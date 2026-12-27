//! A growing handle may keep the same resource and add tile leases. Most host
//! descriptors already start at the first visible level. Only a genuinely
//! missing prefix of the *host* chain can save physical memory here.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

mod arena;
#[cfg(test)]
mod tests;

const TILE: u64 = 65536;
const MIN_SAVED: u32 = 8; // 512 KiB
const MAX_LEVELS: usize = 16;

static PLACED: AtomicU64 = AtomicU64::new(0);
static FALLBACK: AtomicU64 = AtomicU64::new(0);
static GROWTH: AtomicU64 = AtomicU64::new(0);
static MAPS: AtomicU64 = AtomicU64::new(0);
static THROTTLED: AtomicU64 = AtomicU64::new(0);
static NO_ROOM: AtomicU64 = AtomicU64::new(0);
static PROBES: AtomicU64 = AtomicU64::new(0);

// Promotion is speculative. Give a burst of new handles one chance every
// four presents without banking idle frames. Existing leases can grow
// immediately. Never wait for a permit on the streaming thread.
fn take_turn(next: &AtomicU64, frame: u64) -> bool {
    next.fetch_update(Relaxed, Relaxed, |due| {
        (frame >= due).then(|| frame.saturating_add(4))
    })
    .is_ok()
}

pub(crate) fn admit_stream() -> bool {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if take_turn(&NEXT, crate::queue::presented()) {
        true
    } else {
        THROTTLED.fetch_add(1, Relaxed);
        false
    }
}

// Tight BC blocks are a lower bound. Padding and the packed tail may
// cost more. The actual driver layout and arena lease remain authoritative.
fn minimum_tiles(d: &D3D12_RESOURCE_DESC, first: u32) -> Option<u32> {
    if !eligible(d, first) {
        return None;
    }
    let bytes = if matches!(d.Format.0, 70..=72 | 79..=81) { 8 } else { 16 };
    let mut total = 0u64;
    for level in first..u32::from(d.MipLevels) {
        let w = (d.Width >> level).max(1).div_ceil(4);
        let h = u64::from((d.Height >> level).max(1)).div_ceil(4);
        total = total.checked_add(w.checked_mul(h)?.checked_mul(bytes)?)?;
    }
    total.div_ceil(TILE).try_into().ok()
}

pub(crate) fn has_room(d: &D3D12_RESOURCE_DESC, first: u32) -> bool {
    if minimum_tiles(d, first).is_some_and(arena::may_fit) {
        PROBES.fetch_add(1, Relaxed);
        true
    } else {
        NO_ROOM.fetch_add(1, Relaxed);
        false
    }
}

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_MIP_TILES").as_deref() == Ok("1"))
}

pub(crate) fn report() {
    if !enabled() {
        return;
    }
    let (committed, live, created, reused) = arena::stats();
    tracing::info!(
        placed = PLACED.load(Relaxed),
        probes = PROBES.load(Relaxed),
        throttled = THROTTLED.load(Relaxed),
        no_room = NO_ROOM.load(Relaxed),
        fallback = FALLBACK.load(Relaxed),
        added_ranges = GROWTH.load(Relaxed),
        mappings = MAPS.load(Relaxed),
        committed_bytes = committed,
        held_bytes = live,
        heaps_created = created,
        ranges_reused = reused,
        "physical mip pool"
    );
}

fn eligible(d: &D3D12_RESOURCE_DESC, first: u32) -> bool {
    first > 0
        && first < u32::from(d.MipLevels)
        && d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.DepthOrArraySize == 1
        && d.SampleDesc.Count == 1
        && d.Flags == D3D12_RESOURCE_FLAG_NONE
        && d.Width.max(u64::from(d.Height)) >= 1024
        && (2..=MAX_LEVELS as u16).contains(&d.MipLevels)
        && matches!(d.Format.0,70..=84|94..=99)
}

pub(crate) fn candidate(d: &D3D12_RESOURCE_DESC, (base, held): (u32, u32)) -> u32 {
    if !enabled() {
        return 0;
    }
    let first = held.saturating_sub(base);
    if eligible(d, first) {
        first
    } else {
        PLACED.fetch_add(1, Relaxed);
        0
    }
}

// Include the whole packed tail even for only its last level. Use actual
// tiling from the driver, including padding, to decide whether to pool.
fn worthwhile(total: u32, backed: u32) -> bool {
    backed > 0 && backed <= total / 2 && total - backed >= MIN_SAVED && backed <= arena::MAX_RUN
}

pub(crate) fn reserve(
    host: &Host,
    d: D3D12_RESOURCE_DESC,
    first: u32,
) -> Option<(ID3D12Resource, Box<Tiles>)> {
    if first == 0 {
        return None;
    }
    let result = try_reserve(host, d, first);
    if result.is_none() {
        FALLBACK.fetch_add(1, Relaxed);
    }
    result
}

fn try_reserve(
    host: &Host,
    mut d: D3D12_RESOURCE_DESC,
    first: u32,
) -> Option<(ID3D12Resource, Box<Tiles>)> {
    if !eligible(&d, first) || crate::sparse::tier(&host.device) < D3D12_TILED_RESOURCES_TIER_2.0 {
        return None;
    }
    d.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE;
    d.Alignment = 0;
    let mut resource: Option<ID3D12Resource> = None;
    let mut packed = D3D12_PACKED_MIP_INFO::default();
    let mut n = u32::from(d.MipLevels);
    let mut layout = [D3D12_SUBRESOURCE_TILING::default(); MAX_LEVELS];
    let mut total = 0;
    // SAFETY: single-plane BC texture and storage for every mip.
    unsafe {
        host.device
            .CreateReservedResource(&d, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut resource)
            .ok()?;
        host.device.GetResourceTiling(
            resource.as_ref()?,
            Some(&mut total),
            Some(&mut packed),
            None,
            Some(&mut n),
            0,
            layout.as_mut_ptr(),
        );
    }
    let standard = u32::from(packed.NumStandardMips);
    if standard == 0
        || standard > n
        || standard + u32::from(packed.NumPackedMips) != u32::from(d.MipLevels)
    {
        return None;
    }
    let mut counts = Vec::with_capacity(n as usize);
    for m in &layout[..standard as usize] {
        counts.push(
            m.WidthInTiles
                .checked_mul(u32::from(m.HeightInTiles))?
                .checked_mul(u32::from(m.DepthInTiles))?,
        );
    }
    if packed.NumPackedMips != 0 {
        counts.push(packed.NumTilesForPackedMips);
    }
    if counts.contains(&0) || counts.iter().sum::<u32>() != total {
        return None;
    }
    let start = first.min(standard);
    let count = counts[start as usize..].iter().sum::<u32>();
    if !worthwhile(total, count) {
        return None;
    }
    // Claim the entire immutable suffix before publishing the resource.
    // Pool exhaustion and allocation failures can still use placed storage.
    let lease = arena::acquire(host, count)?;
    let clear = if lease.recycled {
        Some(recycled_clear(host, &d, start)?)
    } else {
        None
    };
    Some((
        resource?,
        Box::new(Tiles {
            growth: std::sync::Mutex::new(Growth {
                first,
                start,
                extra: Vec::new(),
            }),
            start,
            counts,
            lease,
            clear,
            mapped: std::sync::Once::new(),
        }),
    ))
}

struct Addition {
    start: u32,
    end: u32,
    lease: arena::Lease,
    clear: Option<Clear>,
    mapped: bool,
}

struct Growth {
    first: u32,
    start: u32,
    extra: Vec<Addition>,
}

pub(crate) struct Tiles {
    growth: std::sync::Mutex<Growth>,
    start: u32,
    counts: Vec<u32>,
    lease: arena::Lease,
    clear: Option<Clear>,
    mapped: std::sync::Once,
}

impl Tiles {
    pub(crate) fn bytes(&self) -> u64 {
        let growth = self.growth.lock().unwrap_or_else(|e| e.into_inner());
        u64::from(self.lease.len() + growth.extra.iter().map(|a| a.lease.len()).sum::<u32>()) * TILE
    }

    pub(crate) fn first(&self) -> u32 {
        self.growth.lock().unwrap_or_else(|e| e.into_inner()).first
    }

    /// Reserve before any reads target this level. Never remap an existing
    /// region, especially the single packed tail. Failure keeps the old SRV.
    pub(crate) fn extend(
        &self,
        h: &Host,
        d: &D3D12_RESOURCE_DESC,
        old: u32,
        first: u32,
    ) -> Option<u64> {
        let mut growth = self.growth.lock().unwrap_or_else(|e| e.into_inner());
        if !self.mapped.is_completed() || growth.first != old || first >= old {
            return None;
        }
        let end = growth.start;
        let start = first.min(end);
        let count = self.counts[start as usize..end as usize]
            .iter()
            .sum::<u32>();
        if count > 0 {
            let lease = arena::acquire(h, count)?;
            let clear = if lease.recycled {
                let mut clear = recycled_clear(h, d, start)?;
                clear.footprints.truncate((end - start) as usize);
                Some(clear)
            } else {
                None
            };
            growth.extra.push(Addition {
                start,
                end,
                lease,
                clear,
                mapped: false,
            });
        }
        growth.start = start;
        growth.first = first;
        Some(u64::from(count) * TILE)
    }

    /// The caller records the handle's first use under the graphics submission
    /// lock. Uploads and retained-level copies share this single mapping.
    pub(crate) fn activate(
        &self,
        h: &Host,
        res: &ID3D12Resource,
        list: &ID3D12GraphicsCommandList,
    ) {
        self.mapped.call_once(|| {
            map(
                h,
                res,
                self.start,
                &self.counts[self.start as usize..],
                &self.lease,
            );
            if let Some(clear) = &self.clear {
                clear.record(list, res, self.start);
            }
            MAPS.fetch_add(1, Relaxed);
        });
    }

    pub(crate) fn activate_growth(
        &self,
        h: &Host,
        res: &ID3D12Resource,
        list: &ID3D12GraphicsCommandList,
        rest: D3D12_RESOURCE_STATES,
    ) {
        let mut growth = self.growth.lock().unwrap_or_else(|e| e.into_inner());
        for a in growth.extra.iter_mut().filter(|a| !a.mapped) {
            map(
                h,
                res,
                a.start,
                &self.counts[a.start as usize..a.end as usize],
                &a.lease,
            );
            if let Some(clear) = &a.clear {
                // SAFETY: the previous drain left this resource at rest.
                // Only clear the newly mapped prefix. Older levels stay intact.
                unsafe {
                    list.ResourceBarrier(&[transition(res, rest, D3D12_RESOURCE_STATE_COPY_DEST)]);
                }
                clear.record(list, res, a.start);
                unsafe {
                    list.ResourceBarrier(&[transition(res, D3D12_RESOURCE_STATE_COPY_DEST, rest)]);
                }
            }
            a.mapped = true;
            GROWTH.fetch_add(1, Relaxed);
        }
    }
}

fn map(h: &Host, res: &ID3D12Resource, start: u32, counts: &[u32], lease: &arena::Lease) {
    let count = lease.len();
    let offset = lease.offset();
    debug_assert_eq!(counts.iter().sum::<u32>(), count);
    let mut coords = [D3D12_TILED_RESOURCE_COORDINATE::default(); MAX_LEVELS];
    let mut sizes = [D3D12_TILE_REGION_SIZE::default(); MAX_LEVELS];
    for (i, &tiles) in counts.iter().enumerate() {
        coords[i].Subresource = start + i as u32;
        sizes[i].NumTiles = tiles;
    }
    // SAFETY: one non-overlapping run covers exactly these regions. The
    // graphics queue executes mappings before the dependent copy list.
    unsafe {
        h.queues[crate::queues::GRAPHICS].UpdateTileMappings(
            res,
            counts.len() as u32,
            Some(coords.as_ptr()),
            Some(sizes.as_ptr()),
            &lease.heap,
            1,
            None,
            Some(&offset),
            Some(&count),
            D3D12_TILE_MAPPING_FLAG_NONE,
        );
    }
}

// A recycled run may contain texels from its previous owner. Even if a
// storage read fails, or starts midway through a packed tail, no stale
// blocks should be visible. All footprints can read offset zero.
struct Clear {
    source: &'static ID3D12Resource,
    footprints: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
}

fn recycled_clear(h: &Host, d: &D3D12_RESOURCE_DESC, start: u32) -> Option<Clear> {
    const LIMIT: u64 = TILE * arena::MAX_RUN as u64;
    static ZERO: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    let mut footprints = Vec::new();
    for sub in start..u32::from(d.MipLevels) {
        let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut size = 0;
        // SAFETY: a valid subresource and one output footprint.
        unsafe {
            h.device
                .GetCopyableFootprints(d, sub, 1, 0, Some(&mut f), None, None, Some(&mut size))
        };
        if size == 0 || size > LIMIT {
            return None;
        }
        footprints.push(f);
    }
    let source = ZERO
        .get_or_init(|| {
            let (buffer, data) = h.upload_buffer(Pool::Upload, LIMIT)?;
            // SAFETY: this upload buffer is mapped over its entire length.
            unsafe {
                data.write_bytes(0, LIMIT as usize);
                buffer.Unmap(0, None);
            }
            Some(buffer)
        })
        .as_ref()?;
    Some(Clear { source, footprints })
}

impl Clear {
    fn record(&self, list: &ID3D12GraphicsCommandList, res: &ID3D12Resource, start: u32) {
        // SAFETY: borrowed resources stay alive through retirement. The
        // new resource is still in COPY_DEST, and the previous owner was
        // released after all of its submissions finished.
        unsafe {
            list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                        pResourceBefore: std::mem::ManuallyDrop::new(None),
                        pResourceAfter: std::mem::transmute_copy(res),
                    }),
                },
            }]);
            for (i, &f) in self.footprints.iter().enumerate() {
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(self.source),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(res),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: start + i as u32,
                    },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
        }
    }
}

#[test]
fn pooled_backing_requires_both_relative_and_absolute_savings() {
    assert!(!worthwhile(22, 22));
    assert!(!worthwhile(22, 12));
    assert!(!worthwhile(8, 1));
    assert!(worthwhile(16, 8));
    assert!(worthwhile(22, 1));
    assert!(!worthwhile(512, 65));
    assert!(!worthwhile(512, 0));
}
