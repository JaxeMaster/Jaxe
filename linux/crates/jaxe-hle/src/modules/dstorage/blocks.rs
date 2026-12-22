use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

const MIB: usize = 1 << 20;
pub(super) const RESERVE: usize = 3072 * MIB;
pub(super) const REFRESH: Duration = Duration::from_secs(1);

const DECODED_SHARDS: usize = 16;
const DECODED_CAP: usize = 512 * MIB;
const DECODED_MIN: usize = 4 << 10;
const DECODED_MAX: usize = 2 * MIB;
const DECODED_CHUNK: usize = 2 * MIB;

#[derive(Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.write_u64(u64::from(i));
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct DecodedKey {
    dev: u64,
    ino: u64,
    file_size: u64,
    mtime_ns: u64,
    offset: u64,
    source_size: u32,
    intermediate_size: u32,
    destination_size: u32,
    decoding: u32,
}

impl DecodedKey {
    pub(super) fn new(
        (dev, ino, file_size, mtime_ns): (u64, u64, u64, u64),
        offset: u64,
        source_size: u32,
        intermediate_size: u32,
        destination_size: u32,
        decoding: u32,
    ) -> Self {
        Self {
            dev,
            ino,
            file_size,
            mtime_ns,
            offset,
            source_size,
            intermediate_size,
            destination_size,
            decoding,
        }
    }

    fn shard(self) -> usize {
        let mut h = FastHasher::default();
        self.hash(&mut h);
        (h.finish() as usize) & (DECODED_SHARDS - 1)
    }
}

#[derive(Clone, Copy)]
struct Slot {
    protected: bool,
    chunk: u16,
    off: u32,
    len: u32,
}

struct Chunk {
    data: Vec<u8>,
    keys: Vec<DecodedKey>,
}

impl Chunk {
    fn try_new(bytes: usize) -> Option<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact(bytes).ok()?;
        Some(Self {
            data,
            keys: Vec::with_capacity(64),
        })
    }
}

#[derive(Default)]
struct Tier {
    chunks: Vec<Chunk>,
    cur: usize,
    max_chunks: usize,
}

impl Tier {
    fn push_entry(
        &mut self,
        key: DecodedKey,
        bytes: &[u8],
        protected: bool,
        chunk_bytes: usize,
        map: &mut HashMap<DecodedKey, Slot, BuildHasherDefault<FastHasher>>,
    ) -> Option<(usize, usize)> {
        let len = bytes.len();
        if self.max_chunks == 0 || len > chunk_bytes {
            return None;
        }
        if self.chunks.is_empty() {
            self.chunks.push(Chunk::try_new(chunk_bytes)?);
            self.cur = 0;
        } else if self.chunks[self.cur].data.len() + len > chunk_bytes {
            if self.chunks.len() < self.max_chunks {
                self.chunks.push(Chunk::try_new(chunk_bytes)?);
                self.cur = self.chunks.len() - 1;
            } else {
                self.cur = (self.cur + 1) % self.chunks.len();
                let chunk = &mut self.chunks[self.cur];
                for old in chunk.keys.drain(..) {
                    if map.get(&old).is_some_and(|s| {
                        s.protected == protected && usize::from(s.chunk) == self.cur
                    }) {
                        map.remove(&old);
                    }
                }
                chunk.data.clear();
            }
        }
        let chunk = &mut self.chunks[self.cur];
        let off = chunk.data.len();
        chunk.data.extend_from_slice(bytes);
        chunk.keys.push(key);
        Some((self.cur, off))
    }

    fn shrink_to(
        &mut self,
        max_chunks: usize,
        protected: bool,
        map: &mut HashMap<DecodedKey, Slot, BuildHasherDefault<FastHasher>>,
    ) -> Vec<Chunk> {
        self.max_chunks = max_chunks;
        if self.chunks.len() <= max_chunks {
            return Vec::new();
        }
        let dropped: Vec<Chunk> = self.chunks.drain(max_chunks..).collect();
        for (offset, chunk) in dropped.iter().enumerate() {
            let idx = max_chunks + offset;
            for old in &chunk.keys {
                if map
                    .get(old)
                    .is_some_and(|s| s.protected == protected && usize::from(s.chunk) == idx)
                {
                    map.remove(old);
                }
            }
        }
        if max_chunks == 0 {
            self.cur = 0;
        } else if self.cur >= max_chunks {
            self.cur = max_chunks - 1;
        }
        dropped
    }
}

struct DecodedShard {
    map: HashMap<DecodedKey, Slot, BuildHasherDefault<FastHasher>>,
    prob: Tier,
    prot: Tier,
    chunk_bytes: usize,
    limit: usize,
}

impl Default for DecodedShard {
    fn default() -> Self {
        Self::new(DECODED_CHUNK)
    }
}

impl DecodedShard {
    fn new(chunk_bytes: usize) -> Self {
        Self {
            map: HashMap::default(),
            prob: Tier::default(),
            prot: Tier::default(),
            chunk_bytes,
            limit: 0,
        }
    }

    fn shrink_to(&mut self, limit: usize) -> Vec<Chunk> {
        self.limit = limit;
        let total = limit / self.chunk_bytes;
        let prot_max = if total >= 2 { (total * 3) / 4 } else { 0 };
        let prob_max = total - prot_max;
        if total == 0 {
            self.map.clear();
            let mut dropped = std::mem::take(&mut self.prob.chunks);
            dropped.extend(std::mem::take(&mut self.prot.chunks));
            self.prob.cur = 0;
            self.prob.max_chunks = 0;
            self.prot.cur = 0;
            self.prot.max_chunks = 0;
            return dropped;
        }
        let mut dropped = self.prot.shrink_to(prot_max, true, &mut self.map);
        dropped.extend(self.prob.shrink_to(prob_max, false, &mut self.map));
        dropped
    }

    fn read_into(&self, key: DecodedKey, dst: &mut [u8]) -> Option<bool> {
        let slot = *self.map.get(&key)?;
        if dst.len() != slot.len as usize {
            return None;
        }
        let tier = if slot.protected {
            &self.prot
        } else {
            &self.prob
        };
        let off = slot.off as usize;
        dst.copy_from_slice(&tier.chunks[usize::from(slot.chunk)].data[off..off + dst.len()]);
        Some(!slot.protected)
    }

    fn promote(&mut self, key: DecodedKey, bytes: &[u8]) {
        if self.prot.max_chunks == 0 || !self.map.get(&key).is_some_and(|s| !s.protected) {
            return;
        }
        if let Some((chunk, off)) =
            self.prot
                .push_entry(key, bytes, true, self.chunk_bytes, &mut self.map)
        {
            self.map.insert(
                key,
                Slot {
                    protected: true,
                    chunk: chunk as u16,
                    off: off as u32,
                    len: bytes.len() as u32,
                },
            );
        }
    }

    fn insert(&mut self, key: DecodedKey, bytes: &[u8]) {
        if self.prob.max_chunks == 0 || self.map.contains_key(&key) {
            return;
        }
        if let Some((chunk, off)) =
            self.prob
                .push_entry(key, bytes, false, self.chunk_bytes, &mut self.map)
        {
            self.map.insert(
                key,
                Slot {
                    protected: false,
                    chunk: chunk as u16,
                    off: off as u32,
                    len: bytes.len() as u32,
                },
            );
        }
    }
}

static DECODED: OnceLock<[RwLock<DecodedShard>; DECODED_SHARDS]> = OnceLock::new();
static DECODED_LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static DECODED_CHECK: Mutex<Option<Instant>> = Mutex::new(None);

fn decoded_shards() -> &'static [RwLock<DecodedShard>; DECODED_SHARDS] {
    DECODED.get_or_init(|| std::array::from_fn(|_| RwLock::new(DecodedShard::default())))
}

fn decoded_limit(free: usize) -> usize {
    (free.saturating_sub(RESERVE) / 8).min(DECODED_CAP) / DECODED_SHARDS
}

fn current_decoded_limit() -> usize {
    let cached = DECODED_LIMIT.load(Ordering::Relaxed);
    if let Ok(mut last) = DECODED_CHECK.try_lock() {
        let stale = cached == usize::MAX || last.is_none_or(|t| t.elapsed() >= REFRESH);
        if stale {
            let (sampled, free) = available();
            let limit = decoded_limit(free);
            DECODED_LIMIT.store(limit, Ordering::Relaxed);
            *last = Some(sampled);
            return limit;
        }
    }
    if cached == usize::MAX { 0 } else { cached }
}

pub(super) fn decoded_eligible(len: usize) -> bool {
    (DECODED_MIN..=DECODED_MAX).contains(&len)
}

pub(super) fn decoded_active() -> bool {
    let limit = DECODED_LIMIT.load(Ordering::Relaxed);
    let limit = if limit == usize::MAX {
        current_decoded_limit()
    } else {
        limit
    };
    limit >= DECODED_CHUNK
}

pub(super) fn get_decoded_into(key: DecodedKey, dst: &mut [u8]) -> bool {
    if !decoded_eligible(dst.len()) {
        return false;
    }
    let limit = DECODED_LIMIT.load(Ordering::Relaxed);
    if limit == 0 || limit == usize::MAX {
        return false;
    }
    let shard = &decoded_shards()[key.shard()];
    let need_promote = {
        let s = shard.read().unwrap_or_else(|e| e.into_inner());
        match s.read_into(key, dst) {
            Some(promote) => promote,
            None => return false,
        }
    };
    if need_promote && let Ok(mut s) = shard.try_write() {
        s.promote(key, dst);
    }
    true
}

pub(super) fn put_decoded(key: DecodedKey, bytes: &[u8]) {
    if !decoded_eligible(bytes.len()) {
        return;
    }
    let limit = current_decoded_limit();
    if limit == 0 {
        return;
    }
    let shard = &decoded_shards()[key.shard()];
    let dropped = {
        let mut s = shard.write().unwrap_or_else(|e| e.into_inner());
        let dropped = if s.limit != limit {
            s.shrink_to(limit)
        } else {
            Vec::new()
        };
        s.insert(key, bytes);
        dropped
    };
    drop(dropped);
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    format: u8,
    size: usize,
    packed: usize,
    prefix: [u8; 16],
    suffix: [u8; 16],
}

#[derive(Default)]
struct Blocks {
    data: HashMap<Key, (Arc<Vec<u8>>, bool)>,
    order: VecDeque<Key>,
    bytes: usize,
    limit: usize,
    checked: Option<Instant>,
    refreshing: bool,
}

static BLOCKS: OnceLock<Mutex<Blocks>> = OnceLock::new();
static LARGE: OnceLock<Mutex<Blocks>> = OnceLock::new();

fn blocks(cache: &'static OnceLock<Mutex<Blocks>>) -> MutexGuard<'static, Blocks> {
    cache
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(super) fn clear() {
    for cache in [&BLOCKS, &LARGE] {
        let released = std::mem::take(&mut *blocks(cache));
        drop(released);
    }
    if let Some(shards) = DECODED.get() {
        for shard in shards {
            let released = std::mem::take(&mut *shard.write().unwrap_or_else(|e| e.into_inner()));
            drop(released);
        }
    }
    DECODED_LIMIT.store(usize::MAX, Ordering::Relaxed);
}

pub(super) fn trim_decoded(free: usize) {
    let Some(shards) = DECODED.get() else {
        return;
    };
    let limit = decoded_limit(free);
    DECODED_LIMIT.store(limit, Ordering::Relaxed);
    for shard in shards {
        let dropped = shard
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .shrink_to(limit);
        drop(dropped);
    }
}

pub(super) fn available() -> (Instant, usize) {
    static SAMPLE: Mutex<Option<(Instant, usize)>> = Mutex::new(None);
    let cached = *SAMPLE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(reading) = cached
        && reading.0.elapsed() < REFRESH
    {
        return reading;
    }
    let bytes = jaxe_linux::mem::available();
    let reading = (Instant::now(), bytes);
    *SAMPLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(reading);
    reading
}

impl Blocks {
    fn make_room(&mut self, bytes: usize) -> Vec<Arc<Vec<u8>>> {
        let mut dropped = Vec::new();
        while self.bytes + bytes > self.limit {
            let Some(key) = self.order.pop_front() else {
                break;
            };
            if let Some((_, used)) = self.data.get_mut(&key)
                && std::mem::take(used)
            {
                self.order.push_back(key);
            } else if let Some((buf, _)) = self.data.remove(&key) {
                self.bytes -= buf.capacity();
                dropped.push(buf);
            }
        }
        dropped
    }
}

fn ready(cache: &'static OnceLock<Mutex<Blocks>>, cap: usize) -> MutexGuard<'static, Blocks> {
    let mut c = blocks(cache);
    let now = Instant::now();
    if c.refreshing
        || c.checked
            .is_some_and(|last| now.duration_since(last) < REFRESH)
    {
        return c;
    }
    c.checked = Some(now);
    c.refreshing = true;
    drop(c);
    let (sampled, free) = available();
    let limit = (free.saturating_sub(RESERVE) / 16).min(cap);
    let mut c = blocks(cache);
    if c.checked == Some(now) {
        c.refreshing = false;
        if limit == 0 {
            let retired = std::mem::take(&mut *c);
            c.checked = Some(sampled);
            drop(c);
            drop(retired);
            return blocks(cache);
        }
        c.checked = Some(sampled);
        c.limit = limit;
        if c.bytes > limit {
            let dropped = c.make_room(0);
            drop(c);
            drop(dropped);
            return blocks(cache);
        }
    }
    c
}

pub(super) fn decode<E>(
    format: u8,
    file: bool,
    src: &[u8],
    dst: &mut [u8],
    decode: impl FnOnce(&mut [u8]) -> Result<(), E>,
) -> Result<(), E> {
    let bytes = src.len() + dst.len();
    if src.len() < 256 || !(4096..=8 * MIB).contains(&bytes) {
        return decode(dst);
    }
    let large = format == 7 && file && dst.len() >= MIB;
    let (cache, cap) = if large {
        (&LARGE, 14 * MIB)
    } else {
        (&BLOCKS, 128 * MIB)
    };
    let key = Key {
        format,
        size: dst.len(),
        packed: src.len(),
        prefix: *src.first_chunk().unwrap(),
        suffix: *src.last_chunk().unwrap(),
    };
    let existing = {
        let mut c = ready(cache, cap);
        let max = if large { c.limit } else { c.limit / 8 };
        if bytes > max {
            drop(c);
            return decode(dst);
        }
        if let Some((buf, used)) = c.data.get_mut(&key) {
            *used = true;
            Some(Arc::clone(buf))
        } else {
            None
        }
    };
    if let Some(buf) = existing {
        let (packed, decoded) = buf.split_at(src.len());
        if packed == src {
            dst.copy_from_slice(decoded);
            return Ok(());
        }
        return decode(dst);
    }
    decode(dst)?;
    let mut buf = Vec::new();
    if buf.try_reserve_exact(bytes).is_ok() {
        buf.extend_from_slice(src);
        buf.extend_from_slice(dst);
        let mut c = blocks(cache);
        if buf.capacity() <= c.limit && !c.data.contains_key(&key) {
            let dropped = c.make_room(buf.capacity());
            c.bytes += buf.capacity();
            c.order.push_back(key);
            c.data.insert(key, (Arc::new(buf), false));
            drop(c);
            drop(dropped);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(offset: u64, size: u32) -> DecodedKey {
        DecodedKey::new((1, 2, 1024, 3), offset, size / 2, 0, size, 1)
    }

    #[test]
    fn slru_protects_hot_entries_from_one_hit_scan_and_shrinks_under_pressure() {
        let mut shard = DecodedShard::new(8);
        let _ = shard.shrink_to(32); // 4 chunks: 3 prot (24 B), 1 prob (8 B)

        // Insert a hot 4-byte entry and hit it once so it promotes to protected.
        let hot = key(0, 4);
        shard.insert(hot, b"HOT!");
        let mut out = [0u8; 4];
        assert_eq!(shard.read_into(hot, &mut out), Some(true));
        assert_eq!(&out, b"HOT!");
        shard.promote(hot, &out);
        assert_eq!(shard.read_into(hot, &mut out), Some(false));

        // Stream 10 one-hit wonders through probationary: the single prob chunk
        // reuses its buffer without growing, and the hot entry stays resident.
        for i in 1..=10u64 {
            shard.insert(key(i * 4, 4), &[i as u8; 4]);
        }
        assert_eq!(shard.prob.chunks.len(), 1);
        out = [0; 4];
        assert_eq!(shard.read_into(hot, &mut out), Some(false));
        assert_eq!(&out, b"HOT!");

        // Memory pressure shrinking to 0 empties everything and returns all chunks.
        let dropped = shard.shrink_to(0);
        assert_eq!(dropped.len(), 2);
        assert!(shard.map.is_empty());
        assert_eq!(shard.read_into(hot, &mut out), None);
    }
}
