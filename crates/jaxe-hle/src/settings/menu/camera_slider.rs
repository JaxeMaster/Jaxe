//! Mouse gestures arrive on the window thread. Coalesce movement and apply
//! it on the menu's input thread, including a complete click between polls.
use super::*;

struct Drag {
    origin: (i32, i32),
    size: (i32, i32),
    x: i32,
    changed: bool,
    ended: bool,
}

static DRAG: std::sync::Mutex<Option<Drag>> = std::sync::Mutex::new(None);

fn drag() -> std::sync::MutexGuard<'static, Option<Drag>> {
    DRAG.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn start(origin: (i32, i32), size: Option<(i32, i32)>) {
    *drag() = size.map(|size| Drag {
        origin,
        size,
        x: origin.0,
        changed: true,
        ended: false,
    });
}

pub(crate) fn move_to(x: i32, ended: bool) {
    if let Some(d) = drag().as_mut() {
        d.x = x;
        d.changed = true;
        d.ended = ended;
    }
}

pub(crate) fn clear() {
    *drag() = None;
}

#[derive(Default)]
pub(super) struct Preview {
    original: Option<(Target, Option<f64>)>,
}

pub(super) fn cancel(s: &mut State) {
    clear();
    if let Some((target, original)) = s.menu.camera.original.take() {
        super::super::ours(target, original);
    }
}

fn preview(s: &mut State, o: usize, next: usize) {
    let opt = &s.opts[o];
    s.menu.edit = Some(next);
    if opt.def.target.is_lens() && crate::fov::available() {
        s.menu
            .camera
            .original
            .get_or_insert((opt.def.target, opt.written()));
        super::super::ours(opt.def.target, pick(next).map(|i| opt.def.choices[i].value));
    }
}

pub(super) fn edit(s: &mut State, o: usize, current: usize, act: u32) {
    if act & BACK != 0 {
        cancel(s);
        s.menu.edit = None;
    } else if act & CONFIRM != 0 {
        clear();
        s.menu.camera.original = None;
        s.menu.edit = None;
        change(s, o, pick(current));
    } else if act & DIRECTIONS != 0 {
        // Start editing Default at the effective fog resolution.
        let fog = s.opts[o].def.target == Target::FOG_RESOLUTION;
        let current = if current == 0 && fog {
            index(default_choice(s.opts[o].def))
        } else if current == 0 {
            index(default_lens(s.opts[o].def))
        } else {
            current
        };
        let next = if act & (UP | LEFT) != 0 {
            current.saturating_sub(1).max(usize::from(fog))
        } else {
            (current + 1).min(s.opts[o].def.choices.len())
        };
        preview(s, o, next);
    }
}

pub(super) fn track(
    s: &State,
    size: (i32, i32),
    hit: impl Fn(Target, [i32; 4]) -> bool,
) -> Option<(usize, usize, [i32; 4])> {
    let list = on_page(s, TAB_PICTURE);
    list_lines(s, &list, s.menu.top[TAB_PICTURE])
        .into_iter()
        .enumerate()
        .find_map(|(line, (slot, _))| {
            let at = slot?;
            let o = list[at];
            let opt = &s.opts[o];
            if (!opt.def.target.is_lens() && opt.def.target != Target::FOG_RESOLUTION)
                || opt.env.is_some()
                || (s.menu.edit.is_some() && s.menu.cursor[TAB_PICTURE] != at)
            {
                return None;
            }
            // The title and first rule precede the list, including its group headings.
            let rect = overlay::menu_slider_rect(2 + line, FIELD_AT + 1, size)?;
            hit(opt.def.target, rect).then_some((at, o, rect))
        })
}

pub(super) fn poll(s: &mut State) -> bool {
    let (origin, size, x) = {
        let mut held = drag();
        let Some(d) = held.as_mut() else { return false };
        if !d.changed {
            return false;
        }
        let event = (d.origin, d.size, d.x);
        d.changed = false;
        if d.ended {
            *held = None;
        }
        event
    };
    if s.menu.page != TAB_PICTURE || s.menu.shortcuts.prompt_active() {
        clear();
        return false;
    }
    let Some((at, o, [left, _, right, _])) = track(s, size, |_, [l, t, r, b]| {
        r > l && (l..=r).contains(&origin.0) && (t..b).contains(&origin.1)
    }) else {
        clear();
        return false;
    };
    let share = f64::from(x.clamp(left, right) - left) / f64::from(right - left);
    let next = 1 + (share * (s.opts[o].def.choices.len() - 1) as f64).round() as usize;
    if s.menu.edit == Some(next) {
        return false;
    }
    s.menu.cursor[TAB_PICTURE] = at;
    s.menu.note = None;
    preview(s, o, next);
    true
}
