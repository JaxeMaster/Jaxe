use super::*;
use jaxe_core::i18n::text;

#[derive(Clone, Copy)]
enum Prompt {
    Search,
    Rename(usize),
    Slot(usize),
    Reset,
}

#[derive(Default)]
pub(super) struct Input {
    previous: Vec<u8>,
    prompt: Option<Prompt>,
    query: String,
}

impl Input {
    pub(super) fn prompt_active(&self) -> bool {
        self.prompt.is_some()
    }
}

pub(super) fn layout(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split(',').map(|s| s.trim().parse::<u32>().ok());
    let pos = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(pos)
}

fn name(s: &State, slot: usize) -> Option<String> {
    let sections = profile_sections(&std::fs::read_to_string(profiles_path(s)).ok()?);
    sections
        .get(&slot)?
        .iter()
        .find(|(k, _)| k == "name")
        .map(|(_, n)| n.chars().take(16).collect())
}

pub(super) fn named(s: &State, slot: usize, key: &'static str) -> String {
    let label = jaxe_core::i18n::format(key, &[&slot]);
    name(s, slot).map_or(label.clone(), |n| format!("{label} {n}"))
}

fn rename(s: &State, slot: usize, value: &str) -> String {
    let path = profiles_path(s);
    let mut sections = match std::fs::read_to_string(&path) {
        Ok(data) => profile_sections(&data),
        Err(e) => return e.to_string(),
    };
    let Some(entries) = sections.get_mut(&slot) else {
        return jaxe_core::i18n::format("menu.profile.empty", &[&slot]);
    };
    entries.retain(|(k, _)| k != "name");
    if !value.trim().is_empty() {
        entries.push(("name".to_owned(), value.trim().to_owned()))
    }
    match save(&path, &profiles_text(&sections)) {
        Ok(()) => named(s, slot, "menu.profile.load"),
        Err(e) => e.to_string(),
    }
}

fn reset(s: &mut State) -> String {
    match s.menu.page {
        TAB_CONTROLS => {
            if let Err(e) = mnk::reset_defaults() {
                return e.to_string();
            }
            crate::mousehook::sync_vehicle_auto_center_from_env();
        }
        TAB_HUD => {
            perf::set_items(perf::ALL_ITEMS);
            for i in 0..perf::ITEMS.len() {
                perf::set_placement(i, None)
            }
            if let Err(e) = save_hud() {
                return e;
            }
        }
        TAB_PAD => padcfg::reset(),
        TAB_QUICK => {
            if let Err(message) = quick::reset() {
                return message.to_owned();
            }
        }
        page => {
            for o in on_page(s, page) {
                if s.opts[o].env.is_none() && !s.opts[o].fixed_by_reflections {
                    change(s, o, None)
                }
            }
        }
    }
    text("menu.page.done").to_owned()
}

fn find(s: &mut State, next: bool) -> usize {
    let query = s.menu.shortcuts.query.trim().to_lowercase();
    if query.is_empty() {
        return 0;
    }
    let mut hits = Vec::new();
    let mut check = |page: usize, at: usize, label: &str, detail: &str, key: &str| {
        if [label, detail, key]
            .iter()
            .any(|v| v.to_lowercase().contains(&query))
        {
            hits.push((page, at))
        }
    };
    for page in [TAB_PICTURE, TAB_UNTESTED, TAB_GAME] {
        for (at, o) in on_page(s, page).into_iter().enumerate() {
            let d = s.opts[o].def;
            check(page, at, setting_label(d), setting_about(d), d.key);
        }
    }
    for (at, item) in control_rows().into_iter().enumerate() {
        let (label, _, _, about) = control_row_info(item);
        let action = if let ControlRow::Bind(i) = item {
            control_meta(i).label.to_owned()
        } else {
            String::new()
        };
        check(TAB_CONTROLS, at, label, about, &action);
    }
    for (at, item) in hud_rows().into_iter().enumerate() {
        let label = match item {
            HudRow::Item(i) => hud_item_text(i, "label"),
            HudRow::Mode => text("menu.hud.mode.label"),
            HudRow::Mark => text("menu.hud.mark.label"),
            HudRow::ShowAll => text("menu.hud.show_all.label"),
        };
        check(TAB_HUD, at, label, "", "hud");
    }
    for (at, item) in pad_rows().into_iter().enumerate() {
        check(TAB_PAD, at, &pad_label(item), "", "pad")
    }
    for (at, (label, _)) in quick::controls(s).into_iter().enumerate() {
        check(TAB_QUICK, at, &label, "", "quick");
    }
    if !hits.is_empty() {
        let here = (s.menu.page, s.menu.cursor[s.menu.page]);
        let idx = if next {
            hits.iter()
                .position(|v| *v == here)
                .map_or(0, |i| (i + 1) % hits.len())
        } else {
            0
        };
        let (page, at) = hits[idx];
        s.menu.page = page;
        s.menu.cursor[page] = at;
        keep_cursor_in_view(s);
    }
    hits.len()
}

fn adjust(s: &mut State, key: u8) -> bool {
    let Some(&HudRow::Item(i)) = hud_rows().get(s.menu.cursor[TAB_HUD]) else {
        return false;
    };
    let [mut x, mut y, mut size] = perf::placement(i).unwrap_or([5, 5, 100]);
    match key {
        0x25 => x = x.saturating_sub(5),
        0x26 => y = y.saturating_sub(5),
        0x27 => x += 5,
        0x28 => y += 5,
        0xbb | 0x6b => size += 10,
        0xbd | 0x6d => size = size.saturating_sub(10),
        0x24 => {}
        _ => return false,
    }
    perf::set_placement(i, (key != 0x24).then_some([x, y, size]));
    let label = perf::placement(i).map_or_else(
        || "Home".to_owned(),
        |[x, y, size]| format!("X {x}%  Y {y}%  {size}%"),
    );
    s.menu.note = Some(hud_note(hud_item_text(i, "label"), &label));
    true
}

pub(super) fn slot_prompt(s: &mut State, i: usize, keys: &[u8]) {
    let input = &mut s.menu.shortcuts;
    input.previous = keys.to_vec();
    input.prompt = Some(Prompt::Slot(i));
    input.query = s.menu.labels.label(i).to_owned();
    s.menu.note = Some(format!("F2  {}  Enter / Esc", input.query));
}

/// Consume keyboard edges only. Holding Enter after a prompt must not activate a row.
pub(super) fn handle(s: &mut State, keys: &[u8]) -> bool {
    let input = &mut s.menu.shortcuts;
    let key = keys
        .iter()
        .copied()
        .find(|k| !input.previous.contains(k) && !matches!(*k,0x10..=0x12|0xa0..=0xa5));
    input.previous.clear();
    input.previous.extend_from_slice(keys);
    let ctrl = keys.iter().any(|k| matches!(k, 0x11 | 0xa2 | 0xa3));
    let Some(key) = key else {
        return input.prompt.is_some() || (ctrl && s.menu.page == TAB_HUD);
    };
    let page = s.menu.page;
    if let Some(prompt) = input.prompt {
        if key == 0x1b || key == 0x79 {
            input.prompt = None;
            s.menu.note = None;
        } else if key == 0x0d {
            input.prompt = None;
            s.menu.note = match prompt {
                Prompt::Reset => Some(reset(s)),
                Prompt::Rename(slot) => Some(rename(s, slot, &s.menu.shortcuts.query)),
                Prompt::Slot(i) => s
                    .menu
                    .labels
                    .rename(i, &input.query)
                    .err()
                    .map(|e| e.to_string()),
                Prompt::Search => None,
            };
        } else if !matches!(prompt, Prompt::Reset) {
            let q = &mut input.query;
            match key {
                8 => {
                    q.pop();
                }
                0x20 | 0x30..=0x39 | 0x41..=0x5a if q.len() < 16 => q.push(char::from(key)),
                0xbd if q.len() < 16 => q.push('_'),
                _ => {}
            }
            s.menu.note = Some(match prompt {
                Prompt::Search => {
                    let n = find(s, key == 0x72);
                    format!(
                        "Ctrl+F  {}  ({n})  F3 / Enter / Esc",
                        s.menu.shortcuts.query
                    )
                }
                _ => format!("F2  {}  Enter / Esc", s.menu.shortcuts.query),
            });
        }
    } else if key == 0x71
        && page == TAB_CONTROLS
        && control_rows().get(s.menu.cursor[page]) == Some(&ControlRow::SaveSlots)
        && let Some(i) = s.menu.edit
    {
        slot_prompt(s, i, keys);
    } else if key == 0x71
        && page == TAB_CONTROLS
        && control_rows().get(s.menu.cursor[page]) == Some(&ControlRow::Profiles)
        && let Some((_, slot)) = s.menu.edit.and_then(profile_action)
    {
        s.menu.shortcuts.prompt = Some(Prompt::Rename(slot));
        s.menu.shortcuts.query = name(s, slot).unwrap_or_default();
        s.menu.note = Some(format!("F2  {}  Enter / Esc", s.menu.shortcuts.query));
    } else if key == 0x2e
        && !ctrl
        && s.menu.edit.is_none()
        && matches!(page, TAB_PICTURE | TAB_UNTESTED | TAB_GAME)
    {
        // Delete: the setting at the cursor back to its default.
        let list = on_page(s, page);
        let Some(&o) = list.get(s.menu.cursor[page]) else {
            return false;
        };
        if s.opts[o].env.is_some() || s.opts[o].fixed_by_reflections {
            return true;
        }
        change(s, o, None);
    } else if !ctrl || s.menu.edit.is_some() {
        return false;
    } else if key == b'F' {
        input.prompt = Some(Prompt::Search);
        input.query.clear();
        s.menu.note = Some("Ctrl+F  _    F3 / Enter / Esc".to_owned());
    } else if key == 8 {
        input.prompt = Some(Prompt::Reset);
        s.menu.note = Some(text("menu.page.reset").to_owned());
    } else if page != TAB_HUD || !adjust(s, key) {
        return false;
    }
    if s.menu.native_prompt && !s.menu.shortcuts.prompt_active() {
        let error = s.menu.note.take();
        close(s);
        if let Some(message) = error {
            overlay::flash(&message);
        } else if key == 0x0d {
            overlay::flash(text("menu.slots.refresh"));
        }
    } else {
        show(s);
    }
    true
}

#[test]
fn layout_requires_three_numbers() {
    assert_eq!(layout(" 85, 25,125 "), Some([85, 25, 125]));
    for bad in ["1,2", "1,0,a", "1,2,3,4"] {
        assert_eq!(layout(bad), None)
    }
}
