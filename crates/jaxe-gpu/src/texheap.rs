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
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource,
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

/// Only change the size of an existing compact pool. Use the actual
/// adapter, never a simulated VRAM tier or software budget.
fn trial_blocks(
    current: (u64, bool),
    capacity: u64,
    discrete: bool,
    budget: Option<u64>,
) -> (u64, bool) {
    if current == (BLOCK_COMPACT, true)
        && discrete
        && ((6 << 30) - (256 << 20)..=8 << 30).contains(&capacity)
        && budget.is_some_and(|b| b > 0 && b <= capacity)
    {
        (16 << 20, true)
    } else {
        current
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
    let current = select_block_size(override_mb.as_deref(),
        crate::heaps::compact_heaps() || crate::cardmem::radeon::tuning().small_textures);
    ALLOCATOR
        .get_or_init(|| {
            let (block, segregated) = if jaxe_core::support::requested("textures")
                && override_mb.is_none()
                && crate::cardmem::auto::enabled()
                && std::env::var_os("JAXE_TEST_VRAM_GB").is_none()
            {
                let capacity = host.adapter_memory();
                let discrete = crate::host::discrete_device(&host.device);
                let budget = host.video_memory().map(|m| m[0]);
                let choice = trial_blocks(current, capacity, discrete, budget);
                tracing::info!(capacity, discrete, ?budget, active = current != choice,
                    "support pack texture pools");
                choice
            } else {
                current
            };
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
    let (grow, reservation) = if jaxe_core::config::driving().memory {
        let reservation = crate::cardmem::reserve_texture(allocator.block);
        (reservation.is_some(), reservation)
    } else {
        (crate::cardmem::may_grow(allocator.block), None)
    };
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
    drop(reservation);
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
    #[ignore = "isolated D3D12 host, compact heaps, expected top block in JAXE_TEST_TOP_MB"]
    fn support_live_texture_pool_places_and_releases_a_texture() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_STATE_COMMON,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
        };
        let expected: u64 = std::env::var("JAXE_TEST_TOP_MB").unwrap().parse().unwrap();
        let host = crate::host::host().expect("D3D12 device");
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1024,
            Height: 1024,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let resource = texture(host, &d, D3D12_RESOURCE_STATE_COMMON).unwrap();
        let [count, pooled, all] = blocks().unwrap();
        let [_, live] = bytes().unwrap();
        eprintln!("adapter={} top={} count={count} pooled={pooled} all={all} live={live}",
            host.adapter_name(), block() >> 20);
        assert_eq!(block(), expected << 20);
        assert!(count >= 1 && pooled >= expected << 19 && live >= 4 << 20);
        drop(resource);
        assert!(bytes().unwrap()[1] < live);
    }

    #[test]
    fn support_texture_blocks_require_compact_discrete_capacity_and_a_real_budget() {
        let compact = select_block_size(None, true);
        let roomy = select_block_size(None, false);
        for size in [6, 8] {
            assert_eq!(trial_blocks(compact, size << 30, true, Some(5 << 30)), (16 << 20, true));
        }
        for size in [0, 4, 5, 9, 12, 16, 24] {
            assert_eq!(trial_blocks(compact, size << 30, true, Some(4 << 30)), compact);
        }
        for budget in [None, Some(0), Some(10 << 30)] {
            assert_eq!(trial_blocks(compact, 8 << 30, true, budget), compact);
        }
        assert_eq!(trial_blocks(compact, 8 << 30, false, Some(6 << 30)), compact);
        assert_eq!(trial_blocks(roomy, 8 << 30, true, Some(6 << 30)), roomy);
    }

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
