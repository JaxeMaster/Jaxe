//! ABI v1.6 `pause_menu`: whose row of the title's pause menu a UI node is. Jaxe's menu
//! code reports its own rows (the Jaxe and Exit Game rows it adds, and the Store row it
//! hides) while the pause page is up; mods claim other rows until the page closes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use jaxe_mod::pause::{PAUSE_ROW_HOST, PAUSE_ROW_OTHER, PAUSE_ROW_THIS, PAUSE_ROW_TITLE, PauseMenuApi};

/// The Jaxe row, the Exit Game row and the Store row; 0 for none.
static HOST_ROWS: [AtomicUsize; 3] = [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)];
static PAGE_OPEN: AtomicBool = AtomicBool::new(false);
/// Claimed row -> the claiming mod.
static CLAIMS: LazyLock<Mutex<HashMap<usize, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn claims() -> std::sync::MutexGuard<'static, HashMap<usize, usize>> {
    CLAIMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The pause page attached: a new page, so no claims carry over.
pub fn page_attached() {
    let mut claims = claims();
    claims.clear();
    PAGE_OPEN.store(true, Ordering::Release);
}

/// Jaxe's rows on the page now; 0 for a row it does not have (yet).
pub fn set_host_rows(jaxe: usize, exit: usize, store: usize) {
    for (slot, node) in HOST_ROWS.iter().zip([jaxe, exit, store]) {
        slot.store(node, Ordering::Release);
    }
}

/// The pause page closed: its rows and every claim on them are gone.
pub fn page_detached() {
    let mut claims = claims();
    PAGE_OPEN.store(false, Ordering::Release);
    set_host_rows(0, 0, 0);
    claims.clear();
}

/// The rows reported now: Jaxe, Exit Game, Store; and whether the page is up.
pub fn reported() -> ([usize; 3], bool) {
    (HOST_ROWS.each_ref().map(|slot| slot.load(Ordering::Acquire)), PAGE_OPEN.load(Ordering::Acquire))
}

/// Drops every claim of `owner` (a mod that closed).
pub(super) fn release_owner(owner: usize) {
    claims().retain(|_, claimant| *claimant != owner);
}

fn is_host_row(row: usize) -> bool {
    HOST_ROWS.iter().any(|slot| slot.load(Ordering::Acquire) == row)
}

/// `PAUSE_ROW_*` of `row` as `owner` sees it.
pub(super) fn row_owner(owner: usize, row: usize) -> u32 {
    if row == 0 || !PAGE_OPEN.load(Ordering::Acquire) {
        return PAUSE_ROW_TITLE;
    }
    if is_host_row(row) {
        return PAUSE_ROW_HOST;
    }
    match claims().get(&row) {
        Some(&claimant) if claimant == owner => PAUSE_ROW_THIS,
        Some(_) => PAUSE_ROW_OTHER,
        None => PAUSE_ROW_TITLE,
    }
}

/// Claims `row` for `owner` until the page closes; false for no row, no open page, Jaxe's
/// rows or another mod's claim.
pub(super) fn claim_row(owner: usize, row: usize) -> bool {
    if row == 0 || owner == 0 {
        return false;
    }
    let mut claims = claims();
    if !PAGE_OPEN.load(Ordering::Acquire) || is_host_row(row) {
        return false;
    }
    *claims.entry(row).or_insert(owner) == owner
}

/// # Safety
/// `ctx` must be the mod's pinned context address, live for every copy of the table.
pub(super) unsafe fn api(ctx: usize) -> PauseMenuApi {
    PauseMenuApi { ctx, row_owner: row_owner_ffi, claim_row: claim_row_ffi }
}

unsafe extern "C" fn row_owner_ffi(ctx: usize, row: usize) -> u32 {
    row_owner(ctx, row)
}

unsafe extern "C" fn claim_row_ffi(ctx: usize, row: usize) -> bool {
    // SAFETY: the host passes the mod's pinned `ModContext` as `ctx`; a closed mod's is retired.
    (unsafe { super::mod_ctx(ctx) }).is_some() && claim_row(ctx, row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_rows_and_claims_answer_per_mod_until_the_page_closes() {
        let (me, other) = (0x1000, 0x2000);
        let (jaxe, exit, store, title_row, claimed) = (0xa0, 0xb0, 0xc0, 0xd0, 0xe0);

        // No page: nothing is anyone's, and nothing can be claimed.
        page_detached();
        assert!(!claim_row(me, title_row));
        assert_eq!(row_owner(me, title_row), PAUSE_ROW_TITLE);

        page_attached();
        set_host_rows(jaxe, exit, store);
        assert!(claim_row(other, claimed));
        for (row, want_me, want_claim) in [
            (0, PAUSE_ROW_TITLE, false),
            (jaxe, PAUSE_ROW_HOST, false),
            (exit, PAUSE_ROW_HOST, false),
            (store, PAUSE_ROW_HOST, false),
            (claimed, PAUSE_ROW_OTHER, false),
            (title_row, PAUSE_ROW_TITLE, true),
        ] {
            assert_eq!(row_owner(me, row), want_me, "row {row:#x} before claiming");
            assert_eq!(claim_row(me, row), want_claim, "claiming {row:#x}");
        }
        assert_eq!(row_owner(me, title_row), PAUSE_ROW_THIS);
        assert_eq!(row_owner(other, title_row), PAUSE_ROW_OTHER);
        assert_eq!(row_owner(other, claimed), PAUSE_ROW_THIS);
        assert!(claim_row(me, title_row), "claiming its own row again is fine");

        // A mod that closes lets go of its rows.
        release_owner(other);
        assert_eq!(row_owner(me, claimed), PAUSE_ROW_TITLE);

        // Closing the page drops host rows and claims.
        page_detached();
        assert_eq!(row_owner(me, jaxe), PAUSE_ROW_TITLE);
        page_attached();
        assert_eq!(row_owner(me, jaxe), PAUSE_ROW_TITLE, "the next page reports its own rows");
        assert_eq!(row_owner(me, title_row), PAUSE_ROW_TITLE, "no claim carries over");
        page_detached();
    }
}
