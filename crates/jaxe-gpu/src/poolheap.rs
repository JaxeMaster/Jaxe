//! The title's alias pool on the host: its resources' host copies share
//! memory where the title has them share physical pages.
//!
//! The title's render targets, the other textures its passes write and its
//! pass-lifetime buffers lie in one reservation, the alias pool, whose
//! address pages show few physical pages: resources whose passes do not
//! overlap are given the same pages.
//! A drive as a Series S had 1,739 MiB of addresses over 360 MiB of pages.
//! A host copy of memory of its own for each resource holds what the
//! addresses come to, not what the pages do: 1,072 MiB for the 530
//! resources used in one run, 1,645 for all 644.
//!
//! Here the pool's resources are placed in heaps, and two of them
//! overlap only in proportion to the physical bytes they share in the title.
//! JAXE_ALIAS_OVERLAP_LIMIT=0 restores the previous rule, which allowed
//! unrestricted overlap as soon as the pair shared one page. The page
//! restriction is what makes the title's own records enough: the title
//! takes a resource into use by a barrier from the undefined layout, with
//! the discard flag or a clear behind it for a texture, and at that barrier
//! puts every resource that shares a page with it back to undefined
//! (`crate::barriers` passes them unchanged), which is what D3D12 asks of
//! resources that share memory. Two resources the title does not have
//! share get no such barriers between them, however far apart their passes
//! are, so they never overlap here. The title's pages cannot be followed
//! page by page: it gives a resource pages that are not next to each
//! other, and a placed resource is one range of its heap. So the layer
//! packs them itself under the restriction, which came to 387 MiB for
//! those 530 resources and 476 for the 644.
//!
//! **The members** are the title's objects at addresses in the pool
//! ([`member`], at `crate::resource` `create_at_address`; [`gone`] at their
//! end). The title places the pool and creates every object of it before
//! any is used, at start-up and again at a frame reset, where it frees the
//! reservation and takes a new one.
//!
//! **The layout** of a reservation is made at the first host copy asked
//! for in it ([`texture`], [`buffer`]): each member's size and alignment
//! from the device, the physical pages under it from `jaxe_hle`
//! (`crate::regions::pool_pages`), the members packed largest first at the
//! lowest offset where everything they would overlap shares a page with
//! them. JAXE_ALIAS_HEAP_MAX_MB limits individual heaps (512 MiB by
//! default, 0 for one per kind). With a cap, the packer
//! tries alternative orders on pools of 3 to 1024 members and keeps a
//! smaller layout only if it needs no more heaps. JAXE_ALIAS_PACK_SEARCH=0
//! keeps the original largest-first layout.
//! Targets, other textures and buffers stay separate on tier 1 hosts.
//! A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! A placed resource holds its heap (private data), so a layout whose
//! reservation the title freed is dropped here and its heap goes with the
//! last resource in it.
//!
//! Sharing is for a card that has no room for a host copy each
//! (`crate::cardmem::share_pool`); with room, nothing here is used.
//!
//! A heap has the residency tier of what lies in it
//! (`crate::residency::for_alias_heap_flags`): the targets' (or the one
//! heap) critical, as a committed target is, the others elevated.
//!
//! Lock order: [`STATE`] is taken under a texture's own lock
//! (`crate::resource` `hosted`); a buffer's copy asks for its place with no
//! lock of `crate::shadow`'s held. Under it only the reservations' lock
//! (`crate::regions`) is taken, and `jaxe_hle`'s table of pages is
//! asked without waiting for it. A place is fixed per member and nothing
//! is reserved by asking: a copy made and let go unused (another thread's
//! was stored first) leaves nothing behind.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAGS,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_HEAP_TIER_2, ID3D12Heap,
    ID3D12Resource,
};

const PAGE: usize = 64 << 10;

/// A title object at an address of the pool.
struct Member {
    /// The object (several may be made at one address; the last is the
    /// member).
    object: usize,
    /// The end of its title memory.
    end: usize,
    /// Its host copy's description (a buffer's: its bytes on 64 KiB), and
    /// the formats a texture's host copy is made castable to
    /// (`crate::formatviews::casts_for`).
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
}

/// Where a member's host copy lies.
struct Place {
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
}

/// A reservation's layout.
struct Layout {
    range: (usize, usize),
    /// Which placement of the pool it is of
    /// (`crate::regions::pool_placements`).
    placement: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
}

#[derive(Default)]
struct State {
    /// By address.
    members: BTreeMap<usize, Member>,
    layouts: Vec<Layout>,
    /// Reservations (with their placement) no heap could be made for: not
    /// tried again.
    refused: Vec<(usize, usize, u64)>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED_TEXTURES: usize = 1;
const PLACED_BUFFERS: usize = 2;
/// A host copy asked for at a pool address that the layout does not have
/// (made after it), and one whose description is not the one laid out.
const LATE: usize = 3;
const UNLIKE: usize = 4;
/// The pages could not be asked without waiting; a heap was refused; a
/// placement was refused (the caller then makes the copy on its own).
const BUSY: usize = 5;
const NO_HEAP: usize = 6;
const REFUSED: usize = 7;
const COUNTS: usize = 8;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// Of the layout made last: members, the bytes of a host copy each, the
/// heaps' bytes.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title made `object`, of host description `desc`, at `[address,
/// end)` (a buffer's: its bytes on 64 KiB): a member, if the address is in
/// the pool.
/// `casts`: the formats a texture's host copy is made castable to.
pub(crate) fn member(
    object: usize,
    address: usize,
    end: usize,
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
) {
    if crate::regions::pool_range_of(address).is_none() {
        return;
    }
    state().get_or_insert_with(State::default).members.insert(
        address,
        Member {
            object,
            end,
            desc,
            casts,
        },
    );
}

/// `object` at `address` ended.
pub(crate) fn gone(object: usize, address: usize) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if s.members.get(&address).is_some_and(|m| m.object == object) {
        s.members.remove(&address);
    }
}

/// Where the host copy of the texture at `address`, of host description
/// `desc`, is placed: the heap and the offset. `None`: it is made with
/// memory of its own. Then also the pool placement the layout is of
/// ([`crate::regions::pool_placements`]), for [`hold`].
pub(crate) fn texture(
    address: usize,
    desc: &D3D12_RESOURCE_DESC,
) -> Option<(ID3D12Heap, u64, u64)> {
    let found = place(address, desc);
    if found.is_some() {
        COUNT[PLACED_TEXTURES].fetch_add(1, Relaxed);
    }
    found
}

/// As [`texture`], for the host copy of the buffer at `address` of `size`
/// bytes (on 64 KiB).
pub(crate) fn buffer(address: usize, size: u64) -> Option<(ID3D12Heap, u64, u64)> {
    let found = place(address, &buffer_desc(size));
    if found.is_some() {
        COUNT[PLACED_BUFFERS].fetch_add(1, Relaxed);
    }
    found
}

/// A placement the host refused: the caller made the copy on its own.
pub(crate) fn refused() {
    COUNT[REFUSED].fetch_add(1, Relaxed);
}

// {9A1C3F75-7D2E-4F68-A444-62E1D8B5F3CA}
const GENERATION_KEY: windows::core::GUID =
    windows::core::GUID::from_u128(0x9a1c3f75_7d2e_4f68_a444_62e1d8b5f3ca);

/// The pool placement `resource` was placed under ([`hold`]), if it was.
pub(crate) fn generation(resource: &ID3D12Resource) -> Option<u64> {
    let mut generation = 0u64;
    let mut size = 8;
    // SAFETY: GetPrivateData writes at most `size` bytes to this live stack value.
    unsafe {
        resource.GetPrivateData(
            &GENERATION_KEY,
            &mut size,
            Some((&raw mut generation).cast()),
        )
    }
    .ok()
    .filter(|_| size == 8)
    .map(|_| generation)
}

/// `resource`, placed in `heap` under pool placement `generation`, holds
/// it until the host destroys it. `false` where it cannot be made to (said
/// once): the caller lets the resource go and makes the copy on its own.
pub(crate) fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap, generation: u64) -> bool {
    // {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
    const KEY: windows::core::GUID =
        windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the resource.
    match unsafe { resource.SetPrivateDataInterface(&KEY, heap) } {
        Ok(()) => {
            // SAFETY: immutable generation data for this placed resource.
            unsafe {
                resource.SetPrivateData(&GENERATION_KEY, 8, Some((&raw const generation).cast()))
            }
            .is_ok()
        }
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "alias pool: a resource placed in its heap could not be made to hold the heap: made on its own (said once)"));
            false
        }
    }
}

/// The description of a host buffer of `size` bytes, as
/// `Host::uav_buffer_from` makes it.
pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (
        a.Dimension,
        a.Width,
        a.Height,
        a.DepthOrArraySize,
        a.MipLevels,
        a.Format,
        a.SampleDesc.Count,
        a.SampleDesc.Quality,
        a.Flags,
    ) == (
        b.Dimension,
        b.Width,
        b.Height,
        b.DepthOrArraySize,
        b.MipLevels,
        b.Format,
        b.SampleDesc.Count,
        b.SampleDesc.Quality,
        b.Flags,
    )
}

fn place(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64, u64)> {
    let range = crate::regions::pool_range_of(address)?;
    if !crate::cardmem::share_pool() {
        return None;
    }
    let placement = crate::regions::pool_placements();
    let mut g = state();
    let s = g.as_mut()?;
    if !s
        .layouts
        .iter()
        .any(|l| l.range == range && l.placement == placement)
    {
        // The layouts of placements before this one go, and of reservations
        // the title freed: their heaps stay with what is still placed in
        // them.
        let live = crate::regions::pool_ranges();
        s.layouts
            .retain(|l| l.placement == placement && live.contains(&l.range));
        s.refused
            .retain(|r| r.2 == placement && live.contains(&(r.0, r.1)));
        if s.refused.contains(&(range.0, range.1, placement)) {
            return None;
        }
        match lay_out(&s.members, range, placement) {
            Ok(layout) => s.layouts.push(layout),
            Err(Why::Busy) => {
                COUNT[BUSY].fetch_add(1, Relaxed);
                return None;
            }
            Err(Why::NoHeap) => {
                COUNT[NO_HEAP].fetch_add(1, Relaxed);
                s.refused.push((range.0, range.1, placement));
                return None;
            }
        }
    }
    let layout = s
        .layouts
        .iter()
        .find(|l| l.range == range && l.placement == placement)?;
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    Some((layout.heaps[place.heap].clone(), place.offset, placement))
}

enum Why {
    Busy,
    NoHeap,
}

/// Which heap a resource of `desc` goes in on a host whose heaps hold one
/// kind: targets, other textures, buffers.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else if (desc.Flags
        & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL))
        .0
        != 0
    {
        0
    } else {
        1
    }
}

/// The same physical page can occur at several virtual addresses. Keep each
/// byte only once per member, including partial first and last pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PageSpan {
    member: usize,
    start: u32,
    end: u32,
}

fn add_common_bytes(spans: &mut Vec<PageSpan>, common: &mut [Vec<u64>]) {
    spans.sort_unstable();
    spans.dedup_by(|next, prev| {
        if next.member == prev.member && next.start <= prev.end {
            prev.end = prev.end.max(next.end);
            true
        } else {
            false
        }
    });
    for (index, a) in spans.iter().enumerate() {
        for b in &spans[..index] {
            if a.member != b.member {
                let bytes = a.end.min(b.end).saturating_sub(a.start.max(b.start));
                common[a.member][b.member] += u64::from(bytes);
            }
        }
    }
}

/// Equal byte totals can describe different mappings, e.g. [A,B] and
/// [B,A]. For the strict trial, a hole, a different first-byte offset or
/// a mismatched physical page prevents *any* shared host storage.
fn same_mapping(pages: &[(usize, [usize; 2])], a: usize, b: usize, bytes: usize) -> bool {
    let offset = a % PAGE;
    if bytes == 0 || offset != b % PAGE {
        return false;
    }
    let count = bytes.saturating_add(offset).div_ceil(PAGE);
    let slice = |start: usize| {
        let first = pages.partition_point(|p| p.0 < start - offset);
        pages.get(first..first.saturating_add(count))
    };
    let (Some(left), Some(right)) = (slice(a), slice(b)) else { return false };
    left.iter().zip(right).enumerate().all(|(i, (x, y))| {
        x.0 == a - offset + i * PAGE && y.0 == b - offset + i * PAGE && x.1 == y.1
    })
}

/// Each resource may scale differently when allocated on D3D12. Round down
/// on both sides so that neither exposes more than its shared fraction.
fn host_overlap(common: u64, guest: u64, host: u64) -> u64 {
    if guest == 0 {
        return 0;
    }
    ((u128::from(common.min(guest)) * u128::from(host)) / u128::from(guest)) as u64
}

/// Build once per reservation. Store only the lower triangle. A zero bound
/// is safe when two member ranges touch without intersecting.
fn overlap_limits(
    pages: &[(usize, [usize; 2])],
    members: &[(usize, u64, u64)],
) -> Vec<Vec<u64>> {
    let mut spans: HashMap<[usize; 2], Vec<PageSpan>> = HashMap::new();
    for (member, &(start, bytes, _)) in members.iter().enumerate() {
        let end = start.saturating_add(bytes as usize);
        let first = pages.partition_point(|&(base, _)| base < (start & !(PAGE - 1)));
        for &(base, physical) in pages[first..].iter().take_while(|p| p.0 < end) {
            spans.entry(physical).or_default().push(PageSpan {
                member,
                start: start.saturating_sub(base) as u32,
                end: (end - base).min(PAGE) as u32,
            });
        }
    }
    let mut limits: Vec<Vec<u64>> = (0..members.len()).map(|i| vec![0; i]).collect();
    for entries in spans.values_mut() {
        add_common_bytes(entries, &mut limits);
    }
    for (i, row) in limits.iter_mut().enumerate() {
        let (_, guest_i, size_i) = members[i];
        for (j, bytes) in row.iter_mut().enumerate() {
            if *bytes != 0 {
                let (_, guest_j, size_j) = members[j];
                *bytes = host_overlap(*bytes, guest_i, size_i)
                    .min(host_overlap(*bytes, guest_j, size_j));
            }
        }
    }
    limits
}

#[derive(Clone, Copy)]
struct Sharing<'a> {
    pages: &'a [Vec<bool>],
    limits: Option<&'a [Vec<u64>]>,
}

impl Sharing<'_> {
    fn allows(self, i: usize, j: usize, bytes: u64) -> bool {
        self.pages[i][j]
            && self.limits.is_none_or(|limits| bytes <= limits[i.max(j)][i.min(j)])
    }
}

/// The layout of reservation `range`, the pool's `placement`th, for
/// `members` (module comment).
fn lay_out(
    members: &BTreeMap<usize, Member>,
    range: (usize, usize),
    placement: u64,
) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let pages = crate::regions::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (The pages come in address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..]
            .iter()
            .take_while(move |p| p.0 < to)
            .map(|p| p.1)
    };
    struct One {
        address: usize,
        console_bytes: u64,
        desc: D3D12_RESOURCE_DESC,
        size: u64,
        alignment: u64,
        heap: usize,
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    let one_heap = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .is_ok()
        && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let mut ones: Vec<One> = Vec::new();
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (&address, m) in members.range(range.0..range.1) {
        // One the title gave no pages has no memory of the pool's.
        let mut any = false;
        // A format kept apart shares no page here: memory of its own in the pack.
        let apart = own_format(m.desc.Format.0);
        for page in under(address, m.end) {
            if !apart {
                by_page.entry(page).or_default().push(ones.len());
            }
            any = true;
        }
        if !any {
            continue;
        }
        let (size, alignment) = if m.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            (m.desc.Width.next_multiple_of(PAGE as u64), PAGE as u64)
        } else {
            // SAFETY: a plain query on a live device.
            let info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
            if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
                by_page
                    .values_mut()
                    .for_each(|v| v.retain(|&i| i != ones.len()));
                continue;
            }
            // What it takes made castable, where the host says: no less
            // than that.
            let castable = castable_info(host, &m.desc, &m.casts);
            (
                info.SizeInBytes.max(castable.map_or(0, |c| c.0)),
                info.Alignment
                    .max(castable.map_or(0, |c| c.1))
                    .max(PAGE as u64),
            )
        };
        ones.push(One {
            address,
            console_bytes: m.end.saturating_sub(address) as u64,
            desc: m.desc,
            size,
            alignment,
            heap: if one_heap { 0 } else { kind(&m.desc) },
        });
    }
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    let guard_float_alias = crate::barriers::alias_zero_discard();
    let mut common_pages: Vec<Vec<u64>> = if guard_float_alias {
        vec![vec![0; ones.len()]; ones.len()]
    } else {
        Vec::new()
    };
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                if i != j {
                    shares[i][j] = true;
                    if guard_float_alias {
                        common_pages[i][j] += 1;
                    }
                }
            }
        }
    }
    if guard_float_alias {
        for i in 0..ones.len() {
            for j in i + 1..ones.len() {
                if shares[i][j] {
                    let common = common_pages[i][j].saturating_mul(PAGE as u64);
                    if incompatible_float_alias(
                        (&ones[i].desc, ones[i].console_bytes),
                        (&ones[j].desc, ones[j].console_bytes),
                        common,
                    ) {
                        shares[i][j] = false;
                        shares[j][i] = false;
                    }
                }
            }
        }
    }
    // Opt-in isolation for transient lighting corruption. Tighten the
    // eligibility matrix before both greedy placement and layout search.
    if std::env::var("JAXE_ALIAS_EXACT").as_deref() == Ok("1") {
        let mut excluded = 0usize;
        for (i, a) in ones.iter().enumerate() {
            for (j, b) in ones[..i].iter().enumerate() {
                if shares[i][j] && (a.desc != b.desc || a.size != b.size
                    || a.console_bytes != b.console_bytes
                    || !same_mapping(&pages, a.address, b.address, a.console_bytes as usize))
                {
                    shares[i][j] = false;
                    shares[j][i] = false;
                    excluded += 1;
                }
            }
        }
        tracing::info!(placement, excluded, "alias pool: exact mappings only");
    }
    let heaps_n = if one_heap { 1 } else { 3 };
    let items: Vec<PlacedItem> = ones
        .iter()
        .map(|o| PlacedItem {
            size: o.size,
            alignment: o.alignment,
            kind: o.heap,
            address: o.address,
        })
        .collect();
    // The limit can only tighten the existing page and format exclusions.
    let limit_overlap = std::env::var("JAXE_ALIAS_OVERLAP_LIMIT").as_deref() != Ok("0");
    let limits = limit_overlap.then(|| {
        let members: Vec<_> = ones.iter().map(|o| (o.address, o.console_bytes, o.size)).collect();
        overlap_limits(&pages, &members)
    });
    let sharing = Sharing { pages: &shares, limits: limits.as_deref() };
    let max_heap_bytes = alias_heap_max_bytes();
    let (offsets, heap_of, placed, heap_kinds) =
        if max_heap_bytes != 0 && std::env::var("JAXE_ALIAS_PACK_SEARCH").as_deref() != Ok("0") {
            let start = std::time::Instant::now();
            let greedy = first_fit(&items, sharing, max_heap_bytes);
            let before = packed_bytes(&greedy, &items);
            let chosen = improve_packing(&items, sharing, max_heap_bytes, greedy, SEARCH_LIMIT);
            tracing::info!(
                members = items.len(),
                before,
                after = packed_bytes(&chosen, &items),
                search_us = start.elapsed().as_micros() as u64,
                "alias pool: compared placed heap layouts"
            );
            chosen
        } else {
            pack_placed(&items, heaps_n, max_heap_bytes, |i, j, bytes| sharing.allows(i, j, bytes))
        };
    if let Some(limits) = &limits {
        let restricted = limits.iter().enumerate().map(|(i, row)| {
            row.iter().enumerate().filter(|&(j, &limit)| {
                shares[i][j] && items[i].kind == items[j].kind
                    && limit < items[i].size.min(items[j].size)
            }).count()
        }).sum::<usize>();
        tracing::info!(placement, restricted, "alias pool: host overlap limited by shared guest bytes");
    } else {
        tracing::info!(placement, "alias pool: host overlap limit disabled");
    }
    // Audit only after packing. A shared page is a lifetime hint, so a
    // larger overlap is a lead to investigate, not proof of corruption.
    if std::env::var("JAXE_ALIAS_BUFFER_GUARD").as_deref() == Ok("audit") {
        let mut common = HashMap::<(usize, usize), u32>::new();
        for mut members in by_page.into_values() {
            // Each member added its pages in turn. Count each physical
            // page just once, even when mapped twice by the same member.
            members.dedup();
            for (index, &j) in members.iter().enumerate() {
                for &i in &members[..index] {
                    if buffer_pair(&ones[i].desc, &ones[j].desc) {
                        *common.entry((i, j)).or_default() += 1;
                    }
                }
            }
        }
        let mut pairs = 0usize;
        let mut excess = 0usize;
        let mut mixed = 0usize;
        let mut worst = 0u64;
        for heap in &placed {
            for (index, &(a, b, i)) in heap.iter().enumerate() {
                for &(x, y, j) in &heap[..index] {
                    let bytes = b.min(y).saturating_sub(a.max(x));
                    if bytes == 0 || !buffer_pair(&ones[i].desc, &ones[j].desc) {
                        continue;
                    }
                    pairs += 1;
                    let pages = common.get(&(i.min(j), i.max(j))).copied().unwrap_or(0);
                    let backed = u64::from(pages) * PAGE as u64;
                    if bytes > backed {
                        mixed += usize::from(ones[i].desc.Dimension != ones[j].desc.Dimension);
                        excess += 1;
                        worst = worst.max(bytes - backed);
                    }
                }
            }
        }
        tracing::info!(placement, pairs, excess, mixed, worst,
            "alias pool: host buffer overlaps versus shared guest page bytes");
    }
    let heap_flag = |k: usize| -> D3D12_HEAP_FLAGS {
        if one_heap {
            D3D12_HEAP_FLAG_NONE
        } else {
            match k {
                0 => D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
                1 => D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
                _ => D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
            }
        }
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for (n, there) in placed.iter().enumerate() {
        let (size, alignment) = heap_extent(there, &items);
        let flag = heap_flag(heap_kinds[n]);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: size,
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: alignment,
            Flags: flag,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
        let Some(heap) = made.as_ref().ok().and(heap) else {
            tracing::warn!(
                error = ?made.err(),
                bytes = desc.SizeInBytes,
                "alias pool: no heap for its host copies: each gets memory of its own"
            );
            return Err(Why::NoHeap);
        };
        crate::hostmem::heap(crate::hostmem::Pool::AliasPool, &heap);
        // The title's targets lie here: the system's eviction is to take
        // cold textures before them (`crate::residency`, #9). The one heap
        // of a tier 2 host is the case that matters: made with no flags,
        // it would start at the default of a heap of cold textures.
        crate::residency::set_heap(
            &host.device,
            &heap,
            crate::residency::for_alias_heap_flags(flag.0 as u32),
        );
        crate::host::name(&heap, || {
            format!(
                "the alias pool {:#x}+{:#x}, heap {n}",
                range.0,
                range.1 - range.0
            )
        });
        tracing::debug!(
            pool = range.0,
            heap_index = n,
            bytes = desc.SizeInBytes,
            alignment,
            "alias pool: placed heap created"
        );
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    let own: u64 = ones.iter().map(|o| o.size).sum();
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    LAST[0].store(ones.len() as u64, Relaxed);
    LAST[1].store(own, Relaxed);
    LAST[2].store(held, Relaxed);
    tracing::debug!(
        "alias pool: {:#x}+{:#x} laid out on the host: {} members of {} with pages under them, {} MB with memory of its \
         own each, {} MB in {} heap(s), members overlapping only where the title has them share a page",
        range.0,
        range.1 - range.0,
        ones.len(),
        members.range(range.0..range.1).count(),
        own >> 20,
        held >> 20,
        heaps.len(),
    );
    let places = ones
        .iter()
        .enumerate()
        .map(|(i, o)| {
            (
                o.address,
                Place {
                    heap: heap_of[i],
                    offset: offsets[i],
                    desc: o.desc,
                },
            )
        })
        .collect();
    Ok(Layout {
        range,
        placement,
        heaps,
        places,
    })
}

/// The size and alignment of a texture of `desc` made castable to `casts`,
/// where there are any and the host has the call that says.
fn castable_info(
    host: &crate::host::Host,
    desc: &D3D12_RESOURCE_DESC,
    casts: &[u32],
) -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_MIP_REGION, D3D12_RESOURCE_DESC1, ID3D12Device12,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::Interface;
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = host.device.cast().ok()?;
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    };
    let formats: Vec<DXGI_FORMAT> = casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect();
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info =
        unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0)
        .then_some((info.SizeInBytes, info.Alignment))
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let members = state().as_ref().map_or(0, |s| s.members.len());
    tracing::debug!(
        "memory of the alias pool, shared on the host (on: {}): {members} title objects in it now; layouts made {}, the last \
         of {} members, {} MB with memory of its own each, {} MB in its heaps; host copies placed in a heap since the start: \
         {} textures, {} buffers; made with memory of their own: {} not in the layout (made after it), {} of another \
         description than laid out, {} whose placement the host refused (each expected 0); layouts put off because the \
         pages' table was busy {}, heaps refused {}",
        u8::from(crate::cardmem::share_pool()),
        c[LAID_OUT],
        LAST[0].load(Relaxed),
        LAST[1].load(Relaxed) >> 20,
        LAST[2].load(Relaxed) >> 20,
        c[PLACED_TEXTURES],
        c[PLACED_BUFFERS],
        c[LATE],
        c[UNLIKE],
        c[REFUSED],
        c[BUSY],
        c[NO_HEAP],
    );
}

/// Formats whose members get memory of their own in the pack, whatever pages the title has them share
/// (`JAXE_ALIAS_OWN`: DXGI format numbers, comma or space separated; empty keeps none apart). By default
/// R11G11B10_FLOAT: the scene colour the water reads from the previous frame, which an overlap could clobber
/// (coloured dots along waterlines). From larp 1.3.2-rc.4 (clancy-larp adae0edb via VODKA 0.7.1).
fn own_format(format: i32) -> bool {
    static OWN: std::sync::OnceLock<Vec<i32>> = std::sync::OnceLock::new();
    OWN.get_or_init(|| own_formats(std::env::var("JAXE_ALIAS_OWN").ok().as_deref())).contains(&format)
}

fn own_formats(asked: Option<&str>) -> Vec<i32> {
    match asked {
        None => vec![windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT.0],
        Some(text) => text.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|v| v.trim().parse().ok()).collect(),
    }
}

#[cfg(test)]
#[test]
fn the_scene_colour_format_is_kept_apart_unless_asked_otherwise() {
    assert_eq!(own_formats(None), vec![26]);
    assert_eq!(own_formats(Some("")), Vec::<i32>::new());
    assert_eq!(own_formats(Some("26, 10 x")), vec![26, 10]);
}

fn buffer_pair(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    a.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER || b.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER
}

/// Quick format/dimension/flag check for the shoreline RGBA32F UAV and
/// R11G11B10_FLOAT RT+UAV pair (ported from larp-amd `poolheap.rs`, PR #443 /
/// issues #295 & #322, GPL-3.0-or-later).
fn is_shoreline_float_pair(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
    };
    let (storage, target) = match (a.Format, b.Format) {
        (DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R11G11B10_FLOAT) => (a, b),
        (DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT) => (b, a),
        _ => return false,
    };
    storage.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && target.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && storage.Flags == D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        && target.Flags
            == (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
}

/// The shoreline pass writes an RGBA32F UAV and later samples it while a
/// packed-float R11G11B10_FLOAT render target partially aliases it on the
/// console; on D3D12 those opaque native layouts leave a coloured fringe on
/// water edges when placed on the same heap.
fn incompatible_float_alias(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    common: u64,
) -> bool {
    if common >= bytes_a && common >= bytes_b {
        return false;
    }
    is_shoreline_float_pair(a, b)
}

#[cfg(test)]
mod alias_guard_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
    };

    #[test]
    fn shoreline_float_pair_is_separated_on_partial_overlap() {
        let mut storage = D3D12_RESOURCE_DESC::default();
        storage.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        storage.Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
        storage.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;

        let mut target = D3D12_RESOURCE_DESC::default();
        target.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        target.Format = DXGI_FORMAT_R11G11B10_FLOAT;
        target.Flags =
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;

        assert!(is_shoreline_float_pair(&storage, &target));
        assert!(is_shoreline_float_pair(&target, &storage));
        assert!(incompatible_float_alias(
            (&storage, 16 << 20),
            (&target, 8 << 20),
            4 << 20
        ));
        assert!(!incompatible_float_alias(
            (&storage, 8 << 20),
            (&target, 8 << 20),
            8 << 20
        ));

        let mut other = target;
        other.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        assert!(!is_shoreline_float_pair(&storage, &other));
    }
}

/// Limit individual placed alias-pool heap requests. Actual residency still
/// depends on the WDDM budget and memory pressure.
const DEFAULT_PLACED_HEAP_MAX_BYTES: u64 = 512 << 20;

fn parse_heap_max_bytes(raw: Option<&str>) -> u64 {
    match raw {
        None => DEFAULT_PLACED_HEAP_MAX_BYTES,
        Some(s) => {
            let s = s.trim();
            if s == "0" {
                0
            } else if let Ok(mb) = s.parse::<u64>()
                && mb > 0
            {
                mb.saturating_mul(1 << 20).max(PAGE as u64)
            } else {
                DEFAULT_PLACED_HEAP_MAX_BYTES
            }
        }
    }
}

/// Upper bound on each placed alias-pool heap's aligned size
/// (`JAXE_ALIAS_HEAP_MAX_MB`: default `512`; `0` disables splitting).
fn alias_heap_max_bytes() -> u64 {
    static MAX: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| {
        let bytes = parse_heap_max_bytes(std::env::var("JAXE_ALIAS_HEAP_MAX_MB").ok().as_deref());
        tracing::info!(
            max_mb = bytes >> 20,
            "alias pool: max placed heap size (JAXE_ALIAS_HEAP_MAX_MB; 0 disables splitting)"
        );
        bytes
    })
}

/// A member as [`pack_placed`] lays it out.
struct PlacedItem {
    size: u64,
    alignment: u64,
    kind: usize,
    address: usize,
}

type Packing = (
    Vec<u64>,
    Vec<usize>,
    Vec<Vec<(u64, u64, usize)>>,
    Vec<usize>,
);

/// Same rounded sizes for comparing candidates and creating D3D12 heaps.
fn heap_extent(placed: &[(u64, u64, usize)], items: &[PlacedItem]) -> (u64, u64) {
    let page = PAGE as u64;
    let (mut top, mut alignment) = (page, page);
    for &(_, end, i) in placed {
        top = top.max(end);
        alignment = alignment.max(items[i].alignment);
    }
    (
        top.next_multiple_of(page).next_multiple_of(alignment),
        alignment,
    )
}

fn packed_bytes(layout: &Packing, items: &[PlacedItem]) -> u64 {
    layout.2.iter().map(|heap| heap_extent(heap, items).0).sum()
}

// Alternative orders inspired by MiniXS 429399a and funk-larp 51408b4bf.
// Keep the original result on ties and never require additional D3D12 heaps.
// The caller holds the pool lock. Bound both the ranking table and the extra
// search, including probes which cannot fit. Never publish a partial layout.
const SEARCH_LIMIT: usize = 4_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    // The overlap callback can restrict the number of bytes shared.
    ByteLimited,
    ByteLimitedPreferOverlap,
    // These two modes require a symmetric yes/no matrix.
    First,
    PreferOverlap,
}

fn first_fit(items: &[PlacedItem], sharing: Sharing<'_>, cap: u64) -> Packing {
    let order = largest_first(items);
    let mut unlimited = usize::MAX;
    pack_order(
        items,
        cap,
        &order,
        |i, j, bytes| sharing.allows(i, j, bytes),
        if sharing.limits.is_some() { Fit::ByteLimited } else { Fit::First },
        &mut unlimited,
    )
    .expect("unlimited first placement")
}

fn improve_packing(
    items: &[PlacedItem],
    sharing: Sharing<'_>,
    cap: u64,
    mut best: Packing,
    mut budget: usize,
) -> Packing {
    use std::cmp::Reverse;
    if cap == 0 || !(3..=1024).contains(&items.len()) {
        return best;
    }
    let mut order: Vec<_> = (0..items.len()).filter(|&i| items[i].size > 0).collect();
    let mut conflicts = vec![(0u64, 0usize); items.len()];
    for &i in &order {
        for &j in &order {
            if i != j && items[i].kind == items[j].kind && !sharing.allows(i, j, 1) {
                conflicts[i].0 = conflicts[i].0.saturating_add(items[j].size);
                conflicts[i].1 += 1;
            }
        }
    }
    if order.iter().all(|&i| conflicts[i].1 + 1 == order.len()) {
        return best;
    }
    let mut bytes = packed_bytes(&best, items);
    let mut previous = Vec::new();
    for rank in 0..3 {
        order.sort_by_key(|&i| {
            let (blocked, count) = conflicts[i];
            let weight = match rank {
                0 => blocked,
                1 => count as u64,
                _ => items[i].size.saturating_mul(1 + count as u64),
            };
            (Reverse(weight), Reverse(items[i].size), items[i].address)
        });
        if previous.contains(&order) {
            continue;
        }
        previous.push(order.clone());
        let Some(candidate) = pack_order(
            items,
            cap,
            &order,
            |i, j, bytes| sharing.allows(i, j, bytes),
            if sharing.limits.is_some() { Fit::ByteLimitedPreferOverlap } else { Fit::PreferOverlap },
            &mut budget,
        ) else {
            return best;
        };
        let size = packed_bytes(&candidate, items);
        if size < bytes && candidate.2.len() <= best.2.len() {
            bytes = size;
            best = candidate;
        }
    }
    best
}

fn largest_first(items: &[PlacedItem]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).filter(|&i| items[i].size > 0).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(items[i].size), items[i].address));
    order
}

/// Packs placed members into one or more heaps per kind, capping each heap's
/// aligned size to `max_heap_bytes` when non-zero (unless a single member itself
/// exceeds `max_heap_bytes`, in which case it gets a heap of its own that still
/// accepts zero-growth aliasing partners).
/// Returns `(offsets, heap_of, placed, heap_kinds)`.
fn pack_placed<F>(
    items: &[PlacedItem],
    kinds_n: usize,
    max_heap_bytes: u64,
    can_overlap: F,
) -> Packing
where
    F: Fn(usize, usize, u64) -> bool,
{
    let order = largest_first(items);
    if max_heap_bytes != 0 {
        let mut unlimited = usize::MAX;
        return pack_order(
            items,
            max_heap_bytes,
            &order,
            can_overlap,
            Fit::ByteLimited,
            &mut unlimited,
        )
        .expect("unlimited first placement");
    }
    let mut offsets = vec![0u64; items.len()];
    let mut heap_of = vec![0usize; items.len()];

    let mut placed: Vec<Vec<(u64, u64, usize)>> = vec![Vec::new(); kinds_n];
    let mut ends: Vec<Vec<u64>> = vec![vec![0]; kinds_n];
    let heap_kinds: Vec<usize> = (0..kinds_n).collect();
    for (i, item) in items.iter().enumerate() {
        heap_of[i] = item.kind;
    }
    for &i in &order {
        let item = &items[i];
        let align = item.alignment.max(1);
        let h = item.kind;
        let there = &mut placed[h];
        let at = ends[h]
            .iter()
            .map(|&end| end.next_multiple_of(align))
            .find(|&at| {
                let end_at = at + item.size;
                there.iter().all(|&(from, to, j)| {
                    to <= at || from >= end_at || can_overlap(i, j, to.min(end_at) - from.max(at))
                })
            })
            .unwrap_or(0);
        offsets[i] = at;
        heap_of[i] = h;
        let end_at = at + item.size;
        there.push((at, end_at, i));
        let ends = &mut ends[h];
        if let Err(spot) = ends.binary_search(&end_at) {
            ends.insert(spot, end_at);
        }
    }
    (offsets, heap_of, placed, heap_kinds)
}

fn pack_order(
    items: &[PlacedItem],
    max_heap_bytes: u64,
    order: &[usize],
    can_overlap: impl Fn(usize, usize, u64) -> bool,
    fit: Fit,
    budget: &mut usize,
) -> Option<Packing> {
    use std::cmp::Reverse;
    let mut offsets = vec![0u64; items.len()];
    let mut heap_of = vec![0usize; items.len()];
    let mut placed: Vec<Vec<(u64, u64, usize)>> = Vec::new();
    let mut ends: Vec<Vec<u64>> = Vec::new();
    let mut heap_kinds: Vec<usize> = Vec::new();
    let mut heap_tops: Vec<u64> = Vec::new();
    let mut heap_aligns: Vec<u64> = Vec::new();

    let byte_limited = matches!(fit, Fit::ByteLimited | Fit::ByteLimitedPreferOverlap);
    let prefer_overlap = matches!(fit, Fit::PreferOverlap | Fit::ByteLimitedPreferOverlap);
    for &i in order {
        let item = &items[i];
        let align = item.alignment.max(1);
        let mut best: Option<(u64, Reverse<u64>, usize, u64)> = None;
        for h in 0..placed.len() {
            if heap_kinds[h] != item.kind {
                continue;
            }
            // CreateHeap rounds the entire allocation to the strictest alignment.
            let old_size = heap_tops[h].next_multiple_of(heap_aligns[h]);
            let new_align = heap_aligns[h].max(align);
            // The search uses the page-sharing matrix, so a pair either
            // allows every overlap or none. Scan members by start once:
            // a conflicting interval eliminates every offset up to its end.
            // Keep the original end-point search for byte-limited callers.
            let mut first = 0u64;
            let candidates = if !byte_limited {
                *budget = budget.checked_sub(1 + placed[h].len())?;
                for &(from, to, j) in &placed[h] {
                    if from >= first + item.size {
                        break;
                    }
                    if to > first && !can_overlap(i, j, 1) {
                        first = to.next_multiple_of(align);
                    }
                }
                std::slice::from_ref(&first)
            } else {
                ends[h].as_slice()
            };
            for &end in candidates {
                // Charge every end-point attempt, even those rejected by the
                // cap. A limited search must return the last complete layout.
                if fit == Fit::ByteLimitedPreferOverlap {
                    *budget = budget.checked_sub(1 + placed[h].len())?;
                }
                let at = end.next_multiple_of(align);
                let end_at = at + item.size;
                let new_top = heap_tops[h].max(end_at);
                let new_size = new_top.next_multiple_of(new_align);
                if new_size > max_heap_bytes && new_size > old_size {
                    // `ends[h]` is ascending and `new_align` is constant for `(h, item)`,
                    // so no later offset in this heap can satisfy the cap.
                    break;
                }
                let growth = new_size - old_size;
                if best.is_some_and(|b| growth > b.0) {
                    break;
                }
                let mut overlap = 0u64;
                let fits = placed[h].iter().all(|&(from, to, j)| {
                    let bytes = to.min(end_at).saturating_sub(from.max(at));
                    if prefer_overlap {
                        overlap = overlap.saturating_add(bytes);
                    }
                    bytes == 0 || can_overlap(i, j, bytes)
                });
                if fits {
                    let score = (growth, Reverse(overlap), h, at);
                    if best.is_none_or(|b| score < b) {
                        best = Some(score);
                    }
                    break;
                }
            }
            if !prefer_overlap && best.is_some_and(|b| b.0 == 0) {
                break;
            }
        }
        let (h, at) = if let Some((_, _, h, at)) = best {
            (h, at)
        } else {
            let h = placed.len();
            placed.push(Vec::new());
            ends.push(vec![0]);
            heap_kinds.push(item.kind);
            heap_tops.push(0);
            heap_aligns.push(PAGE as u64);
            (h, 0)
        };
        offsets[i] = at;
        heap_of[i] = h;
        let end_at = at + item.size;
        if !byte_limited {
            let index = placed[h].partition_point(|&(from, _, _)| from <= at);
            placed[h].insert(index, (at, end_at, i));
        } else {
            placed[h].push((at, end_at, i));
        }
        heap_tops[h] = heap_tops[h].max(end_at);
        heap_aligns[h] = heap_aligns[h].max(align);
        if byte_limited {
            let ends = &mut ends[h];
            if let Err(spot) = ends.binary_search(&end_at) {
                ends.insert(spot, end_at);
            }
        }
    }
    Some((offsets, heap_of, placed, heap_kinds))
}

#[cfg(test)]
mod split_heap_tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn exact_alias_rejects_reordered_and_incomplete_pages_in_both_packers() {
        let p = PAGE;
        let pages = [
            (0, [1, 0]), (p, [2, 0]),
            (2*p, [2, 0]), (3*p, [1, 0]),
            (4*p, [1, 0]), (5*p, [2, 0]),
            (6*p, [1, 0]), (8*p, [2, 0]),
        ];
        let bytes = 2 * p;
        let members = [0, 2*p, 4*p].map(|start| (start, bytes as u64, bytes as u64));
        let limits = overlap_limits(&pages, &members);
        // A byte ceiling alone permits the complete reversed overlap.
        assert_eq!(limits[1][0], bytes as u64);
        assert!(!same_mapping(&pages, 0, 2*p, bytes));
        assert!(!same_mapping(&pages, 0, 6*p, bytes));
        assert!(!same_mapping(&pages, 1, 4*p, p));
        assert!(same_mapping(&pages, 3, 4*p+3, bytes-3));
        let items: Vec<_> = members.iter().map(|&(address, _, size)| PlacedItem {
            address, size, kind: 0, alignment: p as u64,
        }).collect();
        let shares: Vec<Vec<bool>> = items.iter().map(|a| items.iter().map(|b| {
            a.address != b.address && same_mapping(&pages, a.address, b.address, bytes)
        }).collect()).collect();
        let policy = Sharing { pages: &shares, limits: Some(&limits) };
        let cap = 8 * p as u64;
        let greedy = pack_placed(&items, 1, cap, |i,j,n| policy.allows(i,j,n));
        let searched = improve_packing(&items, policy, cap, greedy.clone(), SEARCH_LIMIT);
        for (offset, heap, ..) in [greedy, searched] {
            assert_eq!((heap[0], offset[0]), (heap[2], offset[2]));
            assert!(heap[0] != heap[1] || offset[0].abs_diff(offset[1]) >= bytes as u64);
        }
    }

    #[test]
    fn clipped_guest_pages_limit_both_host_sizes_without_double_counting() {
        let p = PAGE;
        let pages = [
            (0, [1, 0]),
            (p, [2, 0]),
            (2 * p, [1, 0]),
            (3 * p, [1, 0]),
            (4 * p, [2, 0]),
            (5 * p, [1, 0]),
            (6 * p, [1, 1]),
        ];
        let bytes = p as u64;
        let limits = overlap_limits(&pages, &[
            (p / 2, bytes, 2 * bytes),
            (2 * p, bytes / 2, bytes),
            (3 * p, bytes, bytes),
            (4 * p, 2 * bytes, bytes),
            (6 * p, bytes, bytes),
            (2 * p, 2 * bytes, 2 * bytes),
        ]);
        assert_eq!(limits[1][0], 0); // Opposite halves of the same physical page.
        assert_eq!(limits[2][0], bytes / 2);
        assert_eq!(limits[3][0], bytes / 2); // Two partial pages, host shrinks.
        assert!(limits[4].iter().all(|&n| n == 0)); // Different physical identity.
        assert_eq!(limits[5][0], bytes / 2); // Repeated page counts once.
        assert_eq!(host_overlap(1, 3, 10), 3);
        assert_eq!(host_overlap(1, 0, 10), 0);
        assert_eq!(host_overlap(u64::MAX, u64::MAX, u64::MAX), u64::MAX);
    }

    #[test]
    fn limited_search_and_fallback_preserve_full_aliases_and_exclusions() {
        let page = PAGE as u64;
        let items: Vec<_> = (0..5)
            .map(|address| PlacedItem { address, size: 2 * page, kind: 0, alignment: page })
            .collect();
        let mut pages = vec![vec![true; 5]; 5];
        for i in 0..5 {
            pages[i][4] = false;
            pages[4][i] = false;
        }
        let limits = vec![vec![], vec![page], vec![2 * page, page],
            vec![0, page, 0], vec![2 * page; 4]];
        let policy = Sharing { pages: &pages, limits: Some(&limits) };
        let allows = |i, j, bytes| policy.allows(i, j, bytes);
        assert!(allows(0, 1, page) && allows(1, 0, page));
        assert!(!allows(0, 1, page + 1));
        assert!(!allows(0, 4, 1));
        for cap in [0, 2 * page, 8 * page] {
            let greedy = pack_placed(&items, 1, cap, allows);
            if cap != 0 {
                assert_eq!(first_fit(&items, policy, cap), greedy);
            }
            assert_eq!(greedy.0[0], greedy.0[2]);
            assert_eq!(greedy.1[0], greedy.1[2]);
            for budget in [0, 1, SEARCH_LIMIT] {
                let best = improve_packing(&items, policy, cap, greedy.clone(), budget);
                if budget <= 1 {
                    assert_eq!(greedy, best);
                }
                for heap in best.2 {
                    for (n, &(a, b, i)) in heap.iter().enumerate() {
                        for &(x, y, j) in &heap[..n] {
                            let overlap = b.min(y).saturating_sub(a.max(x));
                            assert!(overlap == 0 || allows(i, j, overlap));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn parse_heap_max_bytes_handles_defaults_zero_valid_and_invalid() {
        assert_eq!(parse_heap_max_bytes(None), 512 * MIB);
        assert_eq!(parse_heap_max_bytes(Some("0")), 0);
        assert_eq!(parse_heap_max_bytes(Some(" 0 ")), 0);
        assert_eq!(parse_heap_max_bytes(Some("256")), 256 * MIB);
        assert_eq!(parse_heap_max_bytes(Some(" 1024 ")), 1024 * MIB);
        assert_eq!(parse_heap_max_bytes(Some("")), 512 * MIB);
        assert_eq!(parse_heap_max_bytes(Some("abc")), 512 * MIB);
        assert_eq!(parse_heap_max_bytes(Some("-12")), 512 * MIB);
    }

    #[test]
    fn disjoint_members_split_across_capped_heaps() {
        let cap = 512 * MIB;
        let items: Vec<PlacedItem> = (0..5)
            .map(|i| PlacedItem {
                size: 200 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: i,
            })
            .collect();
        let (_offsets, heap_of, placed, heap_kinds) = pack_placed(&items, 1, cap, |_, _, _| false);
        assert_eq!(placed.len(), 3);
        assert_eq!(heap_kinds, vec![0, 0, 0]);
        for (h, there) in placed.iter().enumerate() {
            let top = there
                .iter()
                .map(|p| p.1)
                .max()
                .unwrap_or(0)
                .next_multiple_of(PAGE as u64);
            assert!(top <= cap, "heap {h} exceeded cap: {top} > {cap}");
        }
        assert_eq!(
            heap_of
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
    }

    #[test]
    fn sharing_partners_colocate_with_zero_growth() {
        let cap = 512 * MIB;
        let items = vec![
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 0,
            },
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 1,
            },
            PlacedItem {
                size: 250 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 2,
            },
        ];
        // 0 shares with 2; 1 is disjoint from both.
        let (_offsets, heap_of, placed, _) =
            pack_placed(&items, 1, cap, |i, j, _| (i == 0 && j == 2) || (i == 2 && j == 0));
        assert_eq!(placed.len(), 2);
        assert_eq!(
            heap_of[0], heap_of[2],
            "sharing partner must reuse existing heap with zero growth"
        );
        assert_ne!(heap_of[0], heap_of[1]);
    }

    #[test]
    fn oversized_member_gets_own_heap_and_accepts_zero_growth_partner() {
        let cap = 512 * MIB;
        let items = vec![
            PlacedItem {
                size: 700 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 0,
            },
            PlacedItem {
                size: 200 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 1,
            },
            PlacedItem {
                size: 200 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 2,
            },
        ];
        // Member 0 exceeds cap; 1 shares with 0 (zero growth); 2 shares with none.
        let (offsets, heap_of, placed, _) =
            pack_placed(&items, 1, cap, |i, j, _| (i == 0 && j == 1) || (i == 1 && j == 0));
        assert_eq!(placed.len(), 2);
        assert_eq!(heap_of[0], heap_of[1]);
        assert_eq!(offsets[1], 0);
        assert_ne!(heap_of[2], heap_of[0]);
    }

    #[test]
    fn oversized_heap_accepts_stricter_alignment_only_without_growth() {
        for (size, count) in [(600, 1), (601, 2)] {
            let items = [
                PlacedItem {
                    size: size * MIB,
                    alignment: PAGE as u64,
                    kind: 0,
                    address: 0,
                },
                PlacedItem {
                    size: 304 * MIB,
                    alignment: 4 * MIB,
                    kind: 0,
                    address: 1,
                },
            ];
            let (_, _, placed, _) = pack_placed(&items, 1, 512 * MIB, |_, _, _| true);
            assert_eq!(placed.len(), count, "size {size} MiB");
        }
    }

    #[test]
    fn zero_growth_choice_compares_aligned_heap_bytes() {
        let items = [
            PlacedItem {
                size: 301 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 0,
            },
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 1,
            },
            PlacedItem {
                size: 4 * MIB,
                alignment: 4 * MIB,
                kind: 0,
                address: 2,
            },
        ];
        let (_, heap_of, _, _) = pack_placed(&items, 1, 512 * MIB, |i, _, _| i == 2);
        // Heap 0 would round up to 304 MiB. Heap 1 already fits at 300 MiB.
        assert_eq!(heap_of, [0, 1, 1]);
    }

    #[test]
    fn tier1_kinds_never_mix_across_split_heaps() {
        let cap = 512 * MIB;
        let items = vec![
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 0,
            },
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 1,
            },
            PlacedItem {
                size: 200 * MIB,
                alignment: PAGE as u64,
                kind: 1,
                address: 2,
            },
            PlacedItem {
                size: 200 * MIB,
                alignment: PAGE as u64,
                kind: 2,
                address: 3,
            },
        ];
        let (_offsets, heap_of, placed, heap_kinds) = pack_placed(&items, 3, cap, |_, _, _| false);
        assert_eq!(placed.len(), 4);
        for (i, item) in items.iter().enumerate() {
            assert_eq!(heap_kinds[heap_of[i]], item.kind);
        }
        for (h, there) in placed.iter().enumerate() {
            for &(_, _, j) in there {
                assert_eq!(items[j].kind, heap_kinds[h]);
            }
        }
    }

    #[test]
    fn overlap_byte_limit_is_enforced_inside_each_sub_heap() {
        let cap = 512 * MIB;
        let items = vec![
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 0,
            },
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 1,
            },
        ];
        // Candidate `at = 0` overlaps 300 MiB (> 100 MiB limit), and `at = 300 MiB`
        // would reach 600 MiB (> 512 MiB cap), so item 1 must spill to a second heap.
        let (offsets, heap_of, placed, _) =
            pack_placed(&items, 1, cap, |_, _, ov| ov <= 100 * MIB);
        assert_eq!(placed.len(), 2);
        assert_eq!(heap_of, vec![0, 1]);
        assert_eq!(offsets, vec![0, 0]);

        // Sort order places item 0 (300 MiB), then item 1 (200 MiB, shares wholly with 0 -> ends=[0, 200, 300]),
        // then item 2 (190 MiB, may overlap 0 by <= 100 MiB and is disjoint from 1).
        // `at = 0` is rejected; `at = 200 MiB` overlaps 0 by 100 MiB and fits inside 512 MiB.
        let items3 = vec![
            PlacedItem {
                size: 300 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 0,
            },
            PlacedItem {
                size: 200 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 1,
            },
            PlacedItem {
                size: 190 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address: 2,
            },
        ];
        let (offsets3, heap_of3, placed3, _) = pack_placed(&items3, 1, cap, |i, j, ov| {
            let pair = (i.min(j), i.max(j));
            match pair {
                (0, 1) => true,
                (0, 2) => ov <= 100 * MIB,
                _ => false,
            }
        });
        assert_eq!(placed3.len(), 1);
        assert_eq!(heap_of3, vec![0, 0, 0]);
        assert_eq!(offsets3, vec![0, 0, 200 * MIB]);
    }

    #[test]
    fn random_split_pools_respect_bounds_alignment_and_disjointness() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let p = PAGE as u64;
        for _ in 0..100 {
            let n = 1 + rnd(40) as usize;
            let cap = (4 + rnd(20)) * p;
            let kinds_n = if rnd(2) == 0 { 1 } else { 3 };
            let mut items = Vec::with_capacity(n);
            for i in 0..n {
                let sz = rnd(8) * p;
                let align = p << rnd(3); // 64 KiB, 128 KiB, 256 KiB
                let kind = rnd(kinds_n as u64) as usize;
                items.push(PlacedItem {
                    size: sz,
                    alignment: align,
                    kind,
                    address: i,
                });
            }
            let mut shares = vec![vec![false; n]; n];
            for i in 0..n {
                for j in i + 1..n {
                    if rnd(5) == 0 {
                        shares[i][j] = true;
                        shares[j][i] = true;
                    }
                }
            }
            let greedy = pack_placed(&items, kinds_n, cap, |i, j, _| shares[i][j]);
            let policy = Sharing { pages: &shares, limits: None };
            let fast = first_fit(&items, policy, cap);
            assert_eq!(fast.0, greedy.0);
            assert_eq!(fast.1, greedy.1);
            assert_eq!(fast.3, greedy.3);
            assert_eq!(packed_bytes(&fast, &items), packed_bytes(&greedy, &items));
            let best = improve_packing(&items, policy, cap, fast.clone(), SEARCH_LIMIT);
            assert!(packed_bytes(&best, &items) <= packed_bytes(&greedy, &items));
            assert!(best.2.len() <= greedy.2.len());
            assert_eq!(
                best,
                improve_packing(&items, policy, cap, fast, SEARCH_LIMIT)
            );
            let (offsets, heap_of, placed, heap_kinds) = best;
            let mut seen = vec![0; n];
            for (h, members) in placed.iter().enumerate() {
                for &(start, end, i) in members {
                    seen[i] += 1;
                    assert_eq!(
                        (h, start, end - start),
                        (heap_of[i], offsets[i], items[i].size)
                    );
                }
            }
            for (i, &count) in seen.iter().enumerate() {
                assert_eq!(count, usize::from(items[i].size != 0));
            }
            for i in 0..n {
                if items[i].size == 0 {
                    continue;
                }
                let h = heap_of[i];
                assert!(h < placed.len());
                assert_eq!(heap_kinds[h], items[i].kind);
                assert_eq!(offsets[i] % items[i].alignment, 0);
            }
            for there in &placed {
                let mut has_oversized = false;
                let mut top = 0u64;
                let mut max_align = p;
                for a in 0..there.len() {
                    let (fa, ta, ia) = there[a];
                    top = top.max(ta);
                    max_align = max_align.max(items[ia].alignment);
                    if items[ia].size.next_multiple_of(items[ia].alignment.max(p)) > cap {
                        has_oversized = true;
                    }
                    for b in a + 1..there.len() {
                        let (fb, tb, ib) = there[b];
                        if fb < ta && fa < tb {
                            assert!(
                                shares[ia][ib],
                                "disjoint members {ia} and {ib} overlapped in sub-heap"
                            );
                        }
                    }
                }
                if !has_oversized {
                    assert!(
                        top.next_multiple_of(max_align) <= cap,
                        "sub-heap without oversized member exceeded cap: {} > {}",
                        top.next_multiple_of(max_align),
                        cap
                    );
                }
            }
        }
    }
    #[test]
    fn constrained_partners_fit_two_heaps_instead_of_three() {
        let items: Vec<_> = (0..4)
            .map(|address| PlacedItem {
                size: 512 * MIB,
                alignment: PAGE as u64,
                kind: 0,
                address,
            })
            .collect();
        let shares =
            |i: usize, j: usize, _: u64| matches!((i.min(j), i.max(j)), (0, 1) | (0, 2) | (1, 3));
        let matrix: Vec<Vec<_>> = (0..4)
            .map(|i| (0..4).map(|j| shares(i, j, 0)).collect())
            .collect();
        let policy = Sharing { pages: &matrix, limits: None };
        let greedy = pack_placed(&items, 1, 512 * MIB, shares);
        assert_eq!(packed_bytes(&greedy, &items), 1536 * MIB);
        assert_eq!(
            improve_packing(&items, policy, 512 * MIB, greedy.clone(), 1),
            greedy
        );
        let unlimited = pack_placed(&items, 1, 0, shares);
        assert_eq!(
            improve_packing(&items, policy, 0, unlimited.clone(), SEARCH_LIMIT),
            unlimited
        );
        let first = first_fit(&items, policy, 512 * MIB);
        let (_, heap, placed, _) = improve_packing(&items, policy, 512 * MIB, first, SEARCH_LIMIT);
        assert_eq!(placed.len(), 2);
        assert_eq!(heap[0], heap[2]);
        assert_eq!(heap[1], heap[3]);
        assert_ne!(heap[0], heap[1]);
    }
    // Run in a fresh process for each switch combination. Synthetic page
    // mappings feed the real layout builder, heap allocation and placed buffers.
    #[test]
    #[ignore = "isolated D3D12 device, default cap, 2 MiB or 0"]
    fn device_places_shared_buffers_with_search_and_rollback() {
        use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;
        const WIDTH: usize = 2 << 20;
        let host = crate::host::host().expect("D3D12 host");
        let cap = alias_heap_max_bytes();
        assert!(cap == 0 || cap == WIDTH as u64 || cap == DEFAULT_PLACED_HEAP_MAX_BYTES);
        crate::regions::mapped_pages_from(|from, _, pages| {
            for (i, pair) in [[1, 2], [1, 3], [2, 4], [3, 5]].iter().enumerate() {
                for (j, &page) in pair.iter().enumerate() {
                    pages.push((from + i * WIDTH + j * PAGE, [page, 0]));
                }
            }
            true
        });
        let members = (1..=4)
            .map(|i| {
                (
                    i * WIDTH,
                    Member {
                        object: i,
                        end: (i + 1) * WIDTH,
                        desc: buffer_desc(WIDTH as u64),
                        casts: Box::default(),
                    },
                )
            })
            .collect();
        let layout = lay_out(&members, (WIDTH, 5 * WIDTH), 1)
            .ok()
            .expect("placed layout");
        let search = std::env::var("JAXE_ALIAS_PACK_SEARCH").as_deref() != Ok("0");
        assert_eq!(crate::cardmem::share_pool(), std::env::var("JAXE_ALIAS_SHARE").as_deref() != Ok("0"));
        let expected = if cap != 0 && search { 2 } else { 3 };
        let mut bytes = 0;
        for heap in &layout.heaps {
            // SAFETY: the layout owns each heap for this entire test.
            bytes += unsafe { heap.GetDesc() }.SizeInBytes;
        }
        eprintln!(
            "{} search={search} cap={cap} heaps={} bytes={bytes}",
            host.adapter_name(),
            layout.heaps.len()
        );
        // Uncapped tier 1 also has one empty page for each unused kind.
        if std::env::var("JAXE_ALIAS_OVERLAP_LIMIT").as_deref() != Ok("0") {
            // Each pair shares at most one 64 KiB page, regardless of search order.
            for i in 1..=4 {
                for j in i + 1..=4 {
                    let a = &layout.places[&(i * WIDTH)];
                    let b = &layout.places[&(j * WIDTH)];
                    if a.heap == b.heap {
                        let overlap = (WIDTH as u64).saturating_sub(a.offset.abs_diff(b.offset));
                        let allowed = if matches!((i, j), (1, 2) | (1, 3) | (2, 4)) {
                            PAGE as u64
                        } else {
                            0
                        };
                        assert!(overlap <= allowed, "pair {i}/{j} overlaps by {overlap} bytes");
                    }
                }
            }
        } else {
            assert_eq!(bytes - bytes % WIDTH as u64, expected * WIDTH as u64);
        }
        let mut buffers = Vec::new();
        for i in 1..=4 {
            let place = &layout.places[&(i * WIDTH)];
            let mut resource: Option<ID3D12Resource> = None;
            // SAFETY: heap and descriptor outlive creation. No GPU work is submitted.
            unsafe {
                host.device.CreatePlacedResource(
                    &layout.heaps[place.heap],
                    place.offset,
                    &place.desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                )
            }
            .expect("placed buffer");
            buffers.push(resource.unwrap());
        }
        assert_eq!(buffers.len(), 4);
    }
}
