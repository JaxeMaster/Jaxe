//! Engine-side rendering for the native front end. The title still flushes its
//! dirty bindings to the same list that receives the corresponding work.
//! Direct mode emits immediately. Workers mode reuses the ordered list stream.
//! Keep D3D12 binding, hazard, query and mesh-guard policies in draw::State.

use super::{NEWER_LIST_FUNCTIONS, This, count_dispatch, count_draw, noted, state, with_state};
use crate::frame_lab::{self, Op};
use crate::readers::Tally;
use std::sync::{OnceLock, atomic::Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Direct,
    Workers,
    WorkerCallbacks,
}

// The device, replay policy and graphics table are immutable once the
// title starts. Resolve the matching table just once for all callbacks.
struct Active {
    mode: Mode,
    table: &'static crate::object::Table<160>,
}
static ACTIVE: OnceLock<Active> = OnceLock::new();
static COUNTS: [Tally; 9] = [const { Tally::new() }; 9];
// Order is shared with the engine command entry table. Four existing
// owners (readback, write-back, video and release) report in the same row.
static COMMANDS: [Tally; 32] = [const { Tally::new() }; 32];

pub fn commands_requested() -> bool {
    crate::native_trials::options().commands
}

pub fn builder_ready() -> bool {
    crate::bvh::hooked()
}

#[inline]
pub fn command_recorded(site: usize) {
    COMMANDS[site].add(1);
}

static BAD_OBJECT: Tally = Tally::new();
static BAD_RANGE: Tally = Tally::new();
static QUEUED: Tally = Tally::new();
// Same order as the Series native entry points. A callback is a subset
// of the work handled by that entry, never another draw or dispatch.
static CALLBACKS: [Tally; 16] = [const { Tally::new() }; 16];

pub fn callback_completed(site: usize) {
    CALLBACKS[site].add(1);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    InvalidInput,
    NoList,
    UnsupportedList,
    Topology,
    Callback,
}

static FALLBACKS: [Tally; 5] = [const { Tally::new() }; 5];

/// These events can overlap. A converted draw may also need a list.
#[derive(Clone, Copy)]
pub enum DrawPath {
    Acquired,
    LateMesh,
    Fan,
    Quads,
}

static DRAW_PATHS: [Tally; 4] = [const { Tally::new() }; 4];

pub fn draw_path(path: DrawPath) {
    DRAW_PATHS[path as usize].add(1);
}

/// Available before a direct mesh dispatch has selected a list.
pub fn extended_draw_mode() -> Option<Mode> {
    if !crate::native_trials::options().draws {
        return None;
    }
    ACTIVE.get().map(|a| a.mode)
}

/// Number of packed buffer scopes consumed on the worker, after replay.
#[cfg(feature = "bench")]
pub fn recorded_buffer_scopes() -> u64 {
    crate::native_trials::BUFFERS.get()
}

pub fn queued() -> u64 {
    QUEUED.get()
}

/// Select the execution policy before title threads start. Never write directly
/// to a list whose previous bindings might still be running on another thread.
pub fn select(mode: Mode) -> bool {
    if crate::barriers::legacy::enabled() || ACTIVE.get().is_some() {
        return false;
    }
    let ready = match mode {
        Mode::Direct => noted::select_immediate(),
        Mode::Workers | Mode::WorkerCallbacks => noted::on(),
    };
    if !ready { return false; }
    if mode != Mode::Direct && crate::mesh_emu::pairs::mode() == crate::mesh_emu::pairs::Mode::Off {
        crate::native_trials::start();
    }
    let table = match mode {
        Mode::Direct => &NEWER_LIST_FUNCTIONS,
        Mode::Workers | Mode::WorkerCallbacks => noted::functions(true),
    };
    ACTIVE.set(Active { mode, table }).is_ok()
}

/// The caller retains the live list until emit returns.
pub struct Target(This, Mode);

/// # Safety
/// The caller owns a live title command list through the subsequent emit.
/// No list reset or submission may intervene.
pub unsafe fn target(list: usize) -> Option<Target> {
    let this = list as This;
    if this.is_null() {
        return None;
    }
    let &Active { mode, table: expected } = ACTIVE.get()?;
    // SAFETY: the first field of a live command list is its method table.
    let table = unsafe { this.cast::<*const ()>().read() };
    // Worker-owned mutable state must never be inspected here.
    if table != expected.0.as_ptr().cast()
        || (mode == Mode::Direct && super::host_list(this).is_none())
    {
        return None;
    }
    Some(Target(this, mode))
}

/// The engine changed the list while flushing a direct mesh operation.
///
/// # Safety
/// A nonzero list is the current Series graphics list, owned until return.
pub unsafe fn mesh_after_flush(list: usize, n: u32) {
    // SAFETY: the title just selected this list for DispatchMesh.
    if let Some(target) = unsafe { target(list) } {
        // SAFETY: no other call has run since the lookup.
        unsafe { target.emit(Work::Mesh(n)) };
    } else if list != 0 {
        // The title has already committed the bindings. Keep the final API
        // call on its chosen list, even if it uses an unfamiliar method table.
        let this = list as This;
        type Mesh = extern "system" fn(This, u32, u32, u32);
        // SAFETY: the Series DispatchMesh slot accepts the three group counts.
        let dispatch: Mesh = unsafe {
            let table = this.cast::<*const *const ()>().read();
            std::mem::transmute(*table.add(super::newer_slot(127)))
        };
        dispatch(this, n, 1, 1);
    } else {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::error!("missing graphics list after mesh acquisition"));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Vertices(u32, u32, u32),
    Indices(u32, u32, u32, i32),
    Mesh(u32),
    Groups(u32, u32, u32),
    Indirect {
        signature: usize,
        buffer: usize,
        offset: u64,
    },
}

fn command(stride: u32, args: &[[u32; 4]]) -> Option<(u32, u32, u32)> {
    let [[kind, ..]] = args else { return None };
    let kind = match (*kind, stride) {
        (0, 16) | (1, 20) | (crate::indirect::MESH, 12) => *kind,
        (2 | 105, 12) => 2,
        _ => return None,
    };
    Some((kind, stride, 1))
}

fn argument_address(base: u64, len: u64, offset: u64, stride: u32) -> Option<u64> {
    // Stay inside the supplied resource even when a different allocation
    // happens to occupy the next address. A zero stride cannot describe work.
    let end = offset.checked_add(u64::from(stride))?;
    if stride == 0 || end > len {
        return None;
    }
    base.checked_add(end)?;
    base.checked_add(offset)
}

fn reject(counter: &Tally, reason: &'static str) {
    counter.add(1);
    COUNTS[5].add(1);
    super::INDIRECT.fetch_add(1, Ordering::Relaxed);
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::warn!(reason, "invalid native indirect arguments (first)"));
}

impl Target {
    pub fn handles_callbacks(&self) -> bool {
        self.1 == Mode::WorkerCallbacks
    }

    /// # Safety
    /// The caller owns this context. Each non-null handle points to a live
    /// device object. All title bindings have been flushed.
    pub unsafe fn emit(self, work: Work) {
        let this = self.0;
        let mut indirect = None;
        let mut single_mesh = false;
        if let Work::Indirect {
            signature,
            buffer,
            offset,
        } = work
        {
            let Some((stride, args)) = crate::signature::checked_layout(signature as This) else {
                return reject(&BAD_OBJECT, "missing or foreign command signature");
            };
            let buffer = buffer as This;
            if !crate::resource::is_resource(buffer) {
                return reject(&BAD_OBJECT, "missing or foreign resource");
            }
            let Some((p, len)) = crate::resource::buffer_bytes(buffer) else {
                return reject(&BAD_OBJECT, "indirect arguments require a buffer");
            };
            let Some(at) = argument_address(p as u64, len, offset, stride) else {
                return reject(&BAD_RANGE, "outside argument buffer");
            };
            if self.1 == Mode::Direct || crate::native_trials::options().bind {
                indirect = command(stride, args).map(|call| (call, at));
            } else {
                // Use the layout just checked above. Workers retain the handles.
                single_mesh = matches!((stride, args), (12, [[crate::indirect::MESH, ..]]));
            }
        }
        if matches!(self.1, Mode::Workers | Mode::WorkerCallbacks) {
            if !noted::record_bound(this, &work, indirect) {
                noted::record_native(this, work, single_mesh);
            }
            QUEUED.add(1);
            return;
        }
        match work {
            Work::Vertices(n, instances, first) => {
                frame_lab::note(Op::Draw);
                count_draw();
                with_state(this, |l, s| s.draw(l, n, instances, first, 0));
                COUNTS[0].add(1);
            }
            Work::Indices(n, instances, first, base) => {
                frame_lab::note(Op::Draw);
                count_draw();
                with_state(this, |l, s| s.draw_indexed(l, n, instances, first, base, 0));
                COUNTS[1].add(1);
            }
            Work::Mesh(n) => {
                frame_lab::note(Op::Draw);
                count_draw();
                let direct = state::ret_b_direct(this);
                with_state(this, |l, s| s.dispatch_mesh(l, n, direct));
                COUNTS[2].add(1);
            }
            Work::Groups(x, y, z) => {
                frame_lab::note(Op::Dispatch);
                count_dispatch();
                with_state(this, |l, s| s.dispatch(l, x, y, z, false));
                COUNTS[3].add(1);
            }
            Work::Indirect {
                signature,
                buffer,
                offset,
            } => {
                let signature = signature as This;
                let buffer = buffer as This;
                let Some((call, at)) = indirect else {
                    // Unknown layouts keep normal validation and error reporting.
                    COUNTS[6].add(1);
                    return super::execute_indirect(
                        this,
                        signature,
                        1,
                        buffer,
                        offset,
                        std::ptr::null(),
                        0,
                    );
                };
                frame_lab::note(Op::Indirect);
                count_draw();
                with_state(this, |l, s| {
                    let result = s.execute_indirect(l, call, at, None);
                    if call.0 != 2 {
                        s.queried(l, result.is_ok());
                    }
                    match result {
                        Ok(()) => COUNTS[4].add(1),
                        Err(reason) => {
                            COUNTS[5].add(1);
                            super::INDIRECT.fetch_add(1, Ordering::Relaxed);
                            static FIRST: std::sync::Once = std::sync::Once::new();
                            FIRST.call_once(|| {
                                tracing::warn!(reason, "native indirect skipped (first)")
                            });
                        }
                    }
                });
            }
        }
    }
}

pub fn fallback(reason: Fallback) {
    FALLBACKS[reason as usize].add(1);
}
pub fn masked() {
    COUNTS[7].add(1);
}
pub fn asynchronous() {
    COUNTS[8].add(1);
}

pub(crate) fn report() {
    if let Some(Active { mode, .. }) = ACTIVE.get() {
        let [
            vertices,
            indexed,
            mesh,
            groups,
            indirect,
            skipped,
            other_layout,
            masked,
            asynchronous,
        ] = std::array::from_fn(|i| COUNTS[i].get());
        crate::native_trials::report();
        if commands_requested() {
            let sites = COMMANDS.each_ref().map(Tally::get);
            tracing::info!(?sites, "native engine commands");
        }
        if crate::native_trials::options().draws {
            let [acquired, late_mesh, fans, quads] = DRAW_PATHS.each_ref().map(Tally::get);
            tracing::info!(acquired, late_mesh, fans, quads, "native draw paths");
        }
        let [invalid_input, no_list, unsupported_list, topology, callback] =
            std::array::from_fn(|i| FALLBACKS[i].get());
        let original = invalid_input + no_list + unsupported_list + topology + callback;
        let sites = CALLBACKS.each_ref().map(Tally::get);
        tracing::info!(
            ?mode,
            queued = queued(),
            bad_object = BAD_OBJECT.get(),
            bad_range = BAD_RANGE.get(),
            invalid_input,
            no_list,
            unsupported_list,
            topology,
            callback,
            callbacks_run = sites.iter().sum::<u64>(),
            callback_sites = ?sites,
            vertices,
            indexed,
            mesh,
            groups,
            indirect,
            skipped,
            other_layout,
            original,
            masked,
            asynchronous,
            "native render totals"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_mesh_on_replaced_list_calls_only_its_mesh_slot_once() {
        use crate::object::{Object, Table};
        use std::sync::atomic::AtomicU32;
        static CALLS: AtomicU32 = AtomicU32::new(0);
        extern "system" fn mesh(_: This, x: u32, y: u32, z: u32) {
            CALLS.fetch_add(
                if (x, y, z) == (7, 1, 1) { 1 } else { 100 },
                Ordering::Relaxed,
            );
        }
        static OTHER: Table<160> = {
            let mut slots = [std::ptr::null(); 160];
            slots[129] = mesh as *const ();
            Table(slots)
        };
        let other = Object::new(&OTHER);
        // SAFETY: this live fixture supplies the Series mesh method.
        unsafe { mesh_after_flush(std::ptr::from_ref(&other) as usize, 7) };
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn native_indirect_rejects_overflow_and_cross_buffer_reads() {
        assert_eq!(argument_address(0x1000, 40, 20, 20), Some(0x1014));
        assert_eq!(argument_address(0x1000, 40, 0, 0), None);
        assert_eq!(argument_address(0x1000, 40, 21, 20), None);
        assert_eq!(argument_address(0x1000, 40, u64::MAX, 20), None);
        assert_eq!(argument_address(u64::MAX - 8, 40, 20, 20), None);
        assert_eq!(argument_address(u64::MAX - 8, 40, 0, 20), None);
    }

    #[test]
    fn native_indirect_preserves_strides_and_rejects_mixed_signatures() {
        for (kind, stride, host) in [
            (0, 16, 0),
            (1, 20, 1),
            (2, 12, 2),
            (105, 12, 2),
            (10, 12, 10),
        ] {
            let item = [kind, 0, 0, 0];
            assert_eq!(command(stride, &[item]), Some((host, stride, 1)));
            assert_eq!(command(stride + 4, &[item]), None);
            assert_eq!(command(stride, &[item, item]), None);
        }
        assert_eq!(command(12, &[]), None);
        assert_eq!(command(12, &[[42, 0, 0, 0]]), None);
    }
}
#[cfg(test)]
mod device_tests {
    use super::*;
    use crate::list::{
        ALLOCATOR_IIDS, LIST_IIDS, allocator_release, create_allocator, create_list, list_release,
        noted, with_recording,
    };
    use crate::object::{S_OK, guid};
    use std::ptr::null;

    #[test]
    #[ignore = "isolated Direct3D device and immediate title list"]
    fn native_target_uses_live_list_and_rejects_foreign_tables() {
        let mut device = null();
        let iid = guid(
            0x5405c344,
            0xd457,
            0x444e,
            [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39],
        );
        assert_eq!(
            crate::device::create(null(), &crate::device::CHECKED_VERSION, &iid, &mut device),
            S_OK
        );
        crate::require_gameplay_device().unwrap();
        assert!(select(Mode::Direct));
        assert!(!select(Mode::Workers));
        assert!(!noted::on());
        let mut allocator = null();
        let mut list = null();
        assert_eq!(
            create_allocator(null(), 0, &ALLOCATOR_IIDS[0], &mut allocator),
            S_OK
        );
        assert_eq!(
            create_list(null(), 0, 0, allocator, null(), &LIST_IIDS[0], &mut list),
            S_OK
        );
        // SAFETY: allocator and list are live. Handle the allocator through the table check only.
        unsafe {
            assert!(target(0).is_none());
            assert!(target(allocator as usize).is_none());
            target(list as usize)
                .unwrap()
                .emit(Work::Indices(0, 1, 0, -7));
        }
        assert_eq!(COUNTS[1].get(), 1);
        // SAFETY: both objects are live. Deliberately pass the allocator's
        // table where a command signature is required, then a null handle.
        for signature in [allocator as usize, 0] {
            unsafe {
                target(list as usize).unwrap().emit(Work::Indirect {
                    signature,
                    buffer: 0,
                    offset: 0,
                });
            }
        }
        assert_eq!(BAD_OBJECT.get(), 2);
        assert_eq!(COUNTS[5].get(), 2);
        assert_eq!(BAD_RANGE.get(), 0);
        assert_eq!(COUNTS[4].get(), 0);
        assert_eq!(with_recording(list, |_, _| true), Some(true));
        assert_eq!(list_release(list), 0);
        assert_eq!(allocator_release(allocator), 0);
    }
}
