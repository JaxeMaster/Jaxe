//! Handle the pause menu activation before the title constructs its network page.
use super::*;

static PAUSE_BASE: AtomicUsize = AtomicUsize::new(0);
static OVERRIDE: LazyLock<Option<(usize, usize)>> = LazyLock::new(|| {
    let v = std::env::var("JAXE_STORE_ENTRY").ok()?;
    let (i, n) = v.split_once('/')?;
    Some((i.trim().parse().ok()?, n.trim().parse().ok()?))
});
static LABEL: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let mut text = quit_label().into_bytes();
    text.push(0);
    text
});

pub fn configure(hash: &str, base: usize) {
    if hash == jaxe_game::KNOWN_BUILDS[0].blake3
        && std::env::var_os("JAXE_STORE_QUIT").is_none_or(|v| v != "0")
        && READ_BASE.load(Ordering::Acquire) == base
    {
        PAUSE_BASE.store(base, Ordering::Release);
        println!("pause menu     quit input enabled");
    }
}

/// Read the active list on a fresh gamepad A, mouse click or keyboard
/// confirm. The title must never begin a Store transition for this press.
/// Returning success from its HUD open routine left movement locked on cancel.
pub(crate) fn take_pause_quit() -> bool {
    let base = PAUSE_BASE.load(Ordering::Acquire);
    if base == 0 || crate::settings::menu_open() {
        return false;
    }
    let Some(mgr) = pointer(base + UI_HUD_MGR) else {
        return false;
    };
    if selected_pause_item(base, mgr) != Some(0x557529ee) {
        return false;
    }
    crate::settings::ask_quit();
    println!("pause menu     consumed Quit press before Store activation");
    true
}

fn selected_pause_item(base: usize, mgr: usize) -> Option<u32> {
    let comp = hud_component(mgr, HUD_PAUSE_MENU)?;
    if ui_id(comp + 0x38)? & 0x00ff_ffff != 0x20000 || ui_id(comp + 0x34)? & 3 == 1 {
        return None;
    }
    let page = top_page(comp)?;
    if ui_id(page + 8)? != 0x43a623f2 || ui_word(page + 0x30)? != base + 0x619e180 {
        return None;
    }
    let focus = page + 0x30;
    let n = ui_id(focus + 0x5c)? as usize;
    if !(1..=64).contains(&n) {
        return None;
    }
    let layer = pointer(pointer(focus + 0x60)? + (n - 1) * 8)?;
    if ui_id(layer + 0x2c)? != 1 {
        return None;
    }
    let wrapper = pointer(pointer(layer + 0x30)?)?;
    let list = pointer(wrapper)?;
    if ui_id(wrapper + 8)? & 0xff != 0
        || ui_word(list)? != base + 0x61b9f10
        || ui_id(pointer(list + 0x48)? + 0x20)? & 0xff == 0
    {
        return None;
    }
    let widget = pointer(pointer(list + 0x30)? + 0x10)?;
    if ui_word(widget)? != base + 0x631ad00 || ui_id(widget + 0x84)? != 0x10e9604e {
        return None;
    }
    let index = ui_id(list + 0x1a0)? as usize;
    let count = ui_id(widget + 0x16c)? as usize;
    if count > 64 || index >= count {
        return None;
    }
    let item = pointer(pointer(widget + 0x170)? + 8 * index)?;
    ui_id(item + 0x84)
}

pub(super) fn refresh_label(base: usize, now: u64) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(entry) = *OVERRIDE {
        rename_store_entry(now, entry);
    } else if PAUSE_BASE.load(Ordering::Acquire) == base && now >= NEXT.load(Ordering::Relaxed) {
        NEXT.store(now.saturating_add(2_000_000), Ordering::Relaxed);
        let slot = RENAMED_SLOT.load(Ordering::Relaxed) as usize;
        if slot == 0 || ui_word(slot) != Some(LABEL.as_ptr() as usize) {
            rename(base);
        }
    }
}

const RESOURCE: u32 = 0xdb98_2272;
const KEY: u32 = 0x487e_79d9;

fn pointer(at: usize) -> Option<usize> {
    ui_word(at).filter(|p| ptr_ok(*p as u64))
}

// The localized resource uses groups of 16 control bytes followed by 16
// (key, padding, record) pairs. The text's array index varies by language.
fn store_record(pool: usize, vtable: usize) -> Option<usize> {
    let slots = pointer(pool + 0x38)?;
    let count = ui_id(pool + 0x44)? as usize;
    if ui_id(pool + 0x40)? != 16 || !(1..=8192).contains(&count) {
        return None;
    }
    let bytes = read_own(slots, count * 16)?;
    let entry = bytes
        .chunks_exact(16)
        .find(|e| e[8..12] == RESOURCE.to_le_bytes())?;
    let owner = usize::from_le_bytes(entry[..8].try_into().ok()?);
    if !ptr_ok(owner as u64) {
        return None;
    }
    let table = pointer(owner)?;
    let n = ui_id(table)? as usize;
    if !n.is_power_of_two() || n > 65536 {
        return None;
    }
    let group = (KEY as usize >> 7) & (n - 1);
    let at = pointer(table + 8)? + group * 0x110;
    let data = read_own(at, 0x110)?;
    for (i, pair) in data[16..].chunks_exact(16).enumerate() {
        if data[i] < 128 && pair[..4] == KEY.to_le_bytes() {
            let record = usize::from_le_bytes(pair[8..].try_into().ok()?);
            if ptr_ok(record as u64) && record.is_multiple_of(8) && ui_word(record)? == vtable {
                return Some(record);
            }
        }
    }
    None
}

fn rename(base: usize) -> bool {
    let Some(record) = store_record(base + 0xab44380, base + 0x6501a20) else {
        return false;
    };
    let ok = replace_text(record, base + 0x6501a20);
    if ok {
        RENAMED_SLOT.store((record + 8) as u64, Ordering::Relaxed);
    }
    ok
}

fn replace_text(record: usize, vtable: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery,
    };
    let slot = record + 8;
    let Some(old) = ui_word(slot) else {
        return false;
    };
    let ours = LABEL.as_ptr() as usize;
    if old == ours {
        return true;
    }
    if old < 0x10000 || old >> 47 != 0 {
        return false;
    }
    // Verify a short menu string and a writable private record before publishing
    // the process-lifetime text. A stale record must not replace another label.
    let short = read_own(old, 49).and_then(|b| b.iter().position(|v| *v == 0));
    if !matches!(short, Some(1..=48)) {
        return false;
    }
    // SAFETY: query this process into a correctly sized local.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe {
        VirtualQuery(
            slot as *const _,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    } == 0
        || info.State != MEM_COMMIT
        || info.Type != MEM_PRIVATE
        || info.Protect != PAGE_READWRITE
        || ui_word(record) != Some(vtable)
    {
        return false;
    }
    // SAFETY: validated aligned pointer in the supported table, retained by the
    // active UI. Only replace the same string, never mutate its bytes.
    let ok = unsafe { &*(slot as *const AtomicUsize) }
        .compare_exchange(old, ours, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok();
    if ok {
        println!("pause menu     replaced localized Store label");
    }
    ok
}

#[cfg(test)]
#[test]
fn localized_store_uses_key_and_record_type_instead_of_position_or_count() {
    const VT: usize = 0x1234_5678;
    let mut name = [0u8; 64];
    name[..5].copy_from_slice(b"Store");
    let mut record = [VT, name.as_ptr() as usize];
    let other = [VT, name.as_ptr() as usize];
    let mut buckets = vec![0u64; 4096 * 34];
    let i = ((KEY as usize >> 7) & 4095) * 34;
    buckets[i + 2] = (KEY - 1) as u64;
    buckets[i + 3] = other.as_ptr() as u64;
    buckets[i + 12] = KEY as u64;
    buckets[i + 13] = record.as_mut_ptr() as u64;
    let mut table = [4096u64 | (36888 << 32), buckets.as_ptr() as u64];
    let owner = table.as_mut_ptr() as usize;
    let mut slots = [
        0usize,
        0,
        std::ptr::from_ref(&owner) as usize,
        RESOURCE as usize,
    ];
    let mut pool = [0usize; 9];
    pool[7] = slots.as_mut_ptr() as usize;
    pool[8] = 16 | (2 << 32);
    let at = pool.as_ptr() as usize;
    assert_eq!(store_record(at, VT + 1), None);
    let addr = store_record(at, VT).unwrap();
    assert_eq!(addr, record.as_ptr() as usize);
    assert!(replace_text(addr, VT));
    assert_eq!(record[1], LABEL.as_ptr() as usize);
    assert_eq!(other[1], name.as_ptr() as usize);
    table[0] = 4096 | (36828 << 32);
    std::hint::black_box(&table);
    assert_eq!(store_record(at, VT), Some(addr));
    buckets[i] = 0x80_u64 << (5 * 8);
    std::hint::black_box(&buckets);
    assert_eq!(store_record(at, VT), None);
    buckets[i] = 0;
    slots[3] = 0;
    std::hint::black_box((&buckets, &slots));
    assert_eq!(store_record(at, VT), None);
}

/// Isolated input tests own the runtime state. Recreate the two adjacent
/// rows observed in the pause menu and consume input through State::poll.
#[cfg(test)]
pub(crate) fn check_pause_action(mnk: bool) {
    let mut image = vec![0u64; (MENU_PAUSE + 16) / 8];
    let base = image.as_ptr() as usize;
    let old = READ_BASE.swap(base, Ordering::AcqRel);
    let active = [0usize, 0, 0, 0, 1];
    let mut quit = [0usize; 17];
    quit[16] = 0x557529ee << 32;
    let mut help = [0usize; 17];
    help[16] = 0x8f203e8d << 32;
    let items = [0, 0, quit.as_ptr() as usize, help.as_ptr() as usize];
    let mut widget = [0usize; 0x178 / 8];
    widget[0] = base + 0x631ad00;
    widget[0x80 / 8] = 0x10e9604e << 32;
    widget[0x168 / 8] = items.len() << 32;
    widget[0x170 / 8] = items.as_ptr() as usize;
    let holder = [0usize, 0, widget.as_ptr() as usize];
    let mut list = [0usize; 0x1a8 / 8];
    list[0] = base + 0x61b9f10;
    list[0x30 / 8] = holder.as_ptr() as usize;
    list[0x48 / 8] = active.as_ptr() as usize;
    list[0x1a0 / 8] = 3;
    let wrapper = [list.as_mut_ptr() as usize, 0];
    let wrappers = [wrapper.as_ptr() as usize];
    let layer = [0usize, 0, 0, 0, 0, 1 << 32, wrappers.as_ptr() as usize];
    let layers = [layer.as_ptr() as usize];
    let mut page = [0usize; 0x98 / 8];
    page[1] = 0x43a623f2;
    page[6] = base + 0x619e180;
    page[0x88 / 8] = 1 << 32;
    page[0x90 / 8] = layers.as_ptr() as usize;
    let pages = [page.as_ptr() as usize];
    let stack = [1usize << 32, pages.as_ptr() as usize];
    let mut comp = [
        0usize,
        0,
        0,
        0,
        stack.as_ptr() as usize,
        0,
        0x188 << 32,
        0x20000,
    ];
    let entry = [HUD_PAUSE_MENU as usize, comp.as_mut_ptr() as usize];
    let mgr = [0usize, 0, 0, 0, entry.as_ptr() as usize, 1];
    image[UI_HUD_MGR / 8] = mgr.as_ptr() as u64;
    let at = mgr.as_ptr() as usize;
    configure("other", base);
    assert_eq!(PAUSE_BASE.load(Ordering::Acquire), 0);
    configure(jaxe_game::KNOWN_BUILDS[0].blake3, base);
    assert_eq!(selected_pause_item(base, at), Some(0x8f203e8d));
    assert!(!take_pause_quit());
    list[0x1a0 / 8] = 4;
    std::hint::black_box(&list);
    assert_eq!(selected_pause_item(base, at), None);
    list[0x1a0 / 8] = 2;
    comp[7] = 0x20001;
    std::hint::black_box((&list, &comp));
    assert_eq!(selected_pause_item(base, at), None);
    comp[7] = 0x20000;
    std::hint::black_box((&list, &comp, &image));
    assert_eq!(selected_pause_item(base, at), Some(0x557529ee));
    let enabled = std::env::var("JAXE_STORE_QUIT").as_deref() != Ok("0");
    gameinput::check_pause_press(mnk, enabled);
    // A subsequent Help press must still reach the game.
    list[0x1a0 / 8] = 3;
    std::hint::black_box(&list);
    gameinput::check_pause_press(mnk, false);
    PAUSE_BASE.store(0, Ordering::Release);
    READ_BASE.store(old, Ordering::Release);
    std::hint::black_box((
        &image, &mgr, &entry, &comp, &list, &widget, &stack, &page, &items,
    ));
}
