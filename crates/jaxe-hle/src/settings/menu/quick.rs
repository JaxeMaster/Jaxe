//! Controller shortcuts and local history. Only visible inside the settings panel.
use super::*;
use super::super::activity;
use jaxe_core::i18n::text;

pub(super) fn controls(s: &State) -> Vec<(String, String)> {
    let mut list = vec![(text("quick.mark").into(), String::new())];
    for slot in 1..=PROFILE_SLOTS {
        list.push((
            shortcuts::named(s, slot, "menu.profile.load"),
            String::new(),
        ));
    }
    use jaxe_gpu::frame_work as options;
    let label = |state: Option<bool>| match state {
        Some(true) => text("menu.choice.on").to_owned(),
        Some(false) => text("menu.choice.off").to_owned(),
        None => "—".to_owned(),
    };
    list.push((
        text("quick.workers").into(),
        jaxe_core::config::recording_choice()
            .map_or_else(|| text("quick.default").to_owned(), |v| v.to_string()),
    ));
    list.push((text("quick.rays").into(), label(options::rays())));
    list.push((
        text("quick.wire").into(),
        label(options::wire_available().then(options::wire)),
    ));
    list.push((text("quick.focus").into(), label(options::depth_of_field())));
    list.push((
        text("quick.vignette").into(),
        label(Some(!crate::screenfx::is_off(
            crate::screenfx::Effect::Vignette,
        ))),
    ));
    list.push((
        text("quick.translators").into(),
        jaxe_core::config::translation_choice()
            .map_or_else(|| text("quick.default").to_owned(), |v| v.to_string()),
    ));
    list
}

fn items(s: &State) -> Vec<(String, String)> {
    let mut list = controls(s);
    list.extend(activity::rows());
    list
}

pub(super) fn reset() -> Result<(), &'static str> {
    let old = jaxe_core::config::translation_choice();
    if old.is_some() {
        jaxe_core::config::save_translation_choice(0).map_err(|_| text("quick.write_failed"))?;
    }
    if jaxe_core::config::reset_recording_choice().is_err() {
        if let Some(n) = old {
            let _ = jaxe_core::config::save_translation_choice(n);
        }
        return Err(text("quick.write_failed"));
    }
    jaxe_gpu::frame_work::reset_inspection();
    crate::screenfx::reset_vignette();
    Ok(())
}

pub(super) fn act(s: &mut State, act: u32) {
    let n = items(s).len();
    let at = s.menu.cursor[TAB_QUICK].min(n - 1);
    s.menu.note = None;
    if act & BACK != 0 {
        return close(s);
    }
    if act & UP != 0 {
        s.menu.cursor[TAB_QUICK] = (at + n - 1) % n;
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_QUICK] = (at + 1) % n;
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (TAB_QUICK + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (TAB_QUICK + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        let first_scene = controls(s).len() + 1;
        if at > PROFILE_SLOTS && at < PROFILE_SLOTS + 7 {
            match at - PROFILE_SLOTS {
                1 => {
                    if jaxe_core::config::next_recording_choice().is_err() {
                        s.menu.note = Some(text("quick.write_failed").into());
                    }
                }
                6 => {
                    let next = (jaxe_core::config::translation_choice().unwrap_or_default() + 1) % 33;
                    if jaxe_core::config::save_translation_choice(next).is_err() {
                        s.menu.note = Some(text("quick.write_failed").into());
                    }
                }
                2 => jaxe_gpu::frame_work::toggle_rays(),
                3 => jaxe_gpu::frame_work::toggle_wire(),
                4 => jaxe_gpu::frame_work::toggle_depth_of_field(),
                _ => {
                    let fx = crate::screenfx::Effect::Vignette;
                    crate::screenfx::set(fx, !crate::screenfx::is_off(fx));
                }
            }
            return;
        }
        let note = if at == 0 {
            text(if activity::bookmark() {
                perflog::mark();
                "quick.saved"
            } else {
                "quick.failed"
            })
            .to_owned()
        } else if at <= PROFILE_SLOTS {
            load_profile(s, at)
        } else if at >= first_scene && activity::can_pick(at - first_scene) {
            text(if activity::pick(at - first_scene) {
                "quick.queued"
            } else {
                "quick.failed"
            })
            .to_owned()
        } else {
            return;
        };
        s.menu.note = Some(note);
    }
    keep_cursor_in_view(s);
}
pub(super) fn show(s: &State) {
    let list = items(s);
    let at = s.menu.cursor[TAB_QUICK].min(list.len() - 1);
    let mut rows = vec![
        title_row(TAB_QUICK),
        row(
            Band::Plain,
            vec![span(1, format!("{}/{}", at + 1, list.len()), Tone::Dim)],
        ),
        rule(),
    ];
    for slot in 0..VISIBLE {
        let i = s.menu.top[TAB_QUICK] + slot;
        let Some((label, value)) = list.get(i) else {
            rows.push(row(Band::Plain, vec![]));
            continue;
        };
        let tone = if i == at { Tone::Heading } else { Tone::Text };
        rows.push(row(
            if i == at { Band::Selected } else { Band::Plain },
            vec![
                span(LABEL_AT, label.clone(), tone),
                span(VALUE_AT, value.clone(), Tone::Value),
            ],
        ));
    }
    rows.push(rule());
    rows.push(row(
        Band::Plain,
        vec![span(
            1,
            s.menu
                .note
                .clone()
                .unwrap_or_else(|| text("quick.hint").to_owned()),
            Tone::Now,
        )],
    ));
    rows.push(row(
        Band::Plain,
        vec![span(1, text("menu.hud.hints"), Tone::Dim)],
    ));
    super::present(Panel {
        columns: COLUMNS,
        rows,
    });
}
