//! Host snapshots become navigation edges; this module never initializes title input.
use crate::{AppWindow, ControllerFamily, Ink, Nav};
use jaxe_linux::input::{self, ControllerState, Controllers};
use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move(Direction),
    Activate,
    Cancel,
    PreviousTab,
    NextTab,
}

#[derive(Default)]
struct Pad {
    armed: bool,
    buttons: u32,
    stick: Option<Direction>,
}
#[derive(Default)]
pub struct NavigationInput {
    pads: BTreeMap<u64, Pad>,
    owner: Option<u64>,
    last_active: Option<u64>,
    held: Option<Direction>,
    repeat: Duration,
}
fn axis(x: f32, y: f32, previous: Option<Direction>) -> Option<Direction> {
    let magnitude = x.abs().max(y.abs());
    if !magnitude.is_finite() || magnitude < 0.35 {
        return None;
    }
    if previous.is_none() && magnitude < 0.55 {
        return None;
    }
    if x.abs() == y.abs()
        && previous.is_some_and(|direction| match direction {
            Direction::Left => x < 0.0,
            Direction::Right => x > 0.0,
            Direction::Up => y > 0.0,
            Direction::Down => y < 0.0,
        })
    {
        return previous;
    }
    Some(if x.abs() > y.abs() {
        if x > 0.0 {
            Direction::Right
        } else {
            Direction::Left
        }
    } else if y > 0.0 {
        Direction::Up
    } else {
        Direction::Down
    })
}
impl NavigationInput {
    pub fn reset(&mut self) {
        *self = Self {
            last_active: self.last_active,
            ..Self::default()
        };
    }
    // Retain the last navigation controller while neutral. Before anyone has acted,
    // use the first readable device; disconnects and failed reads cannot leave stale hints.
    fn hint_device(&self, connected: &[(u64, ControllerState)]) -> Option<u64> {
        self.last_active
            .filter(|id| connected.iter().any(|(connected, _)| connected == id))
            .or_else(|| connected.first().map(|(id, _)| *id))
    }

    /// `now` is monotonic time supplied by the worker (or a deterministic test clock).
    pub fn poll(&mut self, now: Duration, connected: &[(u64, ControllerState)]) -> Vec<Action> {
        self.pads
            .retain(|id, _| connected.iter().any(|(i, _)| i == id));
        if self.owner.is_some_and(|id| !self.pads.contains_key(&id)) {
            self.owner = None;
            self.held = None;
        }
        let mut actions = Vec::new();
        for &(id, state) in connected {
            let pad = self.pads.entry(id).or_default();
            pad.stick = axis(state.left_x, state.left_y, pad.stick);
            let buttons = state.buttons
                & (input::A
                    | input::B
                    | input::LEFT_SHOULDER
                    | input::RIGHT_SHOULDER
                    | input::UP
                    | input::DOWN
                    | input::LEFT
                    | input::RIGHT);
            let neutral = buttons == 0
                && pad.stick.is_none()
                && state.left_x.abs() < 0.35
                && state.left_y.abs() < 0.35;
            let edges = buttons & !pad.buttons;
            pad.buttons = buttons;
            if !pad.armed {
                pad.armed = neutral;
                continue;
            }
            if neutral {
                if self.owner == Some(id) {
                    self.owner = None;
                    self.held = None;
                }
                continue;
            }
            if self.owner.is_none() {
                if buttons == 0 && pad.stick.is_none() {
                    continue;
                }
                self.owner = Some(id);
            }
            if self.owner != Some(id) {
                continue;
            }
            self.last_active = Some(id);
            let dpad = buttons & (input::UP | input::DOWN | input::LEFT | input::RIGHT);
            let direction = if dpad != 0 {
                let x = i32::from(dpad & input::RIGHT != 0) - i32::from(dpad & input::LEFT != 0);
                let y = i32::from(dpad & input::UP != 0) - i32::from(dpad & input::DOWN != 0);
                axis(x as f32, y as f32, self.held)
            } else {
                pad.stick
            };
            // Buttons act only on edges. Opposing shoulders cancel, including staggered presses.
            if edges & input::B != 0 {
                actions.push(Action::Cancel);
            } else if edges & input::A != 0 {
                actions.push(Action::Activate);
            } else if buttons & (input::LEFT_SHOULDER | input::RIGHT_SHOULDER)
                == input::LEFT_SHOULDER
                && edges & input::LEFT_SHOULDER != 0
            {
                actions.push(Action::PreviousTab);
            } else if buttons & (input::LEFT_SHOULDER | input::RIGHT_SHOULDER)
                == input::RIGHT_SHOULDER
                && edges & input::RIGHT_SHOULDER != 0
            {
                actions.push(Action::NextTab);
            } else if let Some(direction) = direction {
                if self.held != Some(direction) {
                    actions.push(Action::Move(direction));
                    self.repeat = now + Duration::from_millis(350);
                } else if now >= self.repeat {
                    actions.push(Action::Move(direction));
                    self.repeat = now + Duration::from_millis(100);
                }
            }
            self.held = direction;
        }
        actions
    }
}

#[derive(Default)]
struct Flags {
    focused: bool,
    title_running: bool,
    dialogs: u32,
    stopped: bool,
    generation: u64,
}
impl Flags {
    fn token(&self) -> Option<u64> {
        (self.focused && !self.title_running && self.dialogs == 0 && !self.stopped)
            .then_some(self.generation)
    }
}

#[derive(Default)]
pub struct FocusSession {
    flags: Mutex<Flags>,
    changed: Condvar,
}
impl FocusSession {
    fn update(&self, change: impl FnOnce(&mut Flags)) {
        let mut flags = self.flags.lock().unwrap();
        change(&mut flags);
        flags.generation += 1;
        self.changed.notify_all();
    }
    pub fn focused(&self, focused: bool) {
        self.update(|flags| flags.focused = focused);
    }
    fn suspend(&self) {
        self.update(|flags| flags.dialogs += 1);
    }
    fn resume(&self) {
        self.update(|flags| flags.dialogs -= 1);
    }
    fn stop(&self) {
        self.update(|flags| flags.stopped = true);
    }
    fn token(&self) -> Option<u64> {
        self.flags.lock().unwrap().token()
    }
    fn accepts(&self, token: u64) -> bool {
        self.token() == Some(token)
    }
    fn wait(&self) -> Option<u64> {
        let mut flags = self.flags.lock().unwrap();
        loop {
            if flags.stopped {
                return None;
            }
            if let Some(token) = flags.token() {
                return Some(token);
            }
            flags = self.changed.wait(flags).unwrap();
        }
    }
    fn pause(&self, token: u64, interval: Duration) {
        let flags = self.flags.lock().unwrap();
        drop(
            self.changed
                .wait_timeout_while(flags, interval, |flags| flags.token() == Some(token))
                .unwrap(),
        );
    }
}
thread_local! { static SESSION: std::cell::RefCell<Option<Arc<FocusSession>>> = const { std::cell::RefCell::new(None) }; }
/// The title can start before the worker has its window, so whoever comes first makes the session.
fn session() -> Arc<FocusSession> {
    SESSION.with(|s| s.borrow_mut().get_or_insert_default().clone())
}

/// Whether a press on a controller reaches the launcher now.
pub fn listens() -> bool {
    session().token().is_some()
}

/// The controller belongs to the title while it runs, whichever window has the focus.
pub fn title_running(running: bool) {
    session().update(|flags| flags.title_running = running);
}

/// Hiding a window need not produce a focus-loss event.
pub fn window_hidden() {
    session().focused(false);
}

pub(crate) struct NativeDialog(Option<Arc<FocusSession>>);
impl NativeDialog {
    pub(crate) fn suspend() -> Self {
        let session = SESSION.with(|s| s.borrow().clone());
        if let Some(session) = &session {
            session.suspend();
        }
        Self(session)
    }
}
impl Drop for NativeDialog {
    fn drop(&mut self) {
        if let Some(s) = &self.0 {
            s.resume();
        }
    }
}

pub fn window_event(ui: &AppWindow, event: &WindowEvent) {
    match event {
        WindowEvent::Focused(value) => session().focused(*value && ui.window().is_visible()),
        WindowEvent::CursorMoved { .. }
        | WindowEvent::MouseInput { .. }
        | WindowEvent::MouseWheel { .. } => {
            ui.global::<Ink>().set_focus_visible(false);
            ui.global::<Ink>().set_controller_active(false);
        }
        _ => {}
    }
}

pub struct ControllerWorker {
    session: Arc<FocusSession>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ControllerWorker {
    pub async fn start(ui: &AppWindow) -> std::io::Result<Self> {
        use slint::winit_030::WinitWindowAccessor;
        ui.window()
            .winit_window()
            .await
            .map_err(std::io::Error::other)?;
        let session = session();
        ui.window().with_winit_window(|window| {
            session.focused(ui.window().is_visible() && window.has_focus())
        });
        let weak = ui.as_weak();
        let worker_session = session.clone();
        let worker = std::thread::Builder::new()
            .name("launcher-controller".into())
            .spawn(move || {
                let session = worker_session;
                let mut pads = None;
                let mut input = NavigationInput::default();
                let start = Instant::now();
                let mut previous = None;
                let mut shown_family = None;
                loop {
                    if session.token().is_none() {
                        pads = None;
                    }
                    let Some(token) = session.wait() else {
                        return;
                    };
                    if previous != Some(token) {
                        input.reset();
                        previous = Some(token);
                    }
                    let pads = pads.get_or_insert_with(Controllers::default);
                    let connected: Vec<_> = pads
                        .connected(false)
                        .into_iter()
                        .filter(|(id, _)| pads.is_readable(*id))
                        .collect();
                    let actions = input.poll(start.elapsed(), &connected);
                    let family = match input.hint_device(&connected) {
                        None => ControllerFamily::Disconnected,
                        Some(id) if pads.is_sony(id) => ControllerFamily::PlayStation,
                        Some(id) if pads.is_nintendo(id) => ControllerFamily::Nintendo,
                        _ => ControllerFamily::Xbox,
                    };
                    if shown_family != Some(family) || !actions.is_empty() {
                        let focus = session.clone();
                        if weak
                            .upgrade_in_event_loop(move |ui| {
                                ui.global::<Nav>().set_controller_family(family);
                                if focus.accepts(token) {
                                    for action in actions {
                                        crate::navigation::dispatch(&ui, action);
                                    }
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                        shown_family = Some(family);
                    }
                    session.pause(token, Duration::from_millis(8));
                }
            })?;
        Ok(Self {
            session,
            worker: Some(worker),
        })
    }
}
impl Drop for ControllerWorker {
    fn drop(&mut self) {
        SESSION.with(|s| s.borrow_mut().take());
        self.session.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_input_hides_focus_and_controller_input_restores_it() {
        use slint::winit_030::winit::event::{
            DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase,
        };
        let _surface = crate::Offscreen::new(1100, 700).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.global::<Ink>().set_motion(false);
        ui.global::<crate::App>().set_ready(true);
        ui.show().unwrap();
        let device_id = DeviceId::dummy();
        for event in [
            WindowEvent::CursorMoved {
                device_id,
                position: (900.0, 600.0).into(),
            },
            WindowEvent::MouseInput {
                device_id,
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
            WindowEvent::MouseWheel {
                device_id,
                delta: MouseScrollDelta::LineDelta(0.0, 1.0),
                phase: TouchPhase::Moved,
            },
        ] {
            crate::navigation::dispatch(&ui, Action::Move(Direction::Down));
            assert!(ui.global::<Ink>().get_focus_visible());
            assert!(ui.global::<Ink>().get_controller_active());
            window_event(&ui, &WindowEvent::RedrawRequested);
            assert!(ui.global::<Ink>().get_focus_visible());
            window_event(&ui, &event);
            assert!(!ui.global::<Ink>().get_focus_visible(), "{event:?}");
            assert!(!ui.global::<Ink>().get_controller_active(), "{event:?}");
        }
    }

    fn sample(buttons: u32, x: f32, y: f32) -> ControllerState {
        ControllerState {
            buttons,
            left_x: x,
            left_y: y,
            ..Default::default()
        }
    }
    fn poll(
        input: &mut NavigationInput,
        millis: u64,
        pads: &[(u64, ControllerState)],
    ) -> Vec<Action> {
        input.poll(Duration::from_millis(millis), pads)
    }
    #[test]
    fn neutral_arming_hysteresis_dpad_priority_and_repeat_deadlines() {
        let mut input = NavigationInput::default();
        let cases = [
            (0, sample(input::A, 0.0, 0.0), vec![]), // held at connection
            (8, sample(0, 0.4, 0.0), vec![]),        // not neutral yet
            (16, sample(0, 0.0, 0.0), vec![]),
            (24, sample(0, 0.54, 0.0), vec![]),
            (
                32,
                sample(0, 0.55, 0.0),
                vec![Action::Move(Direction::Right)],
            ),
            (381, sample(0, 0.4, 0.0), vec![]),
            (
                382,
                sample(0, 0.4, 0.4),
                vec![Action::Move(Direction::Right)],
            ),
            (481, sample(0, 0.4, 0.0), vec![]),
            (
                482,
                sample(0, 0.35, 0.0),
                vec![Action::Move(Direction::Right)],
            ),
            (490, sample(0, 0.34, 0.0), vec![]),
            (498, sample(0, 0.5, 0.0), vec![]),
            (
                506,
                sample(input::UP, 0.9, 0.0),
                vec![Action::Move(Direction::Up)],
            ),
            (514, sample(input::UP | input::DOWN, 0.9, 0.0), vec![]),
            (
                522,
                sample(input::DOWN, 0.9, 0.0),
                vec![Action::Move(Direction::Down)],
            ),
            (
                530,
                sample(input::UP | input::LEFT, 0.9, 0.0),
                vec![Action::Move(Direction::Up)],
            ),
        ];
        for (time, state, expected) in cases {
            assert_eq!(
                poll(&mut input, time, &[(7, state)]),
                expected,
                "at {time} ms"
            );
        }
    }
    #[test]
    fn button_edges_owner_disconnect_and_focus_reset_do_not_leak_actions() {
        let mut input = NavigationInput::default();
        let neutral = sample(0, 0.0, 0.0);
        let right = sample(input::RIGHT, 0.0, 0.0);
        let a = sample(input::A, 0.0, 0.0);
        assert!(poll(&mut input, 0, &[(1, neutral), (2, neutral)]).is_empty());
        assert_eq!(
            poll(&mut input, 8, &[(1, right), (2, a)]),
            [Action::Move(Direction::Right)]
        );
        assert!(poll(&mut input, 16, &[(1, neutral), (2, a)]).is_empty());
        assert!(poll(&mut input, 24, &[(1, neutral), (2, neutral)]).is_empty());
        assert_eq!(
            poll(&mut input, 32, &[(1, neutral), (2, a)]),
            [Action::Activate]
        );
        assert!(poll(&mut input, 1000, &[(1, neutral), (2, a)]).is_empty());
        assert_eq!(
            poll(
                &mut input,
                1008,
                &[(1, neutral), (2, sample(input::B, 0.0, 0.0))]
            ),
            [Action::Cancel]
        );
        assert!(
            poll(
                &mut input,
                2000,
                &[(1, neutral), (2, sample(input::B, 0.0, 0.0))]
            )
            .is_empty()
        );
        assert_eq!(
            poll(&mut input, 2008, &[(1, right)]),
            [Action::Move(Direction::Right)]
        );
        assert!(poll(&mut input, 3000, &[]).is_empty());
        assert!(poll(&mut input, 3008, &[(1, right)]).is_empty());
        poll(&mut input, 3016, &[(1, neutral)]);
        assert_eq!(
            poll(&mut input, 3024, &[(1, right)]),
            [Action::Move(Direction::Right)]
        );
        input.reset();
        assert!(poll(&mut input, 4000, &[(1, a)]).is_empty());
        poll(&mut input, 4008, &[(1, neutral)]);
        assert_eq!(poll(&mut input, 4016, &[(1, a)]), [Action::Activate]);
    }
    #[test]
    fn shoulders_are_edges_cancel_when_opposed_and_rearm_after_focus() {
        let mut input = NavigationInput::default();
        for (time, buttons, expected) in [
            (0, 0, vec![]),
            (8, input::RIGHT_SHOULDER, vec![Action::NextTab]),
            (1000, input::RIGHT_SHOULDER, vec![]),
            (1008, input::LEFT_SHOULDER | input::RIGHT_SHOULDER, vec![]),
            (1016, input::LEFT_SHOULDER, vec![]),
            (1024, 0, vec![]),
            (1032, input::LEFT_SHOULDER, vec![Action::PreviousTab]),
            (2000, input::LEFT_SHOULDER, vec![]),
            (2008, 0, vec![]),
            (2016, input::LEFT_SHOULDER | input::RIGHT_SHOULDER, vec![]),
        ] {
            assert_eq!(
                poll(&mut input, time, &[(1, sample(buttons, 0.0, 0.0))]),
                expected,
                "at {time}"
            );
        }
        input.reset();
        assert!(
            poll(
                &mut input,
                3000,
                &[(1, sample(input::RIGHT_SHOULDER, 0.0, 0.0))]
            )
            .is_empty()
        );
        poll(&mut input, 3008, &[(1, sample(0, 0.0, 0.0))]);
        assert_eq!(
            poll(
                &mut input,
                3016,
                &[(1, sample(input::RIGHT_SHOULDER, 0.0, 0.0))]
            ),
            [Action::NextTab]
        );
    }
    #[test]
    fn hints_follow_navigation_ownership_and_survive_neutral_and_focus_changes() {
        let mut input = NavigationInput::default();
        let neutral = sample(0, 0.0, 0.0);
        let left = sample(input::LEFT, 0.0, 0.0);
        let right = sample(input::RIGHT, 0.0, 0.0);
        let pads = [(10, neutral), (20, neutral)];
        poll(&mut input, 0, &pads);
        assert_eq!(input.hint_device(&pads), Some(10));
        poll(&mut input, 8, &[(10, neutral), (20, right)]);
        assert_eq!(input.hint_device(&pads), Some(20));
        // The first pad cannot change the hints while the second owns navigation.
        poll(&mut input, 16, &[(10, left), (20, right)]);
        assert_eq!(input.hint_device(&pads), Some(20));
        poll(&mut input, 24, &pads);
        assert_eq!(input.hint_device(&pads), Some(20));
        input.reset();
        assert_eq!(input.hint_device(&pads), Some(20));
        assert_eq!(input.hint_device(&[(10, neutral)]), Some(10));
        assert_eq!(input.hint_device(&[]), None);
        poll(&mut input, 32, &pads);
        poll(&mut input, 40, &[(10, left), (20, neutral)]);
        assert_eq!(input.hint_device(&pads), Some(10));
    }
    #[test]
    fn title_owns_the_controller_until_exit_and_a_hidden_launcher_needs_fresh_focus() {
        let _surface = crate::Offscreen::new(64, 64).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        window_event(&ui, &WindowEvent::Focused(true));
        let session = session();
        let queued = session.token().unwrap();

        title_running(true);
        assert!(!session.accepts(queued));
        window_event(&ui, &WindowEvent::Focused(true));
        assert_eq!(session.token(), None);
        title_running(false);
        assert!(session.token().is_some());
        assert!(!session.accepts(queued));

        window_hidden();
        ui.hide().unwrap();
        assert_eq!(session.token(), None);
        window_event(&ui, &WindowEvent::Focused(true));
        assert_eq!(session.token(), None);
        ui.show().unwrap();
        window_event(&ui, &WindowEvent::Focused(true));
        assert!(session.token().is_some());
    }

    #[test]
    fn focus_sessions_reject_queued_actions_across_dialogs_and_focus_changes() {
        let session = FocusSession::default();
        assert_eq!(session.token(), None);
        session.focused(true);
        let first = session.token().unwrap();
        assert!(session.accepts(first));
        session.suspend();
        assert!(!session.accepts(first));
        session.suspend();
        session.resume();
        assert_eq!(session.token(), None);
        session.resume();
        assert!(!session.accepts(first));
        let second = session.token().unwrap();
        assert!(session.accepts(second));
        session.focused(false);
        session.focused(true);
        assert!(!session.accepts(second));
        assert_eq!(session.wait(), session.token());
        session.stop();
        assert_eq!(session.wait(), None);
    }
}
