//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `jaxe_gpu::overlay`.
//!
//! Its fourth page, HUD, sets what the F9 panel (`jaxe_gpu::overlay::perf`) shows: its state, and each of its
//! parts on or off (kept in hud.ini beside the settings file); the panel resizes to what is left.

use std::time::{Duration, Instant};

use jaxe_game::settings::{Page, Target, When};
use jaxe_gpu::overlay::{self, Band, Panel, Row, Span, Tone, perf};

use crate::modules::gameinput::mnk;
use crate::modules::gameinput::padcfg;

use super::{Pick, QUEUED, State, file, save, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Not the menu's: F7 switches the `first_person` option, menu open or not.
pub const FIRST_PERSON: u32 = 0x200;

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 34;
const WHEN_AT: u16 = 60;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 2;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

const PAGE_COUNT: usize = 5;
const TAB_PICTURE: usize = 0;
const TAB_CONTROLS: usize = 1;
const TAB_UNTESTED: usize = 2;
const TAB_HUD: usize = 3;
const TAB_PAD: usize = 4;
/// The pages' names in the title row, as translation keys.
const TAB_NAMES: [&str; PAGE_COUNT] = [
    "menu.tab.picture",
    "menu.tab.controls",
    "menu.tab.untested",
    "menu.tab.hud",
    "menu.tab.pad",
];

/// Rows of the `HUD` tab: the F9 panel's state, each of its parts, and all of them back on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudRow {
    Mode,
    Item(usize),
    ShowAll,
}

fn hud_rows() -> Vec<HudRow> {
    let mut rows = vec![HudRow::Mode];
    rows.extend((0..perf::ITEMS.len()).map(HudRow::Item));
    rows.push(HudRow::ShowAll);
    rows
}

/// The F9 panel's states in the order the HUD tab offers them (`perf::state`'s numbers) and their names' keys.
const HUD_MODES: [(u32, &str); 4] = [
    (1, "menu.hud.mode.compact"),
    (2, "menu.hud.mode.full"),
    (3, "menu.hud.mode.fps"),
    (0, "menu.hud.mode.hidden"),
];

/// Native mouse sensitivity presets offered in `F10 -> Controls`.
const SENS_STEPS: &[f32] = &[
    0.0004, 0.0006, 0.0008, 0.0010, 0.0012, 0.0015, 0.0020, 0.0025, 0.0030, 0.0040, 0.0050, 0.0070,
    0.0100,
];

/// Rows of the `Controls` tab: MnK options, rebindable actions, and Reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControlRow {
    Enabled,
    Sensitivity,
    InvertY,
    VehicleAutoCenter,
    MenuMouse,
    Prompts,
    Bind(usize),
    Profiles,
    ResetDefaults,
    Restart,
    Quit,
}

fn control_rows() -> Vec<ControlRow> {
    let mut rows = vec![
        ControlRow::Enabled,
        ControlRow::Sensitivity,
        ControlRow::InvertY,
        ControlRow::VehicleAutoCenter,
        ControlRow::MenuMouse,
        ControlRow::Prompts,
    ];
    for i in 0..mnk::CONTROLS.len() {
        rows.push(ControlRow::Bind(i));
    }
    rows.push(ControlRow::Profiles);
    rows.push(ControlRow::ResetDefaults);
    rows.push(ControlRow::Restart);
    rows.push(ControlRow::Quit);
    rows
}

#[derive(Clone, Copy, Debug)]
struct Rebind {
    control_idx: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
}

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; PAGE_COUNT],
    top: [usize; PAGE_COUNT],
    /// While a value is being chosen: its index in the option's picks.
    edit: Option<usize>,
    flare_before_preview: Option<f64>,
    /// While waiting for the user to press a key / mouse button / wheel to rebind.
    rebind: Option<Rebind>,
    /// Ignore navigation keys until all keys are released after a rebind finishes.
    rebind_swallow: bool,
    /// F10 > Pad: waiting for a press on the pad to bind a button to.
    pad_bind: Option<PadBind>,
    /// What was held at the last poll.
    held: u32,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// A line for the next panel (a confirmation or refused change).
    note: Option<String>,
}

/// The options of a settings page (`TAB_PICTURE` or `TAB_UNTESTED`), by index.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    let target = match page {
        TAB_PICTURE => Page::Picture,
        TAB_UNTESTED => Page::Untested,
        _ => return Vec::new(),
    };
    (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == target && !HIDDEN.contains(&s.opts[i].def.key))
        .collect()
}

/// Options the menu does not list: the upscaler (the launcher picks it; `fsr_version`'s off and FSR take its place
/// in the menu), the two frame generation lines the one `frame_gen` line took the place of, and the borderless switch
/// `display_mode` took the place of. They still read their switches and the file, as the launcher starts the game
/// with them; `fsr_version`, `upscaler_mode`, `frame_gen`, `frame_rate`, `display_mode`, `anti_lag`, `resolution` and
/// `ultrawide` are the menu's, shared with the launcher through the settings file.
const HIDDEN: &[&str] = &[
    "upscaler",
    "frame_generation",
    "frame_generator",
    "borderless",
];

/// Where `pick` stands in an option's picks: the default first.
fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Whether the menu is shown (mouse and keyboard lets the mouse go while it is).
pub fn is_open() -> bool {
    state().as_ref().is_some_and(|s| s.menu.open)
}

fn nearest_sens_idx(sens: f32) -> usize {
    SENS_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            ((*a - sens).abs())
                .partial_cmp(&((*b - sens).abs()))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(5, |(i, _)| i)
}

/// Legacy signature kept for tests/callers without raw key list.
#[allow(dead_code)]
pub fn input(held: u32, anything: bool) -> bool {
    input_with_keys(held, anything, &[])
}

/// Asked for when the pause menu's store entry is chosen (`crate::mousehook::watch_store_page`): the menu opens at
/// its next poll on Quit to desktop, "quit now" picked, so the next confirm quits and Back closes it.
static ASK_QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opens the menu on Quit to desktop at its next poll.
/// The title's frame reset (the renderer's resources made again), the way an F10 change of a restart-list option
/// asks for it: "taa" toggled and put back 2 s later. Fixes the flickering shadows and lights some starts have after
/// a loading screen (testers: any F10 change of that kind cured it). On its own thread; a second ask while one runs
/// is dropped.
pub fn reset_frame(why: &'static str) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("jaxe frame reset".into())
        .spawn(move || {
            for step in 0..2 {
                {
                    let mut g = state();
                    let Some(s) = g.as_mut() else { break };
                    let Some(o) = s.opts.iter().position(|o| o.def.key == "taa") else {
                        break;
                    };
                    let n = s.opts[o].def.choices.len();
                    if step == 0 {
                        let now = s.opts[o].wanted;
                        REST.store(
                            now.map_or(usize::MAX, |i| i),
                            std::sync::atomic::Ordering::Relaxed,
                        );
                        tracing::info!(
                            why,
                            "settings: frame reset asked (taa toggled and put back)"
                        );
                        change(s, o, Some(now.map_or(0, |i| (i + 1) % n)));
                    } else {
                        let back = REST.load(std::sync::atomic::Ordering::Relaxed);
                        change(s, o, if back == usize::MAX { None } else { Some(back) });
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            RUNNING.store(false, std::sync::atomic::Ordering::Release);
        });
}
/// The value of "taa" put back after [`reset_frame`].
static REST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

/// Test switch `JAXE_RESET_AT_S=<s>`: that many seconds after the start, the title's frame reset an F10 change of
/// a restart-list option asks for (the renderer's resources made again), by toggling "taa" and back 2 s later.
pub fn reset_test_thread() {
    let Some(secs) = std::env::var("JAXE_RESET_AT_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("jaxe reset test".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            for step in 0..2 {
                {
                    let mut g = state();
                    let Some(s) = g.as_mut() else { return };
                    let Some(o) = s.opts.iter().position(|o| o.def.key == "taa") else {
                        return;
                    };
                    let now = s.opts[o].wanted;
                    let n = s.opts[o].def.choices.len();
                    let to = if step == 0 {
                        Some(now.map_or(0, |i| (i + 1) % n))
                    } else {
                        None
                    };
                    tracing::info!(step, "settings: reset test toggles taa (JAXE_RESET_AT_S)");
                    change(s, o, to);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
}

pub fn ask_quit() {
    ASK_QUIT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The menu's share of a poll of the input: `held` actions, `anything` pressed,
/// and `raw_vks` (currently held keyboard virtual keys for live key rebinding).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_keys(held: u32, anything: bool, raw_vks: &[u8]) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    if ASK_QUIT.swap(false, std::sync::atomic::Ordering::Relaxed) {
        let rows = control_rows();
        if let Some(at) = rows.iter().position(|&r| r == ControlRow::Quit) {
            s.menu.open = true;
            super::set_menu_open(true);
            cancel_flare_preview(s);
            s.menu.page = TAB_CONTROLS;
            s.menu.cursor[TAB_CONTROLS] = at;
            s.menu.edit = Some(1);
            s.menu.rebind = None;
            // The confirm that asked is still held: it must not confirm here too.
            s.menu.held = held;
            s.menu.note = Some("Quit to Desktop? Confirm to quit, Back to stay.".to_owned());
            keep_cursor_in_view(s);
            show(s);
            tracing::info!("pause menu: Quit to Desktop chosen; asking to quit");
            return true;
        }
    }
    // While listening for a keybind press, capture any key, mouse button, or scroll wheel.
    if s.menu.open
        && let Some(mut rb) = s.menu.rebind
    {
        if rb.wait_release {
            let _ = mnk::take_rebind_mouse_vk();
            if !anything {
                rb.wait_release = false;
                s.menu.rebind = Some(rb);
            }
            s.menu.held = held;
            return true;
        }
        let mouse_vk = mnk::take_rebind_mouse_vk();
        let key_vk = raw_vks.iter().copied().find(|&vk| vk != 0x79); // Ignore F10 itself during rebind.
        if let Some(vk) = mouse_vk.or(key_vk) {
            s.menu.rebind = None;
            mnk::set_capturing_rebind(false);
            s.menu.rebind_swallow = true;
            s.menu.held = held;
            let meta = mnk::CONTROLS[rb.control_idx];
            if vk == 0x1B {
                s.menu.note = Some("Rebind cancelled.".to_owned());
            } else if vk == 0x2E {
                match mnk::update(|b| {
                    b.set_keys_for(meta.key, Vec::new());
                }) {
                    Ok(path) => {
                        s.menu.note = Some(format!(
                            "Cleared {} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!("Cleared {} (save failed: {e}).", meta.label));
                    }
                }
            } else {
                match mnk::rebind_control(meta.key, vk) {
                    Ok((name, path)) => {
                        println!(
                            "mnk            rebound {} -> {} (written to {})",
                            meta.key,
                            name,
                            path.display()
                        );
                        s.menu.note = Some(format!(
                            "Bound {} -> {name} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!(
                            "Bound {} live, but could not save bindings.ini ({e}).",
                            meta.label
                        ));
                    }
                }
            }
            show(s);
        }
        return true;
    }

    // F10 > Pad: the next button pressed on the pad is bound (after the one that chose the row is let go); Esc, or
    // no press for a while, gives up.
    if s.menu.open
        && let Some(mut pb) = s.menu.pad_bind
    {
        s.menu.held = held;
        let raw = padcfg::menu_raw();
        if raw_vks.contains(&0x1B) || pb.since.elapsed() >= PAD_BIND_WAIT {
            s.menu.pad_bind = None;
            s.menu.rebind_swallow = true;
            s.menu.note = Some(jaxe_core::i18n::text("menu.pad.bind.cancelled").to_owned());
            show(s);
            return true;
        }
        if pb.wait_release {
            if raw == 0 {
                pb.wait_release = false;
                s.menu.pad_bind = Some(pb);
            }
            return true;
        }
        if let Some(source) = padcfg::button_in(raw) {
            padcfg::bind(pb.target, source);
            s.menu.pad_bind = None;
            s.menu.rebind_swallow = true;
            let what = padcfg::name(pb.target);
            let on = padcfg::name(source);
            s.menu.note = Some(pad_note(what, on));
            tracing::info!(game = what, pad = on, "F10 > Pad: bound");
            show(s);
        }
        return true;
    }

    if s.menu.open && s.menu.rebind_swallow {
        let _ = mnk::take_rebind_mouse_vk();
        if !anything {
            s.menu.rebind_swallow = false;
            s.menu.held = 0;
        } else {
            s.menu.held = held;
        }
        return true;
    }

    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s
            .opts
            .iter()
            .position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            s.menu.open = true;
            super::set_menu_open(true);
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        // (What was held as it closed waits for its release in the input hub: `HELD_AT_CLOSE`.)
        let _ = anything;
        return false;
    }
    let now = Instant::now();
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(s, act);
        if s.menu.open {
            show(s);
        }
    }
    true
}

fn cancel_flare_preview(s: &mut State) {
    if let Some(value) = s.menu.flare_before_preview.take() {
        crate::screenfx::set_flare_strength(value);
    }
}

fn close(s: &mut State) {
    cancel_flare_preview(s);
    s.menu.open = false;
    s.menu.pad_bind = None;
    super::set_menu_open(false);
    s.menu.edit = None;
    s.menu.rebind = None;
    s.menu.rebind_swallow = false;
    mnk::set_capturing_rebind(false);
    s.menu.repeat = None;
    s.menu.note = None;
    overlay::hide();
}

fn keep_cursor_in_view(s: &mut State) {
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

fn act_on(s: &mut State, act: u32) {
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        act_on_controls(s, act);
        return;
    }
    if page == TAB_HUD {
        act_on_hud(s, act);
        return;
    }
    if page == TAB_PAD {
        act_on_pad(s, act);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else { return };
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let opt = &s.opts[o];
        if opt.def.target == Target::LensFlareIntensity {
            let choices = opt.def.choices;
            let current = pick(e).unwrap_or(choices.len() - 1);
            if act & (UP | LEFT | DOWN | RIGHT) != 0 {
                let next = if act & (UP | LEFT) != 0 {
                    current.saturating_sub(1)
                } else {
                    (current + 1).min(choices.len() - 1)
                };
                if next != current {
                    s.menu.flare_before_preview = Some(
                        opt.wanted
                            .map_or(crate::screenfx::DEFAULT_FLARE, |i| choices[i].value),
                    );
                    crate::screenfx::set_flare_strength(choices[next].value);
                    s.menu.edit = Some(index(Some(next)));
                }
            } else if act & CONFIRM != 0 {
                s.menu.flare_before_preview = None;
                s.menu.edit = None;
                change(s, o, pick(e));
            } else if act & BACK != 0 {
                cancel_flare_preview(s);
                s.menu.edit = None;
            }
            return;
        }
        let n = opt.def.choices.len() + 1;
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            change(s, o, pick(e));
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (page + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (page + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            Some(var) => {
                s.menu.note = Some(jaxe_core::i18n::format("menu.note.fixed_by_env", &[&var]));
            }
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

fn control_choice_count(row: ControlRow) -> usize {
    match row {
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::MenuMouse
        | ControlRow::Quit
        | ControlRow::Restart => 2,
        ControlRow::VehicleAutoCenter | ControlRow::Prompts => 3,
        ControlRow::ResetDefaults => 4,
        ControlRow::Profiles => 1 + 2 * PROFILE_SLOTS,
        ControlRow::Sensitivity => SENS_STEPS.len(),
        ControlRow::Bind(_) => 0,
    }
}

fn control_current_edit_idx(row: ControlRow) -> usize {
    let b = mnk::current();
    match row {
        ControlRow::Enabled => usize::from(b.enabled),
        ControlRow::Sensitivity => nearest_sens_idx(b.mouse_sensitivity),
        ControlRow::InvertY => usize::from(b.invert_y),
        ControlRow::VehicleAutoCenter => b.vehicle_auto_center.to_index(),
        ControlRow::MenuMouse => usize::from(b.menu_mouse),
        ControlRow::Prompts => b.prompts.to_index(),
        ControlRow::ResetDefaults => 0, // 0 = cancel, 1 = Standard, 2 = Standard FPS, 3 = everything
        ControlRow::Profiles => 0, // 0 = cancel, then save to each slot, then load each slot
        ControlRow::Quit | ControlRow::Restart => 0,
        ControlRow::Bind(_) => 0,
    }
}

fn control_edit_choice_text(row: ControlRow, idx: usize) -> String {
    match row {
        ControlRow::Enabled | ControlRow::InvertY | ControlRow::MenuMouse => {
            if idx == 0 {
                "off".to_owned()
            } else {
                "on".to_owned()
            }
        }
        ControlRow::VehicleAutoCenter => mnk::AutoCenterMode::from_index(idx)
            .display_label()
            .to_owned(),
        ControlRow::Prompts => mnk::PromptMode::from_index(idx).as_str().to_owned(),
        ControlRow::Sensitivity => format!("{:.4}", SENS_STEPS[idx.min(SENS_STEPS.len() - 1)]),
        ControlRow::Quit => {
            if idx == 1 {
                "quit now".to_owned()
            } else {
                "cancel".to_owned()
            }
        }
        ControlRow::Restart => jaxe_core::i18n::text(if idx == 1 {
            "menu.restart.now"
        } else {
            "menu.restart.cancel"
        })
        .to_owned(),
        ControlRow::Profiles => match profile_action(idx) {
            Some((true, slot)) => jaxe_core::i18n::format("menu.profile.save", &[&slot]),
            Some((false, slot)) => jaxe_core::i18n::format("menu.profile.load", &[&slot]),
            None => jaxe_core::i18n::text("menu.profile.cancel").to_owned(),
        },
        ControlRow::ResetDefaults => match idx {
            1 => "Standard".to_owned(),
            2 => "Standard FPS".to_owned(),
            3 => "every setting to default".to_owned(),
            _ => "cancel".to_owned(),
        },
        ControlRow::Bind(_) => String::new(),
    }
}

fn apply_control_edit(s: &mut State, row: ControlRow, idx: usize) {
    if row == ControlRow::Restart {
        if idx == 1 {
            match restart_through_launcher() {
                // The same end as Quit's: the launcher's start waits for this process to be gone.
                Ok(()) => {
                    crate::modules::lifecycle::end_title("restart from the menu", Box::new(|| {}))
                }
                Err(why) => {
                    tracing::warn!(why = %why, "menu: the game could not be started again");
                    s.menu.note = Some(jaxe_core::i18n::format("menu.restart.failed", &[&why]));
                }
            }
        }
        return;
    }
    if row == ControlRow::Quit {
        if idx == 1 {
            // The same end as closing the window: the title suspends, compiled pipelines go to disk, the process ends.
            crate::modules::lifecycle::end_title("quit from the menu", Box::new(|| {}));
        }
        return;
    }
    if row == ControlRow::Profiles {
        if let Some((save, slot)) = profile_action(idx) {
            let note = if save { save_profile(s, slot) } else { load_profile(s, slot) };
            s.menu.note = Some(note);
        }
        return;
    }
    if row == ControlRow::ResetDefaults && idx == 3 {
        // Every setting of every page back to its default (the game's own or the layer's), and the controls too.
        for o in 0..s.opts.len() {
            change(s, o, None);
        }
        let _ = mnk::reset_defaults();
        crate::mousehook::sync_vehicle_auto_center_from_env();
        println!("settings       menu: every setting and control back to its default");
        return;
    }
    let res = match row {
        ControlRow::Quit | ControlRow::Restart => return,
        ControlRow::Enabled => {
            let on = idx != 0;
            mnk::update(|b| b.enabled = on).map(|p| {
                format!(
                    "Mouse & keyboard -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::Sensitivity => {
            let sens = SENS_STEPS[idx.min(SENS_STEPS.len() - 1)];
            mnk::update(|b| b.mouse_sensitivity = sens).map(|p| {
                format!(
                    "Mouse sensitivity -> {sens:.4} ({})",
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::InvertY => {
            let on = idx != 0;
            mnk::update(|b| b.invert_y = on).map(|p| {
                format!(
                    "Invert mouse Y -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::VehicleAutoCenter => {
            let mode = mnk::AutoCenterMode::from_index(idx);
            crate::mousehook::set_vehicle_auto_center_mode(mode);
            mnk::update(|b| b.vehicle_auto_center = mode).map(|p| {
                format!(
                    "Vehicle auto-center -> {} ({})",
                    mode.display_label(),
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::MenuMouse => {
            let on = idx != 0;
            mnk::update(|b| b.menu_mouse = on).map(|p| {
                format!(
                    "Menu & map mouse -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::Prompts => {
            let mode = mnk::PromptMode::from_index(idx);
            mnk::update(|b| b.prompts = mode).map(|p| {
                format!(
                    "Button prompts -> {} (next start; {})",
                    mode.as_str(),
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::ResetDefaults => match idx {
            1 => match mnk::reset_defaults() {
                Ok(p) => {
                    crate::mousehook::sync_vehicle_auto_center_from_env();
                    Ok(format!(
                        "Reset all controls to Standard PC defaults ({}).",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    ))
                }
                Err(e) => Err(e),
            },
            2 => match mnk::reset_standard_fps() {
                Ok(p) => {
                    crate::mousehook::sync_vehicle_auto_center_from_env();
                    Ok(format!(
                        "Applied Standard FPS preset (LS=Shift, A=Ctrl,Enter; {}).",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    ))
                }
                Err(e) => Err(e),
            },
            _ => return,
        },
        ControlRow::Bind(_) | ControlRow::Profiles => return,
    };
    match res {
        Ok(msg) => {
            println!("mnk            menu: {msg}");
            s.menu.note = Some(msg);
        }
        Err(e) => {
            s.menu.note = Some(format!(
                "Applied live, but failed to save bindings.ini ({e})."
            ));
        }
    }
}

fn act_on_controls(s: &mut State, act: u32) {
    let rows = control_rows();
    let at = s.menu.cursor[TAB_CONTROLS].min(rows.len().saturating_sub(1));
    let Some(&cur) = rows.get(at) else { return };
    s.menu.note = None;

    if let Some(e) = s.menu.edit {
        let n = control_choice_count(cur);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            apply_control_edit(s, cur, e);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }

    if act & UP != 0 {
        s.menu.cursor[TAB_CONTROLS] = (at + rows.len() - 1) % rows.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_CONTROLS] = (at + 1) % rows.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (TAB_CONTROLS + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (TAB_CONTROLS + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        match cur {
            ControlRow::Bind(control_idx) => {
                mnk::set_capturing_rebind(true);
                let _ = mnk::take_rebind_mouse_vk();
                s.menu.rebind = Some(Rebind {
                    control_idx,
                    wait_release: true,
                });
                s.menu.note = Some(
                    "Press any key, mouse button, or scroll wheel (Esc cancels, Del clears)."
                        .to_owned(),
                );
            }
            _ => {
                s.menu.edit = Some(control_current_edit_idx(cur));
            }
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
/// Graphics profiles (F10 > Controls): slots of the picture page's settings, kept in `profiles.ini` beside
/// `settings.ini`. A profile holds each listed picture setting's value as the settings file writes it ("default"
/// for the default), never a hidden one (the title's `taa` among them): loading one goes through [`change`], so a
/// saved profile can never turn the traditional TAA on, and each value takes effect as a pick in the menu would.
const PROFILE_SLOTS: usize = 3;

/// The profiles row's pick `idx`: `Some((true, n))` saves to slot `n`, `Some((false, n))` loads it, `None` cancels.
fn profile_action(idx: usize) -> Option<(bool, usize)> {
    match idx {
        0 => None,
        i if i <= PROFILE_SLOTS => Some((true, i)),
        i if i <= 2 * PROFILE_SLOTS => Some((false, i - PROFILE_SLOTS)),
        _ => None,
    }
}

fn profiles_path(s: &State) -> std::path::PathBuf {
    s.path.with_file_name("profiles.ini")
}

/// The sections of a profiles file: `[profile N]` then `key = value` lines, by slot; other lines are left out.
fn profile_sections(text: &str) -> std::collections::BTreeMap<usize, Vec<(String, String)>> {
    let mut out = std::collections::BTreeMap::new();
    let mut slot = None;
    for line in text.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            slot = head.trim().strip_prefix("profile").and_then(|n| n.trim().parse::<usize>().ok()).filter(|&n| n > 0);
            if let Some(n) = slot {
                out.entry(n).or_insert_with(Vec::new);
            }
            continue;
        }
        let (Some(n), Some((key, value))) = (slot, line.split_once('=')) else { continue };
        let (key, value) = (key.trim(), value.trim());
        if !key.is_empty() && !line.starts_with(['#', ';']) {
            out.entry(n).or_insert_with(Vec::new).push((key.to_owned(), value.to_owned()));
        }
    }
    out
}

/// A profiles file's text from its sections.
fn profiles_text(sections: &std::collections::BTreeMap<usize, Vec<(String, String)>>) -> String {
    let mut text = String::from("; jaxe graphics profiles, by DexterZoo (F10 > Controls > Graphics profiles)\n");
    for (slot, entries) in sections {
        text.push_str(&format!("\n[profile {slot}]\n"));
        for (key, value) in entries {
            text.push_str(&format!("{key} = {value}\n"));
        }
    }
    text
}

/// Saves the picture page's settings as they stand into profile `slot`; the line the menu shows.
fn save_profile(s: &State, slot: usize) -> String {
    let path = profiles_path(s);
    let mut sections = profile_sections(&std::fs::read_to_string(&path).unwrap_or_default());
    let entries: Vec<(String, String)> = on_page(s, TAB_PICTURE)
        .into_iter()
        .map(|o| {
            let opt = &s.opts[o];
            (opt.def.key.to_owned(), opt.wanted.map_or("default", |i| opt.def.choices[i].text).to_owned())
        })
        .collect();
    let count = entries.len();
    sections.insert(slot, entries);
    match save(&path, &profiles_text(&sections)) {
        Ok(()) => {
            println!("settings       menu: profile {slot} saved ({count} settings) to {}", path.display());
            jaxe_core::i18n::format("menu.profile.saved", &[&slot, &count])
        }
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "settings: profile not saved");
            jaxe_core::i18n::format("menu.profile.failed", &[&slot, &e])
        }
    }
}

/// Loads profile `slot`: each of its settings the picture page lists, with a value that setting takes, through
/// [`change`]; the rest of the menu's settings stay as they are. The line the menu shows.
fn load_profile(s: &mut State, slot: usize) -> String {
    let path = profiles_path(s);
    let sections = profile_sections(&std::fs::read_to_string(&path).unwrap_or_default());
    let Some(entries) = sections.get(&slot).filter(|e| !e.is_empty()) else {
        return jaxe_core::i18n::format("menu.profile.empty", &[&slot]);
    };
    let listed = on_page(s, TAB_PICTURE);
    let mut changed = 0usize;
    for (key, value) in entries {
        let Some(&o) = listed.iter().find(|&&o| s.opts[o].def.key == key.as_str()) else { continue };
        let def = s.opts[o].def;
        let to: Pick = if value == "default" {
            None
        } else {
            match def.choices.iter().position(|c| c.text == value.as_str()) {
                Some(i) => Some(i),
                None => continue,
            }
        };
        if s.opts[o].wanted != to {
            change(s, o, to);
            changed += 1;
        }
    }
    println!("settings       menu: profile {slot} loaded from {} ({changed} settings changed)", path.display());
    jaxe_core::i18n::format("menu.profile.loaded", &[&slot, &changed])
}

fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    if def.target == Target::InterfaceColour {
        super::launcher_colour::picked(&s.path, to.is_some());
    }
    let saved = match save(&s.path, &s.file.text()) {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    // The frame-rate cap: the layer's own cap follows the title's field at once (the title asks for its interval
    // again at the apply the change makes).
    if let Target::Field {
        at: super::FRAME_RATE_AT,
        ..
    } = def.target
    {
        jaxe_gpu::frame::ask_cap(to.map(|i| def.choices[i].value.round() as u32));
    }
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now {
                "at once, by the layer"
            } else {
                "at the title's frame reset, which the layer asks for"
            }
            .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now {
                "at once"
            } else {
                "at once, by the title's frame reset"
            }
            .to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}

/// Words / characters of `text` in lines of at most `width` display columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0usize;
    let mut is_first_word = true;
    for word in text.split_whitespace() {
        let word_w = jaxe_core::i18n::display_width(word);
        let need_space = usize::from(!is_first_word && col > 0);
        if col > 0 && col + need_space + word_w <= width {
            let line = lines.last_mut().expect("one line at least");
            if need_space > 0 {
                line.push(' ');
                col += 1;
            }
            line.push_str(word);
            col += word_w;
        } else if word_w <= width {
            if col > 0 {
                lines.push(String::new());
            }
            let line = lines.last_mut().expect("one line at least");
            line.push_str(word);
            col = word_w;
        } else {
            // Long CJK run or unspaced token: break on char boundaries by display width.
            if col > 0 && need_space > 0 {
                let first_cw = word.chars().next().map_or(1, jaxe_core::i18n::char_width);
                if col + 1 + first_cw <= width {
                    lines.last_mut().expect("one line at least").push(' ');
                    col += 1;
                } else {
                    lines.push(String::new());
                    col = 0;
                }
            }
            for ch in word.chars() {
                let cw = jaxe_core::i18n::char_width(ch);
                if col > 0 && col + cw > width {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().expect("one line at least").push(ch);
                col += cw;
            }
        }
        is_first_word = false;
    }
    lines
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => (jaxe_core::i18n::text("menu.when.now"), Tone::Now),
        When::Reset => (jaxe_core::i18n::text("menu.when.reset"), Tone::Now),
        When::Start(_) => (jaxe_core::i18n::text("menu.when.start"), Tone::Later),
    }
}

fn setting_label(def: &jaxe_game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    jaxe_core::i18n::lookup(&key).unwrap_or(def.label)
}

fn setting_about(def: &jaxe_game::settings::Setting) -> &str {
    let key = format!("setting.{}.about", def.key);
    jaxe_core::i18n::lookup(&key).unwrap_or(def.about)
}

fn title_row(page: usize) -> Row {
    let heading = jaxe_core::i18n::text("menu.title");
    let mut title = vec![span(1, heading, Tone::Heading)];
    let names: Vec<String> = TAB_NAMES
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let name = jaxe_core::i18n::text(key);
            if i == page {
                format!("[{name}]")
            } else {
                format!(" {name} ")
            }
        })
        .collect();
    // The tabs against the right edge, a column apart, after the heading whatever the language's words.
    let width = |text: &str| jaxe_core::i18n::display_width(text) as u16;
    let total: u16 = names.iter().map(|t| width(t) + 1).sum();
    let mut column = COLUMNS.saturating_sub(total + 1).max(width(heading) + 3);
    for (i, text) in names.into_iter().enumerate() {
        let tone = if i == page { Tone::Value } else { Tone::Dim };
        let next = column + width(&text) + 1;
        title.push(span(column, text, tone));
        column = next;
    }
    row(Band::Title, title)
}

fn control_row_info(item: ControlRow) -> (&'static str, String, &'static str, &'static str) {
    let b = mnk::current();
    let on_off = |v: bool| if v { "on".to_owned() } else { "off".to_owned() };
    match item {
        ControlRow::Enabled => (
            "Mouse & keyboard",
            on_off(b.enabled),
            "now",
            "Enable native 1:1 mouse aiming, map/menu mouse, and custom keybindings (controllers still work).",
        ),
        ControlRow::Sensitivity => (
            "Mouse sensitivity",
            format!("{:.4}", b.mouse_sensitivity),
            "now",
            "Native 1:1 mouse aiming speed (also live-adjustable in-game with [ and ] keys).",
        ),
        ControlRow::InvertY => (
            "Invert mouse Y",
            on_off(b.invert_y),
            "now",
            "Invert vertical camera mouse movement.",
        ),
        ControlRow::VehicleAutoCenter => (
            "Vehicle auto-center",
            b.vehicle_auto_center.display_label().to_owned(),
            "now",
            "Auto-center driving camera: auto (after 1.5s idle, PC default), on (always), or off (F8 cycles).",
        ),
        ControlRow::MenuMouse => (
            "Menu & map mouse",
            on_off(b.menu_mouse),
            "now",
            "Enable mouse hover/click in pause & shop menus and drag/zoom on the map.",
        ),
        ControlRow::Prompts => (
            "Button prompts",
            b.prompts.as_str().to_owned(),
            "next start",
            "On-screen HUD/menu button icons: auto (keycaps when MnK is on), keyboard, or stock xbox.",
        ),
        ControlRow::Bind(i) => {
            let m = mnk::CONTROLS[i];
            (m.label, mnk::format_binding(m.key), "rebind", m.about)
        }
        ControlRow::Restart => (
            jaxe_core::i18n::text("menu.restart.label"),
            jaxe_core::i18n::text("menu.restart.choose").to_owned(),
            "action",
            jaxe_core::i18n::text("menu.restart.about"),
        ),
        ControlRow::Quit => (
            "Quit to desktop",
            "choose...".to_owned(),
            "action",
            "Ends the game cleanly (as closing the window does): pick 'quit now' and confirm.",
        ),
        ControlRow::Profiles => (
            jaxe_core::i18n::text("menu.profile.label"),
            jaxe_core::i18n::text("menu.restart.choose").to_owned(),
            "action",
            jaxe_core::i18n::text("menu.profile.about"),
        ),
        ControlRow::ResetDefaults => (
            "Reset / Preset",
            "choose...".to_owned(),
            "action",
            "Reset the controls to Standard PC defaults, apply the Standard FPS preset (LS=Shift, A=Ctrl), or put every setting (graphics too) back to its default.",
        ),
    }
}

fn show_controls(s: &State) {
    let list = control_rows();
    let at = s.menu.cursor[TAB_CONTROLS].min(list.len().saturating_sub(1));
    let top = s.menu.top[TAB_CONTROLS];
    let mut rows = Vec::new();
    rows.push(title_row(TAB_CONTROLS));
    rows.push(row(
        Band::Plain,
        vec![
            span(
                1,
                "Live MnK settings (use Standard controls in the title's settings).",
                Tone::Dim,
            ),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let (label, value, tag, _) = control_row_info(item);
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        let tag_tone = if tag == "next start" {
            Tone::Later
        } else {
            Tone::Now
        };
        if selected && s.menu.rebind.is_some() {
            spans.push(span(VALUE_AT, "[ Press key / mouse... ]", Tone::Later));
            spans.push(span(WHEN_AT, "listening", Tone::Later));
        } else if selected && let Some(e) = s.menu.edit {
            spans.push(span(
                VALUE_AT,
                format!("< {} >", control_edit_choice_text(item, e)),
                Tone::Value,
            ));
            spans.push(span(WHEN_AT, tag, tag_tone));
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
            spans.push(span(WHEN_AT, tag, tag_tone));
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }

    rows.push(rule());
    let selected_about = list
        .get(at)
        .map(|&item| control_row_info(item).3)
        .unwrap_or("");
    let mut about = wrap(selected_about, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }

    let effect_text = if s.menu.rebind.is_some() {
        "Press any keyboard key, mouse button (Mouse1-Mouse5), or scroll wheel. Esc cancels; Delete clears.".to_owned()
    } else if let Some(ControlRow::Bind(i)) = list.get(at).copied() {
        format!(
            "Default: {}. Takes effect immediately and saves to bindings.ini.",
            mnk::CONTROLS[i].default_text
        )
    } else {
        "Takes effect immediately and saves to bindings.ini. Hotkeys: F8 auto-center, F11 lock, [/] sens.".to_owned()
    };
    let mut effect = wrap(&effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(
            Band::Plain,
            vec![span(
                1,
                line,
                if s.menu.rebind.is_some() {
                    Tone::Later
                } else {
                    Tone::Now
                },
            )],
        ));
    }

    let max_status = (COLUMNS - 2) as usize;
    let mut status = s
        .menu
        .note
        .clone()
        .unwrap_or_else(|| format!("File: {}", mnk::bindings_path().display()));
    if status.len() > max_status {
        let keep = max_status.saturating_sub(3);
        let tail: String = status
            .chars()
            .rev()
            .take(keep)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        status = format!("...{tail}");
    }
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.rebind.is_some() {
        "Press new key / mouse button / wheel   Esc cancel   Delete clear"
    } else if s.menu.edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        "Up/Down move  Left/Right tab  Enter edit/rebind  Esc close  F10 hide"
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

/// The panel for the menu as it stands, shown from the next present.
fn show(s: &State) {
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        show_controls(s);
        return;
    }
    if page == TAB_HUD {
        show_hud(s);
        return;
    }
    if page == TAB_PAD {
        show_pad(s);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let mut rows = Vec::new();
    rows.push(title_row(page));
    let about_page = match page {
        TAB_PICTURE => "Read in the title's code.",
        _ => "Read by the title; their effect on this host is not known.",
    };
    rows.push(row(
        Band::Plain,
        vec![
            span(1, about_page, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&o) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let opt = &s.opts[o];
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        match (&opt.env, s.menu.edit.filter(|_| selected)) {
            (Some((text, _, _)), _) => {
                spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                spans.push(span(
                    WHEN_AT,
                    jaxe_core::i18n::text("menu.when.env"),
                    Tone::Fixed,
                ));
            }
            (None, Some(e)) => {
                spans.push(span(
                    VALUE_AT,
                    if opt.def.target == Target::LensFlareIntensity {
                        let value = pick(e)
                            .map_or(crate::screenfx::DEFAULT_FLARE, |i| opt.def.choices[i].value);
                        let step = (value * 20.0).round() as usize;
                        format!(
                            "{}|{} {:>3.0}%",
                            "-".repeat(step),
                            "-".repeat(20 - step),
                            value * 100.0
                        )
                    } else {
                        format!("< {} >", opt.display_text(pick(e)))
                    },
                    Tone::Value,
                ));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
            (None, None) => {
                spans.push(span(VALUE_AT, opt.display_text(opt.wanted), Tone::Value));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let selected = list.get(at).map(|&o| &s.opts[o]);
    let mut about = selected.map_or_else(Vec::new, |o| {
        wrap(setting_about(o.def), (COLUMNS - 2) as usize)
    });
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected {
        Some(o) => match (&o.env, o.def.env) {
            (Some((text, _, _)), Some(var)) => (
                jaxe_core::i18n::format("menu.effect.env", &[&var, text]),
                Tone::Fixed,
                String::new(),
            ),
            _ => {
                let when = o.when(s.live);
                let tone = if matches!(when, When::Now | When::Reset) {
                    Tone::Now
                } else {
                    Tone::Later
                };
                let running = if let Some((w, h)) = s.ultrawide_output
                    && matches!(o.def.target, Target::OutputSize { .. } | Target::Ultrawide)
                {
                    jaxe_core::i18n::format("menu.status.this_run", &[&format!("{w}x{h}")])
                } else if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                    // Controls > Restart the game takes it up now (the launcher starts the game again).
                    format!(
                        "{}  {}",
                        jaxe_core::i18n::format(
                            "menu.status.this_run",
                            &[&o.display_text(o.running)]
                        ),
                        jaxe_core::i18n::text("menu.status.restart_hint")
                    )
                } else {
                    super::ours_status(o.def.target)
                };
                (file::when_localized(when), tone, running)
            }
        },
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    if s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                jaxe_core::i18n::text("menu.status.no_hooks"),
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        jaxe_core::i18n::text("menu.hints.edit")
    } else {
        jaxe_core::i18n::text("menu.hints.browse")
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

/// hud.ini, beside the settings file ([`load_hud`]).
static HUD_FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Reads which of the F9 panel's parts show from hud.ini beside the settings file at `settings`: every part
/// shows unless the file sets it off. No file, all show.
pub(super) fn load_hud(settings: &std::path::Path) {
    let path = settings.with_file_name("hud.ini");
    let mut mask = perf::ALL_ITEMS;
    if let Ok(text) = std::fs::read_to_string(&path) {
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(&(_, bit, _)) = perf::ITEMS
                .iter()
                .find(|(k, _, _)| k.eq_ignore_ascii_case(key.trim()))
            else {
                continue;
            };
            match value.trim().to_ascii_lowercase().as_str() {
                "off" | "0" | "false" | "no" => mask &= !bit,
                "on" | "1" | "true" | "yes" => mask |= bit,
                _ => {}
            }
        }
        println!("settings       F9 panel parts from {}", path.display());
    }
    perf::set_items(mask);
    let _ = HUD_FILE.set(path);
}

/// Writes the F9 panel's parts to hud.ini; the file's name, or why it was not written.
fn save_hud() -> Result<String, String> {
    let Some(path) = HUD_FILE.get() else {
        return Err("hud.ini".to_owned());
    };
    let mask = perf::items();
    let mut text = String::from("; jaxe: the parts of the F9 panel (F10 > HUD), on or off.\n");
    for &(key, bit, _) in perf::ITEMS {
        text.push_str(&format!(
            "{key} = {}\n",
            if mask & bit != 0 { "on" } else { "off" }
        ));
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    super::save(path, &text)
        .map(|()| name)
        .map_err(|e| e.to_string())
}

/// A HUD part's name and description in the menu's language (`menu.hud.item.<key>.label` / `.about`).
fn hud_item_text(i: usize, what: &str) -> &'static str {
    let key = perf::ITEMS[i].0;
    jaxe_core::i18n::lookup(&format!("menu.hud.item.{key}.{what}")).unwrap_or(key)
}

fn on_off(on: bool) -> &'static str {
    jaxe_core::i18n::text(if on {
        "menu.choice.on"
    } else {
        "menu.choice.off"
    })
}

/// The note after a HUD change: what changed, and where it was kept.
fn hud_note(name: &str, value: &str) -> String {
    match save_hud() {
        Ok(file) => jaxe_core::i18n::format("menu.hud.note.saved", &[&name, &value, &file]),
        Err(why) => jaxe_core::i18n::format("menu.hud.note.not_saved", &[&name, &value, &why]),
    }
}

fn act_on_hud(s: &mut State, act: u32) {
    let rows = hud_rows();
    let at = s.menu.cursor[TAB_HUD].min(rows.len() - 1);
    let cur = rows[at];
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = HUD_MODES.len();
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            let (state, key) = HUD_MODES[e % n];
            perf::set_state(state);
            let name = jaxe_core::i18n::text("menu.hud.mode.label");
            s.menu.note = Some(jaxe_core::i18n::format(
                "menu.hud.note.mode",
                &[&name, &jaxe_core::i18n::text(key)],
            ));
            println!("settings       menu: F9 panel -> state {state}");
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[TAB_HUD] = (at + rows.len() - 1) % rows.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_HUD] = (at + 1) % rows.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (TAB_HUD + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (TAB_HUD + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        match cur {
            HudRow::Mode => {
                let now = perf::state();
                s.menu.edit = Some(HUD_MODES.iter().position(|&(m, _)| m == now).unwrap_or(0));
            }
            HudRow::Item(i) => {
                let bit = perf::ITEMS[i].1;
                let mask = perf::items() ^ bit;
                perf::set_items(mask);
                let note = hud_note(hud_item_text(i, "label"), on_off(mask & bit != 0));
                println!(
                    "settings       menu: F9 panel {} -> {}",
                    perf::ITEMS[i].0,
                    if mask & bit != 0 { "on" } else { "off" }
                );
                s.menu.note = Some(note);
            }
            HudRow::ShowAll => {
                perf::set_items(perf::ALL_ITEMS);
                let note = hud_note(
                    jaxe_core::i18n::text("menu.hud.show_all.label"),
                    on_off(true),
                );
                println!("settings       menu: F9 panel, every part on");
                s.menu.note = Some(note);
            }
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

fn show_hud(s: &State) {
    let list = hud_rows();
    let at = s.menu.cursor[TAB_HUD].min(list.len() - 1);
    let top = s.menu.top[TAB_HUD];
    let mask = perf::items();
    let mut rows = vec![title_row(TAB_HUD)];
    rows.push(row(
        Band::Plain,
        vec![
            span(1, jaxe_core::i18n::text("menu.hud.about_page"), Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = Vec::new();
        match item {
            HudRow::Mode => {
                spans.push(span(
                    LABEL_AT,
                    jaxe_core::i18n::text("menu.hud.mode.label"),
                    label_tone,
                ));
                let now = perf::state();
                let value = match s.menu.edit.filter(|_| selected) {
                    Some(e) => format!(
                        "< {} >",
                        jaxe_core::i18n::text(HUD_MODES[e % HUD_MODES.len()].1)
                    ),
                    None => HUD_MODES
                        .iter()
                        .find(|&&(m, _)| m == now)
                        .map_or_else(String::new, |&(_, key)| {
                            jaxe_core::i18n::text(key).to_owned()
                        }),
                };
                spans.push(span(VALUE_AT, value, Tone::Value));
                spans.push(span(
                    WHEN_AT,
                    jaxe_core::i18n::text("menu.when.now"),
                    Tone::Now,
                ));
            }
            HudRow::Item(i) => {
                let (_, bit, full_only) = perf::ITEMS[i];
                let shown = mask & bit != 0;
                spans.push(span(LABEL_AT, hud_item_text(i, "label"), label_tone));
                spans.push(span(
                    VALUE_AT,
                    on_off(shown),
                    if shown { Tone::Value } else { Tone::Dim },
                ));
                let (where_key, tone) = if full_only {
                    ("menu.hud.where.full", Tone::Later)
                } else {
                    ("menu.hud.where.both", Tone::Now)
                };
                spans.push(span(WHEN_AT, jaxe_core::i18n::text(where_key), tone));
            }
            HudRow::ShowAll => {
                spans.push(span(
                    LABEL_AT,
                    jaxe_core::i18n::text("menu.hud.show_all.label"),
                    label_tone,
                ));
                let all = mask == perf::ALL_ITEMS;
                spans.push(span(
                    VALUE_AT,
                    jaxe_core::i18n::text("menu.hud.show_all.value"),
                    if all { Tone::Dim } else { Tone::Value },
                ));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let selected = list[at];
    let about_text = match selected {
        HudRow::Mode => jaxe_core::i18n::text("menu.hud.mode.about"),
        HudRow::Item(i) => hud_item_text(i, "about"),
        HudRow::ShowAll => jaxe_core::i18n::text("menu.hud.show_all.about"),
    };
    let mut about = wrap(about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let effect_text = match selected {
        HudRow::Mode => jaxe_core::i18n::text("menu.hud.mode.effect"),
        _ => jaxe_core::i18n::text("menu.hud.effect"),
    };
    let mut effect = wrap(effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Now)]));
    }
    let status = s.menu.note.clone().unwrap_or_else(|| {
        HUD_FILE.get().map_or_else(String::new, |p| {
            jaxe_core::i18n::format("menu.hud.file", &[&p.display()])
        })
    });
    let max_status = (COLUMNS - 2) as usize;
    let status = if jaxe_core::i18n::display_width(&status) > max_status {
        let tail: Vec<char> = status
            .chars()
            .rev()
            .take(max_status.saturating_sub(3))
            .collect();
        format!("...{}", tail.into_iter().rev().collect::<String>())
    } else {
        status
    };
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        jaxe_core::i18n::text("menu.hints.edit")
    } else {
        jaxe_core::i18n::text("menu.hud.hints")
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

/// Starts the launcher again, once this process is gone, to start the game with the settings file as F10 left it
/// (what takes effect only at a start: the resolution, the ultrawide size): `jaxe.ps1 -NoGui` beside the data folder
/// the launcher passed (`JAXE_DATA_DIR`), from a hidden PowerShell that waits for this process first. The caller ends
/// the title after.
fn restart_through_launcher() -> Result<(), String> {
    let data = std::env::var_os("JAXE_DATA_DIR")
        .filter(|d| !d.is_empty())
        .ok_or("not started by the launcher (no JAXE_DATA_DIR)")?;
    let root = std::path::Path::new(&data)
        .parent()
        .ok_or("no folder above the data folder")?;
    let script = root.join("jaxe.ps1");
    if !script.is_file() {
        return Err(format!("{} is not there", script.display()));
    }
    let quoted = script.display().to_string().replace('\'', "''");
    let command = format!(
        "Wait-Process -Id {} -ErrorAction SilentlyContinue; Start-Sleep -Seconds 1; & '{quoted}' -NoGui",
        std::process::id()
    );
    let mut start = std::process::Command::new("powershell.exe");
    start.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &command,
    ]);
    start.current_dir(root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP: no console, and not ended with this process's group.
        start.creation_flags(0x0800_0000 | 0x0000_0200);
    }
    start.spawn().map(|_| ()).map_err(|e| e.to_string())?;
    tracing::info!(script = %script.display(), "menu: restart asked; the launcher starts the game again once this process is gone");
    Ok(())
}

/// F10 > Pad: waiting for a button on the pad for [`PadBind::target`].
#[derive(Clone, Copy, Debug)]
struct PadBind {
    target: usize,
    /// Wait for what chose the row (A on the pad) to be let go first.
    wait_release: bool,
    since: Instant,
}

/// How long a bind waits for a press.
const PAD_BIND_WAIT: Duration = Duration::from_secs(8);

/// Rows of the `Pad` tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadRow {
    Info,
    Layout,
    Vibration,
    TestVibration,
    DeadZone,
    Bind(usize),
    Reset,
}

fn pad_rows() -> Vec<PadRow> {
    let mut rows = vec![
        PadRow::Info,
        PadRow::Layout,
        PadRow::Vibration,
        PadRow::TestVibration,
        PadRow::DeadZone,
    ];
    rows.extend((0..padcfg::BUTTONS.len()).map(PadRow::Bind));
    rows.push(PadRow::Reset);
    rows
}

const PAD_LAYOUT_KEYS: [&str; 3] = [
    "menu.pad.layout.auto",
    "menu.pad.layout.xbox",
    "menu.pad.layout.playstation",
];

/// The choices a row picks from (0 for a row that has none).
fn pad_choices(row: PadRow) -> usize {
    match row {
        PadRow::Layout => padcfg::LAYOUTS.len(),
        PadRow::Vibration => padcfg::VIBRATIONS.len(),
        PadRow::DeadZone => padcfg::DEAD_ZONES.len(),
        _ => 0,
    }
}

/// A row's choice `i` as the menu shows it.
fn pad_choice_text(row: PadRow, i: usize) -> String {
    match row {
        PadRow::Layout => {
            jaxe_core::i18n::text(PAD_LAYOUT_KEYS[i % PAD_LAYOUT_KEYS.len()]).to_owned()
        }
        PadRow::Vibration => format!("{}%", padcfg::VIBRATIONS[i % padcfg::VIBRATIONS.len()]),
        PadRow::DeadZone => match padcfg::DEAD_ZONES[i % padcfg::DEAD_ZONES.len()] {
            0 => jaxe_core::i18n::text("menu.choice.off").to_owned(),
            v => format!("{v}%"),
        },
        _ => String::new(),
    }
}

/// The row's choice in use now.
fn pad_choice_now(row: PadRow) -> usize {
    match row {
        PadRow::Layout => padcfg::layout(),
        PadRow::Vibration => padcfg::VIBRATIONS
            .iter()
            .position(|&v| v == padcfg::vibration())
            .unwrap_or(4),
        PadRow::DeadZone => padcfg::DEAD_ZONES
            .iter()
            .position(|&v| v == padcfg::dead_zone())
            .unwrap_or(0),
        _ => 0,
    }
}

/// The note after a Pad change: what changed, and where it was kept.
fn pad_note(name: &str, value: &str) -> String {
    match padcfg::save() {
        Ok(file) => jaxe_core::i18n::format("menu.hud.note.saved", &[&name, &value, &file]),
        Err(why) => jaxe_core::i18n::format("menu.hud.note.not_saved", &[&name, &value, &why]),
    }
}

fn pad_label(row: PadRow) -> String {
    let t = |k: &str| jaxe_core::i18n::text(k).to_owned();
    match row {
        PadRow::Info => t("menu.pad.info.label"),
        PadRow::Layout => t("menu.pad.layout.label"),
        PadRow::Vibration => t("menu.pad.vibration.label"),
        PadRow::TestVibration => t("menu.pad.test.label"),
        PadRow::DeadZone => t("menu.pad.dead_zone.label"),
        PadRow::Bind(i) => jaxe_core::i18n::format("menu.pad.bind.label", &[&padcfg::name(i)]),
        PadRow::Reset => t("menu.pad.reset.label"),
    }
}

fn act_on_pad(s: &mut State, act: u32) {
    let rows = pad_rows();
    let at = s.menu.cursor[TAB_PAD].min(rows.len() - 1);
    let cur = rows[at];
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = pad_choices(cur).max(1);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            let i = e % n;
            match cur {
                PadRow::Layout => padcfg::set_layout(i),
                PadRow::Vibration => padcfg::set_vibration(padcfg::VIBRATIONS[i]),
                PadRow::DeadZone => padcfg::set_dead_zone(padcfg::DEAD_ZONES[i]),
                _ => {}
            }
            s.menu.note = Some(pad_note(&pad_label(cur), &pad_choice_text(cur, i)));
            println!(
                "settings       menu: pad {cur:?} -> {}",
                pad_choice_text(cur, i)
            );
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[TAB_PAD] = (at + rows.len() - 1) % rows.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_PAD] = (at + 1) % rows.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (TAB_PAD + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (TAB_PAD + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        match cur {
            PadRow::Info => {}
            PadRow::Layout | PadRow::Vibration | PadRow::DeadZone => {
                s.menu.edit = Some(pad_choice_now(cur))
            }
            PadRow::TestVibration => {
                crate::modules::gameinput::test_rumble();
                s.menu.note = Some(jaxe_core::i18n::format(
                    "menu.pad.test.note",
                    &[&padcfg::vibration()],
                ));
            }
            PadRow::Bind(i) => {
                s.menu.pad_bind = Some(PadBind {
                    target: i,
                    wait_release: true,
                    since: Instant::now(),
                });
            }
            PadRow::Reset => {
                padcfg::reset();
                s.menu.note = Some(pad_note(
                    &pad_label(cur),
                    jaxe_core::i18n::text("menu.pad.reset.done"),
                ));
                println!("settings       menu: pad back to its defaults");
            }
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

fn show_pad(s: &State) {
    let list = pad_rows();
    let at = s.menu.cursor[TAB_PAD].min(list.len() - 1);
    let top = s.menu.top[TAB_PAD];
    let mut rows = vec![title_row(TAB_PAD)];
    rows.push(row(
        Band::Plain,
        vec![
            span(1, jaxe_core::i18n::text("menu.pad.about_page"), Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    let info = padcfg::info();
    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, pad_label(item), label_tone)];
        match item {
            PadRow::Info => {
                let low =
                    info.percent.is_some_and(|p| p <= 20) && info.power == padcfg::Power::Battery;
                spans.push(span(
                    VALUE_AT,
                    padcfg::describe(&info),
                    if low { Tone::Later } else { Tone::Value },
                ));
            }
            PadRow::Layout | PadRow::Vibration | PadRow::DeadZone => {
                let value = match s.menu.edit.filter(|_| selected) {
                    Some(e) => format!("< {} >", pad_choice_text(item, e)),
                    None => pad_choice_text(item, pad_choice_now(item)),
                };
                spans.push(span(VALUE_AT, value, Tone::Value));
                spans.push(span(
                    WHEN_AT,
                    jaxe_core::i18n::text("menu.when.now"),
                    Tone::Now,
                ));
            }
            PadRow::TestVibration | PadRow::Reset => {
                spans.push(span(
                    VALUE_AT,
                    jaxe_core::i18n::text("menu.hud.show_all.value"),
                    Tone::Value,
                ));
            }
            PadRow::Bind(i) => {
                let (value, tone) = match s.menu.pad_bind {
                    Some(pb) if pb.target == i => (
                        jaxe_core::i18n::text("menu.pad.bind.waiting").to_owned(),
                        Tone::Later,
                    ),
                    _ => {
                        let source = padcfg::bound(i);
                        (
                            padcfg::name(source).to_owned(),
                            if source == i { Tone::Dim } else { Tone::Value },
                        )
                    }
                };
                spans.push(span(VALUE_AT, value, tone));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let about_text = match list[at] {
        PadRow::Info => jaxe_core::i18n::text("menu.pad.info.about"),
        PadRow::Layout => jaxe_core::i18n::text("menu.pad.layout.about"),
        PadRow::Vibration => jaxe_core::i18n::text("menu.pad.vibration.about"),
        PadRow::TestVibration => jaxe_core::i18n::text("menu.pad.test.about"),
        PadRow::DeadZone => jaxe_core::i18n::text("menu.pad.dead_zone.about"),
        PadRow::Bind(_) => jaxe_core::i18n::text("menu.pad.bind.about"),
        PadRow::Reset => jaxe_core::i18n::text("menu.pad.reset.about"),
    };
    let mut about = wrap(about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let mut effect = wrap(
        jaxe_core::i18n::text("menu.pad.effect"),
        (COLUMNS - 2) as usize,
    );
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Now)]));
    }
    let status = s.menu.note.clone().unwrap_or_default();
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        jaxe_core::i18n::text("menu.hints.edit")
    } else if s.menu.pad_bind.is_some() {
        jaxe_core::i18n::text("menu.pad.bind.hints")
    } else {
        jaxe_core::i18n::text("menu.pad.hints")
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

#[cfg(test)]
mod profile_tests {
    use super::{PROFILE_SLOTS, profile_action, profile_sections, profiles_text};

    #[test]
    fn picks_map_to_save_and_load_slots() {
        assert_eq!(profile_action(0), None);
        assert_eq!(profile_action(1), Some((true, 1)));
        assert_eq!(profile_action(PROFILE_SLOTS), Some((true, PROFILE_SLOTS)));
        assert_eq!(profile_action(PROFILE_SLOTS + 1), Some((false, 1)));
        assert_eq!(profile_action(2 * PROFILE_SLOTS), Some((false, PROFILE_SLOTS)));
        assert_eq!(profile_action(2 * PROFILE_SLOTS + 1), None);
    }

    #[test]
    fn sections_round_trip_and_other_slots_are_kept() {
        let text = "; head\n[profile 2]\nfsr_version = 4.1\nssaa = default\n# note\n\n[profile 1]\npost_aa=smaa\n[other]\nx = 1\n";
        let mut s = profile_sections(text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[&2], vec![("fsr_version".into(), "4.1".into()), ("ssaa".into(), "default".into())]);
        assert_eq!(s[&1], vec![("post_aa".into(), "smaa".into())]);
        s.insert(1, vec![("simple_aa".into(), "cmaa2".into())]);
        let again = profile_sections(&profiles_text(&s));
        assert_eq!(again, s);
        assert!(profile_sections("").is_empty());
        assert!(profile_sections("[profile 0]\na = b\n").is_empty());
    }
}

#[cfg(test)]
mod flare_tests {
    use super::*;

    #[test]
    fn preview_cancels_and_confirm_saves_the_slider_value() {
        let def = jaxe_game::settings::SETTINGS
            .iter()
            .find(|d| d.target == Target::LensFlareIntensity)
            .unwrap();
        assert_eq!(def.target.layer_default(), Some("1.0"));
        assert_eq!(def.choices.len(), 21);
        for (i, choice) in def.choices.iter().enumerate() {
            assert_eq!(choice.value, i as f64 / 20.0);
            assert_eq!(super::super::parse(def, choice.text), Some(Some(i)));
        }
        let path = std::env::temp_dir().join(format!("jaxe-flare-{}.ini", std::process::id()));
        let mut s = State {
            path,
            file: file::File::parse(""),
            menu: Menu::default(),
            opts: vec![super::super::Opt {
                def,
                wanted: None,
                running: None,
                queued: None,
                title: None,
                env: None,
            }],
            manager: None,
            live: false,
            applied: false,
            ultrawide_output: None,
        };
        act_on(&mut s, CONFIRM);
        act_on(&mut s, LEFT);
        assert_eq!(s.menu.edit, Some(index(Some(19))));
        assert_eq!(s.menu.flare_before_preview, Some(1.0));
        act_on(&mut s, BACK);
        assert_eq!(s.opts[0].wanted, None);
        s.opts[0].wanted = Some(10);
        s.opts[0].running = Some(10);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, LEFT);
        assert_eq!(s.menu.edit, Some(index(Some(9))));
        assert_eq!(s.menu.flare_before_preview, Some(0.5));
        act_on(&mut s, BACK);
        assert_eq!(s.opts[0].wanted, Some(10));
        assert!(s.menu.flare_before_preview.is_none());
        act_on(&mut s, CONFIRM);
        for _ in 0..22 {
            act_on(&mut s, RIGHT);
        }
        act_on(&mut s, CONFIRM);
        assert_eq!(s.opts[0].running, Some(20));
        let text = std::fs::read_to_string(&s.path).unwrap();
        std::fs::remove_file(&s.path).unwrap();
        assert!(text.contains("lens_flare_intensity = 1.0"));
        act_on(&mut s, CONFIRM);
        for _ in 0..22 {
            act_on(&mut s, LEFT);
        }
        assert_eq!(s.menu.edit, Some(index(Some(0))));
        act_on(&mut s, BACK);
        assert_eq!(s.opts[0].wanted, Some(20));
        crate::screenfx::set_flare_strength(crate::screenfx::DEFAULT_FLARE);
    }
}
