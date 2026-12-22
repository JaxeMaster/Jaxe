use jaxe_probe::Mutex;
use smallvec::SmallVec;
use std::collections::hash_map::Entry;
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

use crate::fast_hash::FastMap;

type Tsharp = [u32; 8];

const VIEW_SHARDS: usize = 64;

#[repr(align(128))]
struct Padded<T>(T);

type View = (u64, u32, u64);
type Descriptors = SmallVec<[Tsharp; 1]>;
type Views = [Padded<RwLock<ViewShard>>; VIEW_SHARDS];
type ByImage = [Padded<Mutex<FastMap<u64, Descriptors>>>; VIEW_SHARDS];

#[derive(Default)]
struct ViewShard {
    views: FastMap<Tsharp, View>,
    /// The same records keyed by the T#'s first four words (the words that name the image): the title stores other data over words 4-7 of slots holding our T#s and copies such slots.
    halves: FastMap<[u32; 4], View>,
}

static VIEW_TABLE: OnceLock<Box<Views>> = OnceLock::new();
static BY_IMAGE_TABLE: OnceLock<Box<ByImage>> = OnceLock::new();
static BY_HALF: AtomicU64 = AtomicU64::new(0);
const HALF_LOGGED: u64 = 16;
/// Bumped when an existing `views`/`halves` mapping is overwritten or removed; keeps thread-local `Some(Slot)` caches valid across unrelated inserts.
static VIEW_GEN: AtomicU64 = AtomicU64::new(1);
/// Bumped on any `views`/`halves` mutation, so thread-local `None` caches invalidate when a new T# is published.
static VIEW_ANY_GEN: AtomicU64 = AtomicU64::new(1);

#[inline]
pub(crate) fn view_gens() -> (u64, u64) {
    (
        VIEW_GEN.load(Ordering::Acquire),
        VIEW_ANY_GEN.load(Ordering::Acquire),
    )
}

fn changed(replaced: bool) {
    VIEW_ANY_GEN.fetch_add(1, Ordering::Release);
    if replaced {
        VIEW_GEN.fetch_add(1, Ordering::Release);
    }
}

fn view_shards() -> &'static Views {
    VIEW_TABLE.get_or_init(|| {
        Box::new(std::array::from_fn(|_| {
            Padded(RwLock::new(ViewShard {
                views: FastMap::with_capacity_and_hasher(256, BuildHasherDefault::default()),
                halves: FastMap::with_capacity_and_hasher(256, BuildHasherDefault::default()),
            }))
        }))
    })
}

fn by_image_shards() -> &'static ByImage {
    BY_IMAGE_TABLE.get_or_init(|| {
        Box::new(std::array::from_fn(|_| {
            Padded(Mutex::new(FastMap::with_capacity_and_hasher(
                256,
                BuildHasherDefault::default(),
            )))
        }))
    })
}

#[inline]
fn image_shard_index(image: u64) -> usize {
    ((image.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 58) as usize) & (VIEW_SHARDS - 1)
}

#[inline]
fn view_shard_index(h: &[u32; 4]) -> usize {
    let x = u64::from(h[0])
        ^ (u64::from(h[1]) << 32)
        ^ u64::from(h[2]).wrapping_mul(0x9e37_79b9)
        ^ (u64::from(h[3]).wrapping_mul(0x85eb_ca6b) << 17);
    ((x.wrapping_mul(0x517c_c1b7_2722_0a95) >> 58) as usize) & (VIEW_SHARDS - 1)
}

fn half(words: &Tsharp) -> [u32; 4] {
    [words[0], words[1], words[2], words[3]]
}

fn count_half(words: &Tsharp, v: View) {
    let n = BY_HALF.fetch_add(1, Ordering::Relaxed);
    if n < HALF_LOGGED {
        tracing::warn!(
            words = format_args!("{words:08x?}"),
            image = format_args!("{:#x}", v.2),
            texture = format_args!("{:#x}", v.0),
            "slot map: a T# whose first four words are a view of ours and whose words 4-7 are not counts toward that image"
        );
    }
}

pub(crate) fn resolved_by_half() -> u64 {
    BY_HALF.load(Ordering::Relaxed)
}

pub(crate) fn exact_view(words: &Tsharp) -> Option<View> {
    lookup(words, false)
}

pub(crate) fn view_of(words: &Tsharp) -> Option<View> {
    lookup(words, true)
}

fn lookup(words: &Tsharp, allow_half: bool) -> Option<View> {
    let h = half(words);
    let shard = view_shards()[view_shard_index(&h)]
        .0
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let exact = shard.views.get(words).copied();
    if exact.is_some() || !allow_half {
        return exact;
    }
    let v = shard.halves.get(&h).copied()?;
    drop(shard);
    count_half(words, v);
    Some(v)
}

pub(crate) fn view_written(words: &Tsharp, address: u64, first: u32, image: u64) {
    if address == 0 || words.iter().all(|&w| w == 0) {
        return;
    }
    let h = half(words);
    let record = (address, first, image);
    let shard_lock = &view_shards()[view_shard_index(&h)].0;
    {
        let shard = shard_lock.read().unwrap_or_else(|e| e.into_inner());
        if shard.views.get(words) == Some(&record) && shard.halves.get(&h) == Some(&record) {
            return;
        }
    }
    let (whole, partial) = {
        let mut shard = shard_lock.write().unwrap_or_else(|e| e.into_inner());
        let whole = shard.views.insert(*words, record);
        let partial = shard.halves.insert(h, record);
        if whole != Some(record) || partial != Some(record) {
            changed(
                whole.is_some_and(|old| old != record) || partial.is_some_and(|old| old != record),
            );
        }
        (whole, partial)
    };
    if whole.is_none_or(|old| old.2 != image) {
        let mut shard = by_image_shards()[image_shard_index(image)]
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        shard.entry(image).or_default().push(*words);
    }
    for (_, _, other) in [whole, partial].into_iter().flatten() {
        if other != image {
            crate::d3d12x::slot_map::shared_descriptor(image, other);
        }
    }
}

pub(crate) fn unrecord(words: &Tsharp) {
    let h = half(words);
    let shard_lock = &view_shards()[view_shard_index(&h)].0;
    {
        let shard = shard_lock.read().unwrap_or_else(|e| e.into_inner());
        if !shard.views.contains_key(words) && !shard.halves.contains_key(&h) {
            return;
        }
    }
    if remove(shard_lock, *words, None) {
        changed(true);
    }
}

fn remove(lock: &RwLock<ViewShard>, words: Tsharp, owner: Option<u64>) -> bool {
    fn erase<K>(entry: Entry<'_, K, View>, owner: Option<u64>) -> bool {
        if let Entry::Occupied(entry) = entry
            && owner.is_none_or(|id| entry.get().2 == id)
        {
            entry.remove();
            return true;
        }
        false
    }

    let mut shard = lock.write().unwrap_or_else(|e| e.into_inner());
    let whole = erase(shard.views.entry(words), owner);
    let partial = erase(shard.halves.entry(half(&words)), owner);
    whole || partial
}

pub(crate) fn forget(ids: &[u64]) {
    let Some(by_image) = BY_IMAGE_TABLE.get() else {
        return;
    };
    let pending: SmallVec<[(u64, Descriptors); 1]> = ids
        .iter()
        .filter_map(|&id| {
            let mut entries = by_image[image_shard_index(id)]
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            entries.remove(&id).map(|words| (id, words))
        })
        .collect();
    let mut removed = false;
    for (id, list) in pending {
        for words in list {
            let shard = &view_shards()[view_shard_index(&half(&words))].0;
            removed |= remove(shard, words, Some(id));
        }
    }
    if removed {
        changed(true);
    }
}

pub(crate) fn views_known() -> usize {
    view_shards()
        .iter()
        .map(|s| s.0.read().unwrap_or_else(|e| e.into_inner()).views.len())
        .sum()
}
