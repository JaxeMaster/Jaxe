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
//! Here the pool's resources are placed in one heap, and two of them
//! overlap in it only if the title has them share a physical page. That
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
//! them, and a heap of what that comes to. A host whose heaps hold one kind
//! of resource gets a heap for targets, one for other textures and one for
//! buffers. A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! **Only what is used has room.** The title makes an object for whatever its
//! settings may ask: a drive at low settings used 460 of the 644, 757 of
//! 1,469 MB, all of them before the world was up, in a heap of 515 MB with
//! room for every one. So with `JAXE_ALIAS_USED=1` a run notes the members it gives
//! a host copy ([`Seen`]), and the next one sizes the heap by
//! those. Another member gets a place in it where the rule above
//! leaves one, else memory of its own when it is used after all.
//! Off by default, room for all and nothing noted: in the one run that found
//! its list (301 MB in place of 515) cars and pillars had white blotches.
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

use std::collections::{BTreeMap, HashMap, HashSet};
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
    seen: Option<Seen>,
}

/// The members that runs used, each by its own key ([`member_key`]): a line
/// each in [`SEEN_FILE`], beside the pipeline cache. Not one key for the whole
/// layout: a few members differ from start to start, and the list would never
/// be found again.
struct Seen {
    used: HashSet<u64>,
    /// The key of each member of this layout, by address.
    keys: HashMap<usize, u64>,
    file: std::fs::File,
}

const SEEN_FILE: &str = "alias-pool-used.txt";

impl Seen {
    /// `None` where the card's runs keep room for all, or there is no file.
    fn open(keys: HashMap<usize, u64>) -> Option<Self> {
        let on = std::env::var("JAXE_ALIAS_USED").as_deref() == Ok("1");
        let path = crate::pipeline::cache_dir().filter(|_| on)?.join(SEEN_FILE);
        let used = seen_in(&std::fs::read_to_string(&path).unwrap_or_default());
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
        Some(Self { used, keys, file })
    }

    fn has(&self, address: usize) -> bool {
        self.keys.get(&address).is_some_and(|key| self.used.contains(key))
    }

    fn note(&mut self, address: usize) {
        let Some(&key) = self.keys.get(&address) else { return };
        if self.used.insert(key) {
            // (One not written is noted by a later run.)
            let _ = std::io::Write::write_all(&mut self.file, format!("{key:016x}\n").as_bytes());
        }
    }
}

/// Where the title has a member (its offset in the reservation) and what it is.
fn member_key(offset: usize, d: &D3D12_RESOURCE_DESC) -> u64 {
    let mut key = std::hash::DefaultHasher::new();
    let extent = (d.Width, d.Height, d.DepthOrArraySize, d.MipLevels);
    let is = (d.Dimension.0, extent, d.Format.0, d.SampleDesc.Count, d.Flags.0);
    std::hash::Hash::hash(&(offset, is), &mut key);
    std::hash::Hasher::finish(&key)
}

/// (A torn line, or one of the older form, is left out.)
fn seen_in(text: &str) -> HashSet<u64> {
    text.lines()
        .filter(|line| line.len() == 16)
        .filter_map(|line| u64::from_str_radix(line, 16).ok())
        .collect()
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
        .iter_mut()
        .find(|l| l.range == range && l.placement == placement)?;
    if let Some(seen) = &mut layout.seen {
        seen.note(address);
    }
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

/// Each member's offset in its heap, and what each heap holds (from, to, the
/// member), for members of `(size, alignment, heap)`: largest first, each at
/// the lowest offset (0, or the end of one placed) where everything placed
/// that it would overlap shares a page with it. Those not in `used` come after
/// the others, and have an offset only if they fit into what the others take.
#[allow(clippy::type_complexity)]
fn pack(
    items: &[(u64, u64, usize)],
    shares: &[Vec<bool>],
    used: &[bool],
    heaps_n: usize,
) -> (Vec<Option<u64>>, Vec<Vec<(u64, u64, usize)>>) {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| (!used[i], std::cmp::Reverse(items[i].0), i));
    let mut placed: Vec<Vec<(u64, u64, usize)>> = vec![Vec::new(); heaps_n];
    let mut ends: Vec<Vec<u64>> = vec![vec![0]; heaps_n];
    let mut offsets = vec![None; items.len()];
    for i in order {
        let (size, alignment, heap) = items[i];
        let (there, ends) = (&mut placed[heap], &mut ends[heap]);
        let top = if used[i] { u64::MAX } else { ends[ends.len() - 1] };
        let spot = ends
            .iter()
            .map(|&end| end.next_multiple_of(alignment))
            .find(|&at| {
                at + size <= top
                    && there
                        .iter()
                        .all(|&(from, to, j)| to <= at || from >= at + size || shares[i][j])
            });
        let Some(at) = spot else { continue };
        offsets[i] = Some(at);
        there.push((at, at + size, i));
        if let Err(spot) = ends.binary_search(&(at + size)) {
            ends.insert(spot, at + size);
        }
    }
    (offsets, placed)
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
    let keys = ones.iter().map(|o| (o.address, member_key(o.address - range.0, &o.desc)));
    let seen = Seen::open(keys.collect());
    let own: u64 = ones.iter().map(|o| o.size).sum();
    let mut used: Vec<bool> = ones
        .iter()
        .map(|o| seen.as_ref().is_some_and(|s| s.has(o.address)))
        .collect();
    let used_of = |used: &[bool]| -> u64 {
        ones.iter().zip(used).filter(|u| *u.1).map(|u| u.0.size).sum()
    };
    // No list, or that of a run that ended before the world was up (the
    // members a drive used came to half of the bytes): room for all.
    if used_of(&used) < own / 3 {
        used.fill(true);
    }
    let heaps_n = if one_heap { 1 } else { 3 };
    let sizes: Vec<(u64, u64, usize)> =
        ones.iter().map(|o| (o.size, o.alignment, o.heap)).collect();
    let (offsets, placed) = pack(&sizes, &shares, &used, heaps_n);
    let flags: [D3D12_HEAP_FLAGS; 3] = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 3]
    } else {
        [
            D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
            D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
            D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        ]
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for (n, there) in placed.iter().enumerate() {
        let top = there
            .iter()
            .map(|p| p.1)
            .max()
            .unwrap_or(0)
            .max(PAGE as u64)
            .next_multiple_of(PAGE as u64);
        let alignment = there
            .iter()
            .map(|p| ones[p.2].alignment)
            .max()
            .unwrap_or(PAGE as u64);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: top.next_multiple_of(alignment),
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: alignment,
            Flags: flags[n],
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
            crate::residency::for_alias_heap_flags(flags[n].0 as u32),
        );
        crate::host::name(&heap, || {
            format!(
                "the alias pool {:#x}+{:#x}, heap {n}",
                range.0,
                range.1 - range.0
            )
        });
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    LAST[0].store(ones.len() as u64, Relaxed);
    LAST[1].store(own, Relaxed);
    LAST[2].store(held, Relaxed);
    tracing::info!(
        "alias pool: {:#x}+{:#x} laid out on the host: {} members of {} with pages under them, {} MB with memory of its \
         own each, {} MB in {} heap(s), members overlapping only where the title has them share a page; room for {} of \
         {} MB (JAXE_ALIAS_USED), {} without a place",
        range.0,
        range.1 - range.0,
        ones.len(),
        members.range(range.0..range.1).count(),
        own >> 20,
        held >> 20,
        heaps.len(),
        used.iter().filter(|u| **u).count(),
        used_of(&used) >> 20,
        offsets.iter().filter(|at| at.is_none()).count(),
    );
    let places = ones
        .iter()
        .zip(&offsets)
        .filter_map(|(o, &offset)| {
            let place = Place {
                heap: o.heap,
                offset: offset?,
                desc: o.desc,
            };
            Some((o.address, place))
        })
        .collect();
    Ok(Layout {
        range,
        placement,
        heaps,
        places,
        seen,
    })
}

#[cfg(test)]
mod used_tests {
    use super::*;

    #[test]
    fn a_member_is_known_by_its_place_and_kind_and_a_torn_line_is_left_out() {
        let a = D3D12_RESOURCE_DESC { Width: 640, Height: 368, ..Default::default() };
        let b = D3D12_RESOURCE_DESC { Width: 320, ..a };
        let (one, other) = (member_key(0x10000, &a), member_key(0x20000, &a));
        assert!(one != other && one != member_key(0x10000, &b));
        let text = format!("{one:016x}\n00000000000000aa 10000\n{other:016x}\n0000bb");
        assert_eq!(seen_in(&text), HashSet::from([one, other]));
    }

    #[test]
    fn the_heap_is_as_large_as_those_used_and_only_sharers_overlap() {
        // 0 and 1 share, 2 shares with 0, 3 with none.
        let shared = [(0, 1), (0, 2)];
        let shares: Vec<Vec<bool>> = (0..4)
            .map(|i| (0..4).map(|j| shared.contains(&(i.min(j), i.max(j)))).collect())
            .collect();
        let items = [(8, 1, 0), (4, 1, 0), (4, 1, 0), (2, 1, 0)];
        let top = |held: &[Vec<(u64, u64, usize)>]| held[0].iter().map(|p| p.1).max();
        let (all, held) = pack(&items, &shares, &[true; 4], 1);
        assert_eq!(all, [Some(0), Some(0), Some(4), Some(8)]);
        assert_eq!(top(&held), Some(10));
        // Without 2 and 3: 2 finds room beside 1 under the same end, 3 finds none.
        let (some, held) = pack(&items, &shares, &[true, true, false, false], 1);
        assert_eq!(some, [Some(0), Some(0), Some(4), None]);
        assert_eq!(top(&held), Some(8));
    }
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
