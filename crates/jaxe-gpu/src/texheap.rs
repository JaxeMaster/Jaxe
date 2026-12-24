//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`BLOCK`]
//! bytes in two pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! The heaps that hold targets have a target's residency tier, critical
//! (`crate::residency`; the system's default for a heap of targets is in
//! the same bucket, so this states it rather than raises it); the others
//! keep the default with the streamed textures in them, for the system to
//! evict first (#9).
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATES, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4,
};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn jaxe_d3d12ma_info_cache(on: i32);
    fn jaxe_d3d12ma_create(
        device: *mut c_void,
        adapter: *mut c_void,
        block: u64,
        segregated: i32,
        target_priority: i32,
        track: i32,
        heaps: *mut *mut c_void,
    ) -> HRESULT;
    fn jaxe_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn jaxe_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn jaxe_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
    fn jaxe_d3d12ma_heaps(heaps: *mut c_void, out: *mut HeapUse, cap: u32) -> u32;
    fn jaxe_d3d12ma_heap_of(texture: *mut c_void) -> u64;
    fn jaxe_d3d12ma_relocate(
        heaps: *mut c_void,
        device: *mut c_void,
        old: *mut c_void,
        state: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
    ) -> HRESULT;
}

/// A heap of a pool of textures that are no targets: its address, its bytes, those in pieces taken, its pool.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct HeapUse {
    pub(crate) heap: u64,
    pub(crate) size: u64,
    pub(crate) taken: u64,
    pub(crate) pool: u64,
}

/// Default heap size of the texture pools (when `JAXE_COMPACT_HEAPS` and
/// `JAXE_TEX_BLOCK_MB` are unset).
pub(crate) const BLOCK: u64 = 64 << 20;
/// Top block size used by size-segregated pools under `JAXE_COMPACT_HEAPS=1`
/// (ported from victory-bogdy V2.4 `vb-engine` `texheap.rs`, GPL-3.0-or-later).
const BLOCK_COMPACT: u64 = 32 << 20;

/// Selects `(top_block_bytes, use_size_segregated_pools)`.
/// - `JAXE_TEX_BLOCK_MB=<8..=256>`: enables 5 size-segregated pools with that
///   top block size.
/// - `JAXE_COMPACT_HEAPS=1`: enables 5 size-segregated pools with a 32 MiB top
///   block (8 / 16 / 16 / 32 / 32 MiB).
/// - Both unset: keeps the exact legacy 3 x 64 MiB pools.
fn select_block_size(override_mb: Option<&str>, compact: bool) -> (u64, bool) {
    if let Some(raw) = override_mb
        && let Ok(mb) = raw.trim().parse::<u64>()
        && (8..=256).contains(&mb)
    {
        return (mb << 20, true);
    }
    if compact {
        (BLOCK_COMPACT, true)
    } else {
        (BLOCK, false)
    }
}

/// Active top block size of the texture pools (for `cardmem` reporting).
pub(crate) fn block() -> u64 {
    ALLOCATOR
        .get()
        .and_then(|a| a.as_ref())
        .map_or(BLOCK, |a| a.block)
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator {
    raw: *mut c_void,
    block: u64,
}
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    if let Some(a) = ALLOCATOR.get() {
        return a.as_ref();
    }
    let override_mb = std::env::var("JAXE_TEX_BLOCK_MB").ok();
    let (block, segregated) = select_block_size(override_mb.as_deref(), crate::heaps::compact_heaps());
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    let mut allocator = std::ptr::null_mut();
                    let target_priority = crate::residency::raw_for_heaps(crate::residency::Priority::Critical);
                    jaxe_d3d12ma_info_cache(i32::from(info_cache()));
                    jaxe_d3d12ma_create(
                        host.device.as_raw(),
                        adapter.as_raw(),
                        block,
                        i32::from(segregated),
                        target_priority,
                        i32::from(compacting()),
                        &mut allocator,
                    )
                    .ok()?;
                    Ok(Allocator {
                        raw: allocator,
                        block,
                    })
                })()
            };
            match made {
                Ok(allocator) => {
                    if segregated {
                        tracing::info!(
                            "placed textures: host textures cut from D3D12 Memory Allocator's 5 size-segregated pools \
                             (top block {} MB; JAXE_COMPACT_HEAPS / JAXE_TEX_BLOCK_MB)",
                            block >> 20
                        );
                    } else {
                        tracing::info!(
                            "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB in the \
                             layer's pools, a heap made while the card's budget allows",
                            block >> 20
                        );
                    }
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let grow = crate::cardmem::may_grow(allocator.block);
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        jaxe_d3d12ma_texture(
            allocator.raw,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

unsafe extern "C" {
    fn jaxe_d3d12ma_pool(heaps: *mut c_void, pool: u32, figures: *mut u64) -> i32;
}

/// By pool (`d3d12ma/shim.cpp` `Heaps`), for a line: the heaps, their MB and the MB of them taken.
pub(crate) fn by_pool() -> String {
    const NAMES: [&str; 5] = ["medium", "targets", "4 KiB", "large", "xlarge"];
    let Some(Some(allocator)) = ALLOCATOR.get() else {
        return String::new();
    };
    let mut said = Vec::new();
    for (pool, name) in NAMES.iter().enumerate() {
        let mut f = [0u64; 3];
        // SAFETY: the allocator is live for the run; the figures are ours.
        if unsafe { jaxe_d3d12ma_pool(allocator.raw, pool as u32, f.as_mut_ptr()) } != 0 {
            said.push(format!("{name} {} of {} MB, {} taken", f[0], f[1] >> 20, f[2] >> 20));
        }
    }
    said.join("; ")
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { jaxe_d3d12ma_bytes(allocator.raw, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        jaxe_d3d12ma_blocks(allocator.raw, &mut count, &mut pooled);
        jaxe_d3d12ma_bytes(allocator.raw, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}

/// `JAXE_TEX_COMPACT=1`: `crate::mips` moves the textures of the emptiest heaps into the free space of the others.
pub(crate) fn compacting() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_TEX_COMPACT").is_ok_and(|v| v.trim() == "1"))
}

/// The heaps with a piece taken while [`compacting`]. Those empty for ten seconds go back to the system here.
pub(crate) fn heaps() -> Vec<HeapUse> {
    let Some(Some(allocator)) = ALLOCATOR.get() else {
        return Vec::new();
    };
    let mut heaps = vec![HeapUse::default(); 1024];
    // SAFETY: the allocator is live for the run; the call writes `len` entries at most.
    let count = unsafe { jaxe_d3d12ma_heaps(allocator.raw, heaps.as_mut_ptr(), heaps.len() as u32) };
    heaps.truncate(count as usize);
    heaps
}

/// The heap of [`heaps`] that holds `texture`; 0: none.
pub(crate) fn heap_of(texture: &ID3D12Resource) -> u64 {
    if !compacting() {
        return 0;
    }
    // SAFETY: a live resource.
    unsafe { jaxe_d3d12ma_heap_of(texture.as_raw()) }
}

/// A texture as `old`, a copy's destination, in a heap that has more taken than `old`'s, and its bytes; none: no such
/// heap has room.
pub(crate) fn relocate(host: &crate::host::Host, old: &ID3D12Resource) -> Option<(ID3D12Resource, u64)> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let mut texture = std::ptr::null_mut();
    let mut bytes = 0;
    // SAFETY: the allocator, the device and the texture are live; the out pointers are ours.
    let made = unsafe {
        jaxe_d3d12ma_relocate(
            allocator.raw,
            host.device.as_raw(),
            old.as_raw(),
            D3D12_RESOURCE_STATE_COPY_DEST.0,
            &mut texture,
            &mut bytes,
        )
    };
    if made.is_err() || texture.is_null() {
        return None;
    }
    crate::made::at("texture moved to a fuller heap", bytes);
    // SAFETY: a reference the call gave us.
    Some((unsafe { ID3D12Resource::from_raw(texture) }, bytes))
}

/// Whether the device's answers for a placed texture's description are kept (`d3d12ma/shim.cpp`, from larp
/// 1.3.2-rc.4 via VODKA: streamed textures share a few descriptions, each placing asked the device once or twice);
/// `JAXE_TEXTURE_ALLOC_INFO_CACHE=0` asks each time.
fn info_cache() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "JAXE_TEXTURE_ALLOC_INFO_CACHE", "placed textures' allocation info asked once")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_block_size_default_compact_and_override() {
        assert_eq!(select_block_size(None, false), (64 << 20, false));
        assert_eq!(select_block_size(None, true), (32 << 20, true));
        assert_eq!(select_block_size(Some("32"), false), (32 << 20, true));
        assert_eq!(select_block_size(Some("16"), true), (16 << 20, true));
        // Out-of-range or unparseable overrides fall back cleanly.
        assert_eq!(select_block_size(Some("4"), false), (64 << 20, false));
        assert_eq!(select_block_size(Some("512"), true), (32 << 20, true));
        assert_eq!(select_block_size(Some("bad"), false), (64 << 20, false));
    }
}
