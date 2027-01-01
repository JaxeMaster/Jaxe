//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `jaxe_gpu::overlay`.
//!
//! Its fourth page, HUD, sets what the F1 panel (`jaxe_gpu::overlay::perf`) shows: its state, and each of its
//! parts on or off (kept in hud.ini beside the settings file); the panel resizes to what is left.

use std::time::{Duration, Instant};

use jaxe_game::settings::{Page, Target, When};
use jaxe_gpu::overlay::{self, Band, Panel, Row, Span, Tone, perf};
use jaxe_gpu::perflog;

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
/// Optional direct toggle. The camera key normally cycles through distances.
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

mod quick;
pub const QUICK: u32 = 0x400;
const PAGE_COUNT: usize = 7;
const TAB_QUICK: usize = 5;
const TAB_PICTURE: usize = 0;
const TAB_CONTROLS: usize = 1;
const TAB_UNTESTED: usize = 2;
const TAB_HUD: usize = 3;
const TAB_PAD: usize = 4;
const TAB_GAME: usize = 6;
/// The pages' names in the title row, as translation keys.
const TAB_NAMES: [&str; PAGE_COUNT] = [
    "menu.tab.picture",
    "menu.tab.controls",
    "menu.tab.untested",
    "menu.tab.hud",
    "menu.tab.pad",
    "quick.tab",
    "menu.tab.game",
];

/// Rows of the `HUD` tab: the F1 panel's state, each of its parts, and all of them back on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudRow {
    Mode,
    Mark,
    Item(usize),
    ShowAll,
}

fn hud_rows() -> Vec<HudRow> {
    let mut rows = vec![HudRow::Mode, HudRow::Mark];
    rows.extend((0..perf::ITEMS.len()).map(HudRow::Item));
    rows.push(HudRow::ShowAll);
    rows
}

/// The F1 panel's states in the order the HUD tab offers them (`perf::state`'s numbers) and their names' keys.
const HUD_MODES: [(u32, &str); 5] = [
    (perf::FULL, "menu.hud.mode.full"),
    (perf::COMPACT, "menu.hud.mode.compact"),
    (perf::STRIP, "menu.hud.mode.strip"),
    (perf::FPS_ONLY, "menu.hud.mode.fps"),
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
    LightRtStart,
    MenuMouse,
    Prompts,
    Bind(usize),
    SaveIdentity,
    SaveSlots,
    Profiles,
    Portable,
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
        ControlRow::LightRtStart,
        ControlRow::MenuMouse,
        ControlRow::Prompts,
    ];
    for i in 0..mnk::CONTROLS.len() {
        rows.push(ControlRow::Bind(i));
    }
    rows.push(ControlRow::SaveSlots);
    rows.push(ControlRow::Profiles);
    rows.push(ControlRow::Portable);
    if save_identities().len() > 1 {
        rows.push(ControlRow::SaveIdentity);
    }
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

pub(crate) mod camera_slider;
mod labels;
pub(crate) mod native_labels;
mod shortcuts;

#[derive(Default)]
pub(super) struct Menu {
    shortcuts: shortcuts::Input,
    labels: labels::Browser,
    native_prompt: bool,
    f2_down: bool,
    open: bool,
    pause_quit: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; PAGE_COUNT],
    top: [usize; PAGE_COUNT],
    /// While a value is being chosen: its index in the option's picks.
    edit: Option<usize>,
    flare_before_preview: Option<f64>,
    camera: camera_slider::Preview,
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

/// The options of a settings page (`TAB_PICTURE`, `TAB_UNTESTED` or `TAB_GAME`), by index.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    let target = match page {
        TAB_PICTURE => Page::Picture,
        TAB_UNTESTED => Page::Untested,
        TAB_GAME => Page::Game,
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
    "ultrawide", // retained on disk, selected through Resolution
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
pub(crate) fn quick_open() -> bool {
    super::menu_open() && state().as_ref().is_some_and(|s| s.menu.open && s.menu.page == TAB_QUICK)
}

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

/// The pause menu's Store entry hands off to a dedicated confirmation.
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
    input_with_rebind(held, anything, raw_vks, |i| {
        mnk::BoundKey::plain(mnk::normalize_rebind_vk(raw_vks[i]))
    })
}

/// Keep shortcuts and release tracking on raw virtual keys. Only the key chosen for a
/// binding needs its scan code, which the game input poll supplies by index.
pub(crate) fn input_with_rebind(
    held: u32,
    anything: bool,
    raw_vks: &[u8],
    capture: impl FnOnce(usize) -> mnk::BoundKey,
) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    crate::benchfly::check_play_entry();
    let f2 = raw_vks.contains(&0x71);
    let pressed_f2 = f2 && !s.menu.f2_down;
    s.menu.f2_down = f2;
    if ASK_QUIT.swap(false, std::sync::atomic::Ordering::Relaxed) {
        if s.menu.open {
            close(s);
        }
        s.menu.open = true;
        s.menu.pause_quit = true;
        super::set_menu_open(true);
        // Never accept the key or pad button that chose the store entry.
        s.menu.held = held;
        tracing::info!("pause menu: Quit to Desktop chosen; asking to quit");
        let question = jaxe_core::i18n::text("menu.quit.question");
        let keys = jaxe_core::i18n::text("menu.quit.keys");
        overlay::show(Panel {
            columns: 4 + jaxe_core::i18n::display_width(question)
                .max(jaxe_core::i18n::display_width(keys)) as u16,
            rows: vec![
                row(Band::Head, vec![span(2, question, Tone::Heading)]),
                row(Band::Plain, vec![span(2, keys, Tone::Text)]),
            ],
        });
        return true;
    }
    if s.menu.pause_quit {
        let pressed = held & !s.menu.held;
        s.menu.held = held;
        if pressed & (BACK | TOGGLE) != 0 {
            close(s);
        } else if pressed & CONFIRM != 0 {
            apply_control_edit(s, ControlRow::Quit, 1);
        }
        return true;
    }
    if !s.menu.open
        && pressed_f2
        && held & (BACK | CONFIRM | TOGGLE) == 0
        && native_labels::open(s, raw_vks)
    {
        s.menu.held = held;
        return true;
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
        let mouse = mnk::take_rebind_mouse_vk().map(mnk::BoundKey::plain);
        let keyboard = || raw_vks.iter().position(|&vk| vk != 0x79).map(capture); // Skip F10.
        if let Some(key) = mouse.or_else(keyboard) {
            let vk = key.vk;
            let meta = control_meta(rb.control_idx);
            if matches!(vk, mnk::WHEEL_UP | mnk::WHEEL_DOWN) && !mnk::wheel_works(meta.key) {
                s.menu.note = Some(jaxe_core::i18n::text("menu.binding.no_wheel").to_owned());
                show(s);
                return true;
            }
            s.menu.rebind = None;
            mnk::set_capturing_rebind(false);
            s.menu.rebind_swallow = true;
            s.menu.held = held;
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
                match mnk::rebind_control(meta.key, key) {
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

    if s.menu.open
        && s.menu.page == TAB_CONTROLS
        && s.menu.edit.is_none()
        && raw_vks.contains(&0x24)
        && let Some(ControlRow::Bind(i)) = control_rows().get(s.menu.cursor[TAB_CONTROLS]).copied()
    {
        let meta = control_meta(i);
        s.menu.note = Some(match mnk::update(|b| b.reset_action(meta.key)) {
            Ok(_) => jaxe_core::i18n::format("menu.binding.reset", &[&meta.label]),
            Err(error) => format!("Could not save bindings.ini ({error})."),
        });
        s.menu.rebind_swallow = true;
        show(s);
        return true;
    }

    // The frame rate, the card's memory and the shaders on the settings pages, once a second.
    if s.menu.open
        && s.menu.rebind.is_none()
        && matches!(s.menu.page, TAB_PICTURE | TAB_UNTESTED | TAB_GAME)
        && refresh_live()
    {
        show(s);
    }
    if s.menu.open && camera_slider::poll(s) {
        show(s);
    }
    if s.menu.open && shortcuts::handle(s, raw_vks) {
        s.menu.held = held;
        s.menu.repeat = None;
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
            if held & QUICK != 0 {
                s.menu.page = TAB_QUICK;
            }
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
    camera_slider::cancel(s);
    cancel_flare_preview(s);
    s.menu.open = false;
    s.menu.pause_quit = false;
    s.menu.native_prompt = false;
    s.menu.shortcuts = Default::default();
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

/// F10 > Controls listening for the next press for `control`.
#[cfg(test)]
pub(crate) fn listen_for_rebind(control: &str) {
    let mut guard = super::state();
    if guard.is_none() {
        drop(guard);
        super::load(mnk::bindings_path().with_file_name("settings.ini"));
        guard = super::state();
    }
    let s = guard.as_mut().unwrap();
    let control_idx = mnk::CONTROLS.iter().position(|c| c.key == control).unwrap();
    s.menu.open = true;
    super::set_menu_open(true);
    s.menu.page = TAB_CONTROLS;
    s.menu.rebind_swallow = false;
    s.menu.rebind = Some(Rebind {
        control_idx,
        wait_release: false,
    });
    mnk::set_capturing_rebind(true);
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
    if page == TAB_QUICK {
        return quick::act(s, act);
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
        if opt.def.target.is_lens() || opt.def.target == Target::FOG_RESOLUTION {
            camera_slider::edit(s, o, e, act);
            return;
        }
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
        // The selected row already explains how to release the override.
        if s.opts[o].fixed_by_reflections {
            return;
        }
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

fn control_choice_count(s: &State, row: ControlRow) -> usize {
    match row {
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::MenuMouse
        | ControlRow::Quit
        | ControlRow::Restart => 2,
        ControlRow::VehicleAutoCenter | ControlRow::Prompts => 3,
        ControlRow::Portable => if save_identities().is_empty() { 3 } else { 5 },
        ControlRow::ResetDefaults => 4,
        ControlRow::Profiles => 1 + 2 * PROFILE_SLOTS + 4,
        ControlRow::SaveSlots => s.menu.labels.slots.len().max(1),
        ControlRow::SaveIdentity => 1 + 3 * save_identities().len(),
        ControlRow::Sensitivity => SENS_STEPS.len(),
        ControlRow::LightRtStart => mnk::LIGHT_RT_STARTS.len(),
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
        ControlRow::LightRtStart => mnk::LIGHT_RT_STARTS
            .iter()
            .position(|&p| p == b.light_rt_start)
            .unwrap_or_default(),
        ControlRow::MenuMouse => usize::from(b.menu_mouse),
        ControlRow::Prompts => b.prompts.to_index(),
        ControlRow::ResetDefaults => 0, // 0 = cancel, 1 = Standard, 2 = Standard FPS, 3 = everything
        ControlRow::Profiles
        | ControlRow::Portable
        | ControlRow::SaveIdentity
        | ControlRow::SaveSlots => 0,
        ControlRow::Quit | ControlRow::Restart => 0,
        ControlRow::Bind(_) => 0,
    }
}

fn control_edit_choice_text(s: &State, row: ControlRow, idx: usize) -> String {
    match row {
        ControlRow::Enabled | ControlRow::InvertY | ControlRow::MenuMouse => {
            if idx == 0 {
                "off".to_owned()
            } else {
                "on".to_owned()
            }
        }
        ControlRow::LightRtStart => format!("{}%", mnk::LIGHT_RT_STARTS[idx]),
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
        ControlRow::SaveSlots => s.menu.labels.summary(idx),
        ControlRow::SaveIdentity if idx > 2 * save_identities().len() => {
            let name = &save_identities()[idx - 1 - 2 * save_identities().len()].1;
            jaxe_core::i18n::format("menu.live.switch", &[name])
        }
        ControlRow::SaveIdentity if idx > save_identities().len() => {
            let name = &save_identities()[idx - 1 - save_identities().len()].1;
            jaxe_core::i18n::format("menu.live.copy", &[name])
        }
        ControlRow::SaveIdentity => idx
            .checked_sub(1)
            .and_then(|i| save_identities().get(i))
            .map_or_else(
                || jaxe_core::i18n::text("menu.restart.cancel").to_owned(),
                |(_, name)| name.clone(),
            ),
        ControlRow::Portable => jaxe_core::i18n::text(
            [
                "menu.restart.cancel",
                "menu.portable.export",
                "menu.portable.restore",
                "menu.live.export",
                "menu.live.restore",
            ][idx],
        )
        .to_owned(),
        ControlRow::Profiles if idx > 2 * PROFILE_SLOTS => {
            jaxe_core::i18n::text(PRESETS[idx - 1 - 2 * PROFILE_SLOTS]).to_owned()
        }
        ControlRow::Profiles => match profile_action(idx) {
            Some((true, slot)) => shortcuts::named(s, slot, "menu.profile.save"),
            Some((false, slot)) => shortcuts::named(s, slot, "menu.profile.load"),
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

const PRESETS: [&str; 4] = ["menu.live.quality", "menu.live.balanced", "menu.live.performance", "menu.live.latency"];

fn apply_preset(s: &mut State, preset: usize) -> usize {
    let mut changed = 0;
    for o in 0..s.opts.len() {
        let opt = &s.opts[o];
        if opt.env.is_some() {
            continue;
        }
        let value = match opt.def.key {
            "reflection_quality" | "global_illumination_quality" | "volumetrics_raymarch_quality" =>
                ["high", "medium", "low", "low"][preset],
            "lighting_quality" | "directional_shadow_quality" => ["high", "medium", "medium", "low"][preset],
            "motion_blur" | "frame_gen" if preset == 3 => "off",
            _ => continue,
        };
        if let Some(i) = opt.def.choices.iter().position(|c| c.text == value)
            && opt.wanted != Some(i)
        {
            change(s, o, Some(i));
            changed += 1;
        }
    }
    changed
}

fn apply_control_edit(s: &mut State, row: ControlRow, idx: usize) {
    use crate::modules::xgamesave::sessions::{self, Action};
    if row == ControlRow::SaveIdentity && idx > 2 * save_identities().len() {
        if let Some((id, name)) = save_identities().get(idx - 2 * save_identities().len() - 1) {
            sessions::start(Action::Switch(id.clone(), name.clone()));
        }
        return;
    }
    if row == ControlRow::SaveIdentity && idx > save_identities().len() {
        if let Some((id, _)) = save_identities().get(idx - save_identities().len() - 1) {
            sessions::start(Action::Copy(id.clone()));
        }
        return;
    }
    if row == ControlRow::Portable && matches!(idx, 3 | 4) {
        sessions::start(if idx == 3 { Action::Export } else { Action::Restore });
        return;
    }
    if row == ControlRow::Profiles && idx > 2 * PROFILE_SLOTS {
        let at = idx - 2 * PROFILE_SLOTS - 1;
        if let Some(key) = PRESETS.get(at) {
            let n = apply_preset(s, at);
            s.menu.note = Some(format!("{} ({n})", jaxe_core::i18n::text(key)));
        }
        return;
    }
    if matches!(
        row,
        ControlRow::Restart | ControlRow::SaveIdentity | ControlRow::Portable
    ) {
        if idx > 0 {
            let identity = if row == ControlRow::SaveIdentity {
                let Some((id, _)) = save_identities().get(idx - 1) else {
                    return;
                };
                if *id == save_identities()[0].0 {
                    return;
                }
                Some(id.as_str())
            } else {
                None
            };
            match restart_through_launcher(identity, (row == ControlRow::Portable).then_some(idx)) {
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
        ControlRow::Quit | ControlRow::Restart | ControlRow::SaveIdentity => return,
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
        ControlRow::LightRtStart => {
            let percent = mnk::LIGHT_RT_STARTS[idx];
            mnk::update(|b| b.light_rt_start = percent).map(|_| {
                format!("{} -> {percent}%", jaxe_core::i18n::text("menu.controls.rt_start"))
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
                        "Applied Standard FPS preset (LS=Shift, A=Ctrl or Enter, B=Backspace, {}).",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    ))
                }
                Err(e) => Err(e),
            },
            _ => return,
        },
        ControlRow::Bind(_)
        | ControlRow::Portable
        | ControlRow::Profiles
        | ControlRow::SaveSlots => return,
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
        let n = control_choice_count(s, cur);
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
            ControlRow::SaveSlots => match labels::Browser::open(&s.path) {
                Ok(browser) if !browser.slots.is_empty() => {
                    s.menu.labels = browser;
                    s.menu.edit = Some(0);
                }
                Ok(_) => s.menu.note = Some(jaxe_core::i18n::text("menu.slots.empty").to_owned()),
                Err(e) => s.menu.note = Some(e.to_string()),
            },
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
    let mut entries: Vec<(String, String)> = on_page(s, TAB_PICTURE)
        .into_iter()
        .map(|o| {
            let opt = &s.opts[o];
            (opt.def.key.to_owned(), opt.wanted.map_or("default", |i| opt.def.choices[i].text).to_owned())
        })
        .collect();
    let count = entries.len();
    if let Some(name) = sections
        .get(&slot)
        .and_then(|e| e.iter().find(|(k, _)| k == "name"))
    {
        entries.push(name.clone());
    }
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
        let camera_changed = def.target == Target::FirstPerson
            && s.opts[o].env.is_none()
            && crate::firstperson::on() != (to == Some(1));
        if s.opts[o].wanted != to || camera_changed {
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
        // The camera key can change the live view without editing the file.
        if opt.def.target == Target::FirstPerson && opt.env.is_none() {
            super::ours(opt.def.target, opt.written());
        }
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    if matches!(def.target, Target::OutputSize { .. })
        && let Some(wide) = s.opts.iter_mut().find(|o| o.def.target == Target::Ultrawide)
    {
        let mode = wide.def.choices.iter().find(|c| c.text == text).map_or("off", |c| c.text);
        wide.wanted = super::parse(wide.def, mode).unwrap();
        s.file.set(wide.def.key, mode, wide.def.page);
        // Keep the previous ordinary size as Auto's cap. Files from the
        // preview may still have the wide size in the resolution field.
        let cap = s.opts[o].running.map_or("default", |i| def.choices[i].text);
        let value = match mode { "off" => text, "auto" => cap, _ => "default" };
        s.file.set(def.key, value, def.page);
    } else {
        s.file.set(def.key, text, def.page);
    }
    // Keep the restart-only master in step with the quality row, including
    // switches away from Ultra. Running shader choices stay fixed until restart.
    if def.key == "reflection_quality"
        && let Some(master) = s
            .opts
            .iter_mut()
            .find(|o| o.def.target == Target::FullSizeReflections)
    {
        let value = if text == "ultra" { "on" } else { "off" };
        master.wanted = super::parse(master.def, value).unwrap();
        s.file.set(master.def.key, value, master.def.page);
    } else if def.target == Target::FullSizeReflections
        && let Some(quality) = s
            .opts
            .iter_mut()
            .find(|o| o.def.key == "reflection_quality")
        && (text == "on"
            || quality
                .wanted
                .is_some_and(|i| quality.def.choices[i].text == "ultra"))
    {
        // The launcher derives the master from quality when it reads F10 edits.
        let value = if text == "on" { "ultra" } else { "high" };
        quality.wanted = super::parse(quality.def, value).unwrap();
        quality.queued = None;
        s.file.set(quality.def.key, value, quality.def.page);
    }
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
        When::Start(why) => {
            opt.queued = None;
            format!("at the next start ({why})")
        }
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

/// A value's box: from the column before the value's to the one before its effect's.
const FIELD_AT: u16 = VALUE_AT - 2;
const FIELD_W: u16 = WHEN_AT - 1 - FIELD_AT;

/// When a change takes effect, as a tag (a pill of its tone).
fn tag(tone: Tone) -> Tone {
    match tone {
        Tone::Now => Tone::NowTag,
        Tone::Later => Tone::LaterTag,
        Tone::Fixed => Tone::FixedTag,
        other => other,
    }
}

/// A value in its box: in the middle, between arrows when it has other choices and they fit.
fn field(text: String, tone: Tone, arrows: bool) -> Vec<Span> {
    let blank = " ".repeat(FIELD_W as usize);
    let mut spans = vec![span(FIELD_AT, blank, Tone::Field)];
    let w = jaxe_core::i18n::display_width(&text) as u16;
    let arrows = arrows && w + 6 <= FIELD_W;
    if arrows {
        spans.push(span(FIELD_AT + 1, "<", Tone::Heading));
        spans.push(span(FIELD_AT + FIELD_W - 2, ">", Tone::Heading));
    }
    let start = FIELD_AT + FIELD_W.saturating_sub(w).div_ceil(2).max(1);
    spans.push(span(start, text, tone));
    spans
}

/// Lays a card behind `rows` (the panel's whole width).
fn card(rows: &mut [Row]) {
    let last = rows.len().saturating_sub(1);
    let blank = " ".repeat(COLUMNS as usize);
    for (n, r) in rows.iter_mut().enumerate() {
        r.spans.insert(
            0,
            span(
                0,
                blank.clone(),
                Tone::Card {
                    first: n == 0,
                    last: n == last,
                },
            ),
        );
    }
}

/// Shows a page in the menu's look: in the list (between the first two rules), a value in its box (a switch for
/// on and off), when it takes effect as a tag; the lines after the list on a card; the hints' keys in caps.
/// What a page has laid out so already is left.
/// Every page's size: the settings pages' width, and the most any page needs of height (before scaling), so the
/// menu keeps its size from tab to tab.
const PAGE_HEIGHT: u32 = 763;

fn present(panel: Panel) {
    overlay::show(laid_out(panel));
}

/// A page as [`present`] shows it.
fn laid_out(mut panel: Panel) -> Panel {
    let rules: Vec<usize> = (0..panel.rows.len())
        .filter(|&n| panel.rows[n].band == Band::Rule)
        .collect();
    let last = panel.rows.len().saturating_sub(1);
    let hints = panel.rows.last().and_then(|r| match r.spans.as_slice() {
        [only] if r.band == Band::Plain && only.column == 1 && only.tone == Tone::Dim => {
            Some(only.text.clone())
        }
        _ => None,
    });
    if let Some(text) = &hints {
        panel.rows[last] = hint_row(text);
    }
    if let [a, b, ..] = rules[..] {
        for r in &mut panel.rows[a + 1..b] {
            restyle_row(r);
        }
        let keys = panel.rows[last].spans.iter().any(|s| s.tone == Tone::Key);
        let end = rules.get(2).copied().unwrap_or(if hints.is_some() || keys {
            last
        } else {
            last + 1
        });
        let carded = panel.rows[b + 1..end]
            .iter()
            .any(|r| r.spans.iter().any(|s| matches!(s.tone, Tone::Card { .. })));
        if end > b + 1 && !carded {
            card(&mut panel.rows[b + 1..end]);
        }
    }
    // Every page as wide as the settings pages: a card across the page goes across all of it.
    if panel.columns < SETTINGS_COLUMNS {
        let blank = " ".repeat(SETTINGS_COLUMNS as usize);
        for r in &mut panel.rows {
            for sp in &mut r.spans {
                if sp.column == 0 && matches!(sp.tone, Tone::Card { .. }) {
                    sp.text = blank.clone();
                }
            }
        }
        panel.columns = SETTINGS_COLUMNS;
    }
    // And as high: the room left goes above the hints (the last rule).
    let short = PAGE_HEIGHT.saturating_sub(overlay::menu_height(&panel));
    if short > 0 {
        let at = panel
            .rows
            .iter()
            .rposition(|r| r.band == Band::Rule)
            .unwrap_or(panel.rows.len());
        panel.rows.insert(
            at,
            row(Band::Gap(short.min(u32::from(u16::MAX)) as u16), Vec::new()),
        );
    }
    panel
}

/// One row of a page's list in the menu's look ([`present`]).
fn restyle_row(r: &mut Row) {
    if r.spans.iter().any(|s| s.tone == Tone::Field) {
        return;
    }
    let mut spans = Vec::with_capacity(r.spans.len() + 3);
    for sp in r.spans.drain(..) {
        let text = sp.text.trim();
        if sp.column == VALUE_AT
            && !text.is_empty()
            && !matches!(sp.tone, Tone::Heading | Tone::Text)
        {
            let (inner, arrows) = match text.strip_prefix("< ").and_then(|t| t.strip_suffix(" >")) {
                Some(inner) => (inner, true),
                None => (text, false),
            };
            if inner == on_off(true) || inner == on_off(false) {
                spans.push(span(
                    FIELD_AT + (FIELD_W - 3) / 2,
                    "   ",
                    Tone::Switch(inner == on_off(true)),
                ));
            } else {
                spans.extend(field(inner.to_owned(), sp.tone, arrows));
            }
        } else if sp.column == WHEN_AT {
            spans.push(Span {
                tone: tag(sp.tone),
                ..sp
            });
        } else {
            spans.push(sp);
        }
    }
    r.spans = spans;
}

/// The hints' row: each key's name (one with a "+" or "/" in it, a function key, or one of a few named
/// keys) in a cap, the words between plain.
fn hint_row(text: &str) -> Row {
    fn is_key(word: &str) -> bool {
        let word = word.trim_matches(|c: char| c == ',' || c == ':');
        let capital = word
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        word.len() > 1 && capital && (word.contains('+') || word.contains('/'))
            || matches!(
                word,
                "Enter" | "Esc" | "Tab" | "Space" | "Home" | "End" | "Del" | "Delete" | "Backspace"
            )
            || word.len() >= 2
                && word.starts_with('F')
                && word[1..].chars().all(|c| c.is_ascii_digit())
    }
    // The groups three columns apart, fewer when they would not fit.
    for gap in [3u16, 2, 1] {
        let mut spans = Vec::new();
        let mut column = 1u16;
        for (g, group) in text
            .split("  ")
            .filter(|g| !g.trim().is_empty())
            .enumerate()
        {
            if g > 0 {
                column += gap;
            }
            for (n, word) in group.split(' ').filter(|w| !w.is_empty()).enumerate() {
                let key = is_key(word);
                if n > 0 {
                    column += if key { 2 } else { 1 };
                }
                let w = jaxe_core::i18n::display_width(word) as u16;
                spans.push(span(column, word, if key { Tone::Key } else { Tone::Dim }));
                column += w + u16::from(key);
            }
        }
        if column <= COLUMNS || gap == 1 {
            return row(Band::Plain, spans);
        }
    }
    unreachable!()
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
        .map(|key| jaxe_core::i18n::text(key).to_owned())
        .collect();
    // The tabs against the right edge, three columns apart (room for the page's pill), after the heading
    // whatever the language's words.
    let width = |text: &str| jaxe_core::i18n::display_width(text) as u16;
    let total: u16 = names.iter().map(|t| width(t) + 3).sum();
    // All tabs are widened by laid_out. Reserve room for the FPS counter
    // and keep the same title height even when the translation needs paging.
    const FPS_COLUMNS: u16 = 12;
    if total + width(heading) + 4 > SETTINGS_COLUMNS - FPS_COLUMNS {
        return row(
            Band::Title,
            vec![
                span(1, heading, Tone::Heading),
                span(
                    width(heading) + 3,
                    format!("< {} > {}/{}", names[page], page + 1, PAGE_COUNT),
                    Tone::Value,
                ),
            ],
        );
    }
    let mut column = width(heading) + 4;
    for (i, text) in names.into_iter().enumerate() {
        let tone = if i == page { Tone::Tab } else { Tone::Dim };
        let next = column + width(&text) + 3;
        title.push(span(column, text, tone));
        column = next;
    }
    row(Band::Title, title)
}

fn control_meta(i: usize) -> mnk::ControlMeta {
    let m = mnk::CONTROLS[i];
    mnk::ControlMeta {
        label: jaxe_core::i18n::text(m.label),
        about: jaxe_core::i18n::text(m.about),
        ..m
    }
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
        ControlRow::LightRtStart => (
            jaxe_core::i18n::text("menu.controls.rt_start"),
            format!("{}%", b.light_rt_start),
            "now",
            jaxe_core::i18n::text("menu.controls.rt_start_about"),
        ),
        ControlRow::VehicleAutoCenter => (
            jaxe_core::i18n::text("menu.camera.center_label"),
            b.vehicle_auto_center.display_label().to_owned(),
            "now",
            jaxe_core::i18n::text("menu.camera.center_about"),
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
            "On-screen HUD/menu button icons: auto (the device used last), keyboard, or stock xbox.",
        ),
        ControlRow::Bind(i) => {
            let m = control_meta(i);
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
        ControlRow::SaveSlots => (
            jaxe_core::i18n::text("menu.slots.label"),
            jaxe_core::i18n::text("menu.restart.choose").to_owned(),
            "F2",
            jaxe_core::i18n::text("menu.slots.about"),
        ),
        ControlRow::SaveIdentity => (
            jaxe_core::i18n::text("menu.identity.label"),
            crate::modules::xgamesave::sessions::label()
                .or_else(|| save_identities().first().map(|(_, name)| name.clone()))
                .unwrap_or_default(),
            "action",
            jaxe_core::i18n::text("menu.identity.about"),
        ),
        ControlRow::Portable => (
            jaxe_core::i18n::text("menu.portable.label"),
            crate::modules::xgamesave::sessions::portable_label()
                .unwrap_or_else(|| jaxe_core::i18n::text("menu.restart.choose").to_owned()),
            "action",
            jaxe_core::i18n::text("menu.portable.about"),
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
            "Reset the controls to Standard PC defaults, apply the Standard FPS preset (LS=Shift, A=Ctrl or Enter, B=Backspace), or put every setting (graphics too) back to its default.",
        ),
    }
}

fn controls_panel(s: &State) -> Panel {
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
                format!("< {} >", control_edit_choice_text(s, item, e)),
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
    } else if list.get(at) == Some(&ControlRow::SaveSlots)
        && let Some(i) = s.menu.edit
    {
        s.menu.labels.details(i)
    } else if let Some(ControlRow::Bind(i)) = list.get(at).copied() {
        let meta = mnk::CONTROLS[i];
        let conflicts = mnk::current().conflicts(meta.key);
        let default = match mnk::Bindings::default().bound_keys(meta.key) {
            keys if keys.is_empty() => meta.default_text.to_owned(),
            keys => mnk::key_text(&keys),
        };
        let mut text = jaxe_core::i18n::format("menu.binding.home", &[&default]);
        if !conflicts.is_empty() {
            let shared = conflicts
                .into_iter()
                .map(|(vk, other)| format!("{} ({})", control_meta(other).label, mnk::key_text(&[vk])))
                .collect::<Vec<_>>()
                .join(", ");
            text.push(' ');
            text.push_str(&jaxe_core::i18n::format("menu.binding.shared", &[&shared]));
        }
        text.push(' ');
        text.push_str(jaxe_core::i18n::text("menu.binding.icons"));
        text
    } else if list.get(at) == Some(&ControlRow::Prompts) {
        jaxe_core::i18n::text("menu.binding.icons").to_owned()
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
        .or_else(mnk::file_notice)
        .unwrap_or_else(|| format!("File: {}", mnk::bindings_path().display()));
    if jaxe_core::i18n::display_width(&status) > max_status {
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
    Panel {
        columns: COLUMNS,
        rows,
    }
}

/// The panel for the menu as it stands, shown from the next present.
fn show(s: &State) {
    if s.menu.native_prompt {
        native_labels::show_prompt(s);
        return;
    }
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        present(controls_panel(s));
        return;
    }
    if page == TAB_HUD {
        show_hud(s);
        return;
    }
    if page == TAB_QUICK {
        return quick::show(s);
    }
    if page == TAB_PAD {
        show_pad(s);
        return;
    }
    present(settings_panel(s));
}

/// A settings page's row of the setting labelled `label` (tests).
#[cfg(test)]
fn list_row<'a>(panel: &'a Panel, label: &str) -> &'a Row {
    panel
        .rows
        .iter()
        .find(|r| {
            r.spans
                .iter()
                .any(|s| s.column == LABEL_AT && s.text == label)
        })
        .unwrap_or_else(|| panic!("no row for {label}"))
}

/// The settings pages' width: the list, and the cards beside it.
const SETTINGS_COLUMNS: u16 = 104;
/// The cards beside the list: their left column, and where their text starts.
const SIDE_CARD: u16 = 73;
const SIDE_AT: u16 = 75;
/// The cards' text is wrapped to this many characters (the interface font's are narrower than a column).
const SIDE_WRAP: usize = 42;

/// The run's figures the settings pages show, taken at most once a second while the menu is open: the title's
/// frame rate, the card's memory in use and its budget (tenths of a GB), and the shaders queued and not made yet.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Live {
    fps: Option<u32>,
    vram: Option<(u32, u32)>,
    waiting: u64,
}

static LIVE: std::sync::Mutex<(Option<(Instant, u64)>, Live)> = std::sync::Mutex::new((
    None,
    Live {
        fps: None,
        vram: None,
        waiting: 0,
    },
));

fn live() -> Live {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).1
}

/// Takes the run's figures again once a second has passed since the last time; whether what the page shows of
/// them changed.
fn refresh_live() -> bool {
    let now = Instant::now();
    let mut held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let (since, old) = *held;
    if since.is_some_and(|(at, _)| now.duration_since(at) < Duration::from_secs(1)) {
        return false;
    }
    let (frames, vram, waiting) = perf::menu_figures();
    let mut next = old;
    match since {
        Some((at, count)) => {
            let secs = now.duration_since(at).as_secs_f64();
            // Paused or in a loading screen for a while: nothing to tell.
            next.fps = (secs < 5.0 && frames > count)
                .then(|| ((frames - count) as f64 / secs).round() as u32);
        }
        None => next.fps = None,
    }
    let tenths = |b: u64| (b as f64 / f64::from(1u32 << 30) * 10.0).round() as u32;
    next.vram = vram
        .filter(|&(_, budget)| budget > 0)
        .map(|(used, budget)| (tenths(used), tenths(budget)));
    next.waiting = waiting;
    *held = (Some((now, frames)), next);
    next != old
}

/// The heading a setting is listed under on its page, if any (its text's key).
fn group_of(def: &jaxe_game::settings::Setting) -> Option<&'static str> {
    if def.page != Page::Picture {
        return None;
    }
    Some(match def.label {
        "Language" | "Interface colour" => "menu.group.general",
        "Resolution" | "Ultrawide" | "Frame-rate cap" => "menu.group.screen",
        "Upscaler"
        | "Render resolution"
        | "FSR technology"
        | "Upscaler sharpening"
        | "Lens flare intensity"
        | "Exposure (EV)" => "menu.group.image",
        "Field of view"
        | "On-foot FOV"
        | "Vehicle FOV"
        | "First-person FOV"
        | "Vehicle camera height (m)"
        | "Vehicle follow delay (s)" => "menu.group.camera",
        "Borderless fullscreen" | "Display mode" => "menu.group.output",
        "AMD Anti-Lag 2" | "Frame generation" | "Frame generator" | "NVIDIA Reflex" => {
            "menu.group.smoothness"
        }
        "Texture detail"
        | "Fog resolution"
        | "Experimental lighting"
        | "Full-size reflections"
        | "Full-size glass reflections"
        | "Full-size water reflections"
        | "Rain Fix override (F10)" => "menu.group.detail",
        _ => "menu.group.extras",
    })
}

/// The list's lines from the setting at `top`: a heading where the group changes (the first's always), then the
/// setting, [`VISIBLE`] settings in all. `None` for a heading.
fn list_lines(s: &State, list: &[usize], top: usize) -> Vec<(Option<usize>, Option<&'static str>)> {
    let mut lines = Vec::new();
    let mut group = None;
    for (slot, &o) in list.iter().enumerate().skip(top).take(VISIBLE) {
        let g = group_of(s.opts[o].def);
        if g.is_some() && (slot == top || g != group) {
            lines.push((None, g));
        }
        group = g;
        lines.push((Some(slot), None));
    }
    lines
}

/// The most lines the list takes from any setting at its top, so the page keeps its height as it scrolls.
fn list_height(s: &State, list: &[usize]) -> usize {
    (0..list.len().saturating_sub(VISIBLE) + 1)
        .map(|top| list_lines(s, list, top).len())
        .max()
        .unwrap_or(VISIBLE)
        .max(VISIBLE)
}

/// The choice a setting's default is, if it is one of them.
fn default_choice(def: &jaxe_game::settings::Setting) -> Option<usize> {
    let ours = def.target.layer_default()?;
    def.choices.iter().position(|c| c.text == ours)
}

// A per-view default inherits the global scale, including the legacy file
// fallback. Use its closest slider step without writing that value to disk.
fn default_lens(def: &jaxe_game::settings::Setting) -> Option<usize> {
    if def.target == Target::FovScale {
        return default_choice(def);
    }
    let global = f64::from(crate::fov::global_scale());
    def.choices.iter().enumerate().min_by(|(_, a), (_, b)| {
        (a.value - global).abs().total_cmp(&(b.value - global).abs())
    }).map(|(i, _)| i)
}

/// A span that ends at the panel's right edge.
fn at_right(columns: u16, text: impl Into<String>, tone: Tone) -> Span {
    let text = text.into();
    let w = jaxe_core::i18n::display_width(&text) as u16;
    span(columns.saturating_sub(w), text, tone)
}

/// A value's control in the list: a switch for off and on, a slider for a run of figures, else its box (between
/// arrows when it has other choices) with dashes for which choice it is.
fn value_spans(opt: &super::Opt, shown: Pick, editing: bool) -> Vec<Span> {
    let choices = opt.def.choices;
    // During editing, distinguish the default from the same explicit value.
    let fog = opt.def.target == Target::FOG_RESOLUTION;
    if editing && shown.is_none() && !opt.def.target.is_lens() && !fog {
        return field(opt.display_text(None), Tone::Value, true);
    }
    let index = shown.or_else(|| {
        if opt.def.target.is_lens() { default_lens(opt.def) } else { default_choice(opt.def) }
    });
    let switch = choices.len() == 2 && choices[0].text == "off" && choices[1].text == "on";
    let figures = fog
        || (choices.len() >= 8 && choices.windows(2).all(|w| w[0].value < w[1].value));
    if switch && let Some(i) = index {
        return vec![span(FIELD_AT + FIELD_W - 4, "   ", Tone::Switch(i == 1))];
    }
    if figures && let Some(i) = index {
        let track = FIELD_W - 8;
        let at = i as f64 / (choices.len() - 1) as f64;
        let text = if opt.def.target == Target::LensFlareIntensity {
            format!("{:.0}%", choices[i].value * 100.0)
        } else if opt.def.target.is_lens() {
            if shown.is_none() && (editing || opt.def.target != Target::FovScale) {
                jaxe_core::i18n::text("menu.choice.auto").to_owned()
            } else {
                format!("{:.2}×", choices[i].value)
            }
        } else {
            opt.display_text(Some(i))
        };
        return vec![
            span(
                FIELD_AT + 1,
                " ".repeat(track as usize),
                Tone::Slider((at * f64::from(u16::MAX)) as u16),
            ),
            span(FIELD_AT + track + 3, text, Tone::Value),
        ];
    }
    let mut spans = field(
        opt.display_text(shown),
        Tone::Value,
        editing || choices.len() > 1,
    );
    if (2..=8).contains(&choices.len())
        && let Some(i) = index
    {
        spans.push(span(
            FIELD_AT,
            " ".repeat(FIELD_W as usize),
            Tone::Dots(((i as u16) << 8) | choices.len() as u16),
        ));
    }
    spans
}

fn settings_panel(s: &State) -> Panel {
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let columns = SETTINGS_COLUMNS;
    let figures = live();
    let mut rows = Vec::new();
    let mut title = title_row(page);
    if let Some(fps) = figures.fps {
        title
            .spans
            .push(at_right(columns, format!("{fps} FPS"), Tone::Text));
    }
    rows.push(title);
    rows.push(rule());
    let lines = list_lines(s, &list, top);
    for line in 0..list_height(s, &list) {
        let Some(&(item, heading)) = lines.get(line) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let Some(slot) = item else {
            let heading = jaxe_core::i18n::text(heading.unwrap_or_default());
            rows.push(row(Band::Plain, vec![span(1, heading, Tone::Heading)]));
            continue;
        };
        let o = list[slot];
        let opt = &s.opts[o];
        let selected = slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        match (&opt.env, s.menu.edit.filter(|_| selected)) {
            _ if opt.fixed_by_reflections => {
                spans.extend(field(opt.display_text(opt.running), Tone::Fixed, false));
                spans.push(span(
                    WHEN_AT,
                    jaxe_core::i18n::text("menu.when.locked"),
                    Tone::FixedTag,
                ));
            }
            (Some((text, _, _)), _) => {
                spans.extend(field(text.clone(), Tone::Fixed, false));
                spans.push(span(
                    WHEN_AT,
                    jaxe_core::i18n::text("menu.when.env"),
                    Tone::FixedTag,
                ));
            }
            (None, edit) => {
                // Show the live camera. Editing still starts at the saved
                // preference so confirming Default can return to third person.
                let shown = match edit {
                    Some(e) => pick(e),
                    None if opt.def.target == Target::FirstPerson => {
                        Some(usize::from(crate::firstperson::on()))
                    }
                    None => opt.wanted,
                };
                spans.extend(value_spans(opt, shown, edit.is_some()));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, tag(t)));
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
    let list_rows = 2..rows.len();
    // The cards beside the list: the card's memory, and what the setting at the cursor is.
    let mut side: Vec<Vec<Span>> = Vec::new();
    let mut cards: Vec<(usize, usize)> = Vec::new();
    if let Some((used, budget)) = figures.vram {
        side.push(vec![
            span(SIDE_AT, "VRAM", Tone::Text),
            at_right(
                columns,
                format!(
                    "{:.1} / {:.0} GB",
                    f64::from(used) / 10.0,
                    f64::from(budget) / 10.0
                ),
                Tone::Value,
            ),
        ]);
        let share = (f64::from(used) / f64::from(budget.max(1))).clamp(0.0, 1.0);
        side.push(vec![span(
            SIDE_AT,
            " ".repeat((columns - 1 - SIDE_AT) as usize),
            Tone::Slider((share * f64::from(u16::MAX)) as u16),
        )]);
        cards.push((0, 1));
        side.push(Vec::new());
    }
    let selected = list.get(at).map(|&o| &s.opts[o]);
    if let Some(o) = selected {
        let first = side.len();
        side.push(vec![span(SIDE_AT, setting_label(o.def), Tone::Heading)]);
        for line in wrap(setting_about(o.def), SIDE_WRAP).into_iter().take(5) {
            side.push(vec![span(SIDE_AT, line, Tone::Dim)]);
        }
        side.push(Vec::new());
        let (applies, applies_tone, notes) = if o.fixed_by_reflections {
            (
                jaxe_core::i18n::text("menu.when.locked").to_owned(),
                Tone::Fixed,
                vec![(
                    jaxe_core::i18n::text("menu.effect.reflections").to_owned(),
                    Tone::Fixed,
                )],
            )
        } else if let (Some((text, _, _)), Some(var)) = (&o.env, o.def.env) {
            (
                jaxe_core::i18n::text("menu.when.env").to_owned(),
                Tone::Fixed,
                vec![(
                    jaxe_core::i18n::format("menu.effect.env", &[&var, text]),
                    Tone::Fixed,
                )],
            )
        } else {
            let when = o.when(s.live);
            let (word, tone) = when_text(when);
            let running = if let Some((w, h)) = s.ultrawide_output
                && matches!(o.def.target, Target::OutputSize { .. } | Target::Ultrawide)
            {
                jaxe_core::i18n::format("menu.status.this_run", &[&format!("{w}x{h}")])
            } else if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                // Controls > Restart the game takes it up now (the launcher starts the game again).
                format!(
                    "{}  {}",
                    jaxe_core::i18n::format("menu.status.this_run", &[&o.display_text(o.running)]),
                    jaxe_core::i18n::text("menu.status.restart_hint")
                )
            } else {
                super::ours_status(o.def.target)
            };
            // What the change waits for, where nothing of this run is to be told instead.
            let line = if running.is_empty() {
                (file::when_localized(when), tone)
            } else {
                (running, Tone::Later)
            };
            (word.to_owned(), tone, vec![line])
        };
        side.push(vec![
            span(
                SIDE_AT,
                jaxe_core::i18n::text("menu.side.applies"),
                Tone::Dim,
            ),
            at_right(columns, applies, applies_tone),
        ]);
        let default = o.display_text(None);
        let default = default
            .strip_prefix(jaxe_core::i18n::text("menu.value.default"))
            .and_then(|d| d.trim().strip_prefix('('))
            .and_then(|d| d.strip_suffix(')'))
            .map_or(default.clone(), str::to_owned);
        side.push(vec![
            span(
                SIDE_AT,
                jaxe_core::i18n::text("menu.side.default"),
                Tone::Dim,
            ),
            at_right(columns, default, Tone::Text),
        ]);
        let mut notes = notes;
        if let Some(note) = &s.menu.note {
            notes.insert(0, (note.clone(), Tone::Later));
        }
        if s.manager.is_none() && o.def.target.in_block() {
            notes.push((
                jaxe_core::i18n::text("menu.status.no_hooks").to_owned(),
                Tone::Fixed,
            ));
        }
        for (text, tone) in notes {
            for line in wrap(&text, SIDE_WRAP).into_iter().take(3) {
                side.push(vec![span(SIDE_AT, line, tone)]);
            }
        }
        if o.env.is_none() && !o.fixed_by_reflections && s.menu.edit.is_none() {
            side.push(Vec::new());
            side.push(vec![
                span(SIDE_AT, "Del", Tone::Key),
                span(
                    SIDE_AT + 5,
                    jaxe_core::i18n::text("menu.side.reset"),
                    Tone::Dim,
                ),
            ]);
        }
        cards.push((first, side.len() - 1));
    }
    let about_page = match page {
        TAB_PICTURE => "Read in the title's code.",
        TAB_GAME => "The game's own options.",
        _ => "Read by the title; their effect on this host is not known.",
    };
    let room = list_rows.len();
    let count = vec![span(
        SIDE_AT,
        format!("{} / {}   {about_page}", at + 1, list.len()),
        Tone::Dim,
    )];
    if side.len() + 2 <= room {
        side.resize(room - 1, Vec::new());
        side.push(count);
    }
    side.truncate(room);
    for (n, spans) in side.into_iter().enumerate() {
        rows[list_rows.start + n].spans.extend(spans);
    }
    let blank = " ".repeat((columns - SIDE_CARD) as usize);
    for (first, last) in cards {
        let last = last.min(room - 1);
        for n in first..=last.max(first) {
            rows[list_rows.start + n].spans.insert(
                0,
                span(
                    SIDE_CARD,
                    blank.clone(),
                    Tone::Card {
                        first: n == first,
                        last: n == last,
                    },
                ),
            );
        }
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        jaxe_core::i18n::text("menu.hints.edit")
    } else {
        jaxe_core::i18n::text("menu.hints.browse")
    };
    let mut hints = hint_row(hints);
    let (status, tone) = if figures.waiting > 0 {
        (
            jaxe_core::i18n::format("menu.shaders.compiling", &[&figures.waiting]),
            Tone::Later,
        )
    } else {
        (
            jaxe_core::i18n::text("menu.shaders.ready").to_owned(),
            Tone::Now,
        )
    };
    let shift = jaxe_core::i18n::display_width(&status) as u16 + 3;
    for sp in &mut hints.spans {
        sp.column += shift;
    }
    hints.spans.insert(0, span(1, status, tone));
    rows.push(hints);
    Panel { columns, rows }
}

/// hud.ini, beside the settings file ([`load_hud`]).
static HUD_FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Reads which of the F1 panel's parts show from hud.ini beside the settings file at `settings`: every part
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
            if let Some(part) = key.trim().strip_prefix("layout_") {
                if let Some(i) = perf::ITEMS.iter().position(|(k, _, _)| *k == part)
                    && let Some(pos) = shortcuts::layout(value)
                {
                    perf::set_placement(i, Some(pos));
                }
                continue;
            }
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
        println!("settings       F1 panel parts from {}", path.display());
    }
    perf::set_items(mask);
    let _ = HUD_FILE.set(path);
}

/// Writes the F1 panel's parts to hud.ini; the file's name, or why it was not written.
fn save_hud() -> Result<String, String> {
    let Some(path) = HUD_FILE.get() else {
        return Err("hud.ini".to_owned());
    };
    let mask = perf::items();
    let mut text = String::from("; jaxe: the parts of the F1 panel (F10 > HUD), on or off.\n");
    for (i, &(key, bit, _)) in perf::ITEMS.iter().enumerate() {
        if let Some([x, y, scale]) = perf::placement(i) {
            text.push_str(&format!("layout_{key} = {x},{y},{scale}\n"));
        }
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

#[test]
fn hud_mode_applies_the_frame_strip_only_on_confirm() {
    let mut s = State {
        path: Default::default(),
        file: file::File::parse(""),
        menu: Menu::default(),
        opts: Vec::new(),
        manager: None,
        live: false,
        applied: false,
        applied_lod: None,
        ultrawide_output: None,
    };
    s.menu.page = TAB_HUD;
    let original = perf::state();
    perf::set_state(perf::COMPACT);
    for action in [BACK, CONFIRM] {
        act_on_hud(&mut s, CONFIRM);
        act_on_hud(&mut s, RIGHT);
        assert_eq!(perf::state(), perf::COMPACT);
        act_on_hud(&mut s, action);
    }
    assert_eq!(perf::state(), perf::STRIP);
    perf::set_state(original);

    act_on_hud(&mut s, DOWN);
    let original_panel = perf::state();
    let original = perflog::category();
    act_on_hud(&mut s, CONFIRM);
    act_on_hud(&mut s, RIGHT);
    act_on_hud(&mut s, BACK);
    assert_eq!(perflog::category(), original);
    for offset in 1..=perflog::CATEGORIES.len() {
        act_on_hud(&mut s, CONFIRM);
        act_on_hud(&mut s, RIGHT);
        act_on_hud(&mut s, CONFIRM);
        assert_eq!(
            perflog::category(),
            (original + offset) % perflog::CATEGORIES.len()
        );
        assert_eq!(perf::state(), original_panel);
    }
}

fn mark_label(index: usize) -> String {
    let key = format!("menu.hud.mark.{}", perflog::CATEGORIES[index]);
    jaxe_core::i18n::text(&key).to_owned()
}

fn act_on_hud(s: &mut State, act: u32) {
    let rows = hud_rows();
    let at = s.menu.cursor[TAB_HUD].min(rows.len() - 1);
    let cur = rows[at];
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = if cur == HudRow::Mark {
            perflog::CATEGORIES.len()
        } else {
            HUD_MODES.len()
        };
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            if cur == HudRow::Mark {
                perflog::set_category(e % n);
                s.menu.note = Some(jaxe_core::i18n::format(
                    "menu.hud.note.mode",
                    &[
                        &jaxe_core::i18n::text("menu.hud.mark.label"),
                        &mark_label(e % n),
                    ],
                ));
                return;
            }
            let (state, key) = HUD_MODES[e % n];
            perf::set_state(state);
            let name = jaxe_core::i18n::text("menu.hud.mode.label");
            s.menu.note = Some(jaxe_core::i18n::format(
                "menu.hud.note.mode",
                &[&name, &jaxe_core::i18n::text(key)],
            ));
            println!("settings       menu: F1 panel -> state {state}");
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
            HudRow::Mark => s.menu.edit = Some(perflog::category()),
            HudRow::Item(i) => {
                let bit = perf::ITEMS[i].1;
                let mask = perf::items() ^ bit;
                perf::set_items(mask);
                let note = hud_note(hud_item_text(i, "label"), on_off(mask & bit != 0));
                println!(
                    "settings       menu: F1 panel {} -> {}",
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
                println!("settings       menu: F1 panel, every part on");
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
            HudRow::Mark => {
                let value = match s.menu.edit.filter(|_| selected) {
                    Some(e) => format!("< {} >", mark_label(e % perflog::CATEGORIES.len())),
                    None => mark_label(perflog::category()),
                };
                spans.push(span(
                    LABEL_AT,
                    jaxe_core::i18n::text("menu.hud.mark.label"),
                    label_tone,
                ));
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
        HudRow::Mark => jaxe_core::i18n::text("menu.hud.mark.about"),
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
        HudRow::Mark => jaxe_core::i18n::text("menu.hud.mark.effect"),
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
    present(Panel {
        columns: COLUMNS,
        rows,
    });
}

/// Restart through the same installation after F10 settings changes. Older
/// launchers kept data directly below their install directory.
fn parse_identities(list: &str) -> Vec<(String, String)> {
    list.split('|')
        .filter_map(|item| {
            let (id, name) = item.split_once('=')?;
            if !(id == "default" || id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()))
                || name.is_empty()
                || name.chars().count() > 24
                || name.chars().any(char::is_control)
            {
                return None;
            }
            Some((id.to_owned(), name.to_owned()))
        })
        .collect()
}

fn save_identities() -> &'static [(String, String)] {
    static LIST: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        parse_identities(&std::env::var("JAXE_SAVE_IDENTITIES").unwrap_or_default())
    })
}

#[test]
fn identity_picker_accepts_only_launcher_ids_and_preserves_active_first() {
    let rows = parse_identities(
        "0123456789abcdef0123456789abcdef=Second|default=Default|../bad=No|x' =Bad",
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].1, "Second");
    assert_eq!(rows[1].0, "default");
}

fn restart_through_launcher(identity: Option<&str>, portable: Option<usize>) -> Result<(), String> {
    let root = std::env::var_os("JAXE_LAUNCHER_DIR")
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let data = std::env::var_os("JAXE_DATA_DIR")?;
            std::path::Path::new(&data)
                .parent()
                .map(std::path::Path::to_path_buf)
        })
        .ok_or("not started by the launcher (no launcher directory)")?;
    let script = root.join("jaxe.ps1");
    if !script.is_file() {
        return Err(format!("{} is not there", script.display()));
    }
    let quoted = script.display().to_string().replace('\'', "''");
    // Only the validated opaque ID crosses the command line. The save
    // provider is opened by a new process after the old one has exited.
    let option = match portable {
        Some(1) => " -PortableSave Export".to_owned(),
        Some(2) => " -PortableSave Restore".to_owned(),
        _ => identity.map_or_else(String::new, |id| format!(" -SaveIdentity '{id}'")),
    };
    let command = format!(
        "Wait-Process -Id {} -ErrorAction SilentlyContinue; Start-Sleep -Seconds 1; & '{quoted}' -NoGui{option}",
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
    present(Panel {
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
mod reflection_tests {
    use super::*;
    use crate::settings::{Opt, ours, ours_status, parse};

    #[test]
    fn builtins_change_picture_values_without_using_named_slots() {
        let mut s = reflection_state();
        s.path.set_file_name(format!("jaxe-builtins-{}.ini", std::process::id()));
        for (i, expected) in ["high", "medium", "low", "low"].into_iter().enumerate() {
            apply_control_edit(&mut s, ControlRow::Profiles, 2 * PROFILE_SLOTS + i + 1);
            let opt = s.opts.iter().find(|o| o.def.key == "global_illumination_quality").unwrap();
            assert_eq!(opt.def.choices[opt.wanted.unwrap()].text, expected);
            assert!(std::fs::read_to_string(&s.path).unwrap().contains(&format!("global_illumination_quality = {expected}")));
        }
        std::fs::remove_file(s.path).unwrap();
    }

    fn reflection_state() -> State {
        State {
            path: std::env::temp_dir().join(format!("jaxe-ultra-{}.ini", std::process::id())),
            file: file::File::parse("[picture]\nfull_size_reflections = off\n"),
            menu: Menu::default(),
            opts: jaxe_game::settings::SETTINGS
                .iter()
                .filter(|d| {
                    matches!(
                        d.key,
                        "reflection_quality" | "global_illumination_quality" | "game_player_vitals"
                    ) || d.target == Target::FullSizeReflections
                })
                .map(|def| Opt {
                    def,
                    wanted: None,
                    running: None,
                    fixed_by_reflections: false,
                    queued: None,
                    title: None,
                    env: None,
                })
                .collect(),
            manager: None,
            live: false,
            applied: false,
            applied_lod: None,
            ultrawide_output: None,
        }
    }

    #[test]
    fn quick_search_selects_without_activating_and_reset_respects_launch_choices() {
        if std::env::var_os("JAXE_TEST_QUICK_FX").is_none() {
            let dir = std::env::temp_dir().join(format!("jaxe-quick-reset-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("quick_search_selects_without_activating_and_reset_respects_launch_choices")
                .env("JAXE_TEST_QUICK_FX", "1")
                .env("JAXE_DATA_DIR", &dir)
                .env("JAXE_VIGNETTE", "on")
                .env("JAXE_DOF", "off")
                .env("JAXE_INSPECT_WIRE", "1")
                .env_remove("JAXE_DRIVE_BENCH")
                .output()
                .unwrap();
            std::fs::remove_dir_all(dir).unwrap();
            assert!(
                result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return;
        }
        use crate::screenfx::{self, Effect::Vignette};
        use jaxe_gpu::frame_work;
        let mut s = reflection_state();
        let dir = jaxe_core::config::Config::load().unwrap().data_dir;
        assert!(dir.starts_with(std::env::temp_dir()));
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("jaxe-quick-reset-")
        );
        s.path = dir.join("settings.ini");
        let key = |s: &mut State, keys: &[u8]| {
            assert!(shortcuts::handle(s, keys));
            shortcuts::handle(s, &[]);
        };
        screenfx::from_env();
        let picture = on_page(&s, TAB_PICTURE)[0];
        s.opts[picture].wanted = Some(0);
        key(&mut s, &[0x11, b'F']);
        for &c in b"VIGNETTE" {
            key(&mut s, &[c]);
        }
        key(&mut s, &[13]);
        assert_eq!(s.menu.page, TAB_QUICK);
        assert_eq!(s.menu.cursor[TAB_QUICK], PROFILE_SLOTS + 5);
        assert!(!screenfx::is_off(Vignette));
        for index in [1, 3, 4, 5, 6] {
            s.menu.cursor[TAB_QUICK] = PROFILE_SLOTS + index;
            act_on(&mut s, CONFIRM);
        }
        key(&mut s, &[0x11, 8]);
        key(&mut s, &[27]);
        assert!(screenfx::is_off(Vignette));
        assert_eq!(frame_work::depth_of_field(), Some(true));
        assert!(frame_work::wire());
        assert_eq!(jaxe_core::config::recording_choice(), Some(5));
        assert_eq!(jaxe_core::config::translation_choice(), Some(1));
        assert_eq!(std::fs::read_to_string(dir.join("translation-workers.txt")).unwrap(), "1");
        // A failed worker save must not silently apply just the session changes.
        let workers = dir.join("recording-workers.txt");
        std::fs::remove_file(&workers).unwrap();
        std::fs::create_dir(&workers).unwrap();
        key(&mut s, &[0x11, 8]);
        key(&mut s, &[13]);
        assert_eq!(s.menu.note.as_deref(), Some(jaxe_core::i18n::text("quick.write_failed")));
        assert_eq!(jaxe_core::config::recording_choice(), Some(5));
        assert!(screenfx::is_off(Vignette));
        assert!(frame_work::wire());
        assert_eq!(jaxe_core::config::translation_choice(), Some(1));
        std::fs::remove_dir(&workers).unwrap();
        key(&mut s, &[0x11, 8]);
        key(&mut s, &[13]);
        assert!(!screenfx::is_off(Vignette));
        assert_eq!(frame_work::depth_of_field(), Some(false));
        assert!(!frame_work::wire());
        assert_eq!(jaxe_core::config::recording_choice(), None);
        assert_eq!(std::fs::read_to_string(workers).unwrap(), "0");
        assert_eq!(s.opts[picture].wanted, Some(0));
    }

    #[test]
    fn quick_focus_and_vignette_toggle_independently() {
        if std::env::var_os("JAXE_TEST_QUICK_FX").is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("quick_focus_and_vignette_toggle_independently")
                .env("JAXE_TEST_QUICK_FX", "1")
                .env_remove("JAXE_DRIVE_BENCH")
                .output().unwrap();
            assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{}", String::from_utf8_lossy(&result.stdout));
            return;
        }
        let mut s = reflection_state();
        s.menu.page = TAB_QUICK;
        let vignette = crate::screenfx::Effect::Vignette;
        let before = crate::screenfx::is_off(vignette);
        let focus = jaxe_gpu::frame_work::depth_of_field().unwrap();
        s.menu.cursor[TAB_QUICK] = PROFILE_SLOTS + 4;
        act_on(&mut s, CONFIRM);
        assert_eq!(jaxe_gpu::frame_work::depth_of_field(), Some(!focus));
        assert_eq!(crate::screenfx::is_off(vignette), before);
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(crate::screenfx::is_off(vignette), !before);
        assert_eq!(jaxe_gpu::frame_work::depth_of_field(), Some(!focus));
    }

    #[test]
    fn quick_page_applies_a_picture_slot_and_bumpers_return_to_regular_pages() {
        let mut s = reflection_state();
        let dir = std::env::temp_dir().join(format!("jaxe-quick-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        s.path = dir.join("settings.ini");
        let p = on_page(&s, TAB_PICTURE)[0];
        s.opts[p].wanted = Some(0);
        save_profile(&s, 1);
        s.opts[p].wanted = None;
        s.menu.page = TAB_PAD;
        act_on(&mut s, NEXT_PAGE);
        assert_eq!(s.menu.page, TAB_QUICK);
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(s.opts[p].wanted, Some(0));
        act_on(&mut s, NEXT_PAGE);
        assert_eq!(s.menu.page, TAB_GAME);
        act_on(&mut s, NEXT_PAGE);
        assert_eq!(s.menu.page, TAB_PICTURE);
        act_on(&mut s, PREV_PAGE);
        assert_eq!(s.menu.page, TAB_GAME);
        act_on(&mut s, PREV_PAGE);
        assert_eq!(s.menu.page, TAB_QUICK);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn search_finds_a_different_page_and_reset_keeps_other_pages_and_named_preset() {
        let mut s = reflection_state();
        let dir = std::env::temp_dir().join(format!("jaxe-menu-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        s.path = dir.join("settings.ini");
        let o = s
            .opts
            .iter()
            .position(|o| o.def.key == "global_illumination_quality")
            .unwrap();
        let p = on_page(&s, TAB_PICTURE)[0];
        s.opts[o].wanted = Some(0);
        s.opts[p].wanted = Some(0);
        let key = |s: &mut State, k: &[u8]| {
            assert!(shortcuts::handle(s, k));
            shortcuts::handle(s, &[]);
        };
        key(&mut s, &[0xa2, b'F']);
        for k in b"ILLUMINATION" {
            key(&mut s, &[*k]);
        }
        assert_eq!(s.menu.page, TAB_UNTESTED);
        assert_eq!(on_page(&s, TAB_UNTESTED)[s.menu.cursor[TAB_UNTESTED]], o);
        key(&mut s, &[13]);
        key(&mut s, &[0x11, 8]);
        key(&mut s, &[27]);
        assert_eq!(s.opts[o].wanted, Some(0));
        key(&mut s, &[0x11, 8]);
        key(&mut s, &[13]);
        assert_eq!(s.opts[o].wanted, None);
        assert_eq!(s.opts[p].wanted, Some(0));
        save_profile(&s, 1);
        s.menu.page = TAB_CONTROLS;
        s.menu.cursor[TAB_CONTROLS] = control_rows()
            .iter()
            .position(|r| *r == ControlRow::Profiles)
            .unwrap();
        s.menu.edit = Some(1);
        key(&mut s, &[0x71]);
        key(&mut s, &[b'X']);
        key(&mut s, &[13]);
        save_profile(&s, 1);
        assert!(control_edit_choice_text(&s, ControlRow::Profiles, 1).ends_with(" X"));
        s.opts[p].wanted = None;
        load_profile(&mut s, 1);
        assert_eq!(s.opts[p].wanted, Some(0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn f10_shows_and_locks_high_only_when_full_size_reflections_override_gi() {
        for saved in ["default", "low", "medium", "high"] {
            for active in [true, false] {
                let mut s = reflection_state();
                s.menu.page = TAB_UNTESTED;
                s.live = true;
                let list = on_page(&s, TAB_UNTESTED);
                let at = list
                    .iter()
                    .position(|&i| s.opts[i].def.key == "global_illumination_quality")
                    .unwrap();
                s.menu.cursor[TAB_UNTESTED] = at;
                let i = list[at];
                let gi = &mut s.opts[i];
                let wanted = parse(gi.def, saved).unwrap();
                gi.title = Some(1.0); // The title started on Medium.
                gi.wanted = wanted;
                gi.running = wanted;
                let expected = gi.display_text(if active {
                    parse(gi.def, "high").unwrap()
                } else {
                    wanted
                });
                crate::settings::reflection_gi(&mut s.opts, active);
                let panel = settings_panel(&s);
                let spans = &list_row(&panel, setting_label(s.opts[i].def)).spans;
                // The value, in the middle of its box.
                let value = spans
                    .iter()
                    .find(|v| {
                        (FIELD_AT..FIELD_AT + FIELD_W).contains(&v.column)
                            && matches!(v.tone, Tone::Value | Tone::Fixed)
                    })
                    .unwrap();
                assert_eq!(value.text, expected, "saved={saved}, active={active}");
                assert_eq!(value.tone == Tone::Fixed, active);
                if active {
                    let when = spans.iter().find(|v| v.column == WHEN_AT).unwrap();
                    assert_eq!(when.text, jaxe_core::i18n::text("menu.when.locked"));
                }
                act_on(&mut s, CONFIRM);
                assert_eq!(s.menu.edit.is_none(), active);
                assert_eq!(s.opts[i].wanted, wanted);
            }
        }
    }

    #[test]
    fn deferred_shadow_edits_are_saved_without_touching_live_resources() {
        let mut s = reflection_state();
        s.path = std::env::temp_dir().join(format!("jaxe-deferred-{}.ini", std::process::id()));
        s.live = true;
        s.applied = true;
        for (key, value) in [
            ("rt_local_shadows", "medium"),
            ("rt_lod_light_shadows", "on"),
            ("bvh_quality", "high"),
        ] {
            let def = jaxe_game::settings::SETTINGS.iter().find(|d| d.key == key).unwrap();
            let row = s.opts.len();
            s.opts.push(Opt {
                def,
                wanted: None,
                running: None,
                fixed_by_reflections: false,
                queued: None,
                title: None,
                env: None,
            });
            change(&mut s, row, parse(def, value).unwrap());
            assert_eq!(s.opts[row].queued, None, "{key}");
            assert_eq!(s.opts[row].written(), None, "{key}");
            let saved = std::fs::read_to_string(&s.path).unwrap();
            assert!(saved.contains(&format!("{key} = {value}")));
        }
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn ultra_saved_by_f10_and_direct_launch_select_the_same_restart_mode() {
        let mut s = reflection_state();
        let row = |key| s.opts.iter().position(|o| o.def.key == key).unwrap();
        let quality = row("reflection_quality");
        let master = row("full_size_reflections");
        let gi = row("global_illumination_quality");
        let pick = |key: usize, value: &str| parse(s.opts[key].def, value).unwrap();
        let (ultra, high) = (pick(quality, "ultra"), pick(quality, "high"));
        let (on, off) = (pick(master, "on"), pick(master, "off"));
        let (low_gi, high_gi) = (pick(gi, "low"), pick(gi, "high"));
        s.opts[gi].wanted = low_gi;
        s.opts[gi].running = low_gi;
        s.live = true;
        change(&mut s, quality, ultra);
        assert!(s.opts[quality].queued.is_none());
        assert!(matches!(s.opts[quality].when(true), When::Start(_)));
        let text = std::fs::read_to_string(&s.path).unwrap();
        assert!(text.contains("full_size_reflections = on"));
        assert_eq!(s.opts[master].running, None);
        s.opts[master].wanted = off;
        crate::settings::reflection_startup(&mut s.opts);
        assert_eq!(s.opts[master].wanted, on);
        change(&mut s, quality, high);
        let text = std::fs::read_to_string(&s.path).unwrap();
        assert!(text.contains("full_size_reflections = off"));
        crate::settings::reflection_startup(&mut s.opts);
        assert_eq!(s.opts[master].wanted, off);
        assert_eq!(s.opts[quality].when(true), When::Reset);
        change(&mut s, master, on);
        assert_eq!(s.opts[quality].wanted, ultra);
        assert!(
            std::fs::read_to_string(&s.path)
                .unwrap()
                .contains("reflection_quality = ultra")
        );
        s.opts[quality].running = ultra;
        change(&mut s, master, off);
        assert_eq!(s.opts[quality].wanted, high);
        assert!(matches!(s.opts[quality].when(true), When::Start(_)));
        crate::settings::reflection_gi(&mut s.opts, false);
        assert_eq!(s.opts[gi].running, low_gi);
        crate::settings::reflection_gi(&mut s.opts, true);
        assert_eq!(s.opts[gi].running, high_gi);
        assert_eq!(s.opts[gi].wanted, low_gi);
        std::fs::remove_file(&s.path).unwrap();
    }

    #[test]
    fn global_illumination_leaves_ultra_at_the_next_start_only() {
        let mut s = reflection_state();
        s.path = std::env::temp_dir().join(format!("jaxe-gi-ultra-{}.ini", std::process::id()));
        s.live = true;
        let gi = s.opts.iter().position(|o| o.def.key == "global_illumination_quality").unwrap();
        let [medium, high, ultra] = ["medium", "high", "ultra"].map(|v| parse(s.opts[gi].def, v).unwrap());
        s.opts[gi].running = high;
        for to in [medium, ultra] {
            change(&mut s, gi, to);
            assert_eq!(s.opts[gi].queued.take(), Some(to)); // Every other step is given at once.
            s.opts[gi].running = to;
        }
        for to in [high, None, medium] {
            change(&mut s, gi, to);
            assert_eq!((s.opts[gi].wanted, s.opts[gi].queued, s.opts[gi].written()), (to, None, Some(3.0)));
        }
        assert!(std::fs::read_to_string(&s.path).unwrap().contains("global_illumination_quality = medium"));
        // Ultra as the title's own value counts too.
        (s.opts[gi].running, s.opts[gi].title) = (None, Some(3.0));
        assert!(matches!(s.opts[gi].when(true), When::Start(_)));
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn picture_saves_each_reflection_layer_for_the_next_start() {
        let path =
            std::env::temp_dir().join(format!("jaxe-reflections-{}.ini", std::process::id()));
        let mut s = State {
            path,
            file: file::File::parse("[picture]\nfull_size_reflections = off\n"),
            menu: Menu::default(),
            opts: jaxe_game::settings::SETTINGS
                .iter()
                .filter(|d| matches!(d.target, Target::FullSizeGlass | Target::FullSizeWater))
                .map(|def| Opt {
                    def,
                    wanted: None,
                    running: None,
                    fixed_by_reflections: false,
                    queued: None,
                    title: None,
                    env: None,
                })
                .collect(),
            manager: None,
            live: true,
            applied: false,
            applied_lod: None,
            ultrawide_output: None,
        };
        assert_eq!(on_page(&s, TAB_PICTURE).len(), 2);
        // Select on for glass, then off for water. Neither takes effect mid-frame.
        for key in [CONFIRM, LEFT, CONFIRM, DOWN, CONFIRM, RIGHT, CONFIRM] {
            act_on(&mut s, key);
        }
        assert!(
            s.opts
                .iter()
                .all(|o| o.running.is_none() && o.queued.is_none())
        );
        let text = std::fs::read_to_string(&s.path).unwrap();
        std::fs::remove_file(&s.path).unwrap();
        assert!(text.contains("full_size_reflections = off"));
        assert!(text.contains("full_size_glass = on"));
        assert!(text.contains("full_size_water = off"));

        // Reload the saved picks. Only the enabled layer should ask for the master switch.
        let saved = file::File::parse(&text);
        for opt in &mut s.opts {
            let entry = saved.entries().find(|e| e.key == opt.def.key).unwrap();
            opt.running = parse(opt.def, entry.value).unwrap();
            ours(opt.def.target, opt.written());
        }
        assert_eq!(
            ours_status(Target::FullSizeGlass),
            jaxe_core::i18n::text("status.reflections_required")
        );
        assert!(ours_status(Target::FullSizeWater).is_empty());
        ours(Target::FullSizeGlass, None);
        ours(Target::FullSizeWater, None);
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
                fixed_by_reflections: false,
                queued: None,
                title: None,
                env: None,
            }],
            manager: None,
            live: false,
            applied: false,
            applied_lod: None,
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

#[cfg(test)]
mod display_tests {
    use super::*;
    use crate::settings::{load, parse, requested_resolution, state, ultrawide_requested};

    /// The text of F10 > Controls with the cursor on `row`.
    fn controls_text(s: &mut State, row: ControlRow) -> String {
        s.menu.page = TAB_CONTROLS;
        s.menu.cursor[TAB_CONTROLS] = control_rows().iter().position(|&r| r == row).unwrap();
        keep_cursor_in_view(s);
        let lines = controls_panel(s).rows.into_iter().map(|row| {
            let spans: Vec<_> = row.spans.iter().map(|s| s.text.to_string()).collect();
            spans.join(" ")
        });
        lines.collect::<Vec<_>>().join(" ")
    }

    fn bind_row(key: &str) -> ControlRow {
        ControlRow::Bind(mnk::CONTROLS.iter().position(|c| c.key == key).unwrap())
    }

    #[test]
    fn f10_light_rt_start_defaults_to_half_and_saves_the_selected_percentage() {
        const NAME: &str = concat!(
            "settings::menu::display_tests::",
            "f10_light_rt_start_defaults_to_half_and_saves_the_selected_percentage"
        );
        let Some(path) = mnk::alone(NAME, Some(b"LightRT = P\n"), &[]) else {
            return;
        };
        jaxe_core::i18n::set_language(Some("en"));
        load(path.with_file_name("settings.ini"));
        let mut locked = state();
        let s = locked.as_mut().unwrap();
        let row = ControlRow::LightRtStart;
        assert!(controls_text(s, row).contains("Light RT start"));
        assert_eq!(control_row_info(row).1, "50%");
        act_on_controls(s, CONFIRM);
        for _ in 0..5 {
            act_on_controls(s, LEFT);
        }
        assert_eq!(control_edit_choice_text(s, row, s.menu.edit.unwrap()), "25%");
        act_on_controls(s, CONFIRM);
        assert!(controls_text(s, row).contains("25%"));
        let saved = std::fs::read_to_string(&path).unwrap();
        let b = mnk::parse(&saved).unwrap();
        assert_eq!(b.light_rt_start, 25);
        assert_eq!(b.keys_for("LightRT"), vec![b'P']);
        act_on_controls(s, CONFIRM);
        for _ in 0..5 {
            act_on_controls(s, RIGHT);
        }
        act_on_controls(s, CONFIRM);
        assert!(!std::fs::read_to_string(path).unwrap().contains("LightRTStart"));
        for bad in ["0", "23", "105", "fast"] {
            assert!(mnk::parse(&format!("LightRTStart = {bad}")).is_err());
        }
    }

    #[test]
    fn f10_refuses_the_wheel_for_held_controls_and_goes_on_listening() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_XBUTTONDOWN;
        const NAME: &str = concat!(
            "settings::menu::display_tests::",
            "f10_refuses_the_wheel_for_held_controls_and_goes_on_listening"
        );
        if mnk::alone(NAME, None, &[]).is_none() {
            return;
        }
        jaxe_core::i18n::set_language(Some("en"));
        let poll = || crate::settings::input_with_keys(0, false, &[]);
        for (control, works) in [
            ("MoveUp", false),
            ("LookLeft", false),
            ("RightStickMouse", false),
            ("LightRT", false),
            ("RTMore", false),
            ("FullRT", false),
            ("Camera", true),
            ("RT", true),
            ("DpadUp", true),
            ("AircraftGear", true),
        ] {
            let before = mnk::current().keys_for(control);
            listen_for_rebind(control);
            mnk::wheel_scroll(std::ptr::null_mut(), 120);
            poll();
            let keys = mnk::current().keys_for(control);
            if works {
                assert_eq!(keys, [mnk::WHEEL_UP], "{control}");
                continue;
            }
            assert_eq!(keys, before, "{control}");
            let text = controls_text(state().as_mut().unwrap(), bind_row(control));
            assert!(text.contains("This control is held. The wheel cannot do that."), "{text}");
            // Still listening: a mouse button is taken.
            mnk::note_button(WM_XBUTTONDOWN, 1 << 16);
            poll();
            assert_eq!(mnk::current().keys_for(control), [5], "{control}");
        }
    }

    #[test]
    fn a_rebind_row_says_the_button_icons_follow_at_the_next_start() {
        let Some(path) = mnk::alone(
            concat!(
                "settings::menu::display_tests::",
                "a_rebind_row_says_the_button_icons_follow_at_the_next_start"
            ),
            Some(b"Y = T\nLB = T\nnonsense\n"),
            &[],
        ) else {
            return;
        };
        jaxe_core::i18n::set_language(Some("en"));
        load(path.with_file_name("settings.ini"));
        let mut locked = state();
        let s = locked.as_mut().unwrap();
        const NEXT_START: &str = "Button icons change at the next start.";
        const NOW: &str = "Takes effect immediately";
        for row in [bind_row("Y"), ControlRow::Prompts] {
            let text = controls_text(s, row);
            assert!(text.contains(NEXT_START) && !text.contains(NOW), "{text}");
        }
        let text = controls_text(s, bind_row("Y"));
        assert!(text.contains("Shared with Weapon wheel (LB) (T)."), "{text}");
        // The page also shows what of the file did not count.
        assert!(text.contains("not understood and skipped: 3"), "{text}");
        let text = controls_text(s, ControlRow::InvertY);
        assert!(text.contains(NOW) && !text.contains(NEXT_START), "{text}");
    }

    #[test]
    fn camera_taps_and_reconfirming_the_saved_choice_change_the_live_view() {
        // Settings, bindings and camera input are process-wide.
        const CHILD: &str = "JAXE_TEST_CAMERA_CHILD";
        const NAME: &str = concat!(
            "settings::menu::display_tests::",
            "camera_taps_and_reconfirming_the_saved_choice_change_the_live_view"
        );
        if std::env::var_os(CHILD).is_none() {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("JAXE_") {
                    cmd.env_remove(key);
                }
            }
            let dir = std::env::temp_dir().join(format!("jaxe-camera-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let output = cmd
                .args(["--exact", NAME])
                .env(CHILD, &dir)
                .env("JAXE_MNK_BINDINGS", dir.join("bindings.ini"))
                .output()
                .unwrap();
            std::fs::remove_dir_all(dir).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        use crate::firstperson as fp;
        jaxe_core::i18n::set_language(Some("en"));
        let path = std::path::PathBuf::from(std::env::var_os(CHILD).unwrap()).join("settings.ini");
        std::fs::write(&path, "[picture]\nfirst_person = default\n").unwrap();
        load(path.clone());
        let mut locked = state();
        let s = locked.as_mut().unwrap();
        let rows = on_page(s, TAB_PICTURE);
        let row = rows
            .iter()
            .position(|&i| s.opts[i].def.target == Target::FirstPerson)
            .unwrap();
        s.menu.cursor[TAB_PICTURE] = row;
        keep_cursor_in_view(s);
        let switch = |s: &State| {
            let panel = settings_panel(s);
            let row = list_row(&panel, "First-person view");
            row.spans
                .iter()
                .find_map(|span| match span.tone {
                    Tone::Switch(value) => Some(value),
                    _ => None,
                })
                .unwrap()
        };
        let mut mode = 0u32;
        // SAFETY: local mode. The simulated distance cycle wraps on this tap.
        let mut select = || unsafe {
            fp::selecting(&mut mode, &mut 0, true, || true);
            mode
        };
        fp::camera(true);
        fp::camera(false);
        assert_eq!(select(), 2);
        let after_tap = switch(s);
        for key in [CONFIRM, CONFIRM] {
            act_on(s, key);
        }
        assert_eq!((after_tap, select(), switch(s)), (true, 0, false));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("first_person = default")
        );

        save_profile(s, 1);
        for reset in [false, true] {
            fp::camera(true);
            fp::camera(false);
            assert_eq!(select(), 2);
            if reset {
                shortcuts::handle(s, &[0x2e]); // Delete on the camera row
            } else {
                load_profile(s, 1);
            }
            assert_eq!(select(), 0);
        }

        for key in [CONFIRM, LEFT, CONFIRM] {
            act_on(s, key);
        }
        assert_eq!(select(), 2);
        fp::camera(true);
        fp::camera(false);
        assert_eq!(select(), 0);
        assert!(!switch(s));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("first_person = on")
        );
        for key in [CONFIRM, CONFIRM] {
            act_on(s, key);
        }
        assert_eq!(select(), 2);
        for key in [CONFIRM, LEFT, CONFIRM] {
            act_on(s, key);
        }
        assert_eq!(select(), 0);
        drop(locked);
        load(path);
        assert_eq!(select(), 0);
    }

    #[test]
    fn raymarch_quality_cycles_in_f10_and_only_changes_its_own_field() {
        // load() replaces the process-wide settings, including the menu.
        const CHILD: &str = "JAXE_TEST_RAYMARCH_CHILD";
        const NAME: &str = concat!(
            "settings::menu::display_tests::",
            "raymarch_quality_cycles_in_f10_and_only_changes_its_own_field"
        );
        if std::env::var_os(CHILD).is_none() {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("JAXE_") {
                    cmd.env_remove(key);
                }
            }
            cmd.args(["--exact", NAME]).env(CHILD, "1");
            let output = cmd.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        const KEY: &str = "volumetrics_raymarch_quality";
        jaxe_core::i18n::set_language(Some("en"));
        let dir = std::env::temp_dir().join(format!("jaxe-raymarch-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.ini");
        std::fs::write(
            &path,
            "[untested]\n\
             volumetrics_lighting_quality = high\n\
             volumetrics_raymarch_resolution_unclamped = on\n",
        )
        .unwrap();
        let apply = |original: u8, expected: u8| {
            load(path.clone());
            let mut block = [0u8; jaxe_game::settings::BLOCK_SIZE];
            block[0x4d8] = 4; // The title's custom volumetrics preset.
            block[0x5e4] = original;
            // SAFETY: this test owns a full writable settings block.
            unsafe { crate::settings::applying(block.as_mut_ptr()) };
            assert_eq!(block[0x4d8], 4);
            assert_eq!(&block[0x5e0..0x5e9], &[2, 0, 0, 0, expected, 0, 0, 0, 1]);
        };
        apply(1, 1); // An existing file without the key preserves Medium.
        for (text, value) in [
            ("low", 0),
            ("medium", 1),
            ("high", 2),
            ("ultra", 3),
            ("default", 2), // A game preset of High must also survive.
        ] {
            {
                let mut locked = state();
                let s = locked.as_mut().unwrap();
                s.live = true;
                s.menu.page = TAB_UNTESTED;
                let rows = on_page(s, TAB_UNTESTED);
                let row = rows
                    .iter()
                    .position(|&i| s.opts[i].def.key == KEY)
                    .expect(KEY);
                s.menu.cursor[TAB_UNTESTED] = row;
                keep_cursor_in_view(s);
                let panel = settings_panel(s);
                let selected = list_row(&panel, "Volumetric raymarch quality");
                assert_eq!(selected.band, Band::Selected);
                let i = rows[row];
                assert_eq!(s.opts[i].when(true), When::Reset);
                for action in [CONFIRM, RIGHT, CONFIRM] {
                    act_on(s, action);
                }
                assert_eq!(s.opts[i].queued, Some(parse(s.opts[i].def, text).unwrap()));
            }
            let saved = std::fs::read_to_string(&path).unwrap();
            let entry = format!("{KEY} = {text}");
            assert!(saved.lines().any(|line| line == entry));
            apply(2, value);
        }
        fog_grid_in_f10(&path);
        std::fs::remove_dir_all(dir).unwrap();
    }

    // Start from the old Untested entry. The Picture slider saves the same
    // key and leaves the running grid unchanged until settings are reloaded.
    fn fog_grid_in_f10(path: &std::path::Path) {
        const GRID: &str = "volumetrics_raymarch_resolution_unclamped";
        assert_eq!(crate::settings::fine_fog_grid(), None);
        for (action, next, percent, flag) in [
            (RIGHT, "75%", Some(75), 1),
            (RIGHT, "100%", Some(100), 1),
            (LEFT, "75%", Some(75), 1),
            (LEFT, "on", None, 1),
            (LEFT, "off", None, 0),
        ] {
            {
                let mut locked = state();
                let s = locked.as_mut().unwrap();
                s.live = true;
                s.menu.page = TAB_PICTURE;
                let rows = on_page(s, TAB_PICTURE);
                let row = rows.iter().position(|&i| s.opts[i].def.key == GRID).unwrap();
                s.menu.cursor[TAB_PICTURE] = row;
                keep_cursor_in_view(s);
                let opt = rows[row];
                let before = s.opts[opt].running;
                for action in [CONFIRM, action, CONFIRM] {
                    act_on(s, action);
                }
                let o = &s.opts[opt];
                assert_eq!(o.wanted, parse(o.def, next).unwrap());
                assert_eq!(o.running, before);
                assert!(matches!(o.when(true), When::Start(_)));
                assert!(o.queued.is_none());
            }
            let saved = std::fs::read_to_string(path).unwrap();
            assert!(saved.lines().any(|line| line == format!("{GRID} = {next}")));
            load(path.to_path_buf());
            assert_eq!(crate::settings::fine_fog_grid(), percent);
            let mut block = [0u8; jaxe_game::settings::BLOCK_SIZE];
            block[0x5e4] = 2;
            block[0x5ec] = 3;
            // SAFETY: the test owns this whole writable settings block.
            unsafe { crate::settings::applying(block.as_mut_ptr()) };
            assert_eq!(&block[0x5e4..=0x5ec], &[2, 0, 0, 0, flag, 0, 0, 0, 3]);
        }
        for content in ["[picture]\n", "[picture]\nvolumetrics_raymarch_resolution_unclamped = default\n"] {
            std::fs::write(path, content).unwrap();
            load(path.to_path_buf());
            // Both missing and default entries use 75% without pinning a manual choice.
            assert_eq!(crate::settings::fine_fog_grid(), Some(75));
            {
                let mut locked = state();
                let s = locked.as_mut().unwrap();
                let o = s.opts.iter().position(|o| o.def.key == GRID).unwrap();
                let opt = &s.opts[o];
                assert_eq!(opt.wanted, None);
                assert_eq!(opt.text(None), "default (75%)");
                assert_eq!(default_choice(opt.def), parse(opt.def, "75%").unwrap());
                camera_slider::edit(s, o, 0, RIGHT);
                assert_eq!(s.menu.edit, Some(4));
                camera_slider::edit(s, o, 4, BACK);
            }
            assert_eq!(std::fs::read_to_string(path).unwrap(), content);
            let mut block = [0u8; jaxe_game::settings::BLOCK_SIZE];
            // SAFETY: the test owns this whole writable settings block.
            unsafe { crate::settings::applying(block.as_mut_ptr()) };
            assert_eq!(block[0x5e8], 1);
        }
    }

    #[test]
    fn resolution_menu_survives_restart_and_keeps_wide_sizes_out_of_title_fields() {
        const NAME: &str = "settings::menu::display_tests::resolution_menu_survives_restart_and_keeps_wide_sizes_out_of_title_fields";
        const CHILD: &str = "JAXE_TEST_DISPLAY_CHILD";
        if std::env::var_os(CHILD).is_none() {
            for mode in ["file", "env", "off"] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", NAME]).env(CHILD, mode);
                for (key, _) in std::env::vars_os() {
                    if key.to_string_lossy().starts_with("JAXE_") {
                        cmd.env_remove(key);
                    }
                }
                if mode == "env" {
                    cmd.env("JAXE_RESOLUTION", "3440x1440");
                } else if mode == "off" {
                    cmd.env("JAXE_ULTRAWIDE", "off");
                }
                let output = cmd.output().unwrap();
                assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                    "{mode} {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            }
            return;
        }
        let mode = std::env::var(CHILD).unwrap();
        let dir = std::env::temp_dir().join(format!("jaxe-display-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.ini");
        let start = |resolution: &str, wide: &str| {
            std::fs::write(&path, format!("[picture]\nresolution = {resolution}\nultrawide = {wide}\nfov_scale = 1.25\n")).unwrap();
            load(path.clone());
        };
        start(if mode == "env" { "1920x1080" } else { "3440x1440" }, "off");
        assert_eq!(ultrawide_requested(), (mode != "off").then_some(Some((3440, 1440))));
        if mode != "env" { assert_eq!(requested_resolution(), None); }
        if mode == "file" {
            let choose = |key: &str, text: &str| {
                let mut locked = state();
                let s = locked.as_mut().unwrap();
                let at = s.opts.iter().position(|o| o.def.key == key).unwrap();
                assert!(on_page(s, TAB_PICTURE).contains(&at));
                let to = parse(s.opts[at].def, text).unwrap();
                change(s, at, to);
            };
            let lens = crate::fov::test_camera(1.1);
            let wide = lens(50.0);
            assert!(wide > 60.0 && wide < 61.0);
            let select_fov = || {
                let mut guard = state();
                let s = guard.as_mut().unwrap();
                s.menu.page = TAB_PICTURE;
                s.menu.cursor[TAB_PICTURE] = on_page(s, TAB_PICTURE)
                    .iter()
                    .position(|&i| s.opts[i].def.target == Target::FovScale)
                    .unwrap();
                keep_cursor_in_view(s);
            };
            select_fov();
            let tap = |key| {
                input(key, true);
                input(0, false);
            };
            tap(TOGGLE);
            tap(CONFIRM);
            tap(RIGHT);
            assert!(lens(50.0) > wide, "F10 must preview before confirmation");
            assert!(
                std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("fov_scale = 1.25")
            );
            tap(BACK);
            assert_eq!(lens(50.0), wide);
            for size in [(1280, 720), (1920, 1080), (3440, 1440), (3840, 2160)] {
                let (_, _, [left, top, right, bottom]) =
                    camera_slider::track(state().as_ref().unwrap(), size, |t, _| t == Target::FovScale).unwrap();
                let y = (top + bottom) / 2;
                camera_slider::start((left - 1, y), Some(size));
                camera_slider::move_to(right, true);
                input(0, false);
                assert_eq!(
                    lens(50.0),
                    wide,
                    "a drag starting outside the track is ignored"
                );
                crate::modules::lifecycle::test_menu_drag(size, left, left, y, || {
                    input(0, false);
                    assert!(lens(50.0) < 50.0);
                });
                crate::modules::lifecycle::test_menu_drag(size, left, right + 15, y, || {
                    input(0, false);
                    assert!(lens(50.0) > wide);
                });
                input(0, false);
                assert!(lens(50.0) > wide);
                assert_eq!(lens(15.0), 15.0);
                tap(TOGGLE);
                assert_eq!(lens(50.0), wide);
                tap(TOGGLE);
            }
            tap(CONFIRM);
            tap(RIGHT);
            tap(RIGHT);
            tap(CONFIRM);
            let saved = lens(50.0);
            assert!(saved > wide);
            tap(TOGGLE);
            load(path.clone());
            assert_eq!(lens(50.0), saved);
            assert!(std::fs::read_to_string(&path).unwrap().contains("1.35"));
            choose("fov_scale", "0.8");
            assert!(lens(50.0) < 50.0);
            choose("fov_scale", "1.0");
            assert_eq!(lens(50.0), 50.0);
            choose("fov_scale", "default");
            assert!(lens(50.0) > 50.0 && lens(50.0) < wide);
            let fallback = lens(50.0);
            select_fov();
            tap(TOGGLE);
            tap(CONFIRM);
            tap(RIGHT);
            assert!(lens(50.0) > 50.0 && lens(50.0) < fallback);
            tap(BACK);
            assert_eq!(lens(50.0), fallback);
            tap(TOGGLE);
            choose("foot_fov", "0.8");
            choose("vehicle_fov", "1.25");
            choose("first_person_fov", "1.4");
            choose("vehicle_camera_height", "0.3");
            choose("vehicle_follow_delay", "0.25");
            load(path.clone());
            assert!(lens(50.0) < 50.0);
            let follows = |us: u64| !crate::mousehook::should_bypass_auto_center_at(0, 1, us + 1);
            assert!(!follows(249_999));
            assert!(follows(250_000));
            choose("vehicle_follow_delay", "0");
            assert!(follows(0));
            choose("vehicle_follow_delay", "default");
            assert!(!follows(1_499_999));
            assert!(follows(1_500_000));

            let mut view = 0;
            // SAFETY: local camera selector fields, no native call.
            let mut select = |first| unsafe {
                crate::firstperson::set(first);
                crate::firstperson::selecting(&mut view, &mut 0, true, || unreachable!());
            };
            select(true);
            assert!(lens(50.0) > wide);
            select(false);
            let foot = lens(50.0);
            assert!(foot < 50.0);
            tap(TOGGLE);
            let size = (5120, 1440);
            let (_, _, [left, top, right, bottom]) =
                camera_slider::track(state().as_ref().unwrap(), size, |t, _| t == Target::FootFov).unwrap();
            let y = (top + bottom) / 2;
            crate::modules::lifecycle::test_menu_drag(size, left, right, y, || {
                input(0, false);
                assert!(lens(50.0) > wide);
            });
            tap(BACK);
            assert_eq!(lens(50.0), foot);
            tap(TOGGLE);
            choose("foot_fov", "default");
            assert_eq!(lens(50.0), fallback);
            start("1920x1080", "auto");
            assert_eq!(ultrawide_requested(), Some(None));
            assert_eq!(requested_resolution(), Some((1920, 1080)));
            start("1920x1080", "2560x1080");
            assert_eq!(ultrawide_requested(), Some(Some((2560, 1080))));
            for (w, h) in [(3440,1440),(3840,1600),(5120,2160),(3840,1080),(5120,1440),(2560,1080)] {
                choose("resolution", &format!("{w}x{h}"));
                load(path.clone());
                assert_eq!(ultrawide_requested(), Some(Some((w,h))));
                assert_eq!(requested_resolution(), None);
            }
            choose("resolution", "1920x1080");
            load(path.clone());
            assert_eq!(requested_resolution(), Some((1920, 1080)));
            assert_eq!(ultrawide_requested(), None);
            choose("resolution", "auto");
            load(path.clone());
            assert_eq!(ultrawide_requested(), Some(None));
            assert_eq!(requested_resolution(), Some((1920, 1080)));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    fn every_setting(tag: &str) -> State {
        State {
            path: std::env::temp_dir().join(format!("jaxe-layout-{tag}-{}.ini", std::process::id())),
            file: file::File::parse(""),
            menu: Menu::default(),
            opts: jaxe_game::settings::SETTINGS
                .iter()
                .map(|def| super::super::Opt {
                    def,
                    wanted: None,
                    running: None,
                    fixed_by_reflections: false,
                    queued: None,
                    title: None,
                    env: None,
                })
                .collect(),
            manager: None,
            live: false,
            applied: false,
            applied_lod: None,
            ultrawide_output: None,
        }
    }

    #[test]
    fn every_page_is_laid_out_at_the_same_size() {
        let mut s = every_setting("size");
        let mut pages = Vec::new();
        for page in [TAB_PICTURE, TAB_UNTESTED, TAB_GAME] {
            s.menu.page = page;
            pages.push(settings_panel(&s));
        }
        // A page of a few rows, narrower than the settings pages.
        pages.push(Panel {
            columns: COLUMNS,
            rows: vec![
                title_row(TAB_QUICK),
                rule(),
                row(Band::Plain, Vec::new()),
                rule(),
                hint_row("Esc close"),
            ],
        });
        let raw: Vec<(u16, u32)> = pages.iter().map(|p| (p.columns, overlay::menu_height(p))).collect();
        assert!(raw.iter().any(|&r| r != raw[0]), "the pages differ before they are laid out: {raw:?}");
        for page in pages {
            let page = laid_out(page);
            assert_eq!((page.columns, overlay::menu_height(&page)), (SETTINGS_COLUMNS, PAGE_HEIGHT));
            // The hints stay the last row, under the room added.
            assert!(page.rows.last().unwrap().spans.iter().any(|s| s.tone == Tone::Key));
        }
    }

    #[test]
    fn every_tab_keeps_the_title_band_and_space_for_fps() {
        for page in 0..PAGE_COUNT {
            let title = title_row(page);
            assert!(title.band == Band::Title);
            for item in &title.spans {
                let end = usize::from(item.column) + jaxe_core::i18n::display_width(&item.text);
                assert!(end <= usize::from(SETTINGS_COLUMNS) - 12, "tab {page}");
            }
        }
    }

    #[test]
    fn game_tab_is_reachable_in_both_directions_and_search_resets_only_game_rows() {
        let mut s = every_setting("game-search");
        for step in 1..=PAGE_COUNT {
            act_on(&mut s, NEXT_PAGE);
            assert_eq!(s.menu.page, step % PAGE_COUNT);
        }
        for step in 1..=PAGE_COUNT {
            act_on(&mut s, PREV_PAGE);
            assert_eq!(s.menu.page, PAGE_COUNT - step);
        }
        let find = |key| s.opts.iter().position(|o| o.def.key == key).unwrap();
        let music = find("game_volume_music");
        let traffic = find("game_vehicle_density");
        let graphics = find("fsr_quality");
        let key = |s: &mut State, keys: &[u8]| {
            assert!(shortcuts::handle(s, keys));
            shortcuts::handle(s, &[]);
        };
        key(&mut s, &[0x11, b'F']);
        for k in b"MUSIC" {
            key(&mut s, &[*k]);
        }
        key(&mut s, &[0x72]); // F3
        key(&mut s, &[13]);
        assert_eq!(s.menu.page, TAB_GAME);
        assert_eq!(on_page(&s, TAB_GAME)[s.menu.cursor[TAB_GAME]], music);
        change(&mut s, graphics, Some(2));
        change(&mut s, music, Some(0));
        s.live = true;
        change(&mut s, traffic, Some(1));
        assert_eq!(s.opts[traffic].queued, None);
        s.live = false;
        key(&mut s, &[0x11, 8]);
        key(&mut s, &[13]);
        assert_eq!(s.opts[music].wanted, None);
        assert_eq!(s.opts[traffic].wanted, None);
        assert_eq!(s.opts[graphics].wanted, Some(2));
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn game_tab_delete_keeps_the_untested_graphics_choice() {
        let mut s = every_setting("game-delete");
        let fsr = s
            .opts
            .iter()
            .position(|o| o.def.key == "fsr_quality")
            .unwrap();
        let aim = s
            .opts
            .iter()
            .position(|o| o.def.key == "game_aim_assist")
            .unwrap();
        change(&mut s, fsr, Some(4));
        change(&mut s, aim, Some(3));
        s.menu.page = TAB_GAME;
        s.menu.cursor[TAB_GAME] = on_page(&s, TAB_GAME)
            .iter()
            .position(|&i| i == aim)
            .unwrap();
        assert!(shortcuts::handle(&mut s, &[0x2e]));
        assert_eq!(s.opts[aim].wanted, None);
        assert_eq!(s.opts[fsr].wanted, Some(4));
        let saved = std::fs::read_to_string(&s.path).unwrap();
        let (graphics, game) = saved.split_once("[game]").unwrap();
        assert!(graphics.contains("fsr_quality = 4"));
        assert!(game.contains("game_aim_assist = default"));
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn delete_returns_only_the_highlighted_setting_to_its_default() {
        let mut s = every_setting("delete");
        s.menu.page = TAB_PICTURE;
        let list = on_page(&s, TAB_PICTURE);
        let at = |label: &str| list.iter().position(|&o| s.opts[o].def.label == label).unwrap();
        let (a, b) = (at("Upscaler sharpening"), at("Exposure (EV)"));
        let (oa, ob) = (list[a], list[b]);
        s.opts[oa].wanted = Some(3);
        s.opts[ob].wanted = Some(2);
        s.menu.cursor[TAB_PICTURE] = a;
        let key = |s: &mut State, k: &[u8]| {
            shortcuts::handle(s, k);
            shortcuts::handle(s, &[]);
        };
        key(&mut s, &[0x2e]);
        assert_eq!(s.opts[oa].wanted, None);
        assert_eq!(s.opts[ob].wanted, Some(2), "another setting keeps its value");
        // While a value is being chosen, Delete does nothing.
        s.menu.cursor[TAB_PICTURE] = b;
        act_on(&mut s, CONFIRM);
        assert!(s.menu.edit.is_some());
        key(&mut s, &[0x2e]);
        assert_eq!(s.opts[ob].wanted, Some(2));
        let _ = std::fs::remove_file(&s.path);
    }
}
