//! Extend the completed wheel while the manager is still in its loader.
//! No copying of live station objects, locks, show lists or allocation state.
//! The normal clear pass destroys the new stations with the same allocator.
use super::{SCAN_EMPTY, STATION, logos, select};
use crate::mousehook::RadioTuning;
use jaxe_game::hooks::Radio;
use std::collections::HashMap;
use std::ffi::CString;
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const TABLE: usize = 8;
const LIST: usize = 0x40;
const TOTAL: usize = 0x840;
const VISIBLE: usize = 0x964;
const CURRENT: usize = 0xf60;
const SETTINGS: usize = 0x360;
const STATION_BYTES: usize = 0x660;
const MAX_VISIBLE: usize = 28; // 30 list entries including non-station actions

// The following four bytes belong to the manager, not to this descriptor.
#[repr(C, packed(4))]
#[derive(Clone, Copy, Default)]
struct Array {
    data: usize,
    len: u16,
    capacity: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Entry {
    id: u32,
    label: u32,
    icon: u64,
    reserved: u64,
}

#[repr(C)]
struct Text {
    methods: usize,
    string: usize,
}

// The wheel caches each of its two song lines by label key. Give different
// text different keys. Keep returned objects immutable, even across a skip.
const FIRST_LINE: u32 = 0x7ab5_0000;
const MAX_LINES: u32 = 16384;

#[derive(Default)]
struct Titles {
    keys: HashMap<CString, u32>,
    // The string allocations belong to keys. Neither is removed or replaced.
    lines: Vec<(usize, OnceLock<Box<Text>>)>,
}

impl Titles {
    fn intern(&mut self, value: &str) -> u32 {
        if value.is_empty() {
            return 0;
        }
        let Ok(bytes) = CString::new(value) else {
            return 0;
        };
        if let Some(key) = self.keys.get(&bytes) {
            return *key;
        }
        if self.lines.len() >= MAX_LINES as usize {
            return 0;
        }
        let key = FIRST_LINE + self.lines.len() as u32;
        // Keep a unique key so the wheel refreshes on skip. Reserve the
        // line when its font would replace the glyphs with question marks.
        let ptr = if needs_fallback(value) { c" ".as_ptr() } else { bytes.as_ptr() };
        self.lines.push((ptr as usize, OnceLock::new()));
        self.keys.insert(bytes, key);
        key
    }

    fn lookup(&self, key: u32, methods: usize) -> usize {
        let Some((bytes, text)) = self.lines.get(key.wrapping_sub(FIRST_LINE) as usize) else {
            return 0;
        };
        let text = text.get_or_init(|| {
            Box::new(Text {
                methods,
                string: *bytes,
            })
        });
        &**text as *const Text as usize
    }
}

fn needs_fallback(text: &str) -> bool {
    // The active UI language need not include the song's alphabet.
    // Keep Western names and punctuation native, including common accents.
    text.chars().any(|c| {
        jaxe_core::i18n::char_width(c) == 2
            || matches!(c, '\u{ff61}'..='\u{ff9f}')
            || (c > '\u{024f}' && c.is_alphabetic())
    })
}

// Only the audio worker owns this. Wheel queries publish an atomic request,
// never a font operation or a pointer to a title entity.
#[derive(Default)]
pub(super) struct Caption {
    keys: u64,
    seen: Option<Instant>,
    visible: Option<jaxe_gpu::overlay::radio::Caption>,
}

impl Caption {
    pub(super) fn start(&mut self, artist: &str, title: &str) {
        let keys = now_playing(Some((artist, title)));
        if needs_fallback(title) || needs_fallback(artist) {
            self.keys = keys;
        }
    }

    pub(super) fn update(&mut self, now: Instant, cabin: bool, artist: &str, title: &str) {
        if self.keys == 0 {
            return;
        }
        let Some(game) = GAME.get() else { return };
        let request = game.label.request.swap(0, Ordering::AcqRel);
        if !cabin || game.label.playing.load(Ordering::Acquire) != self.keys {
            self.seen = None;
        } else if request == self.keys {
            self.seen = Some(now);
        }
        // The menu re-queries the song approximately every 125 ms.
        if self.seen.is_some_and(|at| now.duration_since(at) < Duration::from_millis(220)) {
            if self.visible.is_none() {
                let fallback = |s| if needs_fallback(s) { s } else { "" };
                self.visible = Some(jaxe_gpu::overlay::radio::Caption::show(
                    fallback(title),
                    fallback(artist),
                ));
                tracing::info!("local radio: wheel font fallback");
            }
        } else {
            self.visible = None;
        }
    }
}

pub(super) fn now_playing(track: Option<(&str, &str)>) -> u64 {
    if let Some(game) = GAME.get() {
        let keys = track.map_or(0, |(artist, title)| {
            let mut labels = game.label.titles.lock().unwrap_or_else(|e| e.into_inner());
            u64::from(labels.intern(title)) | (u64::from(labels.intern(artist)) << 32)
        });
        game.label.request.store(0, Ordering::Release);
        game.label.playing.store(keys, Ordering::Release);
        return keys;
    }
    0
}

struct Label {
    id: u32,
    text: OnceLock<Text>,
    titles: Mutex<Titles>,
    playing: AtomicU64,
    request: AtomicU64,
    object: AtomicUsize,
}

struct Game {
    entity_station: unsafe extern "system" fn(*mut u32, usize) -> usize,
    allocate: unsafe extern "system" fn(usize) -> usize,
    release: unsafe extern "system" fn(usize),
    construct: unsafe extern "system" fn(usize, usize) -> usize,
    prepare: unsafe extern "system" fn(usize),
    label: Label,
    template: AtomicU32,
    owner: AtomicUsize,
    saved: Mutex<Option<Saved>>,
}

struct Saved {
    car: crate::mousehook::RadioCar,
    original: Array,
    // These are borrowed by the game only until clear. Keep the table and
    // settings at stable addresses independent of the station allocations.
    table: Box<[Entry]>,
    _settings: Box<[u64]>,
}

static GAME: OnceLock<Game> = OnceLock::new();
static OPEN_PACK: AtomicUsize = AtomicUsize::new(0);
static LOAD: AtomicUsize = AtomicUsize::new(0);
static CLEAR: AtomicUsize = AtomicUsize::new(0);
static UPDATE: AtomicUsize = AtomicUsize::new(0);
static DICTIONARY: AtomicUsize = AtomicUsize::new(0);
static SONG_TITLE: AtomicUsize = AtomicUsize::new(0);
static SONG_ARTIST: AtomicUsize = AtomicUsize::new(0);

fn station_id() -> u32 {
    // Keep a private namespace separate from the
    // community plugin. Refuse collisions before changing any manager state.
    b"jaxe.local/"
        .iter()
        .chain(STATION.as_bytes())
        .fold(2166136261, |h, b| {
            (h ^ u32::from(*b)).wrapping_mul(16777619)
        })
}

pub(super) unsafe fn install(layout: Radio, base: usize, size: usize) -> bool {
    let sites = [
        (
            layout.open_pack,
            open_pack as *const () as usize,
            &OPEN_PACK,
        ),
        (
            layout.dictionary,
            dictionary as *const () as usize,
            &DICTIONARY,
        ),
        (
            layout.song_title,
            song_title as *const () as usize,
            &SONG_TITLE,
        ),
        (
            layout.song_artist,
            song_artist as *const () as usize,
            &SONG_ARTIST,
        ),
        (layout.clear, clear as *const () as usize, &CLEAR),
        (layout.update, update as *const () as usize, &UPDATE),
        (layout.load, load as *const () as usize, &LOAD),
    ];
    if GAME.get().is_some() {
        return false;
    }
    for f in sites.iter().map(|s| s.0).chain([
        layout.entity_station,
        layout.allocate,
        layout.release,
        layout.construct,
        layout.prepare,
    ]) {
        if f.rva + f.entry.len() > size ||
            // SAFETY: the caller keeps the whole image mapped.
            unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry
        {
            return false;
        }
    }
    let label = Label {
        id: station_id(),
        text: OnceLock::new(),
        titles: Mutex::default(),
        playing: AtomicU64::new(0),
        request: AtomicU64::new(0),
        object: AtomicUsize::new(0),
    };
    if label.id == 0 {
        return false;
    }
    // SAFETY: all entries were checked before the first write. The load
    // detour is last and every hook passes through until GAME is published.
    unsafe {
        for (f, hook, orig) in sites {
            if jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, orig).is_err() {
                return false;
            }
        }
        GAME.set(Game {
            entity_station: std::mem::transmute::<usize, unsafe extern "system" fn(*mut u32, usize) -> usize>(base + layout.entity_station.rva),
            release: std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(base + layout.release.rva),
            allocate: std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(base + layout.allocate.rva),
            construct: std::mem::transmute::<usize, unsafe extern "system" fn(usize,usize) -> usize>(base + layout.construct.rva),
            prepare: std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(base + layout.prepare.rva),
            label,
            template: AtomicU32::new(0),
            owner: AtomicUsize::new(0),
            saved: Mutex::new(None),
        }).is_ok()
    }
}

extern "system" fn open_pack(file: usize, path: *const u16) -> usize {
    // SAFETY: the checked opener returns a fully initialized, still private pack.
    unsafe {
        let open: extern "system" fn(usize, *const u16) -> usize =
            std::mem::transmute(OPEN_PACK.load(Ordering::Acquire));
        let pack = open(file, path);
        if let Some(game) = GAME.get() {
            logos::extend(pack, game.allocate, game.release);
        }
        pack
    }
}

unsafe fn original(slot: &AtomicUsize, manager: usize) {
    // SAFETY: all three lifecycle entries take just the live manager.
    let f: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(slot.load(Ordering::Acquire)) };
    unsafe { f(manager) }
}

extern "system" fn load(manager: usize) {
    // SAFETY: after the original returns all list entries have been initialized.
    unsafe {
        original(&LOAD, manager);
        if let Some(game) = GAME.get()
            && !SCAN_EMPTY.load(Ordering::Acquire)
        {
            let count = game.append(manager);
            tracing::info!(count, "local radio: wheel stations added");
        }
    }
}

extern "system" fn clear(manager: usize) {
    // SAFETY: restore the game's table before its teardown, retaining the
    // borrowed storage until every station's destructor has returned.
    let saved = GAME.get().and_then(|game| unsafe { game.remove(manager) });
    unsafe { original(&CLEAR, manager) };
    drop(saved);
}

extern "system" fn update(manager: usize) {
    // SAFETY: sample only at the manager's own update, never from the player.
    unsafe {
        original(&UPDATE, manager);
        if let Some(game) = GAME.get()
            && manager != 0
            && game.owner.load(Ordering::Acquire) == manager
        {
            let mut state = game.saved.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(saved) = state.as_mut() {
                select(saved.car.sample(game.tuning(manager)));
            }
        }
    }
}

// These are the game's per-entity song queries, independent of the station
// name. A different radio can be audible even while the player is in a car.
extern "system" fn song_title(entity: usize) -> u32 {
    song_key(entity, &SONG_TITLE, 0)
}
extern "system" fn song_artist(entity: usize) -> u32 {
    song_key(entity, &SONG_ARTIST, 32)
}

fn song_key(entity: usize, slot: &AtomicUsize, shift: u32) -> u32 {
    // SAFETY: calls use the live two-word entity reference in the original
    // audio context. Never retain the reference or call from the decoder.
    unsafe {
        let original: extern "system" fn(usize) -> u32 =
            std::mem::transmute(slot.load(Ordering::Acquire));
        let answer = original(entity);
        let Some(game) = GAME.get() else {
            return answer;
        };
        if entity == 0 || game.label.object.load(Ordering::Acquire) == 0 {
            return answer;
        }
        let mut station = 0;
        (game.entity_station)(&mut station, entity);
        if station != game.label.id {
            return answer;
        }
        let keys = game.label.playing.load(Ordering::Acquire);
        let key = (keys >> shift) as u32;
        game.label.request.store(keys, Ordering::Release);
        static REPORTED: AtomicU32 = AtomicU32::new(0);
        let flag = if shift == 0 { 1 } else { 2 };
        if key != 0
            && REPORTED.load(Ordering::Relaxed) & flag == 0
            && REPORTED.fetch_or(flag, Ordering::Relaxed) & flag == 0
        {
            tracing::info!(
                artist = shift != 0,
                "local radio: wheel requested song line"
            );
        }
        key
    }
}

extern "system" fn dictionary(dict: u32, key: u32) -> usize {
    // SAFETY: the dictionary returns immutable {methods, UTF-8 string}
    // objects. Use the existing radio label's methods from this dictionary.
    let lookup: extern "system" fn(u32, u32) -> usize =
        unsafe { std::mem::transmute(DICTIONARY.load(Ordering::Acquire)) };
    let found = lookup(dict, key);
    if found != 0 {
        return found;
    }
    let Some(game) = GAME.get() else { return 0 };
    let label = &game.label;
    if label.object.load(Ordering::Acquire) == 0
        || (key != label.id && key.wrapping_sub(FIRST_LINE) >= MAX_LINES)
    {
        return 0;
    }
    if label.text.get().is_none() {
        let sample = lookup(dict, game.template.load(Ordering::Acquire));
        if sample == 0 {
            return 0;
        }
        let _ = label.text.set(Text {
            // SAFETY: a successful lookup returns a live text object.
            methods: unsafe { *(sample as *const usize) },
            string: c"Self Radio".as_ptr() as usize,
        });
    }
    let Some(text) = label.text.get() else {
        return 0;
    };
    if label.id == key {
        return text as *const Text as usize;
    }
    label
        .titles
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(key, text.methods)
}

impl Game {
    /// Called only from the title's single-threaded manager load/clear path.
    unsafe fn append(&self, manager: usize) -> usize {
        let mut guard = self.saved.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() || manager == 0 {
            return 0;
        }
        // SAFETY: offsets belong to the checked image. The manager owns a
        // fixed array of 256 pointers. Never trust a count outside its bounds.
        unsafe {
            let original = *((manager + TABLE) as *const Array);
            let total = *((manager + TOTAL) as *const u32) as usize;
            let visible = *((manager + VISIBLE) as *const u32) as usize;
            let label = &self.label;
            tracing::debug!(
                visible,
                total,
                records = original.len,
                capacity = original.capacity,
                "local radio: original wheel"
            );
            if original.data == 0
                || !original.data.is_multiple_of(8)
                || original.len == 0
                || original.len > original.capacity
                || original.capacity > 256
                || visible == 0
                || visible > total
                || visible + 1 > MAX_VISIBLE
                || total + 1 > (TOTAL - LIST) / 8
            {
                return 0;
            }
            let entries =
                std::slice::from_raw_parts(original.data as *const Entry, original.len as usize);
            let list = (manager + LIST) as *mut usize;
            let mut donor = None;
            let mut last_order = 0;
            for i in 0..total {
                let ptr = *list.add(i);
                if ptr == 0 || !ptr.is_multiple_of(8) {
                    return 0;
                }
                let asset = *((ptr + SETTINGS) as *const usize);
                if asset == 0 || *(asset as *const u8) != 0x10 {
                    return 0;
                }
                let id = ((asset + 8) as *const u32).read_unaligned();
                if label.id == id {
                    return 0;
                }
                if i < visible {
                    last_order = last_order.max(((asset + 12) as *const u32).read_unaligned());
                    if donor.is_none()
                        && let Some(e) = entries
                            .iter()
                            .find(|e| e.id == id && e.label != 0 && e.icon != 0)
                    {
                        donor = Some((asset, *e));
                    }
                }
            }
            let Some((source, entry)) = donor else {
                return 0;
            };
            if last_order > 99_990
                || entries
                    .iter()
                    .any(|e| label.id == e.id || label.id == e.label)
            {
                return 0;
            }
            let station = (self.allocate)(STATION_BYTES);
            if station == 0 {
                return 0;
            }
            // A fixed settings header followed by empty show lists and
            // zero padding for the variable-length tuning data.
            let mut storage = vec![0u64; 8192].into_boxed_slice();
            let asset = storage.as_mut_ptr() as usize;
            std::ptr::copy_nonoverlapping(source as *const u8, asset as *mut u8, 0x38);
            *((asset + 8) as *mut u32) = label.id;
            *((asset + 12) as *mut u32) = last_order + 1;
            (self.construct)(station, asset);
            (self.prepare)(station);
            // No world genre: do not opt ambient radios into local playback.
            *((station + 0x380) as *mut usize) = 0;
            let mut table = Vec::with_capacity(entries.len() + 1);
            table.extend_from_slice(entries);
            table.push(Entry {
                id: label.id,
                label: label.id,
                icon: logos::CODE,
                reserved: 0,
            });
            let mut saved = Saved {
                car: Default::default(),
                original,
                table: table.into_boxed_slice(),
                _settings: storage,
            };
            let insert = list.add(visible);
            std::ptr::copy(insert, insert.add(1), total - visible);
            *insert = station;
            *((manager + TABLE) as *mut Array) = Array {
                data: saved.table.as_mut_ptr() as usize,
                len: original.len + 1,
                capacity: saved.table.len() as u16,
            };
            *((manager + TOTAL) as *mut u32) = (total + 1) as u32;
            *((manager + VISIBLE) as *mut u32) = (visible + 1) as u32;
            *guard = Some(saved);
            self.template.store(entry.label, Ordering::Release);
            label.object.store(station, Ordering::Release);
            self.owner.store(manager, Ordering::Release);
            1
        }
    }

    unsafe fn tuning(&self, manager: usize) -> RadioTuning {
        // SAFETY: this is the current station pointer of the updating manager.
        let current = unsafe { *((manager + CURRENT) as *const usize) };
        if current == 0 {
            RadioTuning::NoStation
        } else if self.label.object.load(Ordering::Acquire) == current {
            RadioTuning::Local
        } else {
            RadioTuning::Stock
        }
    }

    unsafe fn remove(&self, manager: usize) -> Option<Saved> {
        if manager == 0
            || self
                .owner
                .compare_exchange(manager, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return None;
        }
        select(crate::mousehook::RadioLocation::Silent);
        self.label.object.store(0, Ordering::Release);
        now_playing(None);
        let saved = self
            .saved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        // SAFETY: this is the same manager we extended in append.
        unsafe {
            *((manager + TABLE) as *mut Array) = saved.original;
        }
        Some(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    extern "system" fn allocate(bytes: usize) -> usize {
        assert_eq!(bytes, STATION_BYTES);
        Box::into_raw(Box::new([0usize; STATION_BYTES / 8])) as usize
    }
    unsafe extern "system" fn construct(ptr: usize, settings: usize) -> usize {
        unsafe {
            *((ptr + SETTINGS) as *mut usize) = settings;
        }
        ptr
    }
    unsafe extern "system" fn prepare(ptr: usize) {
        unsafe {
            *((ptr + 0x380) as *mut usize) = 123;
        }
    }
    extern "system" fn noop(_: usize) {}
    extern "system" fn lookup(_: u32, key: u32) -> usize {
        static STOCK: Text = Text {
            methods: 42,
            string: 0,
        };
        if key == 11 {
            &STOCK as *const _ as usize
        } else {
            0
        }
    }

    extern "system" fn stock_key(_: usize) -> u32 {
        11
    }
    unsafe extern "system" fn entity_station(out: *mut u32, entity: usize) -> usize {
        // Only the first test vehicle plays Self Radio.
        unsafe { *out = if entity == 1 { station_id() } else { 7 } };
        out as usize
    }

    #[test]
    fn wheel_load_preserves_hidden_stations_and_restores_table_before_clear() {
        let label = Label {
            id: station_id(),
            text: OnceLock::new(),
            titles: Mutex::default(),
            playing: AtomicU64::new(0),
            request: AtomicU64::new(0),
            object: AtomicUsize::new(0),
        };
        let game = Game {
            entity_station,
            allocate,
            release: noop,
            construct,
            prepare,
            label,
            owner: AtomicUsize::new(0),
            template: AtomicU32::new(0),
            saved: Mutex::new(None),
        };
        let game = GAME.get_or_init(|| game);
        LOAD.store(noop as *const () as usize, Ordering::Release);
        CLEAR.store(noop as *const () as usize, Ordering::Release);
        DICTIONARY.store(lookup as *const () as usize, Ordering::Release);
        SONG_TITLE.store(stock_key as *const () as usize, Ordering::Release);
        SONG_ARTIST.store(stock_key as *const () as usize, Ordering::Release);
        let mut data = [0usize; 0x1100 / 8];
        let manager = data.as_mut_ptr() as usize;
        let stock = Entry {
            id: 7,
            label: 11,
            icon: 12,
            reserved: 0,
        };
        let table = Array {
            data: &stock as *const _ as usize,
            len: 1,
            capacity: 1,
        };
        let mut asset = [0u32; 20];
        asset[0] = 0x10;
        asset[2] = 7;
        asset[15] = 23;
        let mut hidden = asset;
        hidden[2] = 8;
        let mut objects = [[0usize; STATION_BYTES / 8]; 2];
        objects[0][SETTINGS / 8] = asset.as_ptr() as usize;
        objects[1][SETTINGS / 8] = hidden.as_ptr() as usize;
        let first = objects[0].as_ptr() as usize;
        let last = objects[1].as_ptr() as usize;
        // SAFETY: synthetic title with two objects and a one-entry UI array.
        unsafe {
            *((manager + TABLE) as *mut Array) = table;
            *((manager + 0x14) as *mut u32) = 0x1234;
            data[LIST / 8] = first;
            data[LIST / 8 + 1] = last;
            let total = (manager + TOTAL) as *mut u32;
            let visible = (manager + VISIBLE) as *mut u32;
            *total = 2;
            *visible = 1;
            SCAN_EMPTY.store(true, Ordering::Release);
            load(manager);
            assert_eq!((*visible, *total), (1, 2));
            SCAN_EMPTY.store(false, Ordering::Release);
            *total = 256;
            *visible = 1;
            load(manager);
            assert_eq!(*total, 256);
            assert_eq!(game.owner.load(Ordering::Acquire), 0);
            *total = 2;
            load(manager);
            load(manager);
            assert_eq!((*visible, *total), (2, 3));
            assert_eq!(data[LIST / 8], first);
            assert_eq!(data[LIST / 8 + 2], last);
            assert_eq!(*((manager + 0x14) as *const u32), 0x1234);
            let ui = *((manager + TABLE) as *const Array);
            assert_eq!(ui.len, 2);
            let entries = std::slice::from_raw_parts(ui.data as *const Entry, 2);
            assert_eq!(entries[0].label, 11);
            assert_eq!(entries[0].icon, stock.icon);
            assert_ne!(entries[1].icon, stock.icon);
            assert_eq!(entries[1].icon, logos::CODE);
            assert_eq!(lookup(0, 11), dictionary(0, 11));
            let ptr = data[LIST / 8 + 1];
            assert_eq!(*((ptr + 0x380) as *const usize), 0);
            let settings = *((ptr + SETTINGS) as *const usize);
            assert_eq!(*((settings + 0x3c) as *const u32), 0);
            assert_eq!(*((settings + 8) as *const u32), entries[1].id);
            data[CURRENT / 8] = ptr;
            assert_eq!(game.tuning(manager), RadioTuning::Local);
            let text = &*(dictionary(0, entries[1].label) as *const Text);
            assert_eq!(text.methods, 42);
            assert_eq!(CStr::from_ptr(text.string as *const _), c"Self Radio");
            let caption = |key| {
                let ptr = dictionary(0, key);
                assert_ne!(ptr, 0);
                let label = &*(ptr as *const Text);
                CStr::from_ptr(label.string as *const _).to_str().unwrap()
            };
            assert_eq!(song_title(1), 0);
            let mut display = Caption::default();
            let now = Instant::now();
            let (artist, title) = ("東京 서울", "聽見風");
            display.start(artist, title);
            display.update(now, true, artist, title);
            assert!(display.visible.is_none());
            assert_eq!(caption(entries[1].label), STATION);
            let first_key = song_title(1);
            let first_title = caption(first_key);
            assert_eq!(first_title, " ");
            assert_eq!(caption(song_artist(1)), " ");
            display.update(now, true, artist, title);
            assert!(display.visible.is_some());
            display.update(now + Duration::from_millis(150), true, artist, title);
            assert!(display.visible.is_some());
            display.update(now + Duration::from_millis(221), true, artist, title);
            assert!(display.visible.is_none());
            song_title(1);
            display.update(now, false, artist, title);
            assert!(display.visible.is_none());
            assert_eq!((song_title(2), song_artist(2)), (11, 11));
            assert!(!needs_fallback("Café — Live"));
            assert!(needs_fallback("Звёзды"));
            let mut mixed = Caption::default();
            mixed.start("English artist", "あいう");
            assert_eq!(caption(song_artist(1)), "English artist");
            assert_eq!(caption(song_title(1)), " ");
            mixed.update(now, true, "English artist", "あいう");
            assert!(mixed.visible.is_some());
            now_playing(Some(("Москва", "Ночное небо")));
            assert_eq!(caption(song_artist(1)), " ");
            assert_eq!(caption(song_title(1)), " ");
            now_playing(Some(("", "Other song")));
            mixed.update(now, true, "English artist", "あいう");
            assert!(mixed.visible.is_none());
            assert_ne!(first_key, song_title(1));
            assert_eq!(caption(song_title(1)), "Other song");
            assert_eq!(song_artist(1), 0);
            assert_eq!(first_title, " ");
            assert_eq!(caption(first_key), first_title);
            assert_eq!(lookup(0, 11), dictionary(0, 11));
            now_playing(None);
            assert_eq!((song_title(1), song_artist(1)), (0, 0));
            data[CURRENT / 8] = first;
            assert_eq!(game.tuning(manager), RadioTuning::Stock);
            data[CURRENT / 8] = 0;
            assert_eq!(game.tuning(manager), RadioTuning::NoStation);
            clear(manager);
            assert_eq!(data[TABLE / 8], &stock as *const _ as usize);
            assert_eq!(dictionary(0, game.label.id), 0);
            drop(Box::from_raw(ptr as *mut [usize; STATION_BYTES / 8]));
        }
        assert_eq!(asset[15], 23);
    }
}
