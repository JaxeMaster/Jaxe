use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::CStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use jaxe_probe::{Mutex, MutexGuard};

use jaxe_linux::mem::Store;
use crate::um::binds;

use super::arena::{Arena, Batch, Card, Grant, PoolPage, Renewal, Stopped};
use super::feed::{self, Feed, View};
use super::ffi::*;
use super::host::TitleMemory;

const PAGE: u64 = 4096;

#[expect(clippy::large_enum_variant, reason = "one per device, and a box would add a load to every call")]
pub enum Provider {
    Driver(Driver),
    Arena(ArenaMemory),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardWaits {
    Ready(Vec<(VkSemaphore, u64)>),
    /// The feed's staging ring is full: drop any lane submit lock, wait for `(semaphore, value)`
    /// on the card, then re-acquire and retry.
    Wait(VkSemaphore, u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PagesFrom {
    pub fd: RawFd,
    /// The pages are buffers of the card driver's: one maps only from its first byte.
    pub card: bool,
}

impl Provider {
    /// # Safety
    ///
    /// `request.ppData` is null or points to a pointer the driver may write its answer to.
    pub(crate) unsafe fn request(&self, memory: VkDeviceMemory, request: &VkUmTagRADV) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe { driver.request(memory, request) },
            Self::Arena(memory) => answer(memory.arena.span(), request),
        }
    }

    /// The driver orders its own page-table changes and never calls `stopped`.
    pub(crate) fn bind(
        &self,
        entries: &[binds::Bind],
        stopped: Stopped<'_>,
    ) -> Result<(), (usize, VkResult)> {
        match self {
            Self::Driver(driver) => driver.bind(entries),
            Self::Arena(memory) => bind(&memory.arena, &memory.ram, entries, stopped),
        }
    }

    pub(crate) fn make_pages(
        &self,
        grain: u64,
        bytes: u64,
        card: bool,
        pool: &mut u64,
    ) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe {
                (driver.pages.make)(driver.device, grain, bytes, VkBool32::from(card), pool)
            },
            Self::Arena(memory) => memory.ram().make(grain, bytes, pool),
        }
    }

    /// See [`ArenaMemory::show_from_host`]. The driver maps every heap itself.
    pub(crate) fn show_from_host(&self, pool: Option<u64>, at: u64, len: u64) -> Result<bool, VkResult> {
        match self {
            Self::Driver(_) => Ok(false),
            Self::Arena(memory) => memory.show_from_host(pool, at, len),
        }
    }

    pub(crate) fn pages(
        &self,
        pool: u64,
        first: u32,
        pages: &mut [VkUnifiedMemoryPageJAXE],
    ) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe {
                (driver.pages.get)(
                    driver.device,
                    pool,
                    first,
                    pages.len() as u32,
                    pages.as_mut_ptr(),
                )
            },
            Self::Arena(memory) => memory.ram().pages(pool, first, pages),
        }
    }

    pub(crate) fn free_pages(&self, pool: u64, bound: &mut u32) -> VkResult {
        match self {
            Self::Driver(driver) => unsafe { (driver.pages.free)(driver.device, pool, bound) },
            Self::Arena(memory) => memory.free_pages(pool, bound),
        }
    }

    pub(crate) fn stored(&self, pool: u64, store: Store) {
        if let Self::Arena(memory) = self {
            memory.ram().stored(pool, store);
        }
    }

    pub fn card_waits(&self, lanes: feed::Lanes<'_>) -> Result<CardWaits, VkResult> {
        match self {
            Self::Driver(_) => Ok(CardWaits::Ready(Vec::new())),
            Self::Arena(memory) => memory.card_waits(lanes),
        }
    }

    /// What `card_waits` would hand a submission without flushing the feed: the last bind and the last copy.
    pub fn standing_waits(&self) -> Vec<(VkSemaphore, u64)> {
        match self {
            Self::Driver(_) => Vec::new(),
            Self::Arena(memory) => memory.standing_waits(),
        }
    }

    pub(crate) fn pages_from(&self, pool: u64) -> Option<PagesFrom> {
        match self {
            Self::Driver(driver) => Some(PagesFrom {
                fd: driver.pages.drm_fd,
                card: true,
            }),
            Self::Arena(memory) => memory.ram().pools.get(&pool).map(|pool| PagesFrom {
                fd: pool.fd.as_raw_fd(),
                card: false,
            }),
        }
    }

    pub(crate) fn memory_fd(&self, memory: VkDeviceMemory, fd: &mut RawFd) -> VkResult {
        match self {
            Self::Driver(driver) => driver.memory_fd(memory, fd),
            Self::Arena(_) => VK_ERROR_FEATURE_NOT_PRESENT,
        }
    }

    pub fn title_memory(&self) -> TitleMemory {
        match self {
            Self::Driver(_) => TitleMemory::Identity,
            Self::Arena(memory) if memory.arena.identity() => TitleMemory::Identity,
            Self::Arena(memory) => TitleMemory::Rebased {
                base: memory.arena.base(),
                size: memory.arena.span(),
            },
        }
    }

    pub fn arena(&self) -> Option<&Arena> {
        match self {
            Self::Driver(_) => None,
            Self::Arena(memory) => Some(&memory.arena),
        }
    }

    pub fn claim(&self, at: u64, end: u64) {
        if let Self::Arena(memory) = self {
            memory.feed.claim(at, end);
            memory.arena.invalidate_feed();
        }
    }

    pub fn card_wrote(&self, at: u64, bytes: &[u8]) -> Result<u64, VkResult> {
        match self {
            Self::Driver(_) => Ok(0),
            Self::Arena(memory) => memory.card_wrote(at, bytes),
        }
    }

    pub fn card_wrote_batch(&self, spans: &[(u64, &[u8])]) -> Vec<Result<u64, VkResult>> {
        match self {
            Self::Driver(_) => vec![Ok(0); spans.len()],
            Self::Arena(memory) => memory.card_wrote_batch(spans),
        }
    }

    pub fn announce(&self, at: u64, end: u64) {
        if let Self::Arena(memory) = self {
            memory.announce(at, end);
        }
    }

    pub fn wrote_unseen(&self, store: Store, offset: u64, len: u64) {
        let Self::Arena(memory) = self else {
            return;
        };
        let pool = memory.ram().stores.get(&store).copied();
        if let Some(pool) = pool {
            memory.feed.wrote_pool(pool, offset, len);
            memory.arena.invalidate_feed();
        }
    }

    pub fn feed_snapshot(&self) -> Option<super::feed::FeedSnapshot> {
        match self {
            Self::Driver(_) => None,
            Self::Arena(memory) => Some(memory.feed.snapshot()),
        }
    }
}

pub type Lacks = (&'static CStr, &'static str);

const PATCHED_RADV: &str = "the patched RADV (see 'Patched Mesa' in README.md)";

pub struct Driver {
    device: VkDevice,
    set_tag: PFN_vkSetDebugUtilsObjectTagEXT,
    bind: PFN_vkBindUnifiedMemoryJAXE,
    pages: UnifiedMemoryPages,
    memory_fd: PFN_vkGetMemoryFdKHR,
}

impl Driver {
    pub fn new(
        device: VkDevice,
        set_tag: Option<PFN_vkSetDebugUtilsObjectTagEXT>,
        bind: Option<PFN_vkBindUnifiedMemoryJAXE>,
        pages: Option<UnifiedMemoryPages>,
        memory_fd: Option<PFN_vkGetMemoryFdKHR>,
    ) -> Result<Self, Lacks> {
        Ok(Self {
            device,
            set_tag: set_tag.ok_or((c"vkSetDebugUtilsObjectTagEXT", "VK_EXT_debug_utils"))?,
            bind: bind.ok_or((c"vkBindUnifiedMemoryJAXE", PATCHED_RADV))?,
            pages: pages.ok_or((c"vkMakeUnifiedMemoryPagesJAXE", PATCHED_RADV))?,
            memory_fd: memory_fd.ok_or((c"vkGetMemoryFdKHR", "VK_KHR_external_memory_fd"))?,
        })
    }

    unsafe fn request(&self, memory: VkDeviceMemory, request: &VkUmTagRADV) -> VkResult {
        let info = VkDebugUtilsObjectTagInfoEXT {
            sType: VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_TAG_INFO_EXT,
            pNext: std::ptr::null(),
            objectType: VK_OBJECT_TYPE_DEVICE_MEMORY,
            objectHandle: memory,
            tagName: VK_UM_TAG_RADV,
            tagSize: size_of::<VkUmTagRADV>(),
            pTag: std::ptr::from_ref(request).cast(),
        };
        unsafe { (self.set_tag)(self.device, &info) }
    }

    fn bind(&self, batch: &[binds::Bind]) -> Result<(), (usize, VkResult)> {
        let entries: Vec<_> = batch.iter().map(|entry| {
            let mut out = VkUnifiedMemoryBindJAXE {
                address: entry.at,
                size: entry.len,
                ..Default::default()
            };
            if let binds::Source::Pages { name, offset, shadow } = entry.source {
                out.pool = name.id();
                out.offset = offset;
                if matches!(name, binds::Name::Memory(_)) {
                    out.flags |= VK_UNIFIED_MEMORY_BIND_DEVICE_MEMORY_BIT_JAXE;
                }
                if shadow == binds::Shadow::Zero {
                    out.flags |= VK_UNIFIED_MEMORY_BIND_NO_SHADOW_BIT_JAXE;
                }
            }
            out
        }).collect();
        let mut failed = 0u32;
        let result = unsafe {
            (self.bind)(
                self.device,
                entries.len() as u32,
                entries.as_ptr(),
                VK_UNIFIED_MEMORY_EFFECT_NOW_JAXE,
                &mut failed,
            )
        };
        if result == VK_SUCCESS {
            Ok(())
        } else {
            Err((failed as usize, result))
        }
    }

    fn memory_fd(&self, memory: VkDeviceMemory, fd: &mut RawFd) -> VkResult {
        let info = VkMemoryGetFdInfoKHR {
            sType: VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR,
            pNext: std::ptr::null(),
            memory,
            handleType: VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        };
        unsafe { (self.memory_fd)(self.device, &info, fd) }
    }
}

struct Pool {
    fd: Arc<OwnedFd>,
    start: u64,
    bytes: u64,
    grain: u64,
}

struct Ranges<T>(BTreeMap<u64, (u64, T)>);

impl<T> Default for Ranges<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T: Copy + Eq> Ranges<T> {
    fn touching(&self, start: u64, end: u64) -> impl Iterator<Item = (u64, u64, T)> + '_ {
        self.0.range(..end).rev()
            .take_while(move |&(_, &(to, _))| to > start)
            .map(|(&from, &(to, shows))| (from, to, shows))
    }

    fn over(&self, start: u64, end: u64) -> Vec<(u64, u64, T)> {
        let mut parts: Vec<_> = self.touching(start, end)
            .map(|(from, to, shows)| (from.max(start), to.min(end), shows))
            .collect();
        parts.reverse();
        parts
    }

    fn remove(&mut self, start: u64, end: u64) {
        let over: Vec<_> = self.touching(start, end).map(|(from, _, _)| from).collect();
        for from in over {
            let Some((to, shows)) = self.0.remove(&from) else {
                continue;
            };
            if from < start {
                self.0.insert(from, (start, shows));
            }
            if to > end {
                self.0.insert(end, (to, shows));
            }
        }
    }

    fn insert(&mut self, start: u64, end: u64, shows: T) {
        self.remove(start, end);
        self.0.insert(start, (end, shows));
    }

    fn insert_coalesced(&mut self, mut start: u64, mut end: u64, shows: T) {
        self.remove(start, end);
        if let Some((&prev_from, &(prev_to, prev_shows))) = self.0.range(..start).next_back()
            && prev_to == start
            && prev_shows == shows
        {
            self.0.remove(&prev_from);
            start = prev_from;
        }
        if let Some(&(next_to, next_shows)) = self.0.get(&end)
            && next_shows == shows
        {
            self.0.remove(&end);
            end = next_to;
        }
        self.0.insert(start, (end, shows));
    }

    fn at(&self, addr: u64) -> Option<(u64, u64, T)> {
        let (&from, &(to, shows)) = self.0.range(..=addr).next_back()?;
        (to > addr).then_some((from, to, shows))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    pool: u64,
    delta: u64,
}

#[derive(Default)]
struct Shown {
    /// The pools the card reads from RAM, where the title shows them.
    hosts: Vec<View>,
    made: u64,
    /// The file stays open while any of this arena's pools can be mapped.
    backing: Option<Arc<OwnedFd>>,
    end: u64,
    cpu_generation: u64,
    card_generation: u64,
    card: Ranges<Source>,
    /// The card memory each bound address is in, and that memory's offset less the address.
    pieces: Ranges<(VkDeviceMemory, u64)>,
    /// Bytes of the pieces bound after the bind that published `card` and `pieces`.
    piece_bytes: u64,
    stores: HashMap<Store, u64>,
    window: Option<PoolWindow>,
    pools: HashMap<u64, Pool>,
    last_pool: Cell<Option<(u64, u64, u64)>>,
}

// Pool offsets only grow, even after free. Beyond this prefix reads fall back to pread.
const POOL_WINDOW: usize = 1 << 40;

struct PoolWindow {
    base: usize,
    reserved: usize,
    mapped: u64,
    backed: Vec<Cell<u64>>,
}

impl PoolWindow {
    fn reserve() -> Option<Self> {
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                POOL_WINDOW,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if base == libc::MAP_FAILED {
            return None;
        }
        if (base as usize) < jaxe_linux::mem::SPACE.end {
            unsafe { libc::munmap(base, POOL_WINDOW) };
            return None;
        }
        Some(Self {
            base: base as usize,
            reserved: POOL_WINDOW,
            mapped: 0,
            backed: Vec::new(),
        })
    }

    fn extend(&mut self, pool: &Pool) {
        let end = pool.start + pool.bytes;
        if pool.start != self.mapped || end > POOL_WINDOW as u64 {
            return;
        }
        let target = (self.base + pool.start as usize) as *mut _;
        // SAFETY: make has grown the file through end. Only replace the next page-aligned
        // part of our reservation, never a range already published to readers.
        let result = unsafe {
            libc::mmap(
                target,
                pool.bytes as usize,
                libc::PROT_READ,
                libc::MAP_SHARED | libc::MAP_FIXED,
                pool.fd.as_raw_fd(),
                pool.start as libc::off_t,
            )
        };
        if result == target {
            self.mapped = end;
            self.backed.resize_with((end / PAGE).div_ceil(64) as usize, Default::default);
            return;
        }
        pool_file_error("mmap", VK_ERROR_MEMORY_MAP_FAILED);
        // MAP_FIXED may have removed the reservation before failing. Never replace
        // a mapping another thread acquired in that gap.
        let restored = unsafe {
            libc::mmap(
                target,
                pool.bytes as usize,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE
                    | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            )
        };
        if restored != target {
            // The kernel may have kept the old reservation. Release only the known tail
            // and keep Drop away from the uncertain range.
            if end < POOL_WINDOW as u64 {
                unsafe { libc::munmap((self.base + end as usize) as *mut _, POOL_WINDOW - end as usize) };
            }
            self.reserved = pool.start as usize;
        }
    }

    fn forget(&self, pool: &Pool) {
        let mut page = pool.start / PAGE;
        let end = (pool.start + pool.bytes).min(self.mapped) / PAGE;
        while page < end {
            let bits = &self.backed[(page / 64) as usize];
            let count = (64 - page % 64).min(end - page);
            let mask = (u64::MAX >> (64 - count)) << (page % 64);
            bits.set(bits.get() & !mask);
            page += count;
        }
    }

    // Only free can punch holes. Cache positive probes until then.
    fn backed(&self, start: u64) -> bool {
        let page = start / PAGE;
        let bits = &self.backed[(page / 64) as usize];
        let bit = 1 << (page % 64);
        if bits.get() & bit == 0 {
            let at = (self.base + start as usize) as *mut _;
            let mut resident = 0;
            // SAFETY: this is one aligned page in the mapped prefix, so mincore writes one byte.
            if unsafe { libc::mincore(at, PAGE as usize, &mut resident) } != 0 || resident & 1 == 0 {
                return false;
            }
            bits.set(bits.get() | bit);
        }
        true
    }
}

impl Drop for PoolWindow {
    fn drop(&mut self) {
        if self.reserved != 0 {
            unsafe { libc::munmap(self.base as *mut _, self.reserved) };
        }
    }
}

fn view((at, end, source): (u64, u64, Source)) -> View {
    View {
        at,
        end,
        pool: source.pool,
        delta: source.delta,
    }
}

impl Shown {
    fn update_card(&mut self, updates: &[(u64, u64, Option<Source>)]) {
        for &(at, end, source) in updates {
            match source {
                Some(source) => self.card.insert(at, end, source),
                None => self.card.remove(at, end),
            }
            self.card_generation += 1;
        }
    }
}

impl feed::Title for Shown {
    fn cpu_generation(&self) -> Option<(u64, u64)> {
        Some((self.cpu_generation, jaxe_linux::mem::Table::store_generation()))
    }

    fn card_generation(&self) -> Option<u64> {
        Some(self.card_generation)
    }

    /// Every row of the table's that maps a pool's pages, whatever its access: a page the CPU
    /// wrote before it lost its write access is listed all the same.
    fn cpu(&self) -> Vec<View> {
        let rows = jaxe_linux::mem::rows().into_iter();
        rows.filter_map(|row| {
            let jaxe_linux::mem::Source::Store { store, offset } = row.source else {
                return None;
            };
            let &pool = self.stores.get(&store)?;
            if self.hosts.iter().any(|host| host.pool == pool) {
                return None;
            }
            let at = row.range.start as u64;
            Some(View {
                at,
                end: row.range.end as u64,
                pool,
                delta: offset.wrapping_sub(at),
            })
        })
        .collect()
    }

    fn card(&self, at: u64, end: u64) -> Vec<View> {
        let mut out: Vec<View> = Vec::new();
        for entry in self.card.over(at, end) {
            let next = view(entry);
            match out.last_mut() {
                Some(last)
                    if last.end == next.at && last.pool == next.pool && last.delta == next.delta =>
                {
                    last.end = next.end;
                }
                _ => out.push(next),
            }
        }
        out
    }

    fn read(&self, pool: u64, offset: u64, out: &mut [u8]) -> Result<bool, VkResult> {
        let Some(pool) = self.pools.get(&pool) else {
            return Ok(false);
        };
        let offset = pool.file_range(offset, out.len())?;
        read_full(out, offset, |out, offset| {
            let offset = libc::off_t::try_from(offset)
                .ok()
                .ok_or_else(|| std::io::Error::from_raw_os_error(libc::EOVERFLOW))?;
            let got = unsafe {
                libc::pread(
                    pool.fd.as_raw_fd(),
                    out.as_mut_ptr().cast(),
                    out.len(),
                    offset,
                )
            };
            if got < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(got as usize)
            }
        })
        .map(|()| true)
    }

    fn changed_page_run(
        &self,
        pool: u64,
        offset: u64,
        max_pages: usize,
    ) -> Result<feed::PageRun, VkResult> {
        let (pool_start, pool_bytes) = if let Some((id, start, bytes)) = self.last_pool.get()
            && id == pool
        {
            (start, bytes)
        } else {
            let Some(made) = self.pools.get(&pool) else {
                return Ok(feed::PageRun::Missing);
            };
            self.last_pool.set(Some((pool, made.start, made.bytes)));
            (made.start, made.bytes)
        };
        if offset
            .checked_add(PAGE)
            .is_none_or(|end| end > pool_bytes)
        {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        let start = pool_start + offset;
        let Some(window) = &self.window else {
            return Ok(feed::PageRun::Fallback);
        };
        if !aligned(start) || start >= window.mapped || !window.backed(start) {
            return Ok(feed::PageRun::Fallback);
        }
        let pool_avail = ((pool_bytes - offset) / PAGE) as usize;
        let win_avail = ((window.mapped - start) / PAGE) as usize;
        let cap = max_pages.min(pool_avail).min(win_avail).max(1);
        let mut pages = 1usize;
        while pages < cap {
            let page_idx = (start / PAGE) + pages as u64;
            let word_idx = (page_idx / 64) as usize;
            let bit_idx = (page_idx % 64) as u32;
            let bits = window.backed[word_idx].get();
            if bit_idx == 0 && bits == u64::MAX {
                pages = (pages + 64).min(cap);
                continue;
            }
            let shifted = bits >> bit_idx;
            if shifted == 0 {
                break;
            }
            let ones = shifted.trailing_ones() as usize;
            pages = (pages + ones).min(cap);
            if bit_idx as usize + ones < 64 {
                break;
            }
        }
        Ok(feed::PageRun::Direct {
            ptr: (window.base + start as usize) as *const u8,
            pages,
        })
    }

    fn read_changed(&self, pool: u64, offset: u64, out: &mut [u8]) -> Result<bool, VkResult> {
        use std::sync::atomic::{AtomicU64, Ordering};

        let Some(made) = self.pools.get(&pool) else {
            return Ok(false);
        };
        let start = made.file_range(offset, out.len())?;
        let Some(window) = &self.window else {
            return self.read(pool, offset, out);
        };
        if out.len() != PAGE as usize
            || !aligned(start)
            || start >= window.mapped
            || !window.backed(start)
        {
            return self.read(pool, offset, out);
        }
        let src = (window.base + start as usize) as *const AtomicU64;
        for (i, dst) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            // SAFETY: The held closure locks Shown for the read. Free punches holes under
            // that same lock, and the mapped prefix never shrinks. Each aligned x86-64
            // load samples both 4-byte words once while the title writes via another VMA.
            let word = unsafe { (*src.add(i)).load(Ordering::Relaxed) };
            dst.copy_from_slice(&word.to_ne_bytes());
        }
        Ok(true)
    }

    fn write_pool(&self, pool: u64, offset: u64, bytes: &[u8]) -> Result<bool, VkResult> {
        let Some(pool) = self.pools.get(&pool) else {
            return Ok(false);
        };
        let (mut bytes, mut offset) = (bytes, pool.file_range(offset, bytes.len())?);
        while !bytes.is_empty() {
            let at = libc::off_t::try_from(offset).ok().ok_or(VK_ERROR_MEMORY_MAP_FAILED)?;
            let put = unsafe {
                libc::pwrite(pool.fd.as_raw_fd(), bytes.as_ptr().cast(), bytes.len(), at)
            };
            match put {
                0 => return Err(VK_ERROR_MEMORY_MAP_FAILED),
                put if put > 0 => {
                    offset += put as u64;
                    bytes = &bytes[put as usize..];
                }
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                _ => return Err(VK_ERROR_MEMORY_MAP_FAILED),
            }
        }
        Ok(true)
    }

    fn sparse_run(&self, pool: u64, offset: u64, end: u64) -> Option<(bool, u64)> {
        let pool = self.pools.get(&pool)?;
        if offset >= end || end > pool.bytes {
            return Some((false, end));
        }
        let Ok(file_start) = libc::off_t::try_from(pool.start + offset) else {
            return Some((false, end));
        };
        // SAFETY: `pool.fd` is an open memfd owned by `self.pools`; every other reader/writer on
        // this fd uses positional `pread`/`pwrite` or `mmap`, so moving the fd's file offset with
        // `lseek(SEEK_DATA/SEEK_HOLE)` while holding the `Shown` lock cannot race with them.
        let found = unsafe { libc::lseek(pool.fd.as_raw_fd(), file_start, libc::SEEK_DATA) };
        if found < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENXIO) {
                return Some((true, end));
            }
            return Some((false, end));
        }
        let found = found as u64;
        if found >= pool.start + end {
            return Some((true, end));
        }
        let data_at = (found.saturating_sub(pool.start) & !(PAGE - 1)).clamp(offset, end);
        if data_at > offset {
            return Some((true, data_at));
        }
        // SAFETY: same as above (`pool.fd` is valid and all other accesses are positional/`mmap`).
        let hole = unsafe { libc::lseek(pool.fd.as_raw_fd(), file_start, libc::SEEK_HOLE) };
        if hole < 0 {
            return Some((false, end));
        }
        let hole = hole as u64;
        if hole >= pool.start + end {
            return Some((false, end));
        }
        let min_end = offset.saturating_add(PAGE).min(end);
        let hole_at = (hole.saturating_sub(pool.start) & !(PAGE - 1)).clamp(min_end, end);
        Some((false, hole_at))
    }

    fn piece_of(&self, page: u64) -> Option<(u64, u64)> {
        let (_, _, (memory, delta)) = self.pieces.at(page)?;
        Some((memory, page.wrapping_add(delta)))
    }

    fn piece_run(&self, page: u64) -> Option<(u64, u64, u64)> {
        let (_, to, (memory, delta)) = self.pieces.at(page)?;
        Some((to, memory, delta))
    }

    fn piece_bytes(&self) -> u64 {
        self.piece_bytes
    }
}

fn read_full(
    mut out: &mut [u8],
    mut offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> std::io::Result<usize>,
) -> Result<(), VkResult> {
    while !out.is_empty() {
        match read(out, offset) {
            Ok(0) => return Err(VK_ERROR_MEMORY_MAP_FAILED),
            Ok(got) => {
                offset += got as u64;
                out = &mut out[got..];
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(VK_ERROR_MEMORY_MAP_FAILED),
        }
    }
    Ok(())
}

impl Pool {
    /// Feed offsets are relative to the pool even though CPU mappings use file offsets.
    fn file_range(&self, offset: u64, len: usize) -> Result<u64, VkResult> {
        if offset
            .checked_add(len as u64)
            .is_none_or(|end| end > self.bytes)
        {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        Ok(self.start + offset)
    }
}

impl Shown {
    fn make(&mut self, grain: u64, bytes: u64, pool: &mut u64) -> VkResult {
        if !grain.is_power_of_two() || grain < PAGE || bytes == 0 || !aligned(bytes) {
            return VK_ERROR_MEMORY_MAP_FAILED;
        }
        let Some(end) = self
            .end
            .checked_add(bytes)
            .and_then(|end| libc::off_t::try_from(end).ok())
        else {
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        };
        if self.backing.is_none() {
            let fd = unsafe { libc::memfd_create(c"jaxe-pools".as_ptr(), libc::MFD_CLOEXEC) };
            if fd < 0 {
                return pool_file_error("memfd_create", VK_ERROR_OUT_OF_HOST_MEMORY);
            }
            self.backing = Some(Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }));
        }
        let fd = self.backing.as_ref().unwrap();
        if unsafe { libc::ftruncate(fd.as_raw_fd(), end) } != 0 {
            return pool_file_error("ftruncate", VK_ERROR_OUT_OF_HOST_MEMORY);
        }
        let made = Pool {
            fd: fd.clone(),
            start: self.end,
            bytes,
            grain,
        };
        self.end = end as u64;
        self.made += 1;
        if made.start == 0 {
            self.window = PoolWindow::reserve();
        }
        if let Some(window) = &mut self.window {
            window.extend(&made);
        }
        self.pools.insert(self.made, made);
        *pool = self.made;
        VK_SUCCESS
    }

    /// A closed store's number may be reused: the last pool told of it is the one it stores.
    fn stored(&mut self, pool: u64, store: Store) {
        if self.pools.contains_key(&pool) && self.stores.insert(store, pool) != Some(pool) {
            self.cpu_generation += 1;
        }
    }

    fn shown(&self, pool: u64, grain: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.card
            .0
            .iter()
            .filter(move |(_, (_, source))| source.pool == pool)
            .map(move |(&from, &(to, source))| {
                let offset = from.wrapping_add(source.delta);
                (offset / grain, (offset + (to - from) - 1) / grain)
            })
    }

    fn pages(&self, pool: u64, first: u32, pages: &mut [VkUnifiedMemoryPageJAXE]) -> VkResult {
        let Some(made) = self.pools.get(&pool) else {
            return VK_ERROR_MEMORY_MAP_FAILED;
        };
        let (first, end) = (u64::from(first), u64::from(first) + pages.len() as u64);
        if end > made.bytes.div_ceil(made.grain) {
            return VK_ERROR_MEMORY_MAP_FAILED;
        }
        for (index, page) in (first..).zip(pages.iter_mut()) {
            let offset = index * made.grain;
            *page = VkUnifiedMemoryPageJAXE {
                mapOffset: made.start + offset,
                size: made.grain.min(made.bytes - offset),
                present: 1,
                bound: 0,
            };
        }
        for (low, high) in self.shown(pool, made.grain) {
            for index in low.max(first)..(high + 1).min(end) {
                pages[(index - first) as usize].bound += 1;
            }
        }
        VK_SUCCESS
    }

    /// Without `punch` the pool's pages stay in the file for whoever still holds them.
    fn free(&mut self, pool: u64, bound: &mut u32, punch: bool) -> VkResult {
        let Some(made) = self.pools.get(&pool) else {
            return VK_ERROR_MEMORY_MAP_FAILED;
        };
        if let Some(page) = self
            .shown(pool, made.grain)
            .map(|(low, _)| low)
            .min()
        {
            *bound = page as u32;
            return VK_ERROR_MEMORY_MAP_FAILED;
        }
        // The table has closed this pool's CPU mappings, and the card shows none of it.
        // Drop only its pages; neighbours in the same file must keep their bytes.
        let discard = if punch {
            unsafe {
                libc::fallocate(
                    made.fd.as_raw_fd(),
                    libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                    made.start as libc::off_t,
                    made.bytes as libc::off_t,
                )
            }
        } else {
            0
        };
        if discard != 0 {
            return pool_file_error("fallocate(PUNCH_HOLE)", VK_ERROR_MEMORY_MAP_FAILED);
        }
        if let Some(window) = &self.window {
            window.forget(made);
        }
        self.last_pool.set(None);
        let stores = self.stores.len();
        self.stores.retain(|_, named| *named != pool);
        if self.stores.len() != stores {
            self.cpu_generation += 1;
        }
        self.pools.remove(&pool);
        VK_SUCCESS
    }
}

fn pool_file_error(call: &str, result: VkResult) -> VkResult {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FAILURES: AtomicU64 = AtomicU64::new(0);
    let error = std::io::Error::last_os_error();
    let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
    if failures.is_power_of_two() {
        tracing::warn!(call, %error, errno = error.raw_os_error(), failures, "arena pool backing failed");
    }
    result
}

/// The title's memory on a host whose driver does not map it.
pub struct ArenaMemory<
    C: Card = super::arena::VkCard,
    U: feed::Copies = feed::VkCopies,
    W: feed::Watch = feed::Dirty,
> {
    arena: Arena<C>,
    ram: Mutex<Shown>,
    feed: Feed<U, W>,
}

impl<C: Card, U: feed::Copies, W: feed::Watch> ArenaMemory<C, U, W> {
    pub fn new(mut arena: Arena<C>, feed: Feed<U, W>) -> Self {
        arena.copies = Some(feed.point());
        Self {
            arena,
            ram: Mutex::default(),
            feed,
        }
    }

    fn ram(&self) -> MutexGuard<'_, Shown> {
        self.ram.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn card_wrote(&self, at: u64, bytes: &[u8]) -> Result<u64, VkResult> {
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| then(&*self.ram());
        let result = self.feed.card_wrote(at, bytes, &held);
        self.arena.invalidate_feed();
        result
    }

    fn card_wrote_batch(&self, spans: &[(u64, &[u8])]) -> Vec<Result<u64, VkResult>> {
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| then(&*self.ram());
        let results = self.feed.card_wrote_batch(spans, &held);
        if results.iter().any(|r| !matches!(r, Ok(0))) {
            self.arena.invalidate_feed();
        }
        results
    }

    fn announce(&self, at: u64, end: u64) {
        self.arena.invalidate(feed::Change::Announced { at, end });
    }

    fn card_waits(&self, lanes: feed::Lanes<'_>) -> Result<CardWaits, VkResult> {
        self.arena.retire_done();
        // The changes are read before the bind, so the copies wait for the binds that made them.
        let bind = std::cell::Cell::new(None);
        let changes = || {
            let changes = self.arena.changes();
            let wait = self.arena.wait();
            bind.set(wait);
            (changes, wait)
        };
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| then(&*self.ram());
        match self.feed.flush(&changes, lanes, &held)? {
            feed::Flushed::Ready(fed) => Ok(CardWaits::Ready(
                bind.get().into_iter().chain(fed).collect(),
            )),
            feed::Flushed::Wait(sem, val) => Ok(CardWaits::Wait(sem, val)),
        }
    }

    fn standing_waits(&self) -> Vec<(VkSemaphore, u64)> {
        self.arena.wait().into_iter().chain(self.feed.wait()).collect()
    }
}

impl ArenaMemory {
    /// True once the card reads and writes `pool`, which the title shows whole
    /// at `at`, in RAM from the arena's hole there. Where that fails the arena fills the hole and
    /// holds the heap on the card like the rest: false.
    fn show_from_host(&self, pool: Option<u64>, at: u64, len: u64) -> Result<bool, VkResult> {
        let end = at.checked_add(len).ok_or(VK_ERROR_FEATURE_NOT_PRESENT)?;
        let shown = |host: &View| Some(host.pool) == pool && host.at == at && host.end == end;
        if self.ram().hosts.iter().any(shown) {
            return Ok(true);
        }
        let Err(result) = pool.ok_or(VK_ERROR_MEMORY_MAP_FAILED).and_then(|pool| self.read_from_host(pool, at, len)) else {
            return Ok(true);
        };
        tracing::warn!(result, at = format_args!("{at:#x}"), "a heap could not be read from RAM; the card holds it");
        let pieces = self.arena.fill_hole(at, len)?;
        self.feed.arena_grew(pieces);
        Ok(false)
    }

    /// A pool shown from RAM is taken back from the card first, and released once the lanes
    /// finish what they were given before, submits under way included; its part of the hole is
    /// then free for the next. Where the lanes' progress cannot be read it is held until the
    /// device goes.
    fn free_pages(&self, pool: u64, bound: &mut u32) -> VkResult {
        let host = self.ram().hosts.iter().find(|host| host.pool == pool).map(|host| host.at);
        // A heap the card reads from RAM keeps its pages until the card is done with it.
        let mut punch = true;
        if let Some(at) = host {
            let after = match crate::console_side::active_points() {
                Ok(after) => Some(after),
                Err(result) => {
                    tracing::warn!(result, at = format_args!("{at:#x}"), "a freed heap is held until the device goes: the lanes' progress is unknown");
                    None
                }
            };
            let file = self.ram().pools.get(&pool).map(|made| (made.fd.clone(), made.start));
            if self.arena.hide_from_host(at, after, file) {
                punch = false;
            } else {
                tracing::warn!(at = format_args!("{at:#x}"), "a heap read from RAM was not shown to the card");
            }
            let mut ram = self.ram();
            ram.hosts.retain(|host| host.pool != pool);
            ram.cpu_generation += 1;
        }
        self.ram().free(pool, bound, punch)
    }

    /// `Shown` is not held while the arena imports: a submission takes it while a bind holds the
    /// arena and waits for the lanes.
    fn read_from_host(&self, pool: u64, at: u64, len: u64) -> Result<(), VkResult> {
        let end = at.checked_add(len).ok_or(VK_ERROR_FEATURE_NOT_PRESENT)?;
        let (fd, start) = {
            let ram = self.ram();
            let made = ram.pools.get(&pool).ok_or(VK_ERROR_MEMORY_MAP_FAILED)?;
            if made.bytes != len || ram.hosts.iter().any(|host| host.pool == pool || (host.at < end && at < host.end)) {
                return Err(VK_ERROR_FEATURE_NOT_PRESENT);
            }
            if ram.card.covered(at, end) {
                return Err(VK_ERROR_MEMORY_MAP_FAILED);
            }
            (made.fd.clone(), made.start)
        };
        self.arena.show_from_host(at, len, fd.as_raw_fd(), start)?;
        let mut ram = self.ram();
        ram.hosts.push(View {
            at,
            end,
            pool,
            delta: at.wrapping_neg(),
        });
        ram.cpu_generation += 1;
        Ok(())
    }

    /// Copies go first: they name the arena's buffer.
    ///
    /// # Safety
    ///
    /// As [`Arena::destroy`].
    pub unsafe fn destroy(&self) {
        unsafe { self.feed.destroy() };
        unsafe { self.arena.destroy() };
    }
}

const fn aligned(value: u64) -> bool {
    value & (PAGE - 1) == 0
}

fn inside(at: u64, len: u64, span: u64) -> bool {
    let end = at.checked_add(len);
    len != 0 && aligned(at | len) && end.is_some_and(|end| end <= span)
}

/// Only the title's space declaration is the arena's to answer: it spans everything, so the space need only be inside it.
fn answer(span: u64, request: &VkUmTagRADV) -> VkResult {
    let space = VK_MEMORY_ALIAS_SPACE_BIT_RADV | VK_MEMORY_ALIAS_IDENTITY_BIT_RADV;
    let flags = request.protection;
    if request.unmap != 0 || flags & VK_MEMORY_ALIAS_SPACE_BIT_RADV == 0 || flags & !space != 0 {
        return VK_ERROR_FEATURE_NOT_PRESENT;
    }
    if inside(request.pAddress as u64, request.size, span) {
        VK_SUCCESS
    } else {
        VK_ERROR_MEMORY_MAP_FAILED
    }
}

impl Shown {
    fn source(&self, entry: &binds::Bind, span: u64) -> Result<Option<Source>, VkResult> {
        if !inside(entry.at, entry.len, span) {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        let binds::Source::Pages { name, offset, .. } = entry.source else {
            return Ok(None);
        };
        let binds::Name::Pool(pool) = name else {
            return Err(VK_ERROR_FEATURE_NOT_PRESENT);
        };
        let limit = self.pools.get(&pool).ok_or(VK_ERROR_MEMORY_MAP_FAILED)?.bytes;
        if !aligned(offset) || offset.checked_add(entry.len).is_none_or(|end| end > limit) {
            return Err(VK_ERROR_MEMORY_MAP_FAILED);
        }
        Ok(Some(Source { pool, delta: offset.wrapping_sub(entry.at) }))
    }
}

/// `entries` cut where a heap shown from RAM starts or ends inside one, so each part is either
/// all over it or all off it; each with the index of the entry it is part of.
fn cut_at_hosts(hosts: &[View], entries: &[binds::Bind]) -> Vec<(usize, binds::Bind)> {
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let end = entry.at.saturating_add(entry.len);
        let mut cuts: Vec<u64> = hosts
            .iter()
            .flat_map(|host| [host.at, host.end])
            .filter(|&cut| entry.at < cut && cut < end)
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut from = entry.at;
        for cut in cuts.into_iter().chain([end]) {
            let skip = from - entry.at;
            let source = match entry.source {
                binds::Source::Pages { name, offset, shadow } => {
                    binds::Source::Pages { name, offset: offset.wrapping_add(skip), shadow }
                }
                binds::Source::Nothing => binds::Source::Nothing,
            };
            out.push((index, binds::Bind { at: from, len: cut - from, source }));
            from = cut;
        }
    }
    out
}

/// Whether `entry` lies over a heap shown from RAM, which binds there leave as it is; one that
/// would show anything else there, or reaches past it, is refused.
fn from_host(hosts: &[View], entry: &binds::Bind, source: Option<Source>) -> Result<bool, VkResult> {
    let (at, end) = (entry.at, entry.end());
    let Some(&host) = hosts.iter().find(|host| at < host.end && host.at < end) else {
        return Ok(false);
    };
    let own = source.is_none_or(|source| source.pool == host.pool && source.delta == host.delta);
    if own && at >= host.at && end <= host.end {
        Ok(true)
    } else {
        Err(VK_ERROR_MEMORY_MAP_FAILED)
    }
}

impl Ranges<Source> {
    fn covered(&self, at: u64, end: u64) -> bool {
        self.touching(at, end).next().is_some()
    }

    fn grant(&self, at: u64, end: u64, size: u64) -> Option<Grant> {
        let start = at / size * size;
        let stop = start + size;
        let mut parts = self.touching(start, stop);
        let (mut from, to, source) = parts.next()?;
        let offset = start.wrapping_add(source.delta);
        for (prev, end, other) in parts {
            if end != from || source != other {
                break;
            }
            from = prev;
        }
        let shared = from <= start && stop <= to && offset.is_multiple_of(size);
        Some(Grant {
            from: at,
            end,
            pool: shared.then_some(PoolPage {
                pool: source.pool,
                offset,
            }),
        })
    }

    fn prepare(&self, entries: &[(u64, u64, Option<Source>)], page: u64) -> Batch {
        let mut batch = Batch::default();
        let mut staged = Self::default();
        for &(at, end, _) in entries {
            let start = at / page * page;
            let stop = end.div_ceil(page) * page;
            for (from, to, source) in self.touching(start, stop) {
                staged.0.insert(from, (to, source));
            }
        }
        for &(at, end, source) in entries {
            let len = end - at;
            if let Some(source) = source {
                for (from, to, was) in staged.over(at, end) {
                    if was != source {
                        batch
                            .retire
                            .push((from / page..to.div_ceil(page), Renewal::Copy));
                        batch.changes.push(feed::Change::Fresh(from, to - from));
                    }
                }
                staged.insert(at, end, source);
                batch.give.push((at, len));
            } else {
                staged.remove(at, end);
                let mut gone = at / page..end.div_ceil(page);
                if staged.covered(gone.start * page, (gone.start + 1) * page) {
                    gone.start += 1;
                }
                if !gone.is_empty() && staged.covered((gone.end - 1) * page, gone.end * page) {
                    gone.end -= 1;
                }
                if !gone.is_empty() {
                    batch.retire.push((gone, Renewal::Discard));
                }
                batch.changes.push(feed::Change::Taken(at, len));
            }
        }
        for &(at, len) in &batch.give {
            for index in at / page..(at + len).div_ceil(page) {
                if let Some(grant) = staged.grant(
                    at.max(index * page),
                    (at + len).min((index + 1) * page),
                    page,
                ) {
                    batch.grants.push(grant);
                }
            }
        }
        batch
    }
}

fn bind<C: Card>(
    arena: &Arena<C>,
    ram: &Mutex<Shown>,
    entries: &[binds::Bind],
    stopped: Stopped<'_>,
) -> Result<(), (usize, VkResult)> {
    let published = || ram.lock().unwrap_or_else(|e| e.into_inner());
    let (updates, asked, batch) = {
        let shown = published();
        let mut updates = Vec::with_capacity(entries.len());
        let mut asked = Vec::with_capacity(entries.len());
        for (index, entry) in cut_at_hosts(&shown.hosts, entries) {
            let source = shown.source(&entry, arena.span()).map_err(|err| (index, err))?;
            if from_host(&shown.hosts, &entry, source).map_err(|err| (index, err))? {
                continue;
            }
            updates.push((entry.at, entry.end(), source));
            asked.push(index);
        }
        let batch = shown.card.prepare(&updates, arena.page());
        (updates, asked, batch)
    };
    let Some(first) = updates.iter().position(|entry| entry.2.is_some()).map(|first| asked[first]) else {
        arena.hide(&batch);
        published().update_card(&updates);
        for change in batch.changes {
            arena.invalidate(change);
        }
        return Ok(());
    };
    arena
        .flush_with_commit(&batch, stopped, |binds, pieces| {
            let mut told = published();
            told.piece_bytes = pieces;
            told.update_card(&updates);
            for bind in binds {
                told.card_generation += 1;
                match bind.piece {
                    Some(piece) => told.pieces.insert_coalesced(
                        bind.at,
                        bind.at + bind.size,
                        (piece.memory, piece.offset.wrapping_sub(bind.at)),
                    ),
                    None => told.pieces.remove(bind.at, bind.at + bind.size),
                }
            }
        })
        .map(|_| ())
        .map_err(|refused| (first, refused))
}

#[cfg(test)]
mod tests {
    use super::super::arena::tests::{
        CLOCK, LANES, PAGE as CARD_PAGE, SMALL, Stub, all_lanes, arena, lanes,
    };
    use super::super::arena::{Bind, IDLE, SPAN};
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::time::Duration;

    const TAKE: u32 = 0x0020_0000;
    const GIVE: u32 = 0x0040_0000;
    const PLACE: u32 = 0x0080_0000;
    const PAGED: u32 = VK_MEMORY_ALIAS_POOL_BIT_RADV;
    const ON_CARD: u32 = VK_MEMORY_ALIAS_CARD_BIT_RADV;
    const SPACE: u32 = VK_MEMORY_ALIAS_SPACE_BIT_RADV | VK_MEMORY_ALIAS_IDENTITY_BIT_RADV;
    const NOW: u32 = VK_UNIFIED_MEMORY_EFFECT_NOW_JAXE;
    const GRAIN: u64 = 2 << 20;
    const TITLE: u64 = 0x12_3456_0000;
    const FAILED: VkResult = VK_ERROR_MEMORY_MAP_FAILED;

    #[derive(Debug, Clone, PartialEq)]
    enum Called {
        Tag(VkDevice, [u64; 5], usize, [u64; 5]),
        Bind(VkDevice, Vec<VkUnifiedMemoryBindJAXE>, u32),
        Make(VkDevice, u64, u64, u32),
        Get(VkDevice, u64, u32, u32),
        Free(VkDevice, u64),
        Fd(VkDevice, [u64; 4]),
    }

    thread_local! {
        static CALLED: RefCell<Vec<Called>> = const { RefCell::new(Vec::new()) };
        static ANSWER: Cell<(VkResult, u32)> = const { Cell::new((VK_SUCCESS, 0)) };
    }

    fn called() -> Vec<Called> {
        CALLED.with_borrow_mut(std::mem::take)
    }

    fn answered(call: Called) -> (VkResult, u32) {
        CALLED.with_borrow_mut(|calls| calls.push(call));
        ANSWER.get()
    }

    unsafe extern "system" fn door_tag(
        device: VkDevice,
        info: *const VkDebugUtilsObjectTagInfoEXT,
    ) -> VkResult {
        let info = unsafe { &*info };
        let tag = unsafe { &*info.pTag.cast::<VkUmTagRADV>() };
        unsafe { tag.ppData.write(tag.pAddress) };
        let head = [
            u64::from(info.sType),
            info.pNext as u64,
            u64::from(info.objectType),
            info.objectHandle,
            info.tagName,
        ];
        let body = [
            tag.offset,
            tag.size,
            tag.pAddress as u64,
            tag.aliasSize,
            u64::from(tag.protection) << 32 | u64::from(tag.unmap),
        ];
        answered(Called::Tag(device, head, info.tagSize, body)).0
    }

    unsafe extern "system" fn door_bind(
        device: VkDevice,
        count: u32,
        entries: *const VkUnifiedMemoryBindJAXE,
        effect: u32,
        failed: *mut u32,
    ) -> VkResult {
        let entries = unsafe { std::slice::from_raw_parts(entries, count as usize) };
        let (result, index) = answered(Called::Bind(device, entries.to_vec(), effect));
        unsafe { failed.write(index) };
        result
    }

    const DRIVER_POOL: u64 = 0x7f00_dead_0000;

    unsafe extern "system" fn door_make(
        device: VkDevice,
        grain: u64,
        size: u64,
        card: VkBool32,
        pool: *mut u64,
    ) -> VkResult {
        unsafe { pool.write(DRIVER_POOL) };
        answered(Called::Make(device, grain, size, card)).0
    }

    fn driver_page(index: u32) -> VkUnifiedMemoryPageJAXE {
        VkUnifiedMemoryPageJAXE {
            mapOffset: 0x1_0000_3000 + u64::from(index) * 0x5000,
            size: GRAIN,
            present: index % 2,
            bound: index,
        }
    }

    unsafe extern "system" fn door_get(
        device: VkDevice,
        pool: u64,
        first: u32,
        count: u32,
        pages: *mut VkUnifiedMemoryPageJAXE,
    ) -> VkResult {
        for index in 0..count {
            unsafe { pages.add(index as usize).write(driver_page(first + index)) };
        }
        answered(Called::Get(device, pool, first, count)).0
    }

    unsafe extern "system" fn door_free(device: VkDevice, pool: u64, bound: *mut u32) -> VkResult {
        let (result, page) = answered(Called::Free(device, pool));
        unsafe { bound.write(page) };
        result
    }

    unsafe extern "system" fn door_fd(
        device: VkDevice,
        info: *const VkMemoryGetFdInfoKHR,
        fd: *mut i32,
    ) -> VkResult {
        let info = unsafe { &*info };
        let seen = [
            u64::from(info.sType),
            info.pNext as u64,
            info.memory,
            u64::from(info.handleType),
        ];
        let (result, number) = answered(Called::Fd(device, seen));
        unsafe { fd.write(number as i32) };
        result
    }

    const DEVICE: VkDevice = 0xdead;
    const DRM: RawFd = 41;

    fn driver_pages() -> UnifiedMemoryPages {
        UnifiedMemoryPages {
            drm_fd: DRM,
            make: door_make,
            get: door_get,
            free: door_free,
        }
    }

    fn driver(answer: (VkResult, u32)) -> Provider {
        ANSWER.set(answer);
        called();
        let driver = Driver::new(
            DEVICE,
            Some(door_tag),
            Some(door_bind),
            Some(driver_pages()),
            Some(door_fd),
        );
        Provider::Driver(driver.expect("every entry point"))
    }

    fn tag(
        (offset, size, address, alias_size): (u64, u64, u64, u64),
        protection: u32,
        unmap: bool,
        out: *mut *mut c_void,
    ) -> VkUmTagRADV {
        VkUmTagRADV {
            offset,
            size,
            pAddress: address as *mut c_void,
            aliasSize: alias_size,
            protection,
            unmap: u32::from(unmap),
            ppData: out,
        }
    }

    fn pool(ram: &mut Shown, grain: u64, bytes: u64) -> u64 {
        let mut pool = 0;
        assert_eq!(ram.make(grain, bytes, &mut pool), VK_SUCCESS);
        pool
    }

    fn described(
        ram: &Shown,
        pool: u64,
        first: u32,
        count: usize,
    ) -> Result<Vec<VkUnifiedMemoryPageJAXE>, VkResult> {
        let mut pages = vec![VkUnifiedMemoryPageJAXE::default(); count];
        match ram.pages(pool, first, &mut pages) {
            VK_SUCCESS => Ok(pages),
            refused => Err(refused),
        }
    }

    fn pages(at: u64, len: u64, pool: u64, offset: u64) -> binds::Bind {
        binds::Bind {
            at,
            len,
            source: binds::Source::Pages {
                name: binds::Name::Pool(pool),
                offset,
                shadow: binds::Shadow::Follows,
            },
        }
    }

    fn nothing(at: u64, len: u64) -> binds::Bind {
        binds::Bind { at, len, source: binds::Source::Nothing }
    }

    #[test]
    fn the_driver_is_sent_the_request_as_um_built_it() {
        let provider = driver((FAILED, 0));
        let mut out: *mut c_void = std::ptr::null_mut();
        let request = tag((0x1000, 0x2000, TITLE, 0x7000), 3, false, &mut out);
        let result = unsafe { provider.request(0xfeed, &request) };
        assert_eq!(result, FAILED);
        assert_eq!(out as u64, TITLE);
        let head = [1_000_128_001, 0, 8, 0xfeed, 0x7261_6476_756d_0001];
        let body = [0x1000, 0x2000, TITLE, 0x7000, 3 << 32];
        assert_eq!(called(), [Called::Tag(DEVICE, head, 48, body)]);
        assert_eq!(provider.title_memory(), TitleMemory::Identity);
        assert!(provider.arena().is_none());
    }

    #[test]
    fn the_driver_is_sent_the_bind_as_um_built_it() {
        let provider = driver((VK_SUCCESS, 0));
        let batch = [
            pages(TITLE, 2 * PAGE, 0x7000_0000_0000, GRAIN),
            nothing(TITLE + GRAIN, PAGE),
            binds::Bind {
                at: TITLE + 2 * GRAIN,
                len: PAGE,
                source: binds::Source::Pages {
                    name: binds::Name::Memory(0xfeed),
                    offset: 0,
                    shadow: binds::Shadow::Zero,
                },
            },
        ];
        let stopped = |_: &mut dyn FnMut(&[(VkSemaphore, u64)])| -> Result<(), VkResult> {
            panic!("the driver orders its own")
        };
        let expected = [
            (TITLE, 2 * PAGE, 0x7000_0000_0000, GRAIN, 0),
            (TITLE + GRAIN, PAGE, 0, 0, 0),
            (TITLE + 2 * GRAIN, PAGE, 0xfeed, 0, 3),
        ].map(|(address, size, pool, offset, flags)| VkUnifiedMemoryBindJAXE {
            address, size, pool, offset, flags, _pad: 0,
        });
        assert_eq!(provider.bind(&batch, &stopped), Ok(()));
        assert_eq!(called(), [Called::Bind(DEVICE, expected.to_vec(), NOW)]);
        ANSWER.set((VK_ERROR_DEVICE_LOST, 1));
        assert_eq!(provider.bind(&batch[..2], &stopped), Err((1, VK_ERROR_DEVICE_LOST)));
        assert_eq!(called(), [Called::Bind(DEVICE, expected[..2].to_vec(), NOW)]);
    }

    #[test]
    fn the_driver_is_asked_for_a_pool_and_its_pages_as_um_asks() {
        let provider = driver((VK_SUCCESS, 0));
        let mut pool = 0;
        assert_eq!(
            provider.make_pages(GRAIN, 3 * GRAIN, true, &mut pool),
            VK_SUCCESS
        );
        assert_eq!(pool, DRIVER_POOL);
        assert_eq!(called(), [Called::Make(DEVICE, GRAIN, 3 * GRAIN, 1)]);
        ANSWER.set((VK_ERROR_OUT_OF_DEVICE_MEMORY, 0));
        assert_eq!(
            provider.make_pages(GRAIN, PAGE, false, &mut pool),
            VK_ERROR_OUT_OF_DEVICE_MEMORY
        );
        assert_eq!(called(), [Called::Make(DEVICE, GRAIN, PAGE, 0)]);
        ANSWER.set((VK_SUCCESS, 0));
        let mut two = [VkUnifiedMemoryPageJAXE::default(); 2];
        assert_eq!(provider.pages(DRIVER_POOL, 1, &mut two), VK_SUCCESS);
        assert_eq!(two, [driver_page(1), driver_page(2)]);
        assert_eq!(called(), [Called::Get(DEVICE, DRIVER_POOL, 1, 2)]);
        let from = PagesFrom {
            fd: DRM,
            card: true,
        };
        assert_eq!(provider.pages_from(DRIVER_POOL), Some(from));
        ANSWER.set((FAILED, 7));
        let mut bound = 0;
        assert_eq!(provider.free_pages(DRIVER_POOL, &mut bound), FAILED);
        assert_eq!(bound, 7);
        assert_eq!(called(), [Called::Free(DEVICE, DRIVER_POOL)]);
    }

    #[test]
    fn the_driver_is_asked_for_a_descriptor_of_its_memory() {
        let provider = driver((VK_SUCCESS, 9));
        let mut fd = -1;
        assert_eq!(provider.memory_fd(0xfeed, &mut fd), VK_SUCCESS);
        assert_eq!(fd, 9);
        let info = [1_000_074_002, 0, 0xfeed, 0x200];
        assert_eq!(called(), [Called::Fd(DEVICE, info)]);
        ANSWER.set((VK_ERROR_OUT_OF_HOST_MEMORY, 0));
        assert_eq!(
            provider.memory_fd(0xfeed, &mut fd),
            VK_ERROR_OUT_OF_HOST_MEMORY
        );
    }

    #[test]
    fn the_titles_space_is_declared_when_the_arena_holds_it() {
        let declare = |span, at, len| {
            answer(
                span,
                &tag((0, len, at, 0), SPACE, false, std::ptr::null_mut()),
            )
        };
        assert_eq!(declare(SPAN, 4 << 20, SPAN - (4 << 20)), VK_SUCCESS);
        assert_eq!(declare(SPAN, 4 << 20, SPAN), FAILED);
        assert_eq!(declare(SPAN, (4 << 20) + 1, PAGE), FAILED);
        assert_eq!(declare(SPAN, 4 << 20, 0), FAILED);
        assert_eq!(declare(SMALL, 4 << 20, SMALL), FAILED);
        assert_eq!(declare(SMALL, 4 << 20, SMALL - (4 << 20)), VK_SUCCESS);
    }

    #[test]
    fn the_tag_carries_nothing_else_to_the_arena() {
        let absent = VK_ERROR_FEATURE_NOT_PRESENT;
        let ask =
            |request, flags, unmap| answer(SPAN, &tag(request, flags, unmap, std::ptr::null_mut()));
        let bvh64 = VK_MEMORY_ALIAS_BVH64_BIT_RADV;
        let raw_info = VK_MEMORY_ALIAS_RAW_INFO_BIT_RADV;
        for flags in [GIVE, TAKE, TAKE | ON_CARD, raw_info, bvh64, PLACE] {
            for with in [flags, flags | 3, flags | SPACE] {
                assert_eq!(ask((0, PAGE, TITLE, 1), with, false), absent, "{with:#x}");
            }
        }
        assert_eq!(ask((GRAIN, 2 * GRAIN, 0, 0), PAGED, false), absent);
        assert_eq!(
            ask((GRAIN, 2 * GRAIN, 0, 0), PAGED | ON_CARD, false),
            absent
        );
        assert_eq!(ask((0, 0, 1, 0), PAGED, true), absent);
        assert_eq!(ask((0, PAGE, TITLE, 1), 3, false), absent);
        assert_eq!(ask((0, PAGE, TITLE, 1), 0, false), absent);
        assert_eq!(ask((0, 0, TITLE, PAGE), 0, true), absent);
        assert_eq!(ask((0, PAGE, TITLE, 0), SPACE, true), absent);
    }

    #[test]
    fn pools_share_one_descriptor_without_sharing_offsets() {
        let mut ram = Shown::default();
        let first = pool(&mut ram, GRAIN, 2 * GRAIN + PAGE);
        let second = pool(&mut ram, PAGE, 2 * PAGE);
        assert!(first != 0 && second != 0 && first != second);
        let page = |offset, size| VkUnifiedMemoryPageJAXE {
            mapOffset: offset,
            size,
            present: 1,
            bound: 0,
        };
        assert_eq!(
            described(&ram, first, 0, 3),
            Ok(vec![
                page(0, GRAIN),
                page(GRAIN, GRAIN),
                page(2 * GRAIN, PAGE)
            ])
        );
        assert_eq!(
            described(&ram, first, 2, 1),
            Ok(vec![page(2 * GRAIN, PAGE)])
        );
        assert_eq!(described(&ram, first, 3, 0), Ok(Vec::new()));
        assert_eq!(described(&ram, first, 2, 2), Err(FAILED));
        assert_eq!(described(&ram, first, 4, 0), Err(FAILED));
        assert_eq!(described(&ram, second + 1, 0, 1), Err(FAILED));
        let size = |pool: u64| {
            let fd = ram.pools[&pool].fd.as_raw_fd();
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::fstat(fd, &mut stat) }, 0);
            (fd, stat.st_size as u64)
        };
        let ((one, bytes), (two, _)) = (size(first), size(second));
        assert_eq!(bytes, 2 * GRAIN + 3 * PAGE);
        assert_eq!(one, two);
        assert_eq!(
            described(&ram, second, 0, 2),
            Ok(vec![
                page(2 * GRAIN + PAGE, PAGE),
                page(2 * GRAIN + 2 * PAGE, PAGE),
            ])
        );
    }

    #[test]
    fn changed_reads_follow_pool_growth_and_fall_back_beyond_the_window() {
        use feed::Title;

        let mut ram = Shown::default();
        let first = pool(&mut ram, PAGE, PAGE);
        let second = pool(&mut ram, PAGE, 2 * PAGE);
        let beyond = pool(&mut ram, PAGE, POOL_WINDOW as u64);
        let mut now = [0; PAGE as usize];
        for (id, offset) in [(first, 0), (second, PAGE), (beyond, POOL_WINDOW as u64 - PAGE)] {
            let bytes: [u8; PAGE as usize] =
                std::array::from_fn(|i| (i as u8).wrapping_add(id as u8));
            let shown = &ram;
            assert_eq!(shown.write_pool(id, offset, &bytes), Ok(true));
            assert_eq!(shown.read_changed(id, offset, &mut now), Ok(true));
            assert_eq!(now, bytes);
        }
        assert_eq!(ram.free(second, &mut 0, true), VK_SUCCESS);
        assert_eq!(ram.read_changed(second, PAGE, &mut now), Ok(false));
        assert_eq!(ram.window.as_ref().unwrap().backed[0].get(), 1);
    }

    #[test]
    fn a_freed_pool_the_card_still_reads_keeps_its_pages_and_any_other_gives_them_back() {
        use feed::Title;

        let mut ram = Shown::default();
        let held = pool(&mut ram, PAGE, PAGE);
        let other = pool(&mut ram, PAGE, PAGE);
        let bytes = [0x5a_u8; PAGE as usize];
        for id in [held, other] {
            assert_eq!(ram.write_pool(id, 0, &bytes), Ok(true));
        }
        let file = |id: u64| (ram.pools[&id].fd.clone(), ram.pools[&id].start);
        let ((held_fd, held_at), (other_fd, other_at)) = (file(held), file(other));
        let read = |fd: &OwnedFd, at: u64| {
            let mut now = [0_u8; PAGE as usize];
            // SAFETY: `now` is PAGE bytes, all of which pread may write.
            let got = unsafe { libc::pread(fd.as_raw_fd(), now.as_mut_ptr().cast(), now.len(), at as libc::off_t) };
            assert_eq!(got, PAGE as isize);
            now
        };

        assert_eq!(ram.free(held, &mut 0, false), VK_SUCCESS);
        assert_eq!(ram.free(other, &mut 0, true), VK_SUCCESS);

        assert_eq!(read(&held_fd, held_at), bytes, "the card's import still reads these pages");
        assert_eq!(read(&other_fd, other_at), [0; PAGE as usize]);
    }

    #[test]
    fn arena_pool_count_can_exceed_the_process_descriptor_limit() {
        use feed::Title;

        // Also run this test with RLIMIT_NOFILE=1024, the failing NVIDIA run's soft limit.
        let mut ram = Shown::default();
        let first = pool(&mut ram, PAGE, PAGE);
        let fd = ram.pools[&first].fd.as_raw_fd();
        for _ in 0..1200 {
            let id = pool(&mut ram, PAGE, PAGE);
            assert_eq!(ram.pools[&id].fd.as_raw_fd(), fd);
        }

        let last = ram.made;
        assert_eq!(ram.write_pool(first, 0, &[1]), Ok(true));
        assert_eq!(ram.write_pool(last, 0, &[2]), Ok(true));
        let mut byte = [0];
        assert_eq!(ram.read(first, 0, &mut byte), Ok(true));
        assert_eq!(byte, [1]);
        assert_eq!(ram.write_pool(first, PAGE - 1, &[3, 4]), Err(FAILED));

        let mut bound = 0;
        assert_eq!(ram.free(first, &mut bound, true), VK_SUCCESS);
        assert_eq!(ram.read(first, 0, &mut byte), Ok(false));
        // Its old file range is a hole, while the neighbouring pools remain usable.
        assert_eq!(
            unsafe { libc::pread(fd, byte.as_mut_ptr().cast(), byte.len(), 0) },
            1
        );
        assert_eq!(byte, [0]);
        assert_eq!(ram.read(last, 0, &mut byte), Ok(true));
        assert_eq!(byte, [2]);
    }

    #[test]
    fn the_feed_finds_the_cpus_views_in_the_table_and_reads_the_pool_by_its_descriptor() {
        use feed::Title;
        use jaxe_linux::mem::{self, Access, Owner, Place};
        const K64: u64 = 0x1_0000;
        let mut ram = Shown::default();
        pool(&mut ram, PAGE, PAGE);
        let pool = pool(&mut ram, GRAIN, 2 * GRAIN);
        let pages = described(&ram, pool, 0, 2).expect("both pages");
        let from = PagesFrom {
            fd: ram.pools[&pool].fd.as_raw_fd(),
            card: false,
        };
        let store = mem::store(crate::um::pool_pages(from, 2 * GRAIN, &pages))
            .expect("the table takes the pool");
        let at = mem::reserve(
            Place::Anywhere,
            2 * K64 as usize,
            K64 as usize,
            Owner::Title,
        )
        .expect("an address");
        let offset = GRAIN + K64;
        mem::map(at, K64 as usize, store, offset, Access::ReadWrite).expect("mapped");
        let ours = |ram: &Shown| -> Vec<View> {
            let views = ram.cpu();
            views.into_iter().filter(|view| view.pool == pool).collect()
        };
        assert!(ours(&ram).is_empty(), "a store the feed was not told of");
        let before = ram.cpu_generation().unwrap();
        ram.stored(pool, store);
        let mapped = ram.cpu_generation().unwrap();
        assert_ne!(before.0, mapped.0);
        let at = at as u64;
        let view = View {
            at,
            end: at + K64,
            pool,
            delta: offset.wrapping_sub(at),
        };
        assert_eq!(ours(&ram), [view]);
        // SAFETY: the address just mapped.
        unsafe { ((at + 8) as *mut u64).write_volatile(0x7061_6765) };
        let mut bytes = [0u8; 8];
        assert_eq!(ram.read(pool, offset + 8, &mut bytes), Ok(true));
        assert_eq!(u64::from_le_bytes(bytes), 0x7061_6765);
        assert!(
            ram.read(pool, 2 * GRAIN - 4, &mut bytes).is_err(),
            "past the pool's end"
        );
        assert_eq!(ram.read(pool + 1, 0, &mut bytes), Ok(false));
        mem::unmap(at as usize, K64 as usize).expect("unmapped");
        assert_ne!(mapped.1, ram.cpu_generation().unwrap().1);
        assert!(ours(&ram).is_empty(), "an unmapped view");
        mem::close(store).expect("closed");
        mem::release(at as usize).expect("released");
        let mut bound = 0;
        assert_eq!(ram.free(pool, &mut bound, true), VK_SUCCESS);
        assert_eq!(ram.read(pool, 0, &mut bytes), Ok(false));
        assert!(ram.stores.is_empty());
    }

    struct Door {
        arena: Arena<Stub>,
        card: Stub,
        ram: Mutex<Shown>,
        stops: Cell<u32>,
        pool: u64,
    }

    const AT: u64 = 64 << 20;

    impl Door {
        fn new() -> Self {
            let (arena, card) = arena();
            let mut ram = Shown::default();
            let pool = pool(&mut ram, CARD_PAGE, 16 * CARD_PAGE);
            Self {
                arena,
                card,
                ram: Mutex::new(ram),
                stops: Cell::new(0),
                pool,
            }
        }

        fn bind(&self, entries: &[binds::Bind]) -> Result<(), (usize, VkResult)> {
            bind(&self.arena, &self.ram, entries, &lanes(&self.stops))
        }

        fn page(&self, page: u64, at: u64) -> binds::Bind {
            pages(at, CARD_PAGE, self.pool, page * CARD_PAGE)
        }

        fn show(&self, at: u64) -> Result<(), (usize, VkResult)> {
            self.bind(&[self.page(0, at)])
        }

        fn hide(&self, at: u64) -> Result<(), (usize, VkResult)> {
            self.bind(&[nothing(at, CARD_PAGE)])
        }

        fn binds(&self) -> Vec<(Vec<Bind>, Vec<(VkSemaphore, u64)>, u64)> {
            self.card.sent().binds.clone()
        }

        fn told(&self) -> Vec<(u64, u64, u64)> {
            let ram = self.ram.lock().unwrap();
            let shown = ram.card.0.iter();
            shown
                .map(|(&from, &(to, source))| (from, to, source.delta.wrapping_add(from)))
                .collect()
        }

        fn bound(&self) -> Vec<u32> {
            let ram = self.ram.lock().unwrap();
            let pages = described(&ram, self.pool, 0, 16).expect("the pool's pages");
            pages.iter().map(|page| page.bound).collect()
        }

        fn free(&self) -> (VkResult, u32) {
            let mut bound = u32::MAX;
            let freed = self.ram.lock().unwrap().free(self.pool, &mut bound, true);
            (freed, bound)
        }
    }

    #[test]
    fn the_feed_resolves_both_pager_windows_until_their_views_are_removed() {
        use feed::Title;
        let door = Door::new();
        let twin = AT + 8 * CARD_PAGE;
        assert_eq!(door.bind(&[door.page(0, AT), door.page(0, twin)]), Ok(()));
        let card_at = |at| door.ram.lock().unwrap().card(at, at + CARD_PAGE);
        for at in [AT, twin] {
            assert_eq!(
                card_at(at),
                [View {
                    at,
                    end: at + CARD_PAGE,
                    pool: door.pool,
                    delta: 0u64.wrapping_sub(at),
                }]
            );
        }

        assert_eq!(door.hide(twin), Ok(()));
        assert!(card_at(twin).is_empty());
        assert_eq!(door.hide(AT), Ok(()));
        assert!(card_at(AT).is_empty());
        assert_eq!(door.free(), (VK_SUCCESS, u32::MAX));

        let next = pool(&mut door.ram.lock().unwrap(), CARD_PAGE, CARD_PAGE);
        assert_eq!(door.bind(&[pages(AT, CARD_PAGE, next, 0)]), Ok(()));
        assert_eq!(card_at(AT)[0].pool, next);
    }

    #[test]
    fn a_pool_the_card_is_shown_is_not_freed_and_names_the_first_page_shown() {
        let door = Door::new();
        let far = AT + 8 * CARD_PAGE;
        assert_eq!(door.bind(&[door.page(3, AT), door.page(1, far)]), Ok(()));
        let two = pages(far + CARD_PAGE, 2 * CARD_PAGE, door.pool, 3 * CARD_PAGE);
        assert_eq!(door.bind(&[two]), Ok(()));
        let mut bound = vec![0; 16];
        (bound[1], bound[3], bound[4]) = (1, 2, 1);
        assert_eq!(door.bound(), bound);
        assert_eq!(door.free(), (FAILED, 1));
        assert_eq!(door.bound(), bound);
        assert_eq!(door.hide(far), Ok(()));
        assert_eq!(door.free(), (FAILED, 3));
        assert_eq!(door.hide(AT), Ok(()));
        assert_eq!(
            door.bind(&[nothing(far + CARD_PAGE, 2 * CARD_PAGE)]),
            Ok(())
        );
        assert_eq!(door.free(), (VK_SUCCESS, u32::MAX));
        assert_eq!(door.free(), (FAILED, u32::MAX));
        assert_eq!(door.show(AT), Err((0, FAILED)));
        let next = pool(&mut door.ram.lock().unwrap(), CARD_PAGE, CARD_PAGE);
        assert!(next != 0 && next != door.pool);
    }

    #[test]
    fn the_entries_of_one_bind_are_one_bind_on_the_card() {
        let door = Door::new();
        let far = AT + 8 * CARD_PAGE;
        let batch = [door.page(0, AT), door.page(1, far)];
        assert_eq!(door.bind(&batch), Ok(()));
        assert_eq!(door.bind(&batch), Ok(()));
        let binds = door.binds();
        assert_eq!(binds.len(), 1, "what is shown already sends nothing");
        assert_eq!(
            binds[0].0.iter().map(|bind| bind.at).collect::<Vec<_>>(),
            [AT, far]
        );
        assert_eq!(
            door.told(),
            [(AT, AT + CARD_PAGE, 0), (far, far + CARD_PAGE, CARD_PAGE)]
        );
    }

    #[test]
    fn an_entry_the_arena_cannot_show_fails_the_bind_with_nothing_changed() {
        let door = Door::new();
        let last = SMALL - CARD_PAGE;
        let memory = binds::Bind {
            at: AT + CARD_PAGE,
            len: CARD_PAGE,
            source: binds::Source::Pages {
                name: binds::Name::Memory(0xfeed),
                offset: 0,
                shadow: binds::Shadow::Follows,
            },
        };
        let refused = [
            (pages(last, 2 * CARD_PAGE, door.pool, 0), FAILED),
            (nothing(SMALL, CARD_PAGE), FAILED),
            (nothing(AT + CARD_PAGE, 0), FAILED),
            (pages(AT + 1, PAGE, door.pool, 0), FAILED),
            (memory, VK_ERROR_FEATURE_NOT_PRESENT),
            (pages(AT + CARD_PAGE, CARD_PAGE, door.pool + 1, 0), FAILED),
            (
                pages(AT + CARD_PAGE, CARD_PAGE, door.pool, 16 * CARD_PAGE),
                FAILED,
            ),
            (pages(AT + CARD_PAGE, PAGE, door.pool, 1), FAILED),
        ];
        for (entry, result) in refused {
            let batch = [door.page(0, AT), entry, nothing(AT, CARD_PAGE)];
            assert_eq!(door.bind(&batch), Err((1, result)), "{entry:?}");
        }
        assert!(door.binds().is_empty() && door.told().is_empty());
        assert_eq!(door.arena.counts(), (0, 0, 0));
        assert_eq!(door.show(last), Ok(()));
        assert_eq!(door.binds().len(), 1);
    }

    #[test]
    fn binds_over_the_pool_shown_from_ram_leave_the_card_and_refuse_anything_else_there() {
        let door = Door::new();
        let end = AT + 4 * CARD_PAGE;
        let second = AT + 8 * CARD_PAGE;
        let other = pool(&mut door.ram.lock().unwrap(), CARD_PAGE, 2 * CARD_PAGE);
        door.ram.lock().unwrap().hosts = vec![
            View { at: AT, end, pool: door.pool, delta: AT.wrapping_neg() },
            View { at: second, end: second + 2 * CARD_PAGE, pool: other, delta: second.wrapping_neg() },
        ];
        let own = [
            door.page(0, AT),
            door.page(3, end - CARD_PAGE),
            nothing(AT, 4 * CARD_PAGE),
            pages(second + CARD_PAGE, CARD_PAGE, other, CARD_PAGE),
        ];
        assert_eq!(door.bind(&own), Ok(()));
        assert!(door.binds().is_empty() && door.told().is_empty());
        assert_eq!(door.arena.counts(), (0, 0, 0));
        let refused = [
            door.page(0, AT + CARD_PAGE),
            pages(AT - CARD_PAGE, 2 * CARD_PAGE, door.pool, 0),
            door.page(1, second),
            pages(second, 2 * CARD_PAGE, other, CARD_PAGE),
        ];
        for entry in refused {
            assert_eq!(door.bind(&[door.page(5, end), entry]), Err((1, FAILED)), "{entry:?}");
        }
        assert!(door.binds().is_empty() && door.told().is_empty());
        assert_eq!(door.bind(&[door.page(0, AT), door.page(5, end)]), Ok(()));
        assert_eq!(door.told(), [(end, end + CARD_PAGE, 5 * CARD_PAGE)]);
    }

    #[test]
    fn an_entry_across_the_edge_of_a_pool_shown_from_ram_binds_only_its_part_off_it() {
        let door = Door::new();
        let end = AT + 4 * CARD_PAGE;
        door.ram.lock().unwrap().hosts = vec![View { at: AT, end, pool: door.pool, delta: AT.wrapping_neg() }];
        assert_eq!(door.bind(&[nothing(AT - CARD_PAGE, 2 * CARD_PAGE)]), Ok(()));
        assert!(door.told().is_empty());
        assert_eq!(door.bind(&[pages(end - CARD_PAGE, 2 * CARD_PAGE, door.pool, 3 * CARD_PAGE)]), Ok(()));
        assert_eq!(door.told(), [(end, end + CARD_PAGE, 4 * CARD_PAGE)]);
        let offset = |entry: &binds::Bind| match entry.source {
            binds::Source::Pages { offset, .. } => offset,
            binds::Source::Nothing => u64::MAX,
        };
        assert_eq!(
            cut_at_hosts(&door.ram.lock().unwrap().hosts, &[pages(AT - CARD_PAGE, 6 * CARD_PAGE, door.pool, 0)])
                .iter()
                .map(|(index, entry)| (*index, entry.at, entry.len, offset(entry)))
                .collect::<Vec<_>>(),
            [
                (0, AT - CARD_PAGE, CARD_PAGE, 0),
                (0, AT, 4 * CARD_PAGE, CARD_PAGE),
                (0, end, CARD_PAGE, 5 * CARD_PAGE),
            ]
        );
    }

    #[test]
    fn nothing_shown_sends_nothing_and_pages_shown_again_within_the_window_are_one_replace() {
        let door = Door::new();
        assert_eq!(door.show(AT), Ok(()));
        let first = door.binds()[0].0[0].piece;
        assert_eq!(door.hide(AT), Ok(()));
        assert_eq!(door.binds().len(), 1, "an unmap sends nothing by itself");
        assert!(door.told().is_empty());
        door.card.at(IDLE / 2);
        assert_eq!(door.show(AT), Ok(()));
        let binds = door.binds();
        assert_eq!(binds.len(), 2);
        let (entries, _, value) = &binds[1];
        assert_eq!((entries.len(), entries[0].at), (1, AT));
        assert!(
            entries[0].piece.is_some() && entries[0].piece != first,
            "a piece of its own"
        );
        assert_eq!((*value, door.stops.get()), (2, 1));
    }

    #[test]
    fn what_shows_nothing_past_the_window_leaves_with_the_next_bind_behind_the_lanes() {
        let door = Door::new();
        let other = AT + 8 * CARD_PAGE;
        assert_eq!(door.show(AT), Ok(()));
        assert_eq!(door.hide(AT), Ok(()));
        door.card.at(IDLE / 2);
        assert_eq!(door.show(other), Ok(()));
        assert_eq!(
            door.binds()[1]
                .0
                .iter()
                .map(|bind| bind.at)
                .collect::<Vec<_>>(),
            [other]
        );
        assert_eq!(door.stops.get(), 0);
        door.card.at(IDLE + Duration::from_secs(1));
        assert_eq!(door.show(other + CARD_PAGE), Ok(()));
        let (entries, waits, value) = door.binds()[2].clone();
        assert!(
            entries.contains(&Bind {
                at: AT,
                size: CARD_PAGE,
                piece: None
            }),
            "{entries:?}"
        );
        assert!(
            entries
                .iter()
                .any(|bind| bind.at == other + CARD_PAGE && bind.piece.is_some())
        );
        assert_eq!(waits, [&[(CLOCK, 2)][..], &LANES[..]].concat());
        assert_eq!((value, door.stops.get()), (3, 1));
    }

    #[test]
    fn other_pages_shown_over_an_address_get_a_new_piece_after_copying_the_old_and_invalidate_the_view()
     {
        let door = Door::new();
        door.bind(&[door.page(0, AT)]).unwrap();
        let old = door.binds()[0].0[0].piece;
        door.arena.changes();
        door.bind(&[door.page(1, AT)]).unwrap();
        assert_eq!(door.binds().len(), 2);
        let new = door.binds()[1].0[0].piece;
        assert!(new.is_some() && new != old);
        assert_eq!(door.stops.get(), 1);
        assert_eq!(door.card.sent().copies.len(), 1);
        assert_eq!(
            door.arena.changes(),
            [
                feed::Change::Fresh(AT, CARD_PAGE),
                feed::Change::Given(AT, CARD_PAGE)
            ]
        );
        assert_eq!(door.told(), [(AT, AT + CARD_PAGE, CARD_PAGE)]);
    }

    #[test]
    fn a_bind_the_card_refuses_is_rolled_back_and_leaves_its_pool_free() {
        let door = Door::new();
        door.card.sent().refuse = Some(VK_ERROR_OUT_OF_DEVICE_MEMORY);
        let batch = [nothing(AT + 8 * CARD_PAGE, CARD_PAGE), door.page(0, AT)];
        assert_eq!(door.bind(&batch), Err((1, VK_ERROR_OUT_OF_DEVICE_MEMORY)));
        assert!(door.binds().is_empty() && door.told().is_empty());
        assert_eq!(door.bound(), vec![0; 16]);
        assert_eq!(door.free().0, VK_SUCCESS);
    }

    #[test]
    fn a_refused_replace_flush_restores_the_prior_mapping_and_emits_no_change() {
        let door = Door::new();
        door.bind(&[door.page(0, AT)]).unwrap();
        let _ = door.arena.changes();
        door.card.sent().refuse = Some(VK_ERROR_OUT_OF_DEVICE_MEMORY);
        assert_eq!(
            door.bind(&[door.page(1, AT)]),
            Err((0, VK_ERROR_OUT_OF_DEVICE_MEMORY))
        );
        assert_eq!(door.told(), [(AT, AT + CARD_PAGE, 0)]);
        assert!(door.arena.changes().is_empty());
    }

    #[test]
    fn both_copy_and_bind_release_the_titles_lock() {
        let door = Door::new();
        door.show(AT).unwrap();
        let on_stop = |send: &mut dyn FnMut(&[(VkSemaphore, u64)])| {
            assert!(door.ram.try_lock().is_ok());
            send(&LANES);
            assert!(door.ram.try_lock().is_ok());
            Ok(())
        };
        bind(&door.arena, &door.ram, &[door.page(1, AT)], &on_stop).unwrap();
        assert_eq!(door.told(), [(AT, AT + CARD_PAGE, CARD_PAGE)]);
    }

    #[test]
    fn a_page_keeps_its_piece_while_another_view_is_over_it() {
        let door = Door::new();
        let sub = |off| pages(AT + off, PAGE, door.pool, off);
        door.bind(&[sub(0), sub(2 * PAGE)]).unwrap();
        door.bind(&[nothing(AT, PAGE)]).unwrap();
        door.card.at(IDLE * 10);
        door.show(AT + 4 * CARD_PAGE).unwrap();
        assert!(door.card.piece(AT).is_some());
        door.bind(&[nothing(AT + 2 * PAGE, PAGE)]).unwrap();
        door.card.at(IDLE * 11);
        door.show(AT + 4 * CARD_PAGE).unwrap();
        assert!(door.card.piece(AT).is_none());
    }

    #[test]
    fn mapped_ranges_join_and_split() {
        let door = Door::new();
        let entry = |at, len| pages(AT + at, len, door.pool, at);
        door.bind(&[
            entry(0, 5 * CARD_PAGE),
            nothing(AT + CARD_PAGE, CARD_PAGE),
            entry(10 * CARD_PAGE - PAGE, 2 * PAGE),
        ])
        .unwrap();
        let sent = door.binds();
        let layout: Vec<_> = sent[0].0.iter().map(|b| (b.at - AT, b.size)).collect();
        assert_eq!(
            layout,
            [
                (0, CARD_PAGE),
                (2 * CARD_PAGE, 3 * CARD_PAGE),
                (9 * CARD_PAGE, 2 * CARD_PAGE)
            ]
        );
    }

    #[test]
    fn pool_reads_retry_interrupts_and_short_reads_and_refuse_eof_or_io_errors() {
        let mut out = [0; 5];
        let mut step = 0;
        assert_eq!(
            read_full(&mut out, 17, |out, offset| {
                step += 1;
                if step == 1 {
                    return Err(std::io::Error::from_raw_os_error(libc::EINTR));
                }
                assert_eq!(offset, 17 + 2 * (step - 2) as u64);
                let len = out.len().min(2);
                out[..len].fill(7);
                Ok(len)
            }),
            Ok(())
        );
        assert_eq!(out, [7; 5]);
        assert_eq!(
            read_full(&mut out, 0, |_, _| Ok(0)),
            Err(VK_ERROR_MEMORY_MAP_FAILED)
        );
        assert_eq!(
            read_full(&mut out, 0, |_, _| Err(std::io::Error::from_raw_os_error(
                libc::EIO
            ))),
            Err(VK_ERROR_MEMORY_MAP_FAILED)
        );
    }

    impl feed::Copies for Stub {
        fn budget(&self) -> usize {
            self.sent().budget
        }

        fn send(
            &mut self,
            staged: &[u8],
            regions: &[feed::Region],
            zeros: &[(u64, u64)],
            _: &[(VkSemaphore, u64)],
            _: u64,
        ) -> Result<feed::SendResult, VkResult> {
            if let Some(room) = &mut self.sent().room {
                if *room == 0 {
                    return Ok(feed::SendResult::Wait(0xfeed, 1));
                }
                *room -= 1;
            }
            for &(at, len) in zeros {
                self.write(at, &vec![0; len as usize]);
            }
            for r in regions {
                self.write(r.at, &staged[r.from as usize..(r.from + r.len) as usize]);
            }
            let mut card = self.sent();
            card.uploads.extend(regions.iter().map(|r| (r.at, r.len)));
            card.uploads.extend_from_slice(zeros);
            Ok(feed::SendResult::Ok)
        }
    }

    type Memory<W = Unwatched> = ArenaMemory<Stub, Stub, W>;

    fn device<W: feed::Watch>(budget: usize, watch: W) -> (Memory<W>, Stub) {
        let (arena, card) = arena();
        card.sent().budget = budget;
        (ArenaMemory::new(arena, Feed::new(card.clone(), watch, 0xfeed)), card)
    }

    struct Unwatched;
    impl feed::Watch for Unwatched {
        fn written(&mut self, _: &mut feed::WatchRun) -> feed::Written {
            feed::Written::All
        }
    }

    #[test]
    fn feed_reads_leave_holes_sparse_even_when_the_watch_lists_them() {
        use feed::Title;
        use std::os::unix::fs::MetadataExt;

        let (memory, _) = sent_memory();
        let id = pool(&mut memory.ram(), PAGE, 2 * PAGE);
        let file = std::fs::File::from(memory.ram().pools[&id].fd.try_clone().unwrap());
        give(&memory, &[pages(AT, PAGE, id, 0)]);
        fed(&memory);
        memory.announce(AT, AT + PAGE);
        fed(&memory);
        memory.feed.claim(AT, AT + PAGE);
        fed(&memory);
        let ram = memory.ram();
        assert_eq!(file.metadata().unwrap().blocks(), 0);

        // The first scan can list every page committed before the watch began.
        let mut now = [0; PAGE as usize];
        let shown = &*ram;
        assert_eq!(shown.read_changed(id, 0, &mut now), Ok(true));
        assert_eq!(file.metadata().unwrap().blocks(), 0);
        for value in [7, 9] {
            assert_eq!(shown.write_pool(id, 0, &[value]), Ok(true));
            assert_eq!(shown.read_changed(id, 0, &mut now), Ok(true));
            assert_eq!(now[0], value);
        }

        // A mapped read starting in the cached page would fault in the next hole.
        let blocks = file.metadata().unwrap().blocks();
        assert_eq!(shown.read_changed(id, 8, &mut now), Ok(true));
        assert!(now.iter().all(|&b| b == 0));
        assert_eq!(file.metadata().unwrap().blocks(), blocks);
    }

    fn fill_pool<C: Card, U: feed::Copies, W: feed::Watch>(
        memory: &ArenaMemory<C, U, W>,
        pool: u64,
        byte: u8,
        len: u64,
    ) {
        let bytes = vec![byte; len as usize];
        assert_eq!(
            feed::Title::write_pool(&*memory.ram(), pool, 0, &bytes),
            Ok(true)
        );
    }

    fn uploading(bytes: [u8; 2]) -> (Memory, Stub, [u64; 2]) {
        let (memory, card) = device(CARD_PAGE as usize, Unwatched);
        let pools = bytes.map(|byte| {
            let id = pool(&mut memory.ram(), PAGE, CARD_PAGE);
            fill_pool(&memory, id, byte, CARD_PAGE);
            id
        });
        (memory, card, pools)
    }

    #[test]
    fn replacing_or_remapping_one_view_keeps_the_shared_piece_and_neighbours_gpu_writes() {
        for mode in 0..3 {
            let (memory, card, [one, two]) = uploading([17, 19]);
            let stops = Cell::new(0);
            let bind = |entries: &[binds::Bind]| {
                super::bind(&memory.arena, &memory.ram, entries, &lanes(&stops)).unwrap()
            };
            bind(&[pages(AT, CARD_PAGE, one, 0)]);
            memory.card_waits(&|| Ok(Vec::new())).unwrap();
            card.write(AT + PAGE, &[219; PAGE as usize]);
            card.write(AT, &[220; PAGE as usize]);
            if mode != 0 {
                bind(&[nothing(AT, PAGE)]);
            }
            let new_pool = if mode == 2 { one } else { two };
            bind(&[pages(AT, PAGE, new_pool, 0)]);
            memory.card_waits(&|| Ok(Vec::new())).unwrap();
            assert_eq!(
                card.read(AT, PAGE),
                vec![if mode == 2 { 17 } else { 19 }; PAGE as usize].as_slice()
            );
            assert_eq!(
                card.read(AT + PAGE, PAGE),
                vec![219; PAGE as usize].as_slice()
            );
            let sent = card.sent();
            let card_saw = (sent.copies.len(), sent.binds.len(), stops.get());
            let replaced = if mode == 0 { (1, 2, 1) } else { (0, 1, 0) };
            assert_eq!(card_saw, replaced, "mode {mode}");
        }
    }

    struct Releasing(Stub, Arc<std::sync::atomic::AtomicU32>);

    impl Card for Releasing {
        fn memory(&mut self, bytes: u64) -> Result<VkDeviceMemory, VkResult> {
            self.0.memory(bytes)
        }

        fn copy(&mut self, copies: &[super::super::arena::Copy], waits: &[(VkSemaphore, u64)], signal: u64) -> Result<(), VkResult> {
            self.0.copy(copies, waits, signal)
        }

        fn bind(&mut self, binds: &[Bind], waits: &[(VkSemaphore, u64)], signal: u64) -> Result<(), VkResult> {
            self.0.bind(binds, waits, signal)
        }

        fn reached(&self) -> Result<u64, VkResult> {
            self.0.reached()
        }

        fn now(&self) -> std::time::Instant {
            self.0.now()
        }

        fn retire_done(&mut self) {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[test]
    fn each_flush_releases_the_freed_heaps_the_card_is_done_with() {
        use super::super::arena::tests::arena_on;

        let (_, card) = arena();
        card.sent().budget = CARD_PAGE as usize;
        let released = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let memory = ArenaMemory::new(arena_on(Releasing(card.clone(), released.clone())), Feed::new(card, Unwatched, 0xfeed));
        for flushes in 1..=2 {
            memory.card_waits(&|| Ok(Vec::new())).unwrap();
            assert_eq!(released.load(std::sync::atomic::Ordering::Relaxed), flushes);
        }
    }

    #[test]
    fn feed_flush_during_refused_replace_stages_only_old_pool_bytes() {
        let (memory, card, [old_pool, new_pool]) = uploading([0x11, 0x22]);
        let old = [pages(AT, CARD_PAGE, old_pool, 0)];
        super::bind(&memory.arena, &memory.ram, &old, &all_lanes).unwrap();
        memory.card_waits(&|| Ok(Vec::new())).unwrap();
        assert_eq!(
            card.read(AT, PAGE),
            vec![0x11; PAGE as usize].as_slice()
        );

        fill_pool(&memory, old_pool, 0x33, CARD_PAGE);
        memory.announce(AT, AT + PAGE);

        card.sent().refuse = Some(VK_ERROR_OUT_OF_DEVICE_MEMORY);
        let flushed_in_stop = Cell::new(false);
        let result = super::bind(
            &memory.arena,
            &memory.ram,
            &[pages(AT, CARD_PAGE, new_pool, 0)],
            &|send| {
                memory.card_waits(&|| Ok(Vec::new())).unwrap();
                flushed_in_stop.set(true);
                send(&[]);
                Ok(())
            },
        );
        assert_eq!(result, Err((0, VK_ERROR_OUT_OF_DEVICE_MEMORY)));
        assert!(flushed_in_stop.get());
        assert_eq!(
            card.read(AT, PAGE),
            vec![0x33; PAGE as usize].as_slice(),
            "feed staged bytes from the replacement pool before the bind was accepted"
        );
    }

    type CardMemory = ArenaMemory<super::super::arena::VkCard, feed::VkCopies, Unwatched>;

    fn on_the_card_memory() -> (&'static crate::vk::VkContext, CardMemory, u64) {
        let (ctx, arena, page) = super::super::arena::tests::on_the_card(SMALL, IDLE);
        assert!(page >= 2 * PAGE, "no shared arena page: {page} bytes");
        let (copies, clock) = feed::VkCopies::new(feed::On {
            device: ctx.device,
            dev: &ctx.dev,
            queue: ctx.transfer_queue().clone(),
            memory: &ctx.memory_properties,
            arena: super::super::arena::Pieces::whole(arena.buffer()),
            origin: arena.origin(),
        })
        .unwrap();
        let memory = ArenaMemory::new(arena, Feed::new(copies, Unwatched, clock));
        (ctx, memory, page)
    }

    #[test]
    fn on_the_card_replacing_one_view_feeds_it_and_keeps_a_neighbours_gpu_writes() {
        use super::super::arena::tests::{
            DESTINATION, copy, finish, for_the_cpu, host_buffer, no_lanes, read, send,
        };
        let (ctx, memory, page) = on_the_card_memory();
        let one = pool(&mut memory.ram(), PAGE, page);
        let two = pool(&mut memory.ram(), PAGE, page);
        fill_pool(&memory, one, 17, page);
        fill_pool(&memory, two, 19, page);
        bind(
            &memory.arena,
            &memory.ram,
            &[pages(AT, page, one, 0)],
            &no_lanes,
        )
        .unwrap();
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        let bytes = vec![219u8; PAGE as usize];
        let wrote = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| unsafe {
            (ctx.dev.cmd_update_buffer)(
                cmd,
                memory.arena.buffer(),
                AT + PAGE,
                PAGE,
                bytes.as_ptr().cast(),
            );
        });
        finish(wrote);
        bind(
            &memory.arena,
            &memory.ram,
            &[pages(AT, PAGE, two, 0)],
            &no_lanes,
        )
        .unwrap();
        assert_eq!(memory.arena.wait(), Some((memory.arena.clock(), 3)));
        assert_eq!(memory.arena.counts().2, 1);
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        let back = host_buffer(ctx, 2 * PAGE, DESTINATION);
        let readback = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| {
            copy(
                ctx,
                cmd,
                (memory.arena.buffer(), AT),
                (back.buffer, 0),
                2 * PAGE,
            );
            for_the_cpu(ctx, cmd);
        });
        finish(readback);
        assert_eq!(
            &read(&back, 2 * PAGE)[..PAGE as usize],
            vec![19; PAGE as usize].as_slice()
        );
        assert_eq!(&read(&back, 2 * PAGE)[PAGE as usize..], bytes.as_slice());
        unsafe {
            memory.feed.destroy();
            memory.arena.destroy();
        }
    }

    #[test]
    fn sub_page_and_unaligned_views_keep_private_pieces_while_whole_aligned_views_share() {
        let door = Door::new();
        let second = AT + 4 * CARD_PAGE;
        let third = AT + 8 * CARD_PAGE;
        let fourth = AT + 12 * CARD_PAGE;

        door.bind(&[door.page(0, AT), door.page(0, second)])
            .unwrap();
        assert_eq!(door.arena.pieces(), 1);
        assert_eq!(door.card.piece(AT), door.card.piece(second));

        door.bind(&[
            pages(third, PAGE, door.pool, 0),
            pages(fourth, CARD_PAGE, door.pool, PAGE),
        ])
        .unwrap();
        assert_eq!(door.arena.pieces(), 3);
        assert_ne!(door.card.piece(third), door.card.piece(AT));
        assert_ne!(door.card.piece(fourth), door.card.piece(AT));
        assert_ne!(door.card.piece(third), door.card.piece(fourth));
    }

    fn sent_memory() -> (Memory, Stub) {
        device(2 * CARD_PAGE as usize, Unwatched)
    }

    fn give(memory: &Memory, entries: &[binds::Bind]) {
        super::bind(&memory.arena, &memory.ram, entries, &all_lanes).unwrap();
    }

    fn fed(memory: &Memory) {
        memory.card_waits(&|| Ok(Vec::new())).unwrap();
    }

    #[test]
    fn standing_waits_name_the_last_bind_and_copy_without_sending_or_taking_changes() {
        let (memory, sent) = sent_memory();
        let one = pool(&mut memory.ram(), PAGE, CARD_PAGE);
        let two = pool(&mut memory.ram(), PAGE, CARD_PAGE);
        let other = AT + 4 * CARD_PAGE;
        assert!(memory.standing_waits().is_empty());

        give(&memory, &[pages(AT, CARD_PAGE, one, 0)]);
        let bound = memory.arena.wait().expect("the bind has a point");
        assert_eq!(memory.standing_waits(), [bound]);
        assert!(sent.sent().uploads.is_empty(), "standing waits sent a copy");

        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        assert_eq!(sent.sent().uploads, [(AT, CARD_PAGE)]);
        assert_eq!(memory.standing_waits(), waits);

        give(&memory, &[pages(other, CARD_PAGE, two, 0)]);
        let rebound = memory.arena.wait().expect("the bind has a point");
        assert_ne!(rebound, bound);
        assert_eq!(memory.standing_waits(), [rebound, waits[1]]);
        fed(&memory);
        assert_eq!(sent.sent().uploads, [(AT, CARD_PAGE), (other, CARD_PAGE)]);
    }

    #[test]
    fn aliases_sharing_a_piece_are_sent_once_and_views_on_their_own_pieces_each() {
        let (memory, sent) = sent_memory();
        let shared = pool(&mut memory.ram(), PAGE, CARD_PAGE);
        let (other, third, fourth) = (AT + 4 * CARD_PAGE, AT + 8 * CARD_PAGE, AT + 12 * CARD_PAGE);
        give(
            &memory,
            &[
                pages(AT, CARD_PAGE, shared, 0),
                pages(other, CARD_PAGE, shared, 0),
            ],
        );
        fed(&memory);
        assert_eq!(sent.sent().uploads, [(AT, CARD_PAGE)]);

        sent.sent().uploads.clear();
        give(
            &memory,
            &[
                pages(third, PAGE, shared, 0),
                pages(fourth, PAGE, shared, 0),
            ],
        );
        fed(&memory);
        assert_eq!(sent.sent().uploads, [(third, PAGE), (fourth, PAGE)]);
    }

    #[test]
    fn an_alias_taking_the_piece_its_sole_holder_leaves_in_the_same_bind_sends_nothing() {
        let (memory, sent) = sent_memory();
        let shared = pool(&mut memory.ram(), PAGE, CARD_PAGE);
        let other = AT + 4 * CARD_PAGE;
        give(&memory, &[pages(AT, CARD_PAGE, shared, 0)]);
        fed(&memory);
        let piece = sent.piece(AT);
        sent.write(AT + 80, &[39; 8]);

        sent.sent().uploads.clear();
        give(
            &memory,
            &[nothing(AT, CARD_PAGE), pages(other, CARD_PAGE, shared, 0)],
        );
        fed(&memory);
        assert_eq!(sent.piece(other), piece);
        assert_eq!(sent.sent().uploads, []);
        assert_eq!(sent.read(other + 80, 8), [39; 8]);
    }

    #[test]
    fn a_slice_hidden_at_one_alias_then_joined_or_shown_again_keeps_the_cards_writes() {
        for case in ["hidden before", "hidden in the same bind", "shown again"] {
            let (memory, sent) = sent_memory();
            let shared = pool(&mut memory.ram(), PAGE, CARD_PAGE);
            let (other, third) = (AT + 4 * CARD_PAGE, AT + 8 * CARD_PAGE);
            give(
                &memory,
                &[
                    pages(AT, CARD_PAGE, shared, 0),
                    pages(other, CARD_PAGE, shared, 0),
                ],
            );
            if case == "hidden before" {
                give(&memory, &[nothing(AT, PAGE)]);
            }
            fed(&memory);
            sent.sent().uploads.clear();
            sent.write(other, &[71; 8]);
            let joined = match case {
                "hidden before" => {
                    give(&memory, &[pages(third, CARD_PAGE, shared, 0)]);
                    third
                }
                "hidden in the same bind" => {
                    give(
                        &memory,
                        &[nothing(AT, PAGE), pages(third, CARD_PAGE, shared, 0)],
                    );
                    third
                }
                _ => {
                    give(&memory, &[nothing(AT, PAGE)]);
                    fed(&memory);
                    sent.sent().uploads.clear();
                    give(&memory, &[pages(AT, PAGE, shared, 0)]);
                    AT
                }
            };
            fed(&memory);
            assert_eq!(
                sent.piece(joined),
                sent.piece(other),
                "{case}"
            );
            assert_eq!(sent.read(joined, 8), [71; 8], "{case}");
            assert_eq!(sent.sent().uploads, [], "{case}");
        }
    }

    #[test]
    fn only_writes_announced_after_rebinding_an_alias_reach_the_card() {
        let (memory, sent) = sent_memory();
        let shared = pool(&mut memory.ram(), CARD_PAGE, CARD_PAGE);
        let alias = AT + CARD_PAGE;
        give(&memory, &[pages(AT, CARD_PAGE, shared, 0)]);
        give(&memory, &[pages(alias, CARD_PAGE, shared, 0)]);
        fed(&memory);
        sent.sent().uploads.clear();

        memory.announce(alias, alias + PAGE);
        give(&memory, &[nothing(alias, CARD_PAGE)]);
        give(&memory, &[pages(alias, CARD_PAGE, shared, 0)]);
        let offset = CARD_PAGE - 2 * PAGE;
        let bytes = [0x74; 6144];
        assert_eq!(
            feed::Title::write_pool(&*memory.ram(), shared, offset, &bytes),
            Ok(true)
        );
        let at = alias + offset;
        memory.announce(at, at + bytes.len() as u64);
        fed(&memory);

        assert_eq!(sent.read(AT + offset, 6144), bytes);
        assert_eq!(sent.sent().uploads, [(at, 6144)]);
    }

    #[test]
    fn replacing_an_alias_with_a_new_pool_does_not_lend_its_old_shadow_to_a_co_binder() {
        for joined_later in [false, true] {
            let (memory, sent) = sent_memory();
            let old_pool = pool(&mut memory.ram(), PAGE, CARD_PAGE);
            let new_pool = pool(&mut memory.ram(), PAGE, CARD_PAGE);
            let other = AT + 4 * CARD_PAGE;
            give(&memory, &[pages(AT, CARD_PAGE, old_pool, 0)]);
            fed(&memory);

            sent.sent().uploads.clear();
            fill_pool(&memory, new_pool, 51, CARD_PAGE);
            if joined_later {
                give(&memory, &[nothing(AT, CARD_PAGE)]);
                give(&memory, &[pages(AT, CARD_PAGE, new_pool, 0)]);
                give(&memory, &[pages(other, CARD_PAGE, new_pool, 0)]);
            } else {
                give(
                    &memory,
                    &[
                        pages(AT, CARD_PAGE, new_pool, 0),
                        pages(other, CARD_PAGE, new_pool, 0),
                    ],
                );
            }
            give(&memory, &[nothing(AT, CARD_PAGE)]);
            fed(&memory);
            assert_eq!(sent.read(other, 8), [51; 8]);
            assert_eq!(
                sent.sent().uploads,
                [(other, CARD_PAGE)],
                "joined_later={joined_later}"
            );
        }
    }

    #[test]
    fn completing_an_aligned_view_shares_its_piece_with_a_second_alias() {
        let door = Door::new();
        let second = AT + 4 * CARD_PAGE;

        door.bind(&[pages(AT, PAGE, door.pool, 0)]).unwrap();
        let first = door.card.piece(AT);

        door.bind(&[
            pages(AT + PAGE, CARD_PAGE - PAGE, door.pool, PAGE),
            door.page(0, second),
        ])
        .unwrap();
        assert_eq!(door.card.piece(AT), first);
        assert_eq!(door.card.piece(second), first);
        assert_eq!(door.arena.pieces(), 1);
        assert_eq!(
            door.binds().last().unwrap().0,
            [Bind {
                at: second,
                size: CARD_PAGE,
                piece: first,
            }]
        );
        assert!(door.card.sent().copies.is_empty());
    }

    #[test]
    fn on_the_card_bytes_written_through_one_alias_are_read_through_another() {
        use super::super::arena::tests::{
            DESTINATION, copy, finish, for_a_copy, for_the_cpu, host_buffer, no_lanes, read, send,
        };
        let (ctx, memory, page) = on_the_card_memory();
        let p = pool(&mut memory.ram(), PAGE, page);
        let initial = vec![0x11u8; page as usize];
        assert_eq!(
            // SAFETY: `initial` is `initial.len()` live bytes, and the pool's descriptor is open
            // while `memory` holds the pool.
            unsafe {
                libc::pwrite(
                    memory.ram().pools[&p].fd.as_raw_fd(),
                    initial.as_ptr().cast(),
                    initial.len(),
                    0,
                )
            },
            initial.len() as isize
        );

        let a = AT;
        let b = AT + 4 * page;
        bind(&memory.arena, &memory.ram, &[pages(a, page, p, 0)], &no_lanes).unwrap();
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        assert_eq!(memory.arena.pieces(), 1);

        let from_a = vec![0xABu8; PAGE as usize];
        let wrote_a = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| {
            // SAFETY: `cmd` is recording, the update copies `from_a` while it is live, and
            // `[a + PAGE, a + 2 * PAGE)` is inside the `page` bound at `a`, as `page >= 2 * PAGE`.
            unsafe {
                (ctx.dev.cmd_update_buffer)(
                    cmd,
                    memory.arena.buffer(),
                    a + PAGE,
                    PAGE,
                    from_a.as_ptr().cast(),
                );
            }
        });
        // A fence wait orders the host, not later device reads: each readback on this queue
        // starts with a transfer-write to transfer-read barrier over what was submitted before.
        finish(wrote_a);

        let bytes_before = memory.feed.counts().2.bytes;
        bind(&memory.arena, &memory.ram, &[pages(b, page, p, 0)], &no_lanes).unwrap();
        assert_eq!(memory.arena.pieces(), 1, "both aliases share one card piece");
        assert_eq!(memory.arena.counts().0, 2, "two addresses bound");
        let CardWaits::Ready(waits) = memory.card_waits(&|| Ok(Vec::new())).unwrap() else {
            panic!("ring unexpectedly full");
        };
        assert_eq!(
            memory.feed.counts().2.bytes,
            bytes_before,
            "joining a live alias sends nothing whole"
        );

        let back = host_buffer(ctx, 2 * PAGE, DESTINATION);
        let read_b = send(ctx, ctx.graphics_queue(), &waits, &[], |cmd| {
            for_a_copy(ctx, cmd);
            copy(
                ctx,
                cmd,
                (memory.arena.buffer(), b),
                (back.buffer, 0),
                2 * PAGE,
            );
            for_the_cpu(ctx, cmd);
        });
        finish(read_b);
        assert_eq!(&read(&back, 2 * PAGE)[..PAGE as usize], &initial[..PAGE as usize]);
        assert_eq!(&read(&back, 2 * PAGE)[PAGE as usize..], from_a.as_slice());

        let from_b = vec![0xCDu8; PAGE as usize];
        let wrote_b = send(ctx, ctx.graphics_queue(), &[], &[], |cmd| {
            // SAFETY: `cmd` is recording, the update copies `from_b` while it is live, and
            // `[b, b + PAGE)` is inside the `page` bound at `b`.
            unsafe {
                (ctx.dev.cmd_update_buffer)(
                    cmd,
                    memory.arena.buffer(),
                    b,
                    PAGE,
                    from_b.as_ptr().cast(),
                );
            }
        });
        finish(wrote_b);
        let read_a = send(ctx, ctx.graphics_queue(), &[], &[], |cmd| {
            for_a_copy(ctx, cmd);
            copy(
                ctx,
                cmd,
                (memory.arena.buffer(), a),
                (back.buffer, 0),
                2 * PAGE,
            );
            for_the_cpu(ctx, cmd);
        });
        finish(read_a);
        assert_eq!(&read(&back, 2 * PAGE)[..PAGE as usize], from_b.as_slice());
        assert_eq!(&read(&back, 2 * PAGE)[PAGE as usize..], from_a.as_slice());

        // SAFETY: every submission naming the arena's buffer has finished, `memory` is not used
        // again, and the feed's copies, which name that buffer, go first.
        unsafe {
            memory.feed.destroy();
            memory.arena.destroy();
        }
    }

    #[derive(Clone, Default)]
    struct MarkedPages(std::rc::Rc<RefCell<std::collections::BTreeSet<u64>>>);

    impl feed::Watch for MarkedPages {
        fn written(&mut self, run: &mut feed::WatchRun) -> feed::Written {
            let std::ops::Range { start: at, end } = run.range();
            let mut dirty = self.0.borrow_mut();
            let found: Vec<u64> = dirty.range(at..end).copied().collect();
            for page in &found {
                dirty.remove(page);
            }
            feed::Written::Pages(found)
        }
    }

    struct ShownAsCpu<'a>(&'a Shown);

    impl feed::Title for ShownAsCpu<'_> {
        fn cpu(&self) -> Vec<View> {
            feed::Title::card(self.0, 0, u64::MAX)
        }
        fn card(&self, at: u64, end: u64) -> Vec<View> {
            feed::Title::card(self.0, at, end)
        }
        fn read(&self, pool: u64, offset: u64, out: &mut [u8]) -> Result<bool, VkResult> {
            feed::Title::read(self.0, pool, offset, out)
        }
        fn write_pool(&self, pool: u64, offset: u64, bytes: &[u8]) -> Result<bool, VkResult> {
            feed::Title::write_pool(self.0, pool, offset, bytes)
        }
        fn piece_of(&self, page: u64) -> Option<(u64, u64)> {
            feed::Title::piece_of(self.0, page)
        }
        fn piece_bytes(&self) -> u64 {
            feed::Title::piece_bytes(self.0)
        }
    }

    fn piece_memory(budget: usize) -> (Memory<MarkedPages>, Stub, MarkedPages) {
        let dirty = MarkedPages::default();
        let (memory, card) = device(budget, dirty.clone());
        (memory, card, dirty)
    }

    fn flush_piece(
        memory: &Memory<MarkedPages>,
        card: &Stub,
        room: Option<usize>,
        at_call: usize,
        hook: Option<&dyn Fn()>,
    ) -> feed::Flushed {
        card.sent().room = room;
        let calls = Cell::new(0usize);
        let held = |then: &mut dyn FnMut(&dyn feed::Title)| {
            let call = calls.get() + 1;
            calls.set(call);
            if call == at_call
                && let Some(hook) = hook
            {
                hook();
            }
            let shown = memory.ram();
            then(&ShownAsCpu(&shown))
        };
        let changes = || (memory.arena.changes(), memory.arena.wait());
        let flushed = memory
            .feed
            .flush(&changes, &|| Ok(Vec::new()), &held)
            .unwrap();
        card.sent().room = None;
        flushed
    }

    fn landed(memory: &Memory<MarkedPages>, card: &Stub) {
        assert!(matches!(
            flush_piece(memory, card, None, 0, None),
            feed::Flushed::Ready(_)
        ));
    }

    #[test]
    fn unmapping_one_alias_mid_flush_then_moving_the_other_keeps_the_cards_write() {
        for hook_call in [1usize, 2] {
            let (memory, card, dirty) = piece_memory(16 << 10);
            let p = pool(&mut memory.ram(), PAGE, CARD_PAGE);
            let (a, b, c) = (AT, AT + 2 * CARD_PAGE, AT + 4 * CARD_PAGE);
            let bind_unstopped = |entries: &[binds::Bind]| {
                super::bind(&memory.arena, &memory.ram, entries, &|_| {
                    panic!("bind unexpectedly required stopping lanes")
                })
                .unwrap();
            };

            bind_unstopped(&[pages(a, CARD_PAGE, p, 0), pages(b, CARD_PAGE, p, 0)]);
            landed(&memory, &card);
            let shared = card.piece(a).expect("a has a piece");
            assert_eq!(card.piece(b), Some(shared));

            assert_eq!(
                feed::Title::write_pool(&*memory.ram(), p, 0, &[0xaa; PAGE as usize]),
                Ok(true)
            );
            memory.feed.wrote_pool(p, 0, PAGE);
            let unmap_a = || bind_unstopped(&[nothing(a, CARD_PAGE)]);
            assert!(matches!(
                flush_piece(&memory, &card, None, hook_call, Some(&unmap_a)),
                feed::Flushed::Ready(_)
            ));
            assert_eq!(
                card.read(b, 8),
                [0xaa; 8],
                "hook_call={hook_call}: b got landing"
            );

            card.write(b + 10, &[0xcc; 8]);
            bind_unstopped(&[nothing(b, CARD_PAGE), pages(c, CARD_PAGE, p, 0)]);
            assert_eq!(card.piece(c), Some(shared));

            landed(&memory, &card);
            assert_eq!(
                card.read(c + 10, 8),
                [0xcc; 8],
                "hook_call={hook_call}: move flush overwrote card write"
            );

            assert_eq!(
                feed::Title::write_pool(&*memory.ram(), p, 200, &[0xbb; 8]),
                Ok(true)
            );
            dirty.0.borrow_mut().insert(c);
            landed(&memory, &card);
            assert_eq!(
                card.read(c + 200, 8),
                [0xbb; 8],
                "hook_call={hook_call}: cpu write sent"
            );
            assert_eq!(
                card.read(c + 10, 8),
                [0xcc; 8],
                "hook_call={hook_call}: later cpu write overwrote card write"
            );
        }
    }

    #[test]
    fn a_landing_interrupted_between_two_pieces_reaches_a_moved_alias_and_keeps_the_cards_write() {
        let (memory, card, _) = piece_memory(PAGE as usize);
        let p = pool(&mut memory.ram(), PAGE, CARD_PAGE);
        let a_priv = AT + CARD_PAGE;
        let u_shared = AT + 4 * CARD_PAGE;
        let c_shared = AT + 6 * CARD_PAGE;
        let bind_now = |entries: &[binds::Bind]| {
            super::bind(&memory.arena, &memory.ram, entries, &|send| {
                send(&[]);
                Ok(())
            })
            .unwrap();
        };

        bind_now(&[pages(a_priv, PAGE, p, 0), pages(u_shared, CARD_PAGE, p, 0)]);
        landed(&memory, &card);
        assert_ne!(card.piece(a_priv), card.piece(u_shared));

        // Untouched card bytes on the shared piece outside the landing must survive the move.
        card.write(u_shared + 3000, &[0xcc; 8]);
        assert_eq!(
            feed::Title::write_pool(&*memory.ram(), p, 10, &[0xd5; 2056]),
            Ok(true)
        );
        memory.feed.wrote_pool(p, 10, 2056);
        assert!(matches!(
            flush_piece(&memory, &card, Some(1), 0, None),
            feed::Flushed::Wait(..)
        ));
        assert_eq!(card.read(a_priv + 10, 8), [0xd5; 8]);
        assert_eq!(card.read(u_shared + 10, 8), [0; 8]);

        bind_now(&[
            nothing(a_priv - CARD_PAGE, 2 * CARD_PAGE),
            nothing(u_shared, CARD_PAGE),
            pages(c_shared, CARD_PAGE, p, 0),
        ]);
        landed(&memory, &card);
        assert_eq!(card.read(c_shared + 10, 8), [0xd5; 8]);
        assert_eq!(card.read(c_shared + 3000, 8), [0xcc; 8]);
    }

    #[test]
    fn ranges_coalesce_adjacent_equal_entries_and_split_on_removal() {
        let mut ranges = Ranges::default();
        let a = Source { pool: 1, delta: 0 };
        let b = Source { pool: 2, delta: 0 };
        ranges.insert_coalesced(0, PAGE, a);
        ranges.insert_coalesced(2 * PAGE, 3 * PAGE, a);
        ranges.insert_coalesced(PAGE, 2 * PAGE, a);
        assert_eq!(ranges.over(0, 4 * PAGE), vec![(0, 3 * PAGE, a)]);

        ranges.insert_coalesced(3 * PAGE, 4 * PAGE, b);

        ranges.remove(PAGE, 2 * PAGE);
        assert_eq!(
            ranges.over(0, 4 * PAGE),
            vec![(0, PAGE, a), (2 * PAGE, 3 * PAGE, a), (3 * PAGE, 4 * PAGE, b)]
        );
    }

    #[test]
    fn adjacent_sub_grain_binds_keep_bound_count_while_coalescing_feed_views() {
        let door = Door::new();
        door.bind(&[
            pages(AT, PAGE, door.pool, 0),
            pages(AT + PAGE, PAGE, door.pool, PAGE),
        ])
        .unwrap();
        assert_eq!(door.bound()[0], 2, "both entries in one grain are counted");
        let views = feed::Title::card(&*door.ram.lock().unwrap(), AT, AT + CARD_PAGE);
        assert_eq!(
            views,
            vec![View {
                at: AT,
                end: AT + 2 * PAGE,
                pool: door.pool,
                delta: 0u64.wrapping_sub(AT),
            }],
            "Title::card coalesces adjacent equal-source entries"
        );
    }

    #[test]
    fn shown_sparse_run_skips_memfd_holes_and_bounds_written_data_runs() {
        let mut ram = Shown::default();
        let mut pool = 0;
        assert_eq!(ram.make(PAGE, 10 * PAGE, &mut pool), VK_SUCCESS);
        {
            let told = &ram;
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 0, 10 * PAGE),
                Some((true, 10 * PAGE))
            );
            assert_eq!(
                feed::Title::write_pool(&*told, pool, 5 * PAGE + 12, &[0xAB, 0xCD]),
                Ok(true)
            );
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 0, 10 * PAGE),
                Some((true, 5 * PAGE))
            );
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 5 * PAGE, 10 * PAGE),
                Some((false, 6 * PAGE))
            );
            // Sub-page end must not panic in clamp.
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 5 * PAGE, 5 * PAGE + 100),
                Some((false, 5 * PAGE + 100))
            );
            assert_eq!(
                feed::Title::sparse_run(&*told, pool, 6 * PAGE, 10 * PAGE),
                Some((true, 10 * PAGE))
            );
            assert_eq!(feed::Title::sparse_run(&*told, pool + 99, 0, PAGE), None);
        }
    }
}
