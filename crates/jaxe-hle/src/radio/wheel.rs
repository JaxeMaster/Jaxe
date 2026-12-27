//! Extend the completed wheel while the manager is still in its loader.
//! No copying of live station objects, locks, show lists or allocation state.
//! The normal clear pass destroys the new stations with the same allocator.
use super::{MAX_STATIONS, logos, select};
use jaxe_game::hooks::Radio;
use std::ffi::CString;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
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

struct Label {
    id: u32,
    name: CString,
    text: OnceLock<Text>,
    object: AtomicUsize,
}

struct Game {
    allocate: unsafe extern "system" fn(usize) -> usize,
    release: unsafe extern "system" fn(usize),
    construct: unsafe extern "system" fn(usize, usize) -> usize,
    prepare: unsafe extern "system" fn(usize),
    labels: Vec<Label>,
    template: AtomicU32,
    owner: AtomicUsize,
    saved: Mutex<Option<Saved>>,
}

struct Saved {
    original: Array,
    // These are borrowed by the game only until clear. Keep the table and
    // settings at stable addresses independent of the station allocations.
    table: Box<[Entry]>,
    assets: Vec<Box<[u64]>>,
}

static GAME: OnceLock<Game> = OnceLock::new();
static OPEN_PACK: AtomicUsize = AtomicUsize::new(0);
static LOAD: AtomicUsize = AtomicUsize::new(0);
static CLEAR: AtomicUsize = AtomicUsize::new(0);
static UPDATE: AtomicUsize = AtomicUsize::new(0);
static DICTIONARY: AtomicUsize = AtomicUsize::new(0);

fn station_id(name: &str) -> u32 {
    // Stable across station reordering. Private namespace separate from the
    // community plugin. Refuse collisions before changing any manager state.
    b"jaxe.local/"
        .iter()
        .chain(name.as_bytes())
        .fold(2166136261, |h, b| {
            (h ^ u32::from(*b)).wrapping_mul(16777619)
        })
}

pub(super) unsafe fn install(layout: Radio, base: usize, size: usize, names: &[String]) -> bool {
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
        (layout.clear, clear as *const () as usize, &CLEAR),
        (layout.update, update as *const () as usize, &UPDATE),
        (layout.load, load as *const () as usize, &LOAD),
    ];
    if GAME.get().is_some() || names.is_empty() || names.len() > MAX_STATIONS {
        return false;
    }
    for f in sites.iter().map(|s| s.0).chain([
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
    let labels: Vec<_> = names
        .iter()
        .map(|name| Label {
            id: station_id(name),
            name: CString::new(name.as_str()).unwrap_or_default(),
            text: OnceLock::new(),
            object: AtomicUsize::new(0),
        })
        .collect();
    if labels
        .iter()
        .enumerate()
        .any(|(i, l)| l.id == 0 || labels[..i].iter().any(|p| p.id == l.id))
    {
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
            release: std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(base + layout.release.rva),
            allocate: std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(base + layout.allocate.rva),
            construct: std::mem::transmute::<usize, unsafe extern "system" fn(usize,usize) -> usize>(base + layout.construct.rva),
            prepare: std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(base + layout.prepare.rva),
            labels,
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
        if let Some(game) = GAME.get() {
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
            && game.owner.load(Ordering::Acquire) == manager
        {
            let index = game.selection(manager);
            select(if index != 0 && crate::mousehook::radio_in_vehicle() {
                index
            } else {
                0
            });
        }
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
    let Some(label) = game
        .labels
        .iter()
        .find(|l| l.id == key && l.object.load(Ordering::Acquire) != 0)
    else {
        return 0;
    };
    let sample = lookup(dict, game.template.load(Ordering::Acquire));
    if sample == 0 {
        return 0;
    }
    let text = label.text.get_or_init(|| Text {
        // SAFETY: a successful lookup returns a live text object.
        methods: unsafe { *(sample as *const usize) },
        string: label.name.as_ptr() as usize,
    });
    text as *const Text as usize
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
            let n = self.labels.len();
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
                || visible + n > MAX_VISIBLE
                || total + n > (TOTAL - LIST) / 8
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
                if self.labels.iter().any(|l| l.id == id) {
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
                    .any(|e| self.labels.iter().any(|l| l.id == e.id || l.id == e.label))
            {
                return 0;
            }
            let mut saved = Saved {
                original,
                table: vec![Entry::default(); entries.len() + n].into_boxed_slice(),
                assets: Vec::with_capacity(n),
            };
            saved.table[..entries.len()].copy_from_slice(entries);
            for (i, label) in self.labels.iter().enumerate() {
                let station = (self.allocate)(STATION_BYTES);
                if station == 0 {
                    break;
                }
                // A fixed settings header followed by empty show lists and
                // zero padding for the variable-length tuning data.
                let mut storage = vec![0u64; 8192].into_boxed_slice();
                let asset = storage.as_mut_ptr() as usize;
                std::ptr::copy_nonoverlapping(source as *const u8, asset as *mut u8, 0x38);
                *((asset + 8) as *mut u32) = label.id;
                *((asset + 12) as *mut u32) = last_order + 1 + i as u32;
                (self.construct)(station, asset);
                (self.prepare)(station);
                // No world genre: do not opt ambient radios into local playback.
                *((station + 0x380) as *mut usize) = 0;
                saved.assets.push(storage);
                saved.table[entries.len() + i] = Entry {
                    id: label.id,
                    label: label.id,
                    icon: logos::code(i),
                    reserved: 0,
                };
                let insert = list.add(visible + i);
                std::ptr::copy(insert, insert.add(1), total - visible);
                *insert = station;
                label.object.store(station, Ordering::Release);
            }
            let added = saved.assets.len();
            if added == 0 {
                return 0;
            }
            *((manager + TABLE) as *mut Array) = Array {
                data: saved.table.as_mut_ptr() as usize,
                len: original.len + added as u16,
                capacity: saved.table.len() as u16,
            };
            *((manager + TOTAL) as *mut u32) = (total + added) as u32;
            *((manager + VISIBLE) as *mut u32) = (visible + added) as u32;
            *guard = Some(saved);
            self.template.store(entry.label, Ordering::Release);
            self.owner.store(manager, Ordering::Release);
            added
        }
    }

    unsafe fn selection(&self, manager: usize) -> u32 {
        // SAFETY: this is the current station pointer of the updating manager.
        let current = unsafe { *((manager + CURRENT) as *const usize) };
        if current == 0 {
            return 0;
        }
        self.labels
            .iter()
            .position(|l| l.object.load(Ordering::Acquire) == current)
            .map_or(0, |i| i as u32 + 1)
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
        select(0);
        for l in &self.labels {
            l.object.store(0, Ordering::Release);
        }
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

    #[test]
    fn wheel_load_preserves_hidden_stations_and_restores_table_before_clear() {
        let labels = ["Test one", "Test two"]
            .into_iter()
            .map(|name| Label {
                id: station_id(name),
                name: CString::new(name).unwrap(),
                text: OnceLock::new(),
                object: AtomicUsize::new(0),
            })
            .collect();
        let game = Game {
            allocate,
            release: noop,
            construct,
            prepare,
            labels,
            owner: AtomicUsize::new(0),
            template: AtomicU32::new(0),
            saved: Mutex::new(None),
        };
        let game = GAME.get_or_init(|| game);
        LOAD.store(noop as *const () as usize, Ordering::Release);
        CLEAR.store(noop as *const () as usize, Ordering::Release);
        DICTIONARY.store(lookup as *const () as usize, Ordering::Release);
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
            *total = 256;
            *visible = 1;
            load(manager);
            assert_eq!(*total, 256);
            assert_eq!(game.owner.load(Ordering::Acquire), 0);
            *total = 2;
            load(manager);
            load(manager);
            assert_eq!((*visible, *total), (3, 4));
            assert_eq!(data[LIST / 8], first);
            assert_eq!(data[LIST / 8 + 3], last);
            assert_eq!(*((manager + 0x14) as *const u32), 0x1234);
            let ui = *((manager + TABLE) as *const Array);
            assert_eq!(ui.len, 3);
            let entries = std::slice::from_raw_parts(ui.data as *const Entry, 3);
            assert_eq!(entries[0].label, 11);
            assert_eq!(entries[0].icon, stock.icon);
            assert_ne!(entries[1].icon, stock.icon);
            assert_ne!(entries[2].icon, stock.icon);
            assert_ne!(entries[1].icon, entries[2].icon);
            assert_eq!(lookup(0, 11), dictionary(0, 11));
            for i in 1..=2 {
                let ptr = data[LIST / 8 + i];
                assert_eq!(*((ptr + 0x380) as *const usize), 0);
                let settings = *((ptr + SETTINGS) as *const usize);
                assert_eq!(*((settings + 0x3c) as *const u32), 0);
                assert_eq!(*((settings + 8) as *const u32), entries[i].id);
                data[CURRENT / 8] = ptr;
                assert_eq!(game.selection(manager), i as u32);
                let text = &*(dictionary(0, entries[i].label) as *const Text);
                assert_eq!(text.methods, 42);
                assert_eq!(
                    CStr::from_ptr(text.string as *const _),
                    game.labels[i - 1].name.as_c_str()
                );
            }
            data[CURRENT / 8] = first;
            assert_eq!(game.selection(manager), 0);
            clear(manager);
            assert_eq!(data[TABLE / 8], &stock as *const _ as usize);
            assert_eq!(dictionary(0, game.labels[0].id), 0);
            for i in 1..=2 {
                drop(Box::from_raw(
                    data[LIST / 8 + i] as *mut [usize; STATION_BYTES / 8],
                ));
            }
        }
        assert_eq!(asset[15], 23);
    }
}
