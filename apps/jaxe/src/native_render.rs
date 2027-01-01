//! Series native draw/dispatch front end. See docs/native-render.md.
//! The high-level interception boundary was inspired by Hustler's PC renderer.
//! No external renderer, shader pack, game files or memory managers are linked.
use jaxe_game::native_render as abi;
use jaxe_gpu::list::native::{self, Fallback, Mode, Work};
use std::cell::Cell;
use std::ffi::OsStr;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub(crate) mod commands;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: [AtomicUsize; abi::SITES.len()] =
    [const { AtomicUsize::new(0) }; abi::SITES.len()];

#[derive(Copy, Clone, PartialEq, Eq)]
enum Queue {
    Draw,
    Compute,
    Async,
}

#[derive(Copy, Clone)]
enum Source {
    Buffer(usize, u32),
    Address(u64),
}

#[derive(Copy, Clone)]
enum Call {
    Vertices(u32, u32, u32),
    Indices(u32, u32, u32, i32),
    Mesh(u32),
    Groups(u32, u32, u32),
    Indirect(usize, Source),
}

#[derive(Debug, PartialEq, Eq)]
struct Pending {
    graphics: u64,
    compute: u64,
}

fn pending(bits: u64, graphics: u64, compute: u64) -> Pending {
    Pending {
        graphics: graphics | (bits & abi::GRAPHICS_MASK),
        compute: compute | (bits & abi::COMPUTE_MASK),
    }
}

fn buffer_offset(flags: u16, start: u32, offset: u32) -> u64 {
    u64::from(if flags & 0x2040 != 0 {
        start.wrapping_add(offset)
    } else {
        offset
    })
}

// The title supplies a shared index buffer for each primitive. Only
// convert complete primitives with a representable index count.
fn converted_draw(
    topology: u8,
    vertices: u32,
    instances: u32,
    first: u32,
) -> Option<(usize, Call, native::DrawPath)> {
    use native::DrawPath;
    let (buffer, count, path) = match topology {
        6 if vertices >= 3 => (
            abi::FAN_INDICES,
            (vertices - 2).checked_mul(3)?,
            DrawPath::Fan,
        ),
        19 if vertices != 0 && vertices.is_multiple_of(4) => (
            abi::QUAD_INDICES,
            vertices.checked_mul(6)? / 4,
            DrawPath::Quads,
        ),
        _ => return None,
    };
    Some((
        buffer,
        Call::Indices(count, instances, 0, first as i32),
        path,
    ))
}

// All access is restricted to this module's checked title entry points. The
// title lends one context to the recording thread until the operation returns.
#[derive(Clone, Copy)]
struct Context(usize);

thread_local! {
    static IN_CALLBACK: Cell<bool> = const { Cell::new(false) };
}

struct Callback {
    entry: usize,
    counter: *mut u32,
    site: usize,
}

impl Callback {
    // The title invokes this synchronously on the recording thread. The
    // callback may record more commands or change the bindings we must emit.
    fn run(self, context: Context, bits: u64) {
        type Entry = extern "system" fn(usize, u64, usize);
        // SAFETY: the supported title owns the registered function and the
        // aligned shared counter. Retain the original counter address, but
        // no Rust borrow of it or the recorder across the callback.
        unsafe {
            let entry: Entry = std::mem::transmute(self.entry);
            IN_CALLBACK.set(true);
            AtomicU32::from_ptr(self.counter).fetch_add(abi::CALLBACK_STEP, Ordering::SeqCst);
            entry(context.0, bits, context.get(abi::CALLBACK_DATA));
            AtomicU32::from_ptr(self.counter).fetch_sub(abi::CALLBACK_STEP, Ordering::SeqCst);
            IN_CALLBACK.set(false);
        }
        native::callback_completed(self.site);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Binding {
    // Shared state propagation uses the mask from before the callback.
    initial: u64,
    current: u64,
}

impl Context {
    fn get<T: Copy>(self, offset: usize) -> T {
        // SAFETY: all callers use verified, initialized fields of the indicated
        // width from the matching build. No reference survives a title call.
        unsafe { ((self.0 + offset) as *const T).read_unaligned() }
    }

    fn set<T: Copy>(self, offset: usize, value: T) {
        // SAFETY: the current recorder owns these binding fields on this thread.
        unsafe { ((self.0 + offset) as *mut T).write_unaligned(value) };
    }

    fn helper(self, rva: usize) -> usize {
        #[cfg(test)]
        {
            coverage_tests::helper(rva)
        }
        #[cfg(not(test))]
        {
            self.0 + rva
        }
    }

    fn bind_graphics(self, image: Context, rva: usize, bits: u64) {
        // SAFETY: the two graphics state binders take the context and dirty mask.
        let bind: extern "system" fn(usize, u64) =
            unsafe { std::mem::transmute(image.helper(rva)) };
        bind(self.0, bits);
    }

    fn call(self, image: Context, block: usize, rva: usize) {
        // SAFETY: the compute binders take only the context. Barrier and
        // list acquisition functions take only the appropriate subobject.
        let f: extern "system" fn(usize) = unsafe { std::mem::transmute(image.helper(rva)) };
        f(self.0 + block);
    }

    fn callback(self, image: Context, site: Option<usize>) -> Result<Option<Callback>, Fallback> {
        let entry = self.get::<usize>(abi::CALLBACK);
        if entry == 0 {
            return Ok(None);
        }
        let site = site.ok_or(Fallback::Callback)?;
        if IN_CALLBACK.get() || !abi::TEXT.contains(&entry.wrapping_sub(image.0)) {
            return Err(Fallback::Callback);
        }
        let counter = self.get::<*mut u32>(abi::CALLBACK_COUNTER);
        if counter.is_null() || !counter.is_aligned() {
            return Err(Fallback::Callback);
        }
        Ok(Some(Callback {
            entry,
            counter,
            site,
        }))
    }

    fn async_dirty(
        self,
        image: Context,
        site: Option<usize>,
        buffer: bool,
        flush: impl FnOnce(),
    ) -> Result<u64, Fallback> {
        // The buffer entry flushes before reading the dirty mask. On this
        // build the flush only submits barriers and clears the barrier block.
        // Validate the registration first so no fallback can repeat a flush.
        let (bits, callback) = if buffer {
            let callback = self.callback(image, site)?;
            flush();
            (self.get(abi::PENDING), callback)
        } else {
            let bits = self.get::<u64>(abi::PENDING);
            if bits & abi::NEEDS_CALLBACK == 0 {
                return Ok(bits);
            }
            (bits, self.callback(image, site)?)
        };
        if bits & abi::NEEDS_CALLBACK != 0
            && let Some(callback) = callback
        {
            callback.run(self, bits);
            return Ok(self.get(abi::PENDING));
        }
        Ok(bits)
    }

    fn prepare(
        self,
        image: Context,
        site: Option<usize>,
        queue: Queue,
    ) -> Result<Binding, Fallback> {
        let bits = self.get::<u64>(abi::PENDING);
        let graphics = self.get::<u64>(abi::GRAPHICS_DIRTY);
        let compute = self.get::<u64>(abi::COMPUTE_DIRTY);
        let state = pending(bits, graphics, compute);
        let (initial, field) = if queue == Queue::Draw {
            (state.graphics, abi::GRAPHICS_DIRTY)
        } else {
            (state.compute, abi::COMPUTE_DIRTY)
        };
        let callback = if initial & abi::NEEDS_CALLBACK != 0 {
            self.callback(image, site)?
        } else {
            None
        };
        // The title owns these words on the recording thread. Preserve the
        // callback's view of all three without rewriting clean state.
        if bits != 0 {
            if state.graphics != graphics {
                self.set(abi::GRAPHICS_DIRTY, state.graphics);
            }
            if state.compute != compute {
                self.set(abi::COMPUTE_DIRTY, state.compute);
            }
            self.set(abi::PENDING, 0_u64);
        }
        let current = if let Some(callback) = callback {
            callback.run(self, initial);
            self.get(field)
        } else {
            initial
        };
        Ok(Binding { initial, current })
    }

    fn bind_draw(self, current: u64, bind: impl FnOnce(usize, u64)) {
        if current == 0 {
            return;
        }
        // Choose the binder before folding in changes made by the callback.
        let binder = if current & !abi::SHARED == 0 {
            abi::BIND_GRAPHICS_ROOTS
        } else {
            abi::BIND_GRAPHICS
        };
        let extra = self.get::<u64>(abi::PENDING);
        if extra != 0 {
            self.set(abi::PENDING, 0_u64);
            self.set(
                abi::COMPUTE_DIRTY,
                self.get::<u64>(abi::COMPUTE_DIRTY) | extra,
            );
        }
        self.set(abi::GRAPHICS_DIRTY, 0_u64);
        bind(binder, current | extra);
    }

    fn flush_draw(
        self,
        mesh: bool,
        list: usize,
        flush: impl FnOnce(),
        acquire: impl FnOnce(),
    ) -> Option<usize> {
        self.set(abi::GRAPHICS_ACTIVE, 1_u8);
        flush();
        if self.get::<usize>(abi::GRAPHICS_PROGRAM) == 0 {
            return None;
        }
        if !mesh {
            return Some(list);
        }
        // Direct mesh (unlike indirect mesh) reads the list after barriers.
        let current = || self.get::<usize>(abi::GRAPHICS_BLOCK + abi::LIST);
        if current() == 0 {
            acquire();
        }
        Some(current())
    }

    fn indirect(self, signature: usize, source: Source) -> Work {
        let (buffer, offset) = match source {
            Source::Buffer(object, offset) => {
                let b = Context(object);
                let flags = b.get::<u16>(0x10);
                let start = if flags & 0x2040 != 0 { b.get(0x14) } else { 0 };
                (b.get(0x20), buffer_offset(flags, start, offset))
            }
            Source::Address(address) => {
                let base = self.get::<u64>(abi::ARGUMENT_BASE);
                (self.get(abi::ARGUMENT_ARENA), address.wrapping_sub(base))
            }
        };
        Work::Indirect {
            signature: self.get(signature),
            buffer,
            offset,
        }
    }

    fn finish_draw(self, image: Context, dirty: Binding, mesh: bool, list: usize) -> Option<usize> {
        self.bind_draw(dirty.current, |binder, bits| {
            self.bind_graphics(image, binder, bits)
        });
        if dirty.initial & abi::SHARED != 0 {
            self.set(
                abi::COMPUTE_DIRTY,
                self.get::<u64>(abi::COMPUTE_DIRTY) | abi::SHARED,
            );
        }
        let selected = self.flush_draw(
            mesh,
            list,
            || commands::flush_before_draw(self, image, false),
            || self.call(image, abi::GRAPHICS_BLOCK, abi::ACQUIRE_GRAPHICS),
        );
        if selected.is_none() {
            native::masked();
        }
        selected
    }

    fn set_index(self, index: usize) {
        if self.get::<usize>(abi::INDEX_BUFFER) != index {
            self.set(abi::INDEX_BUFFER, index);
            self.set(
                abi::GRAPHICS_DIRTY,
                self.get::<u64>(abi::GRAPHICS_DIRTY) | abi::INDEX_DIRTY,
            );
        }
    }

    // Only the binding is temporary. A callback can change the current
    // index, so compare again even when it matched on entry.
    fn with_index(
        self,
        index: usize,
        draw: impl FnOnce() -> Result<(), Fallback>,
    ) -> Result<(), Fallback> {
        let saved = self.get::<usize>(abi::INDEX_BUFFER);
        let dirty = self.get::<u64>(abi::GRAPHICS_DIRTY);
        self.set_index(index);
        let result = draw();
        self.set_index(saved);
        if result.is_err() {
            // Callback rejected before prepare consumed any state. The
            // original entry must see exactly its incoming dirty mask.
            self.set(abi::GRAPHICS_DIRTY, dirty);
        }
        result
    }

    // An error hands the entire call back to the original function. After
    // consuming state, never re-enter it and apply bindings or queries twice.
    fn issue(self, queue: Queue, call: Call, site: usize) -> Result<(), Fallback> {
        if self.0 == 0 || matches!(call, Call::Indirect(_, Source::Buffer(0, _))) {
            return Err(Fallback::InvalidInput);
        }
        let image = Context(BASE.load(Ordering::Acquire));
        let block = if queue == Queue::Async {
            abi::ASYNC_BLOCK
        } else {
            abi::GRAPHICS_BLOCK
        };
        let mut list = self.get::<usize>(block + abi::LIST);
        if list == 0 {
            let mode = native::extended_draw_mode().ok_or(Fallback::NoList)?;
            if let Call::Mesh(n) = call {
                // A direct mesh dispatch selects its list only after the
                // callback, binder and barrier flush. Masked work needs none.
                let site = (mode == Mode::WorkerCallbacks).then_some(site);
                let dirty = self.prepare(image, site, Queue::Draw)?;
                if let Some(selected) = self.finish_draw(image, dirty, true, 0) {
                    // SAFETY: the title just selected its mesh list.
                    unsafe { native::mesh_after_flush(selected, n) };
                }
                native::draw_path(native::DrawPath::LateMesh);
                return Ok(());
            }
            // All other entries acquire before even reading the dirty mask.
            let acquire = if queue == Queue::Async {
                abi::ACQUIRE_ASYNC
            } else {
                abi::ACQUIRE_GRAPHICS
            };
            self.call(image, block, acquire);
            list = self.get(block + abi::LIST);
            if list == 0 {
                return Err(Fallback::NoList);
            }
            native::draw_path(native::DrawPath::Acquired);
        }
        // SAFETY: the title owns the live list. If a direct mesh flush
        // changes it, record() discards the original target.
        let target = unsafe { native::target(list) }.ok_or(Fallback::UnsupportedList)?;
        let site = target.handles_callbacks().then_some(site);
        if let Call::Vertices(n, count, first) = call {
            let topology = self.get::<u8>(abi::TOPOLOGY);
            if matches!(topology, 6 | 19) {
                native::extended_draw_mode().ok_or(Fallback::Topology)?;
                let (buffer, indexed, path) =
                    converted_draw(topology, n, count, first).ok_or(Fallback::Topology)?;
                let index = image.get::<usize>(buffer);
                if index == 0 {
                    return Err(Fallback::Topology);
                }
                self.with_index(index, || {
                    self.record(image, queue, indexed, site, list, target)
                })?;
                native::draw_path(path);
                return Ok(());
            }
        }
        self.record(image, queue, call, site, list, target)
    }

    fn record(
        self,
        image: Context,
        queue: Queue,
        call: Call,
        site: Option<usize>,
        list: usize,
        target: native::Target,
    ) -> Result<(), Fallback> {
        let dirty = if queue == Queue::Async {
            let bits = self.async_dirty(
                image,
                site,
                matches!(call, Call::Indirect(_, Source::Buffer(..))),
                || {
                    commands::flush_before_draw(self, image, true);
                },
            )?;
            Binding {
                initial: bits,
                current: bits,
            }
        } else {
            self.prepare(image, site, queue)?
        };

        match queue {
            Queue::Draw => {
                let Some(current) =
                    self.finish_draw(image, dirty, matches!(call, Call::Mesh(_)), list)
                else {
                    return Ok(());
                };
                if current != list
                    && let Call::Mesh(n) = call
                {
                    // SAFETY: this is the title's newly acquired Series list.
                    // Only dispatch the mesh, never replay the entire function.
                    unsafe { native::mesh_after_flush(current, n) };
                    return Ok(());
                }
            }
            Queue::Compute => {
                if dirty.current != 0 {
                    self.call(image, 0, abi::BIND_COMPUTE);
                }
                if dirty.initial & abi::SHARED != 0 {
                    self.set(
                        abi::GRAPHICS_DIRTY,
                        self.get::<u64>(abi::GRAPHICS_DIRTY) | abi::SHARED,
                    );
                }
            }
            Queue::Async => {
                if dirty.current != 0 {
                    self.call(image, 0, abi::BIND_ASYNC);
                }
                native::asynchronous();
            }
        }
        let work = match call {
            Call::Vertices(n, count, first) => Work::Vertices(n, count, first),
            Call::Indices(n, count, first, base) => Work::Indices(n, count, first, base),
            Call::Mesh(n) => Work::Mesh(n),
            Call::Groups(x, y, z) => Work::Groups(x, y, z),
            Call::Indirect(signature, source) => image.indirect(signature, source),
        };
        // SAFETY: the context owns the list and its arguments. The ordinary
        // recorder retains the same signature and resource lifetime contract.
        unsafe { target.emit(work) };
        Ok(())
    }
}

macro_rules! entries {
    ($($i:literal $name:ident ($($a:ident: $t:ty),*) $q:ident => $op:expr;)*) => {
        $(
            extern "system" fn $name(ctx: usize, $($a: $t),*) {
                if let Err(reason) = Context(ctx).issue(Queue::$q, $op, $i) {
                    native::fallback(reason);
                    // SAFETY: the matching entry and original share this exact ABI.
                    let original: extern "system" fn(usize, $($t),*) =
                        unsafe { std::mem::transmute(ORIGINAL[$i].load(Ordering::Acquire)) };
                    original(ctx, $($a),*);
                }
            }
        )*
        fn handlers() -> [usize; abi::SITES.len()] {
            let mut out = [0; abi::SITES.len()];
            $(out[$i] = $name as *const () as usize;)*
            out
        }
    };
}

entries! {
    0 vertices(n:u32, count:u32, first:u32) Draw => Call::Vertices(n, count, first);
    1 one(n:u32, first:u32, base:i32) Draw => Call::Indices(n, 1, first, base);
    2 indexed(n:u32, count:u32, first:u32, base:i32) Draw => Call::Indices(n, count, first, base);
    3 mesh(n:u32) Draw => Call::Mesh(n);
    4 vertices_buffer(b:usize, at:u32) Draw => Call::Indirect(abi::VERTICES, Source::Buffer(b, at));
    5 indices_buffer(b:usize, at:u32) Draw => Call::Indirect(abi::INDICES, Source::Buffer(b, at));
    6 mesh_buffer(b:usize, at:u32) Draw => Call::Indirect(abi::MESH, Source::Buffer(b, at));
    7 vertices_at(at:u64) Draw => Call::Indirect(abi::VERTICES, Source::Address(at));
    8 indices_at(at:u64) Draw => Call::Indirect(abi::INDICES, Source::Address(at));
    9 mesh_at(at:u64) Draw => Call::Indirect(abi::MESH, Source::Address(at));
    10 compute(x:u32, y:u32, z:u32) Compute => Call::Groups(x,y,z);
    11 compute_buffer(b:usize, at:u32) Compute => Call::Indirect(abi::GROUPS, Source::Buffer(b, at));
    12 compute_at(at:u64, offset:u32) Compute => Call::Indirect(abi::GROUPS, Source::Address(at.wrapping_add(u64::from(offset))));
    13 async_compute(x:u32, y:u32, z:u32) Async => Call::Groups(x,y,z);
    14 async_buffer(b:usize, at:u32) Async => Call::Indirect(abi::ASYNC, Source::Buffer(b, at));
    15 async_at(at:u64) Async => Call::Indirect(abi::ASYNC, Source::Address(at));
}

fn fits(size: usize) -> bool {
    size >= abi::FAN_INDICES + size_of::<usize>()
        && abi::SITES
            .iter()
            .all(|(at, code)| *at < size && code.len() <= size - *at)
}

const FULL: &str = "full";

pub(super) fn full_by_default(value: Option<&OsStr>) -> bool {
    value.is_none_or(|v| v.to_str().is_some_and(|s| s.trim() == FULL))
}

fn mode(value: Option<&OsStr>) -> Option<Mode> {
    let Some(value) = value else {
        return Some(Mode::WorkerCallbacks);
    };
    match value.to_str()?.trim() {
        "1" => Some(Mode::Direct),
        "workers" => Some(Mode::Workers),
        "workers-callbacks" | FULL => Some(Mode::WorkerCallbacks),
        _ => None,
    }
}

fn supports(hash: &str, base: usize, size: usize) -> bool {
    base != 0
        && hash.eq_ignore_ascii_case(abi::BUILD)
        && fits(size)
        && base.checked_add(size).is_some()
}

fn mismatched_entry(
    hooks: &[usize; abi::SITES.len()],
    matches: impl Fn(usize, &[u8]) -> bool,
) -> Option<usize> {
    abi::SITES
        .iter()
        .enumerate()
        .position(|(i, &(at, code))| hooks[i] == 0 || !matches(at, code))
}

/// # Safety
/// Called once on the mapped, fully bound executable before any title thread runs.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) -> anyhow::Result<()> {
    let setting = std::env::var_os("JAXE_NATIVE_RENDER");
    let Some(mode) = mode(setting.as_deref()) else {
        return Ok(());
    };
    if !supports(hash, base, size) {
        tracing::warn!("native renderer inactive for this build");
        return Ok(());
    }
    let hooks = handlers();
    if let Some(i) = mismatched_entry(&hooks, |at, code| {
        // SAFETY: checked image identity and bounds. Check all entries before changing one.
        let entry = unsafe { std::slice::from_raw_parts((base + at) as *const u8, code.len()) };
        entry == code
    }) {
        tracing::warn!(entry = i, "native renderer inactive after entry mismatch");
        return Ok(());
    }
    if !native::select(mode) {
        if setting.is_some() {
            tracing::warn!("native renderer inactive because the requested list mode is unavailable");
        } else {
            tracing::info!("native renderer inactive on legacy barriers or without recorded lists");
        }
        return Ok(());
    }
    if native::commands_requested() {
        // SAFETY: startup remains single-threaded and no title code runs
        // before ALL of the requested sites have been installed.
        unsafe { commands::install(base, size) }?;
    }
    BASE.store(base, Ordering::Release);
    for (i, &(at, code)) in abi::SITES.iter().enumerate() {
        // SAFETY: verified entry, whole position-independent register saves.
        // Any installation error aborts startup before an incomplete set can run.
        unsafe { jaxe_loader::detour(base + at, code, &[], hooks[i], &ORIGINAL[i]) }?;
    }
    tracing::info!(
        entries = hooks.len(),
        ?mode,
        default = setting.is_none(),
        "native renderer active (JAXE_NATIVE_RENDER)"
    );
    Ok(())
}

#[cfg(test)]
mod coverage_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_render_converted_draw_keeps_instances_and_signed_vertex_base() {
        for (topology, vertices, index, expected) in [
            (6, 3, abi::FAN_INDICES, 3),
            (6, 5, abi::FAN_INDICES, 9),
            (19, 4, abi::QUAD_INDICES, 6),
            (19, 12, abi::QUAD_INDICES, 18),
        ] {
            let Some((field, Call::Indices(n, count, first, base), _)) =
                converted_draw(topology, vertices, 4, u32::MAX - 2)
            else {
                panic!("expected an indexed draw");
            };
            assert_eq!(field, index);
            assert_eq!((n, count, first, base), (expected, 4, 0, -3));
        }
        for (topology, n) in [
            (4, 3),
            (6, 0),
            (6, 2),
            (6, u32::MAX),
            (19, 0),
            (19, 5),
            (19, u32::MAX - 3),
        ] {
            assert!(converted_draw(topology, n, 2, 0).is_none());
        }
    }

    #[test]
    fn native_render_restores_a_binding_changed_during_a_converted_draw() {
        let mut storage = vec![0_u64; 0x33000 / 8];
        let ctx = Context(storage.as_mut_ptr() as usize);
        ctx.set(abi::INDEX_BUFFER, 22usize);
        ctx.with_index(22, || {
            assert_eq!(ctx.get::<u64>(abi::GRAPHICS_DIRTY), 0);
            ctx.set(abi::INDEX_BUFFER, 33usize);
            ctx.set(abi::GRAPHICS_DIRTY, 8u64);
            Ok(())
        })
        .unwrap();
        assert_eq!(ctx.get::<usize>(abi::INDEX_BUFFER), 22);
        assert_eq!(ctx.get::<u64>(abi::GRAPHICS_DIRTY), 8 | abi::INDEX_DIRTY);
    }

    #[test]
    fn native_render_mask_keeps_local_state_and_splits_shared_changes() {
        assert_eq!(
            pending(0, 12, 34),
            Pending {
                graphics: 12,
                compute: 34
            }
        );
        assert_eq!(
            pending(1 << 17, 0, 0),
            Pending {
                graphics: 0,
                compute: 1 << 17
            }
        );
        assert_eq!(
            pending(1 << 8, 0, 0),
            Pending {
                graphics: 1 << 8,
                compute: 0
            }
        );
        assert_eq!(
            pending(abi::SHARED, 0, 0),
            Pending {
                graphics: abi::SHARED,
                compute: abi::SHARED
            }
        );
        assert_eq!(
            pending(1 << 63, 0, 0),
            Pending {
                graphics: 0,
                compute: 0
            }
        );
    }

    #[test]
    fn native_render_suballocations_use_32_bit_offsets() {
        assert_eq!(buffer_offset(0, 48, 12), 12);
        assert_eq!(buffer_offset(0x40, 48, 12), 60);
        assert_eq!(buffer_offset(0x2000, u32::MAX, 1), 0);
    }

    #[test]
    fn native_render_refuses_missing_context_and_incomplete_images() {
        assert!(!fits(abi::FAN_INDICES + 7));
        assert!(fits(abi::FAN_INDICES + 8));
        assert!(handlers().iter().all(|h| *h != 0));
        assert_eq!(
            Context(0).issue(Queue::Compute, Call::Groups(1, 1, 1), 10),
            Err(Fallback::InvalidInput)
        );
        let mut data = vec![0_u64; 0x33000 / 8];
        let context = Context(data.as_mut_ptr() as usize);
        context.set(abi::PENDING, 0x1234_u64);
        assert_eq!(
            context.issue(Queue::Draw, Call::Vertices(3, 1, 0), 0),
            Err(Fallback::NoList)
        );
        assert_eq!(context.get::<u64>(abi::PENDING), 0x1234);
    }

    #[test]
    fn native_render_rejects_wrong_build_overflow_or_any_mismatched_entry() {
        let size = abi::FAN_INDICES + size_of::<usize>();
        assert!(supports(abi::BUILD, 1, size));
        assert!(!supports("other", 1, size));
        assert!(!supports(abi::BUILD, 0, size));
        assert!(!supports(abi::BUILD, usize::MAX, size));
        let hooks = handlers();
        assert_eq!(mismatched_entry(&hooks, |_, _| true), None);
        for (i, &(bad, _)) in abi::SITES.iter().enumerate() {
            assert_eq!(mismatched_entry(&hooks, |at, _| at != bad), Some(i));
        }
    }

    #[test]
    fn default_and_full_enable_commands_without_overriding_explicit_legacy_modes() {
        for value in [None, Some(OsStr::new(" full "))] {
            assert!(full_by_default(value));
            assert_eq!(mode(value), Some(Mode::WorkerCallbacks));
        }
        for value in ["workers-callbacks", "workers", "1", "0", "off", "", "invalid"] {
            assert!(!full_by_default(Some(OsStr::new(value))));
        }
    }

    #[test]
    fn native_render_defaults_to_workers_with_callbacks() {
        assert_eq!(mode(None), Some(Mode::WorkerCallbacks));
        assert_eq!(
            mode(Some(OsStr::new("workers-callbacks"))),
            Some(Mode::WorkerCallbacks)
        );
    }

    #[derive(Default)]
    struct Probe {
        calls: u32,
        bits: u64,
        pending: u64,
        graphics: u64,
        compute: u64,
        count: u32,
        nested_fallback: bool,
        field: usize,
        replacement: u64,
        extra: u64,
    }

    extern "system" fn observe(ctx: usize, bits: u64, data: usize) {
        let context = Context(ctx);
        // SAFETY: the fixture owns both objects until the synchronous return.
        let probe = unsafe { &mut *(data as *mut Probe) };
        probe.calls += 1;
        probe.bits = bits;
        probe.pending = context.get(abi::PENDING);
        probe.graphics = context.get(abi::GRAPHICS_DIRTY);
        probe.compute = context.get(abi::COMPUTE_DIRTY);
        let counter = context.get::<*mut u32>(abi::CALLBACK_COUNTER);
        let counter = unsafe { AtomicU32::from_ptr(counter) };
        // A reentrant change to the low bits must survive return.
        probe.count = counter.fetch_add(1, Ordering::SeqCst);
        probe.nested_fallback = matches!(
            context.callback(test_image(), Some(0)),
            Err(Fallback::Callback)
        );
        context.set(abi::PENDING, probe.extra);
        context.set(probe.field, probe.replacement);
    }

    fn test_image() -> Context {
        Context(observe as *const () as usize - abi::TEXT.start)
    }

    fn with_recorder(mut probe: Probe, check: impl FnOnce(Context)) -> Probe {
        let mut storage = vec![0_u64; 0x33000 / 8];
        let c = Context(storage.as_mut_ptr() as usize);
        let counter = AtomicU32::new(13);
        c.set(abi::CALLBACK, observe as *const () as usize);
        c.set(abi::CALLBACK_COUNTER, counter.as_ptr());
        c.set(abi::CALLBACK_DATA, std::ptr::addr_of_mut!(probe) as usize);
        check(c);
        assert_eq!(counter.load(Ordering::SeqCst), 13 + probe.calls);
        assert!(!IN_CALLBACK.get());
        probe
    }

    #[test]
    fn clean_pending_mask_keeps_local_state_and_runs_the_requested_callback() {
        let original = abi::NEEDS_CALLBACK | 2;
        let probe = with_recorder(
            Probe {
                field: abi::GRAPHICS_DIRTY,
                replacement: 1,
                ..Probe::default()
            },
            |c| {
                c.set(abi::GRAPHICS_DIRTY, original);
                c.set(abi::COMPUTE_DIRTY, 4_u64);
                let state = c.prepare(test_image(), Some(5), Queue::Draw).unwrap();
                assert_eq!((state.initial, state.current), (original, 1));
                assert_eq!(c.get::<u64>(abi::COMPUTE_DIRTY), 4);
            },
        );
        assert_eq!((probe.calls, probe.bits, probe.pending), (1, original, 0));
        assert_eq!((probe.graphics, probe.compute), (original, 4));
    }

    #[test]
    fn native_render_draw_callback_updates_roots_before_extra_state_is_merged() {
        let original = abi::NEEDS_CALLBACK | 2;
        let extra = 1 << 19;
        let probe = with_recorder(
            Probe {
                field: abi::GRAPHICS_DIRTY,
                replacement: 1,
                extra,
                ..Probe::default()
            },
            |c| {
                c.set(abi::PENDING, original);
                let state = c.prepare(test_image(), Some(5), Queue::Draw).unwrap();
                assert_eq!(
                    state,
                    Binding {
                        initial: original,
                        current: 1
                    }
                );
                let mut bound = None;
                c.bind_draw(state.current, |binder, mask| {
                    assert_eq!(c.get::<u64>(abi::GRAPHICS_DIRTY), 0);
                    assert_eq!(c.get::<u64>(abi::PENDING), 0);
                    assert_eq!(c.get::<u64>(abi::COMPUTE_DIRTY), original | extra);
                    bound = Some((binder, mask));
                });
                assert_eq!(bound, Some((abi::BIND_GRAPHICS_ROOTS, 1 | extra)));
            },
        );
        assert_eq!(probe.calls, 1);
        assert_eq!((probe.bits, probe.pending), (original, 0));
        assert_eq!((probe.graphics, probe.compute), (original, original));
        assert_eq!(probe.count, abi::CALLBACK_STEP + 13);
        assert!(probe.nested_fallback);
    }

    #[test]
    fn native_render_compute_callback_can_consume_state_and_preserve_pending() {
        let initial = abi::NEEDS_CALLBACK | 1;
        let probe = with_recorder(
            Probe {
                field: abi::COMPUTE_DIRTY,
                extra: 32,
                ..Probe::default()
            },
            |c| {
                c.set(abi::PENDING, initial);
                c.set(abi::GRAPHICS_DIRTY, 4_u64);
                let after = c.prepare(test_image(), Some(10), Queue::Compute).unwrap();
                assert_eq!(
                    after,
                    Binding {
                        initial,
                        current: 0
                    }
                );
                assert_eq!(c.get::<u64>(abi::PENDING), 32);
                assert_eq!(c.get::<u64>(abi::GRAPHICS_DIRTY), 4 | initial);
            },
        );
        assert_eq!((probe.calls, probe.bits), (1, initial));
    }

    #[test]
    fn native_render_buffer_callback_sees_post_flush_mask_and_async_binder_sees_result() {
        let probe = with_recorder(
            Probe {
                field: abi::PENDING,
                replacement: 4,
                ..Probe::default()
            },
            |c| {
                let mut flushes = 0;
                let bits = c.async_dirty(test_image(), Some(14), true, || {
                    flushes += 1;
                    c.set(abi::PENDING, abi::NEEDS_CALLBACK);
                });
                assert_eq!(flushes, 1);
                assert_eq!(bits, Ok(4));
                assert_eq!(
                    c.async_dirty(test_image(), Some(13), false, || panic!()),
                    Ok(4)
                );
            },
        );
        assert_eq!(
            (probe.calls, probe.bits, probe.pending),
            (1, abi::NEEDS_CALLBACK, abi::NEEDS_CALLBACK)
        );
    }

    #[test]
    fn native_render_unsupported_or_disabled_callback_does_not_consume_state() {
        let probe = with_recorder(Probe::default(), |c| {
            let image = test_image();
            c.set(abi::PENDING, abi::NEEDS_CALLBACK);
            let refused = |site| {
                assert_eq!(c.prepare(image, site, Queue::Draw), Err(Fallback::Callback));
                assert_eq!(
                    c.async_dirty(image, site, true, || panic!()),
                    Err(Fallback::Callback)
                );
                assert_eq!(c.get::<u64>(abi::PENDING), abi::NEEDS_CALLBACK);
                assert_eq!(c.get::<u64>(abi::GRAPHICS_DIRTY), 0);
                assert_eq!(c.get::<u64>(abi::COMPUTE_DIRTY), 0);
            };
            refused(None);
            c.set(abi::CALLBACK, image.0 + abi::TEXT.end);
            refused(Some(0));
            c.set(abi::CALLBACK, image.0 + abi::TEXT.start);
            c.set(abi::CALLBACK_COUNTER, 0_usize);
            refused(Some(0));
            c.set(abi::CALLBACK_COUNTER, 3_usize);
            refused(Some(0));
            c.set(abi::CALLBACK, 0_usize);
            let state = c.prepare(image, Some(0), Queue::Draw).unwrap();
            assert_eq!(state.current, abi::NEEDS_CALLBACK);
            c.bind_draw(state.current, |binder, bits| {
                assert_eq!((binder, bits), (abi::BIND_GRAPHICS, abi::NEEDS_CALLBACK));
            });
        });
        assert_eq!(probe.calls, 0);
    }

    #[test]
    fn native_render_preserves_overrides_and_fails_closed_for_unknown_modes() {
        assert_eq!(mode(Some(OsStr::new(" 1 "))), Some(Mode::Direct));
        assert_eq!(mode(Some(OsStr::new("workers"))), Some(Mode::Workers));
        for value in ["", "0", "automatic", "off", "callbacks"] {
            assert_eq!(mode(Some(OsStr::new(value))), None);
        }
    }

    #[test]
    fn native_render_mesh_uses_the_list_after_flush_and_keeps_other_draws_on_their_list() {
        let mut data = vec![0_u64; 0x33000 / 8];
        let context = Context(data.as_mut_ptr() as usize);
        let at = abi::GRAPHICS_BLOCK + abi::LIST;
        context.set(abi::GRAPHICS_PROGRAM, 1_usize);
        context.set(at, 17_usize);
        let changed = || context.set(at, 23_usize);
        assert_eq!(context.flush_draw(true, 17, changed, || panic!()), Some(23));
        assert_eq!(
            context.flush_draw(false, 17, changed, || panic!()),
            Some(17)
        );
        assert_eq!(
            context.flush_draw(
                true,
                23,
                || context.set(at, 0_usize),
                || context.set(at, 31_usize)
            ),
            Some(31)
        );
        context.set(abi::GRAPHICS_PROGRAM, 0_usize);
        assert_eq!(
            context.flush_draw(true, 31, || context.set(at, 0_usize), || panic!()),
            None
        );
        assert_eq!(context.get::<u8>(abi::GRAPHICS_ACTIVE), 1);
    }

    #[test]
    fn native_render_async_buffer_reads_dirty_after_flush_and_defers_callbacks() {
        let mut data = vec![0_u64; 0x33000 / 8];
        let context = Context(data.as_mut_ptr() as usize);
        context.set(abi::PENDING, 2_u64);
        assert_eq!(
            context.async_dirty(Context(0), None, true, || context.set(abi::PENDING, 7_u64)),
            Ok(7)
        );
        assert_eq!(
            context.async_dirty(Context(0), None, false, || panic!()),
            Ok(7)
        );
        context.set(abi::CALLBACK, 1_usize);
        context.set(abi::PENDING, abi::NEEDS_CALLBACK);
        assert_eq!(
            context.async_dirty(Context(0), None, true, || panic!()),
            Err(Fallback::Callback)
        );
        assert_eq!(
            context.async_dirty(Context(0), None, false, || panic!()),
            Err(Fallback::Callback)
        );
        assert_eq!(context.get::<u64>(abi::PENDING), abi::NEEDS_CALLBACK);
    }
}
