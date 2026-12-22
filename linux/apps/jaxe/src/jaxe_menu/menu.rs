//! The title's own pages: its pause menu's Store row, which leads nowhere here, becomes Quit to Desktop, and the
//! CONTROL SCHEME page asks for the button prompts of the pad in hand. Frame generation rests while a menu is open.

#![allow(unsafe_code, non_snake_case)]

use super::hook::{hook_inline_n, hook_vtable_slot, read32, read64, rva_if_image};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

const VT_FWUI_PAGE_RVA: usize = 0x61a1ac0;
const SLOT_PAGE_ON_ATTACH: usize = 26; // +0xd0
const FN_PAGE_ON_ATTACH_RVA: usize = 0x5949b30;
const SLOT_PAGE_ON_DETACH: usize = 51; // +0x198
const FN_PAGE_ON_DETACH_RVA: usize = 0x22bc450;

const VT_FWUI_LIST_ITEM_RVA: usize = 0x6310470;
const VT_FWUI_TEXT_RVA: usize = 0x61a2c90;
const VT_COMP_BEHAVIOR_RVA: usize = 0x61bed90;
const FN_TRIGGER_FLOW_ACTION_RVA: usize = 0x230bb90;

const PAUSE_PAGE_ID: u64 = 0xf513ba6d_770f1a11;
/// The settings page, opened on its CONTROL SCHEME tab (the controller diagram).
const SETTINGS_PAGE_ID: u64 = 0xea876174_2e95ba1e;
const MAP_PAGE_ID: u64 = 0x9273ee38_8646b488;
const STORE_ITEM_ID: u64 = 0x557529ee_770f1a11;

const ACCEPT_COMP_HASH: u32 = 0xc427433c;
/// The event the row sends instead of its own ("QUIT").
const QUIT_EVENT_HASH: u32 = 0x51554954;
const QUIT_LABEL: &[u8] = b"Quit to Desktop\0";

static ORIG_PAGE_ON_ATTACH: AtomicUsize = AtomicUsize::new(0);
static ORIG_PAGE_ON_DETACH: AtomicUsize = AtomicUsize::new(0);
static ORIG_TRIGGER_FLOW: AtomicUsize = AtomicUsize::new(0);
/// The text node of the Store row while the pause menu is attached.
static QUIT_TEXT_NODE: AtomicUsize = AtomicUsize::new(0);

/// What text node `node` shows instead of the title's text.
pub(super) fn label_of(node: usize) -> Option<&'static [u8]> {
    (node != 0 && node == QUIT_TEXT_NODE.load(Ordering::Acquire)).then_some(QUIT_LABEL)
}

/// The children of an attached `node` that name it as their parent. `+0x16c` (count) and `+0x170` (array) are a child
/// array only on containers: fwuiText's draw reads `+0x168` as a pointer, so on a text node they read a pointer's high
/// half as a count and walk into other rows. Attaching a child writes its parent to the child's `+0x70` (`+0x669d40`),
/// which no node reached that way carries.
fn children(node: usize) -> Vec<usize> {
    let count = read32(node + 0x16c).unwrap_or(0) as usize;
    let array = read64(node + 0x170).unwrap_or(0);
    if count > 64 || array < 0x10000 {
        return Vec::new();
    }
    (0..count)
        .filter_map(|i| read64(array + i * 8).filter(|&child| child >= 0x10000))
        .filter(|&child| read64(child + 0x70) == Some(node))
        .collect()
}

/// The first node under `root` with the vtable `vt`, and the id `id` when one is given.
fn find_node(root: usize, vt: usize, id: Option<u64>, depth: usize, visited: &mut usize) -> Option<usize> {
    if root < 0x10000 || *visited >= 512 {
        return None;
    }
    *visited += 1;
    if read64(root).and_then(rva_if_image) == Some(vt) && id.is_none_or(|id| read64(root + 0x80) == Some(id as usize)) {
        return Some(root);
    }
    if depth == 0 {
        return None;
    }
    children(root).into_iter().find_map(|child| find_node(child, vt, id, depth - 1, visited))
}

/// The component of `item` that sends its event when it is chosen.
fn accept_behavior(item: usize) -> Option<usize> {
    let bag = read64(item + 0x78).filter(|&bag| bag >= 0x10000)?;
    let array = read64(bag).filter(|&array| array >= 0x10000)?;
    let count = (read32(bag + 8)? & 0xffff) as usize;
    (0..count.min(32)).filter_map(|i| read64(array + i * 8).filter(|&comp| comp >= 0x10000)).find(|&comp| {
        read64(comp).and_then(rva_if_image) == Some(VT_COMP_BEHAVIOR_RVA) && read32(comp + 0x38) == Some(ACCEPT_COMP_HASH)
    })
}

/// Turns the Store row of the attached pause menu into Quit to Desktop; the row stays as it is unless all of it is found.
fn take_store_row(page: usize) {
    let row = find_node(page, VT_FWUI_LIST_ITEM_RVA, Some(STORE_ITEM_ID), 12, &mut 0);
    let parts = row.and_then(|row| Some((find_node(row, VT_FWUI_TEXT_RVA, None, 8, &mut 0)?, accept_behavior(row)?)));
    let Some((text, accept)) = parts else {
        super::log(&format!("menu: the pause menu's Store row is not as expected (row {row:x?}), so it stays"));
        return;
    };
    // SAFETY: `accept` is the row's own component, found by its vtable and hash just above; the event it sends is at +0x78.
    unsafe { std::ptr::write_volatile((accept + 0x78) as *mut u32, QUIT_EVENT_HASH) };
    QUIT_TEXT_NODE.store(text, Ordering::Release);
    tracing::debug!(target: "jaxe_menu", "the pause menu's Store row {row:x?} is Quit to Desktop");
}

/// Tells the pacing whether one of the title's still menus is open. `attached` is the id of a page that came, None when it left.
fn pace_page(page: usize, attached: Option<u64>) {
    static OPEN: jaxe_probe::Mutex<[usize; 3]> = jaxe_probe::Mutex::new([0; 3]);
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if step_pages(&mut open, page, attached) {
        jaxe_gpu::pacing::policy().set_menu_open(open.iter().any(|&page| page != 0));
    }
}

/// Whether that opened the first of the still menus or closed the last.
fn step_pages(open: &mut [usize; 3], page: usize, attached: Option<u64>) -> bool {
    let before = open.iter().any(|&page| page != 0);
    match attached {
        Some(id) => {
            if let Some(at) = [PAUSE_PAGE_ID, MAP_PAGE_ID, SETTINGS_PAGE_ID].iter().position(|&still| still == id) {
                open[at] = page;
            }
        }
        None => open.iter_mut().filter(|slot| **slot == page).for_each(|slot| *slot = 0),
    }
    before != open.iter().any(|&page| page != 0)
}

unsafe extern "win64" fn hk_page_on_attach(page: usize) {
    let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(ORIG_PAGE_ON_ATTACH.load(Ordering::Acquire)) };
    orig(page);
    let id = read64(page + 0x80).unwrap_or(0) as u64;
    tracing::info!(target: "jaxe_menu", id = format_args!("{id:#018x}"), page = format_args!("{page:#x}"), "page attached to the tree");
    pace_page(page, Some(id));
    match id {
        SETTINGS_PAGE_ID => rico::prompts::set_control_scheme_page(true),
        // Not without the hook that answers the row's event.
        PAUSE_PAGE_ID if ORIG_TRIGGER_FLOW.load(Ordering::Acquire) != 0 => take_store_row(page),
        _ => {}
    }
}

unsafe extern "win64" fn hk_page_on_detach(page: usize) {
    pace_page(page, None);
    match read64(page + 0x80).unwrap_or(0) as u64 {
        SETTINGS_PAGE_ID => rico::prompts::set_control_scheme_page(false),
        PAUSE_PAGE_ID => QUIT_TEXT_NODE.store(0, Ordering::Release),
        _ => {}
    }
    let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(ORIG_PAGE_ON_DETACH.load(Ordering::Acquire)) };
    orig(page);
}

unsafe extern "win64" fn hk_trigger_flow_action(hash: *const u32, flow: *const c_void, flags: u32) -> u32 {
    // SAFETY: the title passes the hash of the event by reference, or null.
    if !hash.is_null() && unsafe { *hash } == QUIT_EVENT_HASH {
        if flags & 0x48 != 0 {
            super::log("menu: Quit to Desktop chosen in the pause menu");
            super::f10::ask_quit();
        }
        return 1;
    }
    let orig: extern "win64" fn(*const u32, *const c_void, u32) -> u32 =
        unsafe { std::mem::transmute(ORIG_TRIGGER_FLOW.load(Ordering::Acquire)) };
    orig(hash, flow, flags)
}

/// Watches the title's pages come and go.
pub fn install_pages(base: usize) {
    let detach = hook_vtable_slot(
        "fwuiPage::OnDetachFromTree",
        base + VT_FWUI_PAGE_RVA,
        SLOT_PAGE_ON_DETACH,
        base + FN_PAGE_ON_DETACH_RVA,
        hk_page_on_detach as *const () as usize,
        &ORIG_PAGE_ON_DETACH,
    );
    // Without it a menu that left would count as open, and a row taken over would keep a stale text node.
    if detach {
        hook_vtable_slot(
            "fwuiPage::OnAttachToTree",
            base + VT_FWUI_PAGE_RVA,
            SLOT_PAGE_ON_ATTACH,
            base + FN_PAGE_ON_ATTACH_RVA,
            hk_page_on_attach as *const () as usize,
            &ORIG_PAGE_ON_ATTACH,
        );
    }
}

pub fn install(base: usize, cave_cursor: &mut usize) {
    hook_inline_n(
        "TriggerFlowAction",
        base + FN_TRIGGER_FLOW_ACTION_RVA,
        &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
        hk_trigger_flow_action as *const () as usize,
        &ORIG_TRIGGER_FLOW,
        cave_cursor,
    );
    install_pages(base);
    super::ultrawide::install(base, cave_cursor);
    super::engine::install(base);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_generation_rests_from_the_first_still_menu_to_the_last() {
        let mut open = [0; 3];
        assert!(!step_pages(&mut open, 9, Some(STORE_ITEM_ID)), "another page");
        assert!(step_pages(&mut open, 1, Some(PAUSE_PAGE_ID)));
        assert!(!step_pages(&mut open, 2, Some(MAP_PAGE_ID)), "the map over the pause menu");
        assert!(!step_pages(&mut open, 9, None), "a page that was never counted");
        assert!(!step_pages(&mut open, 1, None), "the map is still open");
        assert!(step_pages(&mut open, 2, None));
        assert_eq!(open, [0; 3]);
    }
}
