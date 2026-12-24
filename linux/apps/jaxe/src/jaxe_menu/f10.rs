//! The F10 menu: the settings in a panel of our own over the game, driven by the keyboard's arrows, Enter, Esc, Tab
//! and Home or by a pad. The input poll runs it; a change waits for the title's own thread (`flush`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use jaxe_core::f10::{
    self, BACK, CONFIRM, Card, Control, DOWN, Hint, Kind, LEFT, LINES, Line, NEXT_PAGE, PREV_PAGE, Panel, RESET, RIGHT, Row, Sheet, Span,
    TOGGLE, Tone, UP,
};
use jaxe_probe::Mutex;

use super::config::{self, draft};
use super::rows::{self, Row as Setting, TABS};
use super::{gpu_caps, graphics};

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// What a change does to other rows shows this often, once the title has taken it.
const REDRAW: Duration = Duration::from_millis(500);

const COLUMNS: usize = 76;
/// Settings shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
const LABEL_AT: usize = 2;
const VALUE_AT: usize = 34;
const WHEN_AT: usize = 63;
const HELP_ROWS: usize = 4;
/// The page whose last row is Quit.
const QUIT_PAGE: usize = 1;

struct Menu {
    held: u32,
    /// Set by the opening press: a pad opens the menu with buttons that turn its pages, so all are let go first.
    opening: bool,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    page: usize,
    cursor: [usize; TABS.len()],
    /// While a value is being chosen: its step.
    edit: Option<usize>,
    /// The chosen row acts by itself once everything is let go: a hotkey capture would take the confirming key.
    press: bool,
    /// The pause menu opened it on the quit question: Back there closes the menu.
    asked: bool,
    note: &'static str,
    drawn: Option<Instant>,
}

static MENU: Mutex<Menu> = Mutex::new(Menu::new());
static CHANGED: AtomicBool = AtomicBool::new(false);
static ASK_QUIT: AtomicBool = AtomicBool::new(false);

pub fn install() {
    f10::install(poll);
}

/// Applies and saves what the menu changed; the title's settings poll calls it.
pub fn flush() {
    if CHANGED.swap(false, Ordering::AcqRel) {
        config::finish_output(true);
        draft::finish();
        // The launcher holds the file: tried again at the next poll.
        CHANGED.fetch_or(!config::try_save(), Ordering::AcqRel);
    }
}

/// Opens the menu on its quit question at the next poll: the pause menu's Quit to Desktop.
pub fn ask_quit() {
    ASK_QUIT.store(true, Ordering::Release);
}

fn poll(held: u32) {
    let mut menu = MENU.lock().unwrap_or_else(|e| e.into_inner());
    let pressed = held & !std::mem::replace(&mut menu.held, held);
    let quit = ASK_QUIT.swap(false, Ordering::AcqRel);
    // A mod waiting for its new hotkey gets every key until they are let go.
    let capturing = jaxe_runtime::mods::hotkey_capture_active();
    if (quit || pressed & TOGGLE != 0) && !capturing {
        if f10::open() && !quit {
            f10::hide();
        } else if matches!(crate::frame_input::layer(), jaxe_gpu::hud::BenchmarkLayer::None) {
            menu.open(quit);
        }
        return;
    }
    menu.opening = capturing || menu.opening && held != 0;
    if !f10::open() {
        return;
    }
    let now = Instant::now();
    let act = if menu.opening { 0 } else { pressed | menu.repeated(held, pressed, now) };
    if act != 0 {
        menu.act(act);
    }
    if held == 0 && std::mem::take(&mut menu.press) {
        let (rows, _) = listed(menu.page);
        if let Some(press) = rows.get(menu.cursor[menu.page]).and_then(|row| row.press.as_ref()) {
            press();
        }
    }
    if f10::open() && (act != 0 || menu.drawn.is_none_or(|at| now - at >= REDRAW)) {
        menu.show();
    }
}

/// The page's settings, and how many rows it lists: Quit is one more, and no setting.
fn listed(page: usize) -> (Vec<Setting>, usize) {
    let rows = rows::of(page);
    let count = rows.len() + usize::from(page == QUIT_PAGE);
    (rows, count)
}

impl Menu {
    const fn new() -> Self {
        Self { held: 0, opening: false, repeat: None, page: 0, cursor: [0; TABS.len()], edit: None, press: false, asked: false, note: "", drawn: None }
    }

    fn open(&mut self, quit: bool) {
        gpu_caps::get();
        config::reconcile_with_gpu_caps();
        graphics::reload();
        (self.edit, self.note, self.repeat, self.opening, self.press, self.asked) = (None, "", None, true, false, quit);
        if quit {
            // Past the last row: `show` puts the cursor on it.
            (self.page, self.cursor[QUIT_PAGE], self.edit) = (QUIT_PAGE, usize::MAX, Some(0));
            self.note = "Quit to Desktop? Confirm to quit, Back to stay.";
        }
        self.show();
    }

    fn repeated(&mut self, held: u32, pressed: u32, now: Instant) -> u32 {
        let down = pressed & DIRECTIONS;
        if down != 0 {
            self.repeat = Some((down & down.wrapping_neg(), now + REPEAT_AFTER));
            return 0;
        }
        match self.repeat {
            Some((direction, _)) if held & direction == 0 => self.repeat = None,
            Some((direction, at)) if now >= at => {
                self.repeat = Some((direction, now + REPEAT_EVERY));
                return direction;
            }
            _ => {}
        }
        0
    }

    fn act(&mut self, act: u32) {
        let (rows, count) = listed(self.page);
        self.note = "";
        if count == 0 {
            self.edit = None;
        }
        let at = self.cursor[self.page].min(count.saturating_sub(1));
        let row = rows.get(at);
        if let Some(step) = self.edit {
            let steps = row.map_or(1, |row| row.steps);
            if act & BACK != 0 {
                self.edit = None;
                if self.asked {
                    f10::hide();
                }
            } else if act & CONFIRM != 0 {
                self.edit = None;
                match row {
                    Some(row) => change(|| row.set(step)),
                    None => {
                        config::write_back();
                        jaxe_win32::psm::end_title("Quit to desktop from the F10 menu");
                    }
                }
            } else if act & (UP | LEFT) != 0 {
                self.edit = Some(step.saturating_sub(1));
            } else if act & (DOWN | RIGHT) != 0 {
                self.edit = Some((step + 1).min(steps - 1));
            }
            return;
        }
        let pages = rows::tabs();
        if act & BACK != 0 {
            f10::hide();
        } else if act & (LEFT | PREV_PAGE) != 0 {
            self.page = (self.page + pages - 1) % pages;
        } else if act & (RIGHT | NEXT_PAGE) != 0 {
            self.page = (self.page + 1) % pages;
        } else if count == 0 {
        } else if act & UP != 0 {
            self.cursor[self.page] = (at + count - 1) % count;
        } else if act & DOWN != 0 {
            self.cursor[self.page] = (at + 1) % count;
        } else if act & CONFIRM != 0 {
            match row {
                Some(row) if row.locked.is_some() => {}
                Some(row) if row.press.is_some() => self.press = true,
                Some(row) => self.edit = Some(row.at),
                None => self.edit = Some(0),
            }
        } else if act & RESET != 0
            && let Some(row) = row
            && row.locked.is_none()
        {
            change(|| row.reset());
            self.note = "Back to its default.";
        }
    }

    fn show(&mut self) {
        self.drawn = Some(Instant::now());
        self.page = self.page.min(rows::tabs() - 1);
        let (rows, count) = listed(self.page);
        self.cursor[self.page] = self.cursor[self.page].min(count.saturating_sub(1));
        f10::show(panel(self.page, &rows, count, self.cursor[self.page], self.edit, self.note));
    }
}

/// Makes `edit` on the draft, for `flush` to apply.
fn change(edit: impl FnOnce()) {
    draft::begin();
    edit();
    CHANGED.store(true, Ordering::Release);
}

fn span(column: usize, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

/// `text` in at most `width` characters.
fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width { text.to_owned() } else { text.chars().take(width - 2).chain("..".chars()).collect() }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    lines
}

fn panel(page: usize, rows: &[Setting], count: usize, at: usize, edit: Option<usize>, note: &str) -> Panel {
    let tabs = &TABS[..rows::tabs()];
    let mut title = vec![span(1, "jaxe  Settings", Tone::Heading)];
    let mut column = COLUMNS - tabs.iter().map(|name| name.len() + 3).sum::<usize>();
    for (n, name) in tabs.iter().enumerate() {
        let (text, tone) = if n == page { (format!("[{name}]"), Tone::Value) } else { (format!(" {name} "), Tone::Dim) };
        title.push(span(column, text, tone));
        column += name.len() + 3;
    }
    let chosen = rows.get(at);
    let place = format!("{}/{count}", (at + 1).min(count));
    let mut out = vec![
        Row::Text(title),
        Row::Text(vec![
            span(1, cut(chosen.map_or("", |row| &row.group), COLUMNS / 2), Tone::Dim),
            span(COLUMNS - 1 - place.len(), place, Tone::Dim),
        ]),
        Row::Rule,
    ];
    // The cursor stays in view, in the middle where the list is long enough.
    let top = at.saturating_sub(VISIBLE / 2).min(count.saturating_sub(VISIBLE));
    for n in top..top + VISIBLE {
        let here = n == at;
        let label = if here { Tone::Heading } else { Tone::Text };
        let edit = edit.filter(|_| here);
        let spans = match rows.get(n) {
            Some(row) => {
                let value = row.text(edit.unwrap_or(row.at));
                let (value, tone) = match edit {
                    Some(_) => (format!("< {} >", cut(&value, WHEN_AT - VALUE_AT - 5)), Tone::Value),
                    None => (cut(&value, WHEN_AT - VALUE_AT - 1), if row.locked.is_some() { Tone::Locked } else { Tone::Value }),
                };
                let (when, when_tone) = when(row);
                vec![
                    span(LABEL_AT, cut(&row.title, VALUE_AT - LABEL_AT - 1), label),
                    span(VALUE_AT, value, tone),
                    span(WHEN_AT, when, when_tone),
                ]
            }
            None if n < count => {
                let ask = if edit.is_some() { "< Quit now >" } else { "" };
                vec![span(LABEL_AT, "Quit to desktop", label), span(VALUE_AT, ask, Tone::Value)]
            }
            None => Vec::new(),
        };
        out.push(if here && n < count { Row::Chosen(spans) } else { Row::Text(spans) });
    }
    out.push(Row::Rule);
    let mut help = wrap(chosen.map_or("Ends the game. Unsaved progress is lost.", |row| &row.help), COLUMNS - 2);
    if let Some(why) = chosen.and_then(|row| row.locked).filter(|why| !why.is_empty()) {
        help.truncate(HELP_ROWS - 1);
        help.push(why.to_owned());
    }
    help.resize(HELP_ROWS, String::new());
    out.extend(help.into_iter().map(|line| Row::Text(vec![span(1, line, Tone::Text)])));
    out.push(Row::Text(vec![span(1, note, Tone::Now)]));
    out.push(Row::Rule);
    let hints = if edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        "Up/Down move  Left/Right page  A/Enter change  Y/Home default  B/Esc close"
    };
    out.push(Row::Text(vec![span(1, hints, Tone::Dim)]));
    Panel { columns: COLUMNS, rows: out, sheet: Some(sheet(page, rows, count, at, edit, note)) }
}

/// The page as `panel` has it, for the painter with controls.
fn sheet(page: usize, rows: &[Setting], count: usize, at: usize, edit: Option<usize>, note: &str) -> Sheet {
    let mut lines = Vec::new();
    let mut cursor = 0;
    let mut group = "";
    for n in 0..count {
        let here = n == at;
        let edit = edit.filter(|_| here);
        let row = rows.get(n);
        let own = row.map_or("Jaxe", |row| &*row.group);
        if own != group {
            group = own;
            lines.push(Line::Group(own.to_owned()));
        }
        if here {
            cursor = lines.len();
        }
        lines.push(match row {
            Some(row) => {
                let step = edit.unwrap_or(row.at);
                let kind = if row.press.is_some() {
                    Kind::Button
                } else if let Some(on) = row.switch(step) {
                    Kind::Switch(on)
                } else if row.slides && row.steps > 1 {
                    Kind::Slider((step * 1000 / (row.steps - 1)) as u16)
                } else {
                    Kind::Choice { at: step, of: row.steps }
                };
                let (when, tone) = when(row);
                Line::Setting {
                    label: row.title.clone(),
                    chosen: here,
                    control: Control { kind, text: row.text(step), editing: edit.is_some(), locked: row.locked.is_some() },
                    when: Some((when.to_owned(), tone)),
                }
            }
            None => Line::Setting {
                label: "Quit to desktop".to_owned(),
                chosen: here,
                control: Control {
                    kind: Kind::Button,
                    text: if edit.is_some() { "Quit now" } else { "Quit" }.to_owned(),
                    editing: edit.is_some(),
                    locked: false,
                },
                when: None,
            },
        });
    }
    // The cursor stays in view, in the middle where the list is long enough, and the first line names its group.
    let top = cursor.saturating_sub(LINES / 2).min(lines.len().saturating_sub(LINES));
    let above = lines[..top].iter().rfind(|line| matches!(line, Line::Group(_))).cloned();
    lines.drain(..top);
    lines.truncate(LINES);
    if let (Some(above), Some(first @ Line::Setting { chosen: false, .. })) = (above, lines.first_mut()) {
        *first = above;
    }

    let chosen = rows.get(at);
    let locked = chosen.and_then(|row| row.locked).filter(|why| !why.is_empty());
    let hint = |keys: &[&'static str], does| Hint { keys: keys.to_vec(), does };
    let card = Card {
        title: chosen.map_or("Quit to desktop", |row| &row.title).to_owned(),
        help: chosen.map_or("Ends the game. Unsaved progress is lost.", |row| &row.help).to_owned(),
        applies: chosen.map(when).map(|(when, tone)| (when.to_owned(), tone)),
        note: match (note, locked) {
            ("", None) => None,
            ("", Some(why)) => Some((why.to_owned(), Tone::Later)),
            (note, _) => Some((note.to_owned(), Tone::Now)),
        },
        hint: chosen.filter(|row| row.locked.is_none() && edit.is_none()).map(|_| hint(&["Home", "Y"], "Reset to default")),
    };
    // Only the keys that do something on this row now.
    let mut hints = Vec::new();
    if edit.is_none() {
        hints.extend([hint(&["Up", "Down"], "Move"), hint(&["Left", "Right"], "Page")]);
    } else if chosen.is_some_and(|row| row.steps > 1) {
        hints.push(hint(&["Left", "Right"], "Choose"));
    }
    match chosen {
        Some(row) if row.locked.is_some() => {}
        Some(_) => hints.push(hint(&["Enter", "A"], if edit.is_some() { "Set" } else { "Change" })),
        None => hints.push(hint(&["Enter", "A"], "Quit")),
    }
    hints.push(hint(&["Esc", "B"], if edit.is_some() { "Cancel" } else { "Close" }));
    Sheet {
        tabs: TABS[..rows::tabs()].iter().map(|name| (*name).to_owned()).collect(),
        tab: page,
        lines,
        card,
        place: format!("{} / {count}", (at + 1).min(count)),
        hints,
    }
}

/// When a change to `row` counts.
fn when(row: &Setting) -> (&'static str, Tone) {
    if row.locked.is_some() {
        ("locked", Tone::Locked)
    } else if row.later {
        ("next start", Tone::Later)
    } else {
        ("now", Tone::Now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings are installed once a process, and other tests run without them.
    #[test]
    fn the_pages_hold_with_settings_installed() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "jaxe_menu::f10::tests::installed"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    #[ignore = "run by the_pages_hold_with_settings_installed, in a process of its own"]
    fn installed() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        std::fs::write(&file, "[display]\nlens_flare = 0.25\nstarbursts = 0.5\nlens_ghosts = 0.75\nexposure = -0.5\ntexture_filtering = 8\npaused_fps = 60\nloading_fps = 30\nbackground_fps = 5\n[input]\nmouse_invert_y = true\nvehicle_auto_centre = \"off\"\n").unwrap();
        let settings = crate::settings::resolve(Some(&file), None, &[]).unwrap().settings;
        crate::settings::install(&settings, &crate::settings::Decided::outside_a_run(&settings.experiments));
        crate::settings::install_written(crate::settings::Written { file: file.clone(), profile: None, pinned: Vec::new() });
        config::seed();
        the_file_reaches_what_reads_it();
        graphics::reload();
        let title = crate::rain::tests::FakeTitle::placed();
        every_value_has_text_and_every_page_fits();
        page_pictures();
        letting_go_of_the_pads_chord_turns_no_page();
        the_pause_menus_quit_asks_first_and_back_closes_it();
        a_choice_stops_at_its_ends_and_back_leaves_it();
        the_keys_named_are_the_ones_that_do_something();
        a_confirmed_choice_is_queued_and_reset_takes_it_back();
        the_rain_fix_row_reaches_the_placed_hook_and_the_file(&title, &file);
    }

    fn the_rain_fix_row_reaches_the_placed_hook_and_the_file(title: &crate::rain::tests::FakeTitle, file: &std::path::Path) {
        let row = || listed(0).0.into_iter().find(|row| row.title == "Rain fix").expect("a row for the placed hook");
        let saved = || std::fs::read_to_string(file).unwrap().contains("rain_fix = false");
        assert_eq!((row().at, title.step(), saved()), (1, 0.75, false));
        change(|| row().set(0));
        flush();
        assert_eq!((row().at, title.step(), saved()), (0, -1.0, true));
        change(|| row().reset());
        flush();
        assert_eq!((row().at, title.step(), saved()), (1, 0.75, false));
    }

    fn the_file_reaches_what_reads_it() {
        use jaxe_gpu::d3d12x::lens::{Light, strength};
        assert_eq!([Light::Halos, Light::Starbursts, Light::Ghosts].map(strength), [0.25, 0.5, 0.75]);
        assert_eq!(jaxe_gpu::vk::compose::grade::exposure(), -0.5);
        let at_launch = jaxe_gpu::settings::settings();
        assert_eq!(at_launch.texture_filtering, 8);
        assert_eq!([at_launch.rest.paused, at_launch.rest.loading, at_launch.rest.background], [60, 30, 5]);
        assert!(rico::mouse_tune::current().turn_invert_y);
        assert_eq!(rico::settings::settings().vehicle_auto_centre, rico::settings::AutoCentre::Off);
    }

    fn every_value_has_text_and_every_page_fits() {
        for (page, name) in TABS[..rows::tabs()].iter().enumerate() {
            let (rows, count) = listed(page);
            assert!(!rows.is_empty(), "{name} is empty");
            for row in &rows {
                assert!(!row.title.is_empty() && !row.group.is_empty(), "{name}: a row has no name: {}", row.help);
                assert!(row.title.chars().count() < VALUE_AT - LABEL_AT, "{name}: {} is cut off", row.title);
                assert!(row.at < row.steps, "{name}: {}", row.title);
                for step in 0..row.steps {
                    let text = row.text(step);
                    assert!(!text.is_empty(), "{name}: {} has no text at {step}", row.title);
                    assert!(text.chars().count() <= WHEN_AT - VALUE_AT - 5, "{name}: {}: {text} is cut off", row.title);
                }
            }
            for at in 0..count {
                let panel = panel(page, &rows, count, at, Some(0), "");
                assert_eq!(panel.rows.iter().filter(|row| matches!(row, Row::Chosen(_))).count(), 1, "{name}: {at}");
                let sheet = panel.sheet.as_ref().unwrap();
                assert!(sheet.lines.len() <= LINES && matches!(sheet.lines[0], Line::Group(_)), "{name}: {at}");
                let titles: Vec<_> = sheet.lines.iter().filter_map(|line| match line {
                    Line::Setting { label, chosen: true, .. } => Some(label.as_str()),
                    _ => None,
                }).collect();
                assert_eq!(titles, [rows.get(at).map_or("Quit to desktop", |row| &row.title)], "{name}: {at}");
                for row in &panel.rows {
                    let (Row::Text(spans) | Row::Chosen(spans)) = row else { continue };
                    for span in spans {
                        assert!(span.column + span.text.chars().count() <= COLUMNS, "{name}: {:?} runs over", span.text);
                    }
                }
            }
        }
    }

    /// `F10_PICTURES=/folder`: writes the real pages there as glass shows them.
    fn page_pictures() {
        let Some(folder) = std::env::var_os("F10_PICTURES").map(std::path::PathBuf::from) else { return };
        jaxe_gpu::hud::set_theme([0xe2, 0x6b, 0xb0], [0x13, 0x10, 0x18]);
        for (page, name) in TABS[..rows::tabs()].iter().enumerate() {
            let (rows, count) = listed(page);
            let longest = (0..rows.len()).max_by_key(|&n| rows[n].help.len()).unwrap();
            println!("{name}: {count} rows, longest help {} letters: {}", rows[longest].help.len(), rows[longest].title);
            for (what, at, edit) in [("first", 0, None), ("help", longest, Some(rows[longest].at)), ("last", count - 1, None)] {
                let ((w, h), pixels) = jaxe_gpu::hud::menu_look(&panel(page, &rows, count, at, edit, ""), (2560, 1440));
                std::fs::write(folder.join(format!("{page}-{what}-{w}x{h}.out")), pixels.as_flattened()).unwrap();
            }
        }
    }

    fn letting_go_of_the_pads_chord_turns_no_page() {
        let page = || MENU.lock().unwrap().page;
        for held in [TOGGLE, PREV_PAGE | NEXT_PAGE, NEXT_PAGE, 0] {
            poll(held);
            assert!(f10::open() && page() == 0, "{held:#x}");
        }
        poll(NEXT_PAGE);
        assert_eq!(page(), 1);
        poll(0);
        poll(BACK);
        assert!(!f10::open() && f10::holds_input());
    }

    fn the_pause_menus_quit_asks_first_and_back_closes_it() {
        poll(CONFIRM);
        ask_quit();
        // The press that chose the pause menu's row is still down, and must not answer the question.
        for held in [CONFIRM, CONFIRM, 0] {
            poll(held);
            let menu = MENU.lock().unwrap();
            assert!(f10::open() && menu.page == QUIT_PAGE && menu.edit == Some(0), "{held:#x}");
            assert_eq!(menu.cursor[QUIT_PAGE], listed(QUIT_PAGE).0.len());
        }
        poll(BACK);
        assert!(!f10::open());
        poll(0);
    }

    fn overlays() -> Menu {
        Menu { page: TABS.iter().position(|tab| *tab == "HUD").unwrap(), ..Menu::new() }
    }

    fn a_choice_stops_at_its_ends_and_back_leaves_it() {
        let mut menu = overlays();
        menu.edit = Some(0);
        menu.act(LEFT);
        assert_eq!(menu.edit, Some(0));
        menu.act(RIGHT);
        assert_eq!(menu.edit, Some(1));
        menu.act(BACK);
        assert_eq!(menu.edit, None);
        assert!(!CHANGED.load(Ordering::Acquire));
    }

    fn the_keys_named_are_the_ones_that_do_something() {
        for page in 0..rows::tabs() {
            let (rows, count) = listed(page);
            for at in 0..count {
                let row = rows.get(at);
                for edit in [None, Some(row.map_or(0, |row| row.at))] {
                    if edit.is_some() && row.is_some_and(|row| row.locked.is_some() || row.press.is_some()) {
                        continue;
                    }
                    let does = |keys: &[u32]| {
                        keys.iter().any(|&key| {
                            let mut menu = Menu { page, edit, ..Menu::new() };
                            menu.cursor[page] = at;
                            menu.act(key);
                            (menu.page, menu.cursor[page], menu.edit, menu.press, menu.note) != (page, at, edit, false, "")
                        })
                    };
                    let sheet = sheet(page, &rows, count, at, edit, "");
                    let named = |key| sheet.hints.iter().chain(&sheet.card.hint).any(|hint| hint.keys.contains(&key));
                    let case = format!("page {page}, {}, editing: {}", row.map_or("Quit", |row| &row.title), edit.is_some());
                    assert_eq!(named("Left"), does(&[LEFT, RIGHT]), "Left and Right: {case}");
                    assert_eq!(named("Home"), does(&[RESET]), "Home: {case}");
                    // Confirming the quit question ends the title.
                    assert_eq!(named("Enter"), row.is_none() || does(&[CONFIRM]), "Enter: {case}");
                }
            }
        }
        CHANGED.store(false, Ordering::Release);
    }

    fn a_confirmed_choice_is_queued_and_reset_takes_it_back() {
        let mut menu = overlays();
        let shown = |menu: &Menu| listed(menu.page).0[0].at;
        let before = shown(&menu);
        menu.act(CONFIRM);
        menu.act(RIGHT);
        menu.act(CONFIRM);
        assert_eq!(shown(&menu), before + 1);
        assert!(CHANGED.load(Ordering::Acquire));
        menu.act(RESET);
        assert_eq!(shown(&menu), before);
    }

    #[test]
    fn a_held_direction_repeats_until_it_is_let_go() {
        let mut menu = overlays();
        let now = Instant::now();
        assert_eq!(menu.repeated(DOWN, DOWN, now), 0);
        assert_eq!(menu.repeated(DOWN, 0, now), 0);
        assert_eq!(menu.repeated(DOWN, 0, now + REPEAT_AFTER), DOWN);
        assert_eq!(menu.repeated(0, 0, now + REPEAT_AFTER * 3), 0);
    }
}
