mod common;

use jaxe_gui::controller::{Action, Direction};
use jaxe_gui::navigation::dispatch;
use jaxe_gui::slint::platform::{Key, PointerEventButton, WindowEvent};
use jaxe_gui::slint::{ComponentHandle, LogicalPosition, ModelRc, SharedString, VecModel};
use jaxe_gui::{
    App, AppWindow, BindingRow, ControllerFamily, Ink, Nav, Offscreen, Page,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const UP: Action = Action::Move(Direction::Up);
const DOWN: Action = Action::Move(Direction::Down);
const RIGHT: Action = Action::Move(Direction::Right);

fn launcher(page: Page) -> (Offscreen, AppWindow) {
    let surface = Offscreen::new(1100, 700).unwrap();
    let ui = AppWindow::new().unwrap();
    ui.global::<Ink>().set_motion(false);
    ui.invoke_skip_intro();
    ui.global::<App>().set_ready(true);
    ui.global::<App>().set_page(page);
    let weak = ui.as_weak();
    ui.global::<App>()
        .on_navigate(move |page| weak.unwrap().global::<App>().set_page(page));
    ui.show().unwrap();
    surface.frame();
    (surface, ui)
}

fn press(surface: &Offscreen, ui: &AppWindow, actions: &[Action]) {
    for action in actions {
        dispatch(ui, *action);
        surface.frame();
    }
}

fn key(surface: &Offscreen, ui: &AppWindow, key: impl Into<SharedString>) {
    let text = key.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    surface.frame();
}

fn plays(ui: &AppWindow) -> Rc<Cell<u32>> {
    let played = Rc::new(Cell::new(0));
    let count = played.clone();
    ui.global::<App>()
        .on_play(move || count.set(count.get() + 1));
    played
}

fn strings(values: &[&str]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        values
            .iter()
            .map(|value| SharedString::from(*value))
            .collect::<Vec<_>>(),
    ))
}

#[test]
fn the_first_press_only_shows_focus_and_the_next_one_activates() {
    let (surface, ui) = launcher(Page::Home);
    let played = plays(&ui);

    press(&surface, &ui, &[Action::Activate]);
    let after_first = played.get();
    press(&surface, &ui, &[Action::Activate]);

    assert_eq!((after_first, played.get()), (0, 1));
}

#[test]
fn a_control_that_is_off_takes_no_activation() {
    let (surface, ui) = launcher(Page::Home);
    ui.global::<App>().set_ready(false);
    let played = plays(&ui);

    press(&surface, &ui, &[Action::Activate, Action::Activate]);

    assert_eq!(played.get(), 0);
}

#[test]
fn dpad_navigation_never_focuses_the_main_tabs() {
    use i_slint_core::{items::AccessibleRole, window::WindowInner};

    let (surface, ui) = launcher(Page::Home);
    key(&surface, &ui, Key::Tab);
    let focused = WindowInner::from_pub(ui.window())
        .focus_item
        .borrow()
        .upgrade()
        .unwrap();
    assert_eq!(
        focused.accessible_role(),
        AccessibleRole::Tab,
        "keyboard access"
    );

    for page in [Page::Home, Page::Settings, Page::Benchmark, Page::Mods] {
        ui.global::<App>().set_page(page);
        surface.frame();
        press(&surface, &ui, &[DOWN]);
        for action in [
            UP,
            Action::Move(Direction::Left),
            Action::Move(Direction::Left),
            Action::Move(Direction::Left),
            Action::Move(Direction::Left),
            RIGHT,
            RIGHT,
            RIGHT,
            RIGHT,
        ] {
            press(&surface, &ui, &[action]);
            let focused = WindowInner::from_pub(ui.window())
                .focus_item
                .borrow()
                .upgrade()
                .unwrap();
            assert_ne!(
                focused.accessible_role(),
                AccessibleRole::Tab,
                "{page:?}, {action:?}"
            );
        }
    }
}

#[test]
fn shoulders_step_through_the_tabs_and_stop_at_both_ends() {
    let (surface, ui) = launcher(Page::Home);
    // The sidebar's order: Play, Settings, Mods, Tools, Changelog, Fixes.
    let steps = [
        (Action::PreviousTab, Page::Home),
        (Action::NextTab, Page::Settings),
        (Action::NextTab, Page::Mods),
        (Action::NextTab, Page::Tools),
        (Action::NextTab, Page::Updates),
        (Action::NextTab, Page::Fixes),
        (Action::NextTab, Page::Fixes),
        (Action::Cancel, Page::Fixes),
        (Action::PreviousTab, Page::Updates),
        (Action::PreviousTab, Page::Tools),
    ];
    for (step, (action, page)) in steps.into_iter().enumerate() {
        press(&surface, &ui, &[action]);
        assert_eq!(ui.global::<App>().get_page(), page, "step {step}");
    }
}

#[test]
fn a_page_opened_with_the_mouse_leaves_the_keyboard_focus_alone() {
    let (surface, ui) = launcher(Page::Settings);
    let played = plays(&ui);
    let (tx, ty) = common::tab_center(&ui, "Play");
    let position = LogicalPosition::new(tx, ty);
    let button = PointerEventButton::Left;

    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    surface.frame();
    key(&surface, &ui, Key::Return);

    assert_eq!(ui.global::<App>().get_page(), Page::Home);
    assert_eq!(played.get(), 0);
}

#[test]
fn a_popup_keeps_the_focus_until_it_closes_and_hands_it_back() {
    let (surface, ui) = launcher(Page::Home);
    let played = plays(&ui);
    ui.global::<App>().set_gpus(strings(&["First", "Second"]));
    let picked = Rc::new(RefCell::new(Vec::new()));
    let seen = picked.clone();
    ui.global::<App>()
        .on_select_gpu(move |index| seen.borrow_mut().push(index));
    surface.frame();

    // Quick settings opens its popup, which holds the graphics card choice.
    press(&surface, &ui, &[Action::Activate]);
    jaxe_gui::navigation::activate(&ui, "Quick settings").unwrap();
    surface.frame();
    press(
        &surface,
        &ui,
        &[DOWN, DOWN, DOWN, RIGHT, Action::NextTab, Action::Activate],
    );
    assert_eq!(*picked.borrow(), [1]);
    assert_eq!(ui.global::<App>().get_page(), Page::Home);

    // Closed, it hands the focus back to Quick settings, and PLAY is still a press away from it.
    press(&surface, &ui, &[Action::Cancel]);
    let focused = i_slint_core::window::WindowInner::from_pub(ui.window()).focus_item.borrow().upgrade().unwrap();
    assert_eq!(
        focused.accessible_string_property(i_slint_core::accessibility::AccessibleStringProperty::Label).as_deref(),
        Some("Quick settings")
    );
    jaxe_gui::navigation::activate(&ui, "PLAY").unwrap();
    assert_eq!(played.get(), 1);
}

fn bindings(rows: i32) -> (Offscreen, AppWindow) {
    let (surface, ui) = launcher(Page::Bindings);
    ui.global::<App>().set_keys(strings(&["A", "B", "C"]));
    ui.global::<App>()
        .set_binding_rows(ModelRc::new(VecModel::from(
            (0..rows)
                .map(|index| BindingRow {
                    index,
                    action: format!("Action {index}").into(),
                    key: "A".into(),
                    choice: 0,
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
    surface.frame();
    (surface, ui)
}

#[test]
fn the_dpad_reaches_list_rows_below_the_viewport() {
    let (surface, ui) = bindings(40);
    let captured = Rc::new(RefCell::new(Vec::new()));
    let seen = captured.clone();
    ui.global::<App>()
        .on_capture_binding(move |row, key| seen.borrow_mut().push((row, key.to_string())));

    press(&surface, &ui, &[Action::Activate, DOWN]);
    press(&surface, &ui, &[DOWN; 31]);
    press(&surface, &ui, &[RIGHT, Action::Activate]);
    key(&surface, &ui, "x");

    assert_eq!(*captured.borrow(), [(30, "x".to_string())]);
}

#[test]
fn a_select_opens_and_changes_its_value_from_the_controller() {
    let (surface, ui) = bindings(4);
    let rebound = Rc::new(RefCell::new(Vec::new()));
    let seen = rebound.clone();
    ui.global::<App>()
        .on_rebind(move |row, choice| seen.borrow_mut().push((row, choice)));

    press(&surface, &ui, &[Action::Activate, DOWN, DOWN, DOWN]);
    press(&surface, &ui, &[Action::Activate, DOWN, Action::Cancel]);
    press(&surface, &ui, &[DOWN]);
    press(&surface, &ui, &[Action::Activate, DOWN, Action::Activate]);

    assert_eq!(*rebound.borrow(), [(1, 1), (2, 1)]);
}

/// Every shown button in the window as `(label, centre x, centre y, width)`.
fn buttons(ui: &AppWindow) -> Vec<(String, f32, f32, f32)> {
    use i_slint_core::accessibility::AccessibleStringProperty;
    use i_slint_core::item_tree::ItemRc;
    use i_slint_core::items::AccessibleRole;
    use i_slint_core::window::WindowInner;

    fn walk(item: &ItemRc, out: &mut Vec<(String, f32, f32, f32)>) {
        let size = item.geometry().size;
        if item.accessible_role() == AccessibleRole::Button && size.width > 0.0 {
            let origin = item.map_to_window(item.geometry().origin);
            let label = item.accessible_string_property(AccessibleStringProperty::Label);
            out.push((
                label.unwrap_or_default().to_string(),
                origin.x + size.width / 2.0,
                origin.y + size.height / 2.0,
                size.width,
            ));
        }
        let mut child = item.first_child();
        while let Some(c) = child {
            walk(&c, out);
            child = c.next_sibling();
        }
    }
    let mut out = Vec::new();
    let root = ItemRc::new(WindowInner::from_pub(ui.window()).component(), 0);
    walk(&root, &mut out);
    out
}

fn click(surface: &Offscreen, ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    surface.frame();
}

#[test]
fn a_newer_release_is_offered_until_it_is_put_off() {
    let (surface, ui) = launcher(Page::Home);
    let app = ui.global::<App>();
    let opened = Rc::new(Cell::new(0));
    let seen = opened.clone();
    app.on_install_update(move || seen.set(seen.get() + 1));
    let shown = |label: &str| buttons(&ui).into_iter().find(|button| button.0 == label);

    app.set_update_offer("2027.1.1".into());
    surface.frame();
    assert!(shown("Update now").is_none(), "notifications are off");
    app.set_notify_updates(true);
    surface.frame();
    let (_, x, y, _) = shown("Update now").expect("the banner's button");
    click(&surface, &ui, x, y);
    assert_eq!(opened.get(), 1);
    assert!(app.get_page() == Page::Updates, "the Changelog page shows how far it is");
    app.set_page(Page::Home);
    surface.frame();

    let (_, x, y, _) = shown("Later").expect("the banner's other button");
    click(&surface, &ui, x, y);
    assert!(shown("Update now").is_none(), "put off");
    app.set_page(Page::Updates);
    surface.frame();
    assert!(shown("Update now").is_some(), "the Changelog page still offers it");
}

#[test]
fn shoulder_hints_show_only_while_a_connected_controller_is_in_use() {
    let (surface, ui) = launcher(Page::Home);
    let nav = ui.global::<Nav>();
    let ink = ui.global::<Ink>();
    let plain = surface.frame();

    nav.set_controller_family(ControllerFamily::Xbox);
    let connected_but_idle = surface.frame();
    ink.set_controller_active(true);
    let in_use = surface.frame();
    nav.set_controller_family(ControllerFamily::Disconnected);
    let unplugged = surface.frame();

    assert!(connected_but_idle == plain);
    assert!(in_use != plain);
    assert!(unplugged == plain);
}

#[test]
fn shoulder_hints_are_named_after_the_controller_family() {
    let (_surface, ui) = launcher(Page::Home);
    let nav = ui.global::<Nav>();
    for (family, left, right) in [
        (ControllerFamily::Xbox, "LB", "RB"),
        (ControllerFamily::PlayStation, "L1", "R1"),
        (ControllerFamily::Nintendo, "L", "R"),
    ] {
        nav.set_controller_family(family);
        assert_eq!(
            (
                nav.get_left_shoulder().as_str(),
                nav.get_right_shoulder().as_str()
            ),
            (left, right),
            "{family:?}"
        );
    }
}

