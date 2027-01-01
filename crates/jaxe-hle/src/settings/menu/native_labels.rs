//! Display-only story labels for the supported title build.
//! The menu owns every row. Only the original string copier sees our temporary
//! buffer. There are no native pointers in the input or settings state.
use super::{labels::Browser, *};
use jaxe_loader::callhook::{self, Regs};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const MANUAL: usize = 15; // 15 itself is the autosave
const TITLE_CALL: usize = 0x2398104;
const ASSIGN: usize = 0xc1b970;

#[derive(Default)]
struct Slot {
    key: Option<String>,
    ambiguous: bool,
}

#[derive(Default)]
struct List {
    labels: BTreeMap<String, String>,
    slots: [Slot; MANUAL],
}

static LIVE: OnceLock<Mutex<List>> = OnceLock::new();
fn list() -> Option<std::sync::MutexGuard<'static, List>> {
    LIVE.get()?.lock().ok()
}

pub(crate) fn story_read(dir: &Path, name: &str) {
    let Some(mut rows) = list() else { return };
    let Some(provider) = dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
    else {
        return;
    };
    let Some(id) = name
        .strip_prefix("SARC")
        .filter(|v| v.len() == 4 && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return;
    };
    let Some(slot) = rows.slots.get_mut(id) else {
        return;
    };
    let key = format!("{provider}/{name}");
    if slot.key.as_ref().is_some_and(|k| k != &key) {
        slot.ambiguous = true;
    }
    slot.key = Some(key);
}

pub(super) fn changed(labels: &BTreeMap<String, String>) {
    if let Some(mut rows) = list() {
        rows.labels.clone_from(labels);
        println!("save labels    saved, reopen the list to refresh");
    }
}

thread_local! {
    static TITLE: RefCell<[u8; 128]> = const { RefCell::new([0; 128]) };
}

// SAFETY: the supported row builder stored its u32 slot ID eight bytes
// before the verified title assignment destination.
unsafe fn row(regs: &Regs) -> Option<(usize, &[u8])> {
    if regs.rcx < 8 || regs.rdx == 0 {
        return None;
    }
    let id = unsafe { ((regs.rcx - 8) as *const u32).read_unaligned() } as usize;
    if id >= MANUAL {
        return None;
    }
    let text = unsafe { CStr::from_ptr(regs.rdx as *const _) }.to_bytes();
    (!text.is_empty() && text.len() < 128).then_some((id, text))
}

unsafe extern "C" fn title(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    let Some((id, original)) = (unsafe { row(regs) }) else {
        return;
    };
    let Some(rows) = list() else { return };
    let slot = &rows.slots[id];
    let Some(key) = slot.key.as_ref().filter(|_| !slot.ambiguous) else {
        return;
    };
    let Some(alias) = rows
        .labels
        .get(key)
        .filter(|s| !s.is_empty() && s.len() + 3 + original.len() < 128)
    else {
        return;
    };
    // The native assignment takes a copy before returning.
    let ptr = TITLE.with_borrow_mut(|text| {
        let end = alias.len() + 3;
        text[..alias.len()].copy_from_slice(alias.as_bytes());
        text[alias.len()..end].copy_from_slice(b" - ");
        text[end..end + original.len()].copy_from_slice(original);
        text[end + original.len()] = 0;
        text.as_ptr() as u64
    });
    regs.rdx = ptr;
    tracing::info!(slot = id, "save labels: row");
}

/// # Safety
/// The original image is mapped at base. No title thread runs yet.
pub unsafe fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3
        || std::env::var_os("JAXE_NATIVE_SAVE_LABELS").is_some_and(|v| v == "0")
    {
        return;
    }
    let Some(path) = state()
        .as_ref()
        .map(|s| crate::modules::xgamesave::sessions::settings(&s.path).with_file_name("slot-labels.ini"))
    else {
        return;
    };
    let Ok(labels) = Browser::read_labels(&path) else {
        return;
    };
    if let Err(e) = unsafe { callhook::redirect_call(base + TITLE_CALL, base + ASSIGN, title) } {
        tracing::warn!("save labels: {e}");
        return;
    }
    let _ = LIVE.set(Mutex::new(List {
        labels,
        ..List::default()
    }));
    println!("save labels    native menu enabled");
}

fn focused() -> Option<String> {
    LIVE.get()?;
    let id = crate::mousehook::manual_load_slot()?;
    let rows = list()?;
    let slot = rows.slots.get(id)?;
    slot.key.clone().filter(|_| !slot.ambiguous)
}

pub(super) fn open(s: &mut State, keys: &[u8]) -> bool {
    let Some(key) = focused() else {
        if LIVE.get().is_some() {
            println!("save labels    F2 without an active manual Load slot");
        }
        return false;
    };
    let Ok(browser) = Browser::open(&s.path) else {
        return false;
    };
    let Some(i) = browser
        .slots
        .iter()
        .position(|v| v.key == key && !v.title.is_empty())
    else {
        return false;
    };
    if focused().as_ref() != Some(&key) {
        return false;
    }
    s.menu.labels = browser;
    s.menu.edit = Some(i);
    s.menu.open = true;
    s.menu.native_prompt = true;
    super::super::set_menu_open(true);
    shortcuts::slot_prompt(s, i, keys);
    show_prompt(s);
    println!("save labels    F2 editor opened");
    true
}

pub(super) fn show_prompt(s: &State) {
    let Some(i) = s.menu.edit else { return };
    let slot = &s.menu.labels.slots[i];
    let title: String = slot.title.chars().take(32).collect();
    overlay::show(Panel {
        columns: 80,
        rows: vec![
            row_line(
                Band::Head,
                jaxe_core::i18n::text("menu.slots.label"),
                Tone::Heading,
            ),
            row_line(Band::Plain, &format!("{}   {title}", slot.name), Tone::Text),
            row_line(
                Band::Plain,
                s.menu.note.as_deref().unwrap_or_default(),
                Tone::Text,
            ),
        ],
    });
}
fn row_line(b: Band, text: &str, tone: Tone) -> Row {
    super::row(b, vec![span(2, text.to_owned(), tone)])
}

#[test]
fn native_f2_reads_the_live_details_after_rebuild_and_preserves_the_save() {
    use crate::modules::xgamesave::slots;
    use std::{fs, path::PathBuf};
    const CHILD: &str = "JAXE_TEST_NATIVE_SLOT";
    let Some(dir) = std::env::var_os(CHILD) else {
        for setting in [None, Some("0"), Some("1")] {
            let dir = std::env::temp_dir().join(format!("jaxe-native-slot-{}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", "settings::menu::native_labels::native_f2_reads_the_live_details_after_rebuild_and_preserves_the_save", "--nocapture"])
                .env(CHILD, &dir)
                .env("JAXE_MNK_BINDINGS", dir.join("bindings.ini"))
                .env_remove("JAXE_NATIVE_SAVE_LABELS");
            if let Some(value) = setting {
                child.env("JAXE_NATIVE_SAVE_LABELS", value);
            }
            let out = child.output().unwrap();
            fs::remove_dir_all(dir).unwrap();
            let log = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && log.contains("1 passed"),
                "JAXE_NATIVE_SAVE_LABELS={setting:?} {log} {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        return;
    };
    let dir = PathBuf::from(dir);
    let path = dir.join("settings.ini");
    let original = slots::fixture(&dir);
    let data = fs::read(original.join("v2/0")).unwrap();
    crate::settings::load(path.clone());
    let comp = crate::mousehook::test_native_save_menu();
    // Synthetic row and details destinations have the same relative ID field.
    let mut entry = [0u64; 2];
    let regs = |dst: &mut [u64; 2], id: u32, text: &CStr| {
        dst[0] = u64::from(id);
        let mut r: Regs = unsafe { std::mem::zeroed() };
        r.rcx = std::ptr::addr_of_mut!(dst[1]) as u64;
        r.rdx = text.as_ptr() as u64;
        r
    };
    let name = c"Mission (35%)";
    let mut r = regs(&mut entry, 1, name);
    unsafe { title(&mut r) };
    assert_eq!(r.rdx, name.as_ptr() as u64);
    // Exercise the real startup gate and destination check in the child.
    // The test only inspects the synthetic call site. No title code runs.
    let mut image = vec![0u8; TITLE_CALL + 5];
    let base = image.as_mut_ptr() as usize;
    let hash = jaxe_game::KNOWN_BUILDS[0].blake3;
    // SAFETY: the image covers both offsets and belongs to this test.
    unsafe { install(hash, base) };
    assert!(LIVE.get().is_none(), "unexpected call site");
    image[TITLE_CALL] = 0xe8;
    image[TITLE_CALL + 1..]
        .copy_from_slice(&((ASSIGN as i32) - (TITLE_CALL as i32 + 5)).to_le_bytes());
    // SAFETY: same private image with a synthetic call to the expected target.
    unsafe { install("unknown", base) };
    assert!(LIVE.get().is_none(), "unsupported build");
    assert!(callhook::is_call_to(
        &image[TITLE_CALL..],
        base + TITLE_CALL,
        base + ASSIGN
    ));
    // SAFETY: the same private image is still mapped and idle.
    unsafe { install(hash, base) };
    let unchanged = callhook::is_call_to(&image[TITLE_CALL..], base + TITLE_CALL, base + ASSIGN);
    if std::env::var("JAXE_NATIVE_SAVE_LABELS").as_deref() == Ok("0") {
        assert!(unchanged && LIVE.get().is_none());
        assert!(!input_with_keys(0, true, &[0x71]));
        assert_eq!(Browser::open(&path).unwrap().slots.len(), 2);
        return;
    }
    assert!(
        LIVE.get().is_some() && !unchanged,
        "native Load editor should be installed"
    );
    story_read(&original, "SARC0001");
    unsafe { title(&mut r) };
    let tap = |held, vk| {
        let consumed = input_with_keys(held, true, &[vk]);
        input_with_keys(0, false, &[]);
        consumed
    };
    for (field, invalid) in [
        (0x2d8, 15),
        (0x310, 0),
        (0x310, 0x101),
        (0x38, 0x10000),
        (0x2a0, 0),
        (0x20, 0),
    ] {
        let prev = std::mem::replace(&mut comp[field / 8], invalid);
        assert!(!tap(0, 0x71));
        comp[field / 8] = prev;
    }
    assert_eq!(focused().as_deref(), Some("default/SARC0001"));
    assert!(tap(0, 0x71));
    assert!(state().as_ref().unwrap().menu.native_prompt);
    assert!(tap(0, b'Z'));
    assert!(tap(BACK, 0x1b));
    assert!(!is_open() && !dir.join("slot-labels.ini").exists());
    assert!(tap(0, 0x71));
    for vk in b"BEACH RUN" {
        assert!(tap(0, *vk))
    }
    assert!(tap(CONFIRM, 0x0d));
    assert!(!is_open());
    assert_eq!(Browser::open(&path).unwrap().label(0), "BEACH RUN");
    let result = |id, text: &CStr| {
        let mut entry = [0u64; 2];
        let mut r = regs(&mut entry, id, text);
        unsafe {
            title(&mut r);
            CStr::from_ptr(r.rdx as *const _)
        }
        .to_owned()
    };
    assert_eq!(result(1, name).as_c_str(), c"BEACH RUN - Mission (35%)");
    for id in [0, 2, 15, u32::MAX] {
        assert_eq!(result(id, name).as_c_str(), name)
    }
    assert!(tap(0, 0x71));
    for _ in 0..9 {
        assert!(tap(0, 8))
    }
    assert!(tap(CONFIRM, 0x0d));
    assert_eq!(result(1, name).as_c_str(), name);
    assert!(fs::read(dir.join("slot-labels.ini")).unwrap().is_empty());
    assert!(focused().is_some());
    comp[0x38 / 8] = 0x10000;
    assert!(!tap(0, 0x71));
    comp[0x38 / 8] = 0x20000;
    crate::mousehook::check_pause_action(true);
    crate::modules::gameinput::check_movement_after_prompts();
    story_read(&dir.join("other/SARC0001"), "SARC0001");
    assert!(focused().is_none());
    assert_eq!(fs::read(original.join("v2/0")).unwrap(), data);
    assert_eq!(fs::read(original.join("v2/1")).unwrap(), b"original");
}
