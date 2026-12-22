use super::{
    ActionTable, CELLPHONE_ZOOM, CURSOR_ACCEPT_ACTION, HOTWIRE_ACTION, MAP_ACCEPT_ACTION,
    MAP_MOVE_ACTION, MENU_ACTIONS, MOVE_LR, MOVE_UD, PLAY_ACTION, VEH_ACCEL_ACTION, action_active,
    active_actions, joaat, read32, screen_prompts, trigger_minigame_now,
};
use std::sync::atomic::{AtomicU32, Ordering};

/// The pad sources whose active actions are logged, by group: the right stick (X, Y), the left
/// stick (X, Y), the triggers (left, right).
const SOURCE_GROUPS: [(&str, [u32; 2]); 3] = [
    ("right stick", [0x3012, 0x3013]),
    ("left stick", [0x3010, 0x3011]),
    ("triggers", [0x3009, 0x300c]),
];
/// The camera's look: on the right stick in play.
const LOOK: [u32; 2] = [joaat("INPUT_LOOK_LR"), joaat("INPUT_LOOK_UD")];

/// The ids of the active actions on `codes`, sorted.
pub(super) fn source_active(codes: [u32; 2]) -> Vec<u32> {
    let mut ids: Vec<u32> = codes.into_iter().flat_map(active_actions).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

// The right menu axes and look also coexist while taking a seat and on the way to
// the map. The shop directions on the other stick arrive with the rotate prompt.
fn preview_sticks(left: &[u32], right: &[u32]) -> bool {
    [joaat("INPUT_SHOP_MENU_STICK_LEFT"), joaat("INPUT_SHOP_MENU_STICK_RIGHT")]
        .iter().all(|id| left.contains(id))
        && right.len() == 4
        && [joaat("INPUT_GAME_MENU_RIGHT_AXIS_X"), joaat("INPUT_GAME_MENU_RIGHT_AXIS_Y"), LOOK[0], LOOK[1]]
            .iter().all(|id| right.contains(id))
}

pub(super) fn shop_preview() -> bool {
    let right = source_active([0x3012, 0x3013]);
    right.len() == 4 && preview_sticks(&source_active([0x3010, 0x3011]), &right)
}

/// The rule on trial (#2675): the mouse drives the right stick when the camera's look is off it
/// and another of its actions is on. `active` is the right stick's active actions, sorted.
fn mouse_on_right_stick(active: &[u32]) -> bool {
    !active.iter().any(|id| LOOK.contains(id)) && !active.is_empty()
}

static CAPTURE: AtomicU32 = AtomicU32::new(0);

macro_rules! capture_flags {
    ($($field:ident: $bit:literal),+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct Capture { $(pub $field: bool),+ }

        impl Capture {
            fn bits(self) -> u32 { 0 $(| (u32::from(self.$field) << $bit))+ }
            fn read(word: u32) -> Self { Self { $($field: word & (1 << $bit) != 0),+ } }
        }
    };
}

capture_flags!(menu: 0, map: 1, free_move: 2, wheel: 3, tabs: 4, phone: 5, hotwire: 6,
    rotate: 7, gym: 8, vehicle: 9, walking: 10, cue: 11, valid: 12, preview: 13, lure: 14,
    trigger_minigame: 15, script_stick: 16, cue_placement: 17);

/// Whether no menu action other than [`CURSOR_ACCEPT_ACTION`] is active (Pause, Map, etc.).
pub(super) fn no_real_menu(on: impl Fn(u32) -> bool) -> bool {
    !MENU_ACTIONS.into_iter().any(|id| id != CURSOR_ACCEPT_ACTION && on(id))
}

pub fn capture() -> Capture {
    Capture::read(CAPTURE.load(Ordering::Acquire))
}

pub(super) fn set_wheel(wheel: bool) {
    let _ = CAPTURE.try_update(Ordering::Release, Ordering::Relaxed, |word| {
        Some(
            Capture {
                wheel,
                tabs: false,
                ..Capture::read(word)
            }
            .bits(),
        )
    });
}

impl Capture {
    pub(super) fn publish(self, prior: Self) -> bool {
        CAPTURE
            .compare_exchange(
                prior.bits(),
                self.bits(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .is_ok()
    }

    pub fn minigame(self) -> bool {
        self.hotwire || self.rotate
    }
    pub(super) fn scripted(self) -> bool {
        self.valid && !self.menu && !self.wheel && !self.vehicle && !self.walking
    }

    pub(super) fn resolve(mut self, on: impl Fn(u32) -> bool, held: bool, radial: bool) -> Self {
        self.walking = on(PLAY_ACTION);
        self.menu = !held
            && !self.walking
            && MENU_ACTIONS.into_iter().any(&on)
            && !(self.script_stick && no_real_menu(&on) && !on(VEH_ACCEL_ACTION));
        self.wheel = held || (!self.menu && radial);
        self.free_move = self.menu && (on(MOVE_LR) || on(MOVE_UD));
        self.map = self.menu && !self.free_move && (on(MAP_MOVE_ACTION) || on(MAP_ACCEPT_ACTION));
        self.vehicle = !self.menu && on(VEH_ACCEL_ACTION);
        self.hotwire = !self.menu && on(HOTWIRE_ACTION);
        self.phone = on(CELLPHONE_ZOOM);
        self.rotate &= !self.menu && !self.wheel;
        self.gym &= !self.menu && !self.wheel && !self.walking;
        self.valid = true;
        self
    }

    pub(super) fn for_key(self, base: usize) -> Self {
        let table = ActionTable::read(base);
        if table.find(PLAY_ACTION) == 0 {
            return self;
        }
        let on = |id| action_active(table.find(id));
        let mut resolved = self.resolve(on, self.wheel, false);
        resolved.trigger_minigame = resolved.menu && !on(VEH_ACCEL_ACTION) && no_real_menu(on) && trigger_minigame_now();
        resolved
    }
}

#[derive(Default)]
pub(super) struct Watch {
    route: Capture,
    active: Vec<u32>,
    labels: Option<Vec<u32>>,
    sources: [Vec<u32>; SOURCE_GROUPS.len()],
    source_lines: u32,
}

const ACTIONS_LISTED: usize = 32;
const SOURCE_LINES: u32 = 5000;

fn hex(ids: &[u32]) -> String {
    let mut out: Vec<String> = ids
        .iter()
        .take(ACTIONS_LISTED)
        .map(|id| format!("{id:08x}"))
        .collect();
    if ids.len() > ACTIONS_LISTED {
        out.push(format!("+{}", ids.len() - ACTIONS_LISTED));
    }
    out.join(" ")
}

/// The items of `a` not in `b`, both sorted.
fn missing(a: &[u32], b: &[u32]) -> Vec<u32> {
    a.iter()
        .copied()
        .filter(|x| b.binary_search(x).is_err())
        .collect()
}

fn prompts_text(prompts: Option<&Vec<(u32, u32, bool)>>) -> String {
    prompts.map_or_else(
        || "unread".into(),
        |p| {
            p.iter()
                .map(|&(cap, action, usable)| {
                    format!("{action:08x}/{cap}{}", if usable { "" } else { "/grey" })
                })
                .collect::<Vec<_>>()
                .join(" ")
        },
    )
}

impl Watch {
    pub(super) fn poll(
        &mut self,
        table: ActionTable,
        route: Capture,
        labels: Option<Vec<u32>>,
        right: Vec<u32>,
    ) {
        if self.route != route || self.labels != labels {
            let mut active = table
                .objects()
                .filter(|&a| action_active(a))
                .map(|a| read32(a + 0x128))
                .collect::<Vec<_>>();
            active.sort_unstable();
            active.dedup();
            tracing::info!(
                target: "keyboard_events::screen", ?route,
                labels = labels.as_deref().map_or_else(|| "unread".into(), hex),
                prompts = prompts_text(screen_prompts().as_ref()),
                on = hex(&missing(&active, &self.active)),
                off = hex(&missing(&self.active, &active)),
                "screen changed"
            );
            self.route = route;
            self.active = active;
            self.labels = labels;
        }
        let mut right = Some(right);
        for (i, &(group, codes)) in SOURCE_GROUPS.iter().enumerate() {
            let active = right.take().unwrap_or_else(|| source_active(codes));
            if active == self.sources[i] {
                continue;
            }
            if self.source_lines < SOURCE_LINES {
                self.source_lines += 1;
                // The groups go in order, so the right stick's (the first) is this poll's already.
                let right = if i == 0 { &active } else { &self.sources[0] };
                tracing::info!(
                    target: "keyboard_events::screen",
                    group,
                    active = hex(&active),
                    look = active.iter().any(|id| LOOK.contains(id)),
                    mouse_on_right_stick = mouse_on_right_stick(right),
                    ?route,
                    "screen: a source's active actions changed"
                );
            }
            self.sources[i] = active;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::RADIAL_SLOT_NEXT;
    use super::*;

    #[test]
    fn navigation_routes_keys_to_the_active_surface() {
        let nav = MENU_ACTIONS[0];
        let cases: &[(&[u32], bool, [bool; 4])] = &[
            (&[], false, [false; 4]),
            (&[PLAY_ACTION, nav], false, [false; 4]),
            (&[nav], false, [true, false, false, false]),
            (&[nav, MAP_MOVE_ACTION], false, [true, true, false, false]),
            (&[nav, MOVE_LR], false, [true, false, true, false]),
            (&[nav, RADIAL_SLOT_NEXT], true, [false, false, false, true]),
        ];
        for &(active, held, want) in cases {
            let on = |id| active.contains(&id);
            let c = Capture::default().resolve(on, held, on(RADIAL_SLOT_NEXT));
            assert_eq!([c.menu, c.map, c.free_move, c.wheel], want, "{active:?}");
        }
    }

    #[test]
    fn shop_preview_starts_after_the_seating_transition() {
        let right = [0x4685aa33, 0x60c65eb4, 0xa987235f, 0xd2047988];
        let left = [0x06c089d4, 0x226eb1ef, 0x31dd5833, 0x3f8d1351, 0x56b16645,
            0x5bdbe841, 0x63898d36, 0x9ca97399, 0xe4530f9e, 0xf431d57a];
        assert!(!preview_sticks(&[0x226eb1ef, 0xf431d57a], &right));
        assert!(preview_sticks(&left, &right));
        assert!(!preview_sticks(&left, &right[2..]));
        assert!(!preview_sticks(&left[3..], &right));
    }

    #[test]
    fn the_mouse_takes_the_right_stick_only_with_the_look_off_and_another_action_on() {
        let lockpick = 0x1aaa_e62a;
        let cases: [(&str, &[u32], bool); 5] = [
            ("nothing on the stick", &[], false),
            ("the camera's look", &[LOOK[0], LOOK[1]], false),
            (
                "the look beside another action",
                &[LOOK[0], lockpick],
                false,
            ),
            ("another action, the look off", &[lockpick], true),
            ("only the look's up/down", &[LOOK[1]], false),
        ];
        for (what, active, want) in cases {
            assert_eq!(mouse_on_right_stick(active), want, "{what}");
        }
    }

    #[test]
    fn script_stick_suppresses_only_cursor_only_menus_outside_vehicles() {
        let cases: &[(&str, bool, &[u32], bool)] = &[
            ("cursor-only without script_stick", false, &[CURSOR_ACCEPT_ACTION], true),
            ("cursor-only with script_stick", true, &[CURSOR_ACCEPT_ACTION], false),
            ("real menu action with script_stick", true, &[CURSOR_ACCEPT_ACTION, MENU_ACTIONS[0]], true),
            ("vehicle accel with script_stick", true, &[CURSOR_ACCEPT_ACTION, VEH_ACCEL_ACTION], true),
        ];
        for &(what, script_stick, active, want_menu) in cases {
            let c = Capture { script_stick, ..Capture::default() }
                .resolve(|id| active.contains(&id), false, false);
            assert_eq!(c.menu, want_menu, "{what}");
        }
    }
}
