//! Engine command bridge. One thread owns a context until its call returns.
//! Arguments and any nested pointers belong to that call. Hand transient
//! descriptions to the list synchronously so its recorder takes a copy.
//! Device allocation, worker submission and lifetime tracking stay in Jaxe.
use super::{Context, abi, native};
use abi::commands::{ENTRIES, Site};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    All,
    Transfers,
    Copies,
    Publication,
    Work,
}

static INSTALLED: OnceLock<Group> = OnceLock::new();

impl Group {
    fn parse(value: Option<&str>) -> anyhow::Result<Self> {
        match value {
            None | Some("all") => Ok(Self::All),
            Some("transfers") => Ok(Self::Transfers),
            Some("copies") => Ok(Self::Copies),
            Some("publication") => Ok(Self::Publication),
            Some("work") => Ok(Self::Work),
            _ => anyhow::bail!("JAXE_NATIVE_COMMAND_GROUP must be all, transfers, copies, publication or work"),
        }
    }

    fn requested() -> anyhow::Result<Self> {
        let value = std::env::var("JAXE_NATIVE_COMMAND_GROUP");
        match value {
            Ok(value) => Self::parse(Some(&value)),
            Err(std::env::VarError::NotPresent) => Self::parse(None),
            Err(err) => Err(err.into()),
        }
    }

    fn includes(self, site: Site) -> bool {
        use Site::*;
        let owner = match site {
            Copy | CopyInPlace | Cache | Transitions | FlushGraphics | SubmitGraphics
            | FlushAsync | SubmitAsync | AllocateGraphics | AllocateAsync => Self::Copies,
            Frame | Await => Self::Publication,
            Clear | BeginQuery | ResolveQueries | EndQuery | BeginSegment | EndSegment
            | RateImage | RatePattern | Count | Build | Compact | Restore | BuildAsync
            | CompactAsync | RestoreAsync | InstanceFlags => Self::Work,
        };
        self == Self::All
            || self == owner
            || (self == Self::Transfers && matches!(owner, Self::Copies | Self::Publication))
    }

    fn shared(self) -> bool {
        // Frame calls the shared write-back hook. Keep their routing together.
        self.includes(Site::Frame)
    }

    // Use the same routing for the startup installer and the isolated fixture.
    fn apply(
        self,
        mut replace: impl FnMut(Site, usize, &'static [u8], usize) -> anyhow::Result<()>,
        place: impl FnOnce(usize),
    ) -> anyhow::Result<usize> {
        let mut count = 0;
        for (site, offset, bytes) in ENTRIES {
            if self.includes(site) {
                replace(site, offset, bytes, address(site))?;
                count += 1;
            }
        }
        if self.shared() {
            place(return_view as *const () as usize);
        }
        Ok(count)
    }
}

// Readback already has a permanent owner. Only its counter, write-back,
// video publication and the last step of view recycling follow this group.
#[inline]
pub(crate) fn shared_active() -> bool {
    INSTALLED.get().is_some_and(|group| group.shared())
}

fn image() -> Context {
    #[cfg(test)]
    return tests::image_context();
    #[cfg(not(test))]
    return Context(super::BASE.load(Ordering::Acquire));
}

// These private adapters are reachable only via the table below. The only
// indirect calls are to fixed helpers of the checked image and to the
// current command list. No pointer or borrowed description crosses a cut.
fn helper(rva: usize) -> usize {
    #[cfg(test)]
    return tests::helper(rva);
    #[cfg(not(test))]
    return image().0 + rva;
}

macro_rules! invoke {
    ($entry:expr, ($($arg:ty),*) -> $ret:ty, $($value:expr),* $(,)?) => {{
        let address: usize = $entry;
        // SAFETY: the function signature at each call is the ABI of the
        // indicated checked helper or list slot. Calls are synchronous.
        let f: extern "system" fn($($arg),*) -> $ret = unsafe { std::mem::transmute(address) };
        f($($value),*)
    }};
}

#[derive(Clone, Copy)]
struct List(usize);

impl List {
    fn slot(self, index: usize) -> usize {
        Context(Context(self.0).get(0)).get(index * 8)
    }
}

#[derive(Clone, Copy)]
struct Block {
    base: Context,
    compute: bool,
}

impl Block {
    fn graphics(ctx: usize) -> Self {
        Self::new(ctx + abi::GRAPHICS_BLOCK, false)
    }

    fn new(base: usize, compute: bool) -> Self {
        Self {
            base: Context(base),
            compute,
        }
    }

    fn owner(self) -> usize {
        self.base.0
            - if self.compute {
                abi::ASYNC_BLOCK
            } else {
                abi::GRAPHICS_BLOCK
            }
    }

    fn list(self) -> List {
        let mut p: usize = self.base.get(abi::LIST);
        if p == 0 {
            let acquire = if self.compute {
                abi::ACQUIRE_ASYNC
            } else {
                abi::ACQUIRE_GRAPHICS
            };
            invoke!(helper(acquire), (usize) -> (), self.base.0);
            p = self.base.get(abi::LIST);
        }
        List(p)
    }

    // Clear and RT handlers also flush internally. With the transfer group
    // absent both checked flush entries still lead to the original methods.
    fn flush_for_work(self) {
        if INSTALLED.get() == Some(&Group::Work) {
            let at = if self.compute { abi::FLUSH_ASYNC } else { abi::FLUSH_BARRIERS };
            invoke!(helper(at), (usize) -> (), self.base.0);
        } else {
            self.flush(false);
        }
    }

    // The title passes group descriptions by value to the list. Clear
    // pending state only after the recorder has copied nested barriers.
    fn flush(self, force: bool) {
        const COUNT: usize = 0x1b1a0;
        if !force && self.base.get::<u32>(COUNT) == 0 {
            return;
        }
        let list = self.list();
        let count = self.base.get::<u32>(COUNT);
        invoke!(list.slot(146), (usize,u32,usize) -> (), list.0,count,self.base.0+0xa0);
        self.base.set(COUNT, [0u64; 3]);
    }
}

mod clear;
mod queries;
mod rays;
#[cfg(test)]
mod tests;
mod transfers;

fn address(site: Site) -> usize {
    use Site::*;
    let p = match site {
        Copy => transfers::copy as *const (),
        Clear => clear::targets as *const (),
        BeginQuery => queries::begin as *const (),
        ResolveQueries => queries::resolve as *const (),
        Cache => cache as *const (),
        EndSegment => queries::stop as *const (),
        BeginSegment => queries::start as *const (),
        RateImage => rate_image as *const (),
        RatePattern => rate_pattern as *const (),
        CopyInPlace => transfers::in_place as *const (),
        Transitions => transitions as *const (),
        FlushGraphics => flush_graphics as *const (),
        SubmitGraphics => submit_graphics as *const (),
        FlushAsync => flush_async as *const (),
        SubmitAsync => submit_async as *const (),
        AllocateGraphics => allocate_graphics as *const (),
        AllocateAsync => allocate_async as *const (),
        EndQuery => queries::end as *const (),
        Count => count as *const (),
        Frame => frame as *const (),
        Await => wait as *const (),
        Build => rays::build::<false> as *const (),
        Compact => rays::compact::<false> as *const (),
        Restore => rays::restore::<false> as *const (),
        BuildAsync => rays::build::<true> as *const (),
        CompactAsync => rays::compact::<true> as *const (),
        RestoreAsync => rays::restore::<true> as *const (),
        InstanceFlags => rays::instance_flags as *const (),
    };
    p as usize
}

fn valid(size: usize, matches: impl Fn(usize, &[u8]) -> bool) -> bool {
    // Includes the last texture metadata global read by clear.
    size >= 0xa943ac8
        && ENTRIES.iter().all(|&(site, at, signature)| {
            address(site) != 0
                && at < size
                && signature.len() <= size - at
                && signature.len() >= 5
                && matches(at, signature)
        })
}

// Only an automatic request may keep the existing command path on a
// failed preflight. Never recover after the first replacement starts.
fn preflight(
    automatic: bool,
    integrations: bool,
    entries_match: impl FnOnce() -> bool,
) -> anyhow::Result<Option<Group>> {
    let unavailable = if !integrations {
        Some("native commands require heap, video, view and BVH integration")
    } else if !entries_match() {
        Some("native command entry mismatch")
    } else {
        None
    };
    if let Some(reason) = unavailable {
        anyhow::ensure!(automatic, reason);
        tracing::warn!(reason, "native engine commands inactive");
        return Ok(None);
    }
    // A group alone has never opted in to partial command recording.
    if automatic {
        Ok(Some(Group::All))
    } else {
        Group::requested().map(Some)
    }
}

/// # Safety
/// The supported image is mapped and its required hooks are in place.
/// No game thread may run before the last replacement succeeds.
pub(super) unsafe fn install(base: usize, size: usize) -> anyhow::Result<()> {
    anyhow::ensure!(INSTALLED.get().is_none(), "native commands already installed");
    let automatic = std::env::var("JAXE_NATIVE_COMMANDS").is_ok_and(|v| v.trim() == "auto");
    let Some(group) = preflight(
        automatic,
        crate::heap_events::writeback_ready()
            && crate::hooks::native_recycling_ready()
            && native::builder_ready(),
        || valid(size, |off, bytes| {
            // SAFETY: checked image span, matching build and no running threads.
            unsafe { std::slice::from_raw_parts((base + off) as *const u8, bytes.len()) == bytes }
        }),
    )? else {
        return Ok(());
    };
    let count = group.apply(
        |_, offset, bytes, handler| {
            // SAFETY: all sites were checked before the first replacement.
            // Any installation failure aborts startup before gameplay.
            unsafe { jaxe_loader::replace(base + offset, bytes, handler) }?;
            Ok(())
        },
        |release| jaxe_hle::slotfree::placed(release),
    )?;
    INSTALLED.set(group).map_err(|_| anyhow::anyhow!("duplicate command installation"))?;
    tracing::info!(
        new_entries = count,
        existing = if group.shared() { 4 } else { 0 },
        ?group,
        "native engine commands active"
    );
    Ok(())
}

#[inline]
fn record(site: Site) {
    native::command_recorded(site as usize);
}

// Draws and indirect async dispatches already have the context. When
// Jaxe owns the flush, go straight to the same recorder as the external
// entry. A requested group is insufficient until installation succeeds.
#[inline]
pub(super) fn flush_before_draw(ctx: Context, image: Context, compute: bool) {
    let (site, block, entry) = if compute {
        (Site::FlushAsync, abi::ASYNC_BLOCK, abi::FLUSH_ASYNC)
    } else {
        (Site::FlushGraphics, abi::GRAPHICS_BLOCK, abi::FLUSH_BARRIERS)
    };
    if INSTALLED.get().is_some_and(|group| group.includes(site)) {
        record(site);
        Block::new(ctx.0 + block, compute).flush(false);
    } else {
        ctx.call(image, block, entry);
    }
}

extern "system" fn flush_graphics(block: usize) {
    record(Site::FlushGraphics);
    Block::new(block, false).flush(false);
}
extern "system" fn flush_async(block: usize) {
    record(Site::FlushAsync);
    Block::new(block, true).flush(false);
}
extern "system" fn submit_graphics(block: usize) {
    record(Site::SubmitGraphics);
    Block::new(block, false).flush(true);
}
extern "system" fn submit_async(block: usize) {
    record(Site::SubmitAsync);
    Block::new(block, true).flush(true);
}

extern "system" fn allocate_graphics(owner: usize, bytes: u32, align: u32) -> usize {
    record(Site::AllocateGraphics);
    invoke!(helper(0x4d9f3e0), (usize,u32,u32) -> usize,Context(owner).get(8),bytes,align)
}
extern "system" fn allocate_async(owner: usize, bytes: u32, align: u32) -> usize {
    record(Site::AllocateAsync);
    invoke!(helper(0x4e32420), (usize,u32,u32) -> usize,Context(owner).get(8),bytes,align)
}

extern "system" fn cache(ctx: usize) {
    record(Site::Cache);
    let list = Block::graphics(ctx).list();
    invoke!(list.slot(131),(usize,u32,u32,u64,u64)->(),list.0,0xc280,0x20000,0,0xffff_ffff_ff00);
}

// Neither console shading-rate extension has a Jaxe method. Keep the
// context caches and list acquisition. Do not send an unsupported opcode.
extern "system" fn rate_image(ctx: usize, view: usize) {
    record(Site::RateImage);
    let c = Context(ctx);
    if c.get::<usize>(0x47a28) != view {
        c.set(0x47a28, view);
        Block::graphics(ctx).list();
    }
}

extern "system" fn rate_pattern(ctx: usize, value: u32) {
    record(Site::RatePattern);
    let c = Context(ctx);
    if c.get::<u32>(0x47a30) != value {
        Block::graphics(ctx).list();
        c.set(0x47a30, value);
    }
}

extern "system" fn transitions(mut item: usize) {
    record(Site::Transitions);
    let img = image();
    if item == 0 && img.get::<u8>(0x75deff0) != 1 {
        return;
    }
    #[cfg(not(test))]
    let slot = Context(crate::hooks::title_tls_block());
    #[cfg(test)]
    let slot = tests::tls();
    let saved = slot.get::<usize>(0x12a8);
    let main = img.get::<usize>(0x75defe8);
    slot.set(0x12a8, main);
    while item != 0 {
        invoke!(helper(0x4e3b090),(usize)->(),item);
        item = Context(item).get(0);
    }
    invoke!(helper(0x4e9e100),(usize)->(),main);
    slot.set(0x12a8, saved);
}

// On the PC these allocations are coherent. Publish stores before allowing
// any consumer to read them. Heap event tracking runs before this call.
pub(crate) fn writeback(address: usize, len: usize) -> u64 {
    #[cfg(test)]
    tests::log(&[28, address as u64, len as u64]);
    native::command_recorded(16);
    std::sync::atomic::fence(Ordering::SeqCst);
    address.wrapping_add(len).wrapping_sub(1) as u64
}

extern "system" fn frame() -> u8 {
    record(Site::Frame);
    let img = image();
    for i in 0..3 {
        // Each 64-bit state holds a bottom cursor followed by a top cursor.
        // Only the bottom cursor gives the byte count for this heap.
        let offset = size_of::<u64>() * i;
        crate::heap_events::written_back(
            img.get(0x77ae318 + offset),
            img.get::<u32>(0x77ae348 + offset) as usize,
        );
    }
    crate::heap_events::written_back(img.get(0x77ae390), img.get(0x77ae398));
    invoke!(helper(0x44b6a0),()->(),);
    1
}

extern "system" fn count() {
    record(Site::Count);
    // SAFETY: aligned, process-lifetime counter in the checked image.
    let counter = unsafe { &*((image().0 + 0x6891a00) as *const AtomicU64) };
    counter.fetch_add(1, Ordering::Relaxed);
}

extern "system" fn wait(queue: usize, fence: u64, mode: u32) -> u64 {
    record(Site::Await);
    let mut callback = [0usize, helper(0x10a330), 0, 0];
    invoke!(helper(0x4fb0ad0),(usize,u64,*mut usize,u32)->u64,queue,fence & 0x00ff_ffff_ffff_ffff,callback.as_mut_ptr(),mode)
}

fn push(head: &AtomicU64, index: u32, mut link: impl FnMut(u32)) -> u64 {
    let mut old = head.load(Ordering::Acquire);
    loop {
        link(old as u32);
        let tag = ((old >> 32) as u32).wrapping_add(1);
        let next = ((tag as u64) << 32) | index as u64;
        match head.compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(prev) => return prev,
            Err(current) => old = current,
        }
    }
}

extern "system" fn return_view(slot: u64) -> u64 {
    native::command_recorded(20);
    let img = image();
    let pool = Context(img.get(0x75e74e0));
    let stride: usize = pool.get(0x30);
    let index = (slot as usize - img.get::<usize>(0x75e74e8)) / stride;
    // SAFETY: this is the aligned tagged head shared with the engine's
    // allocator. The retired slot is exclusively ours until the CAS succeeds.
    let head = unsafe { &*((img.0 + 0x75e74f0) as *const AtomicU64) };
    push(head, index as u32, |prior| {
        Context(slot as usize).set(0, prior)
    })
}
