//! One click on a control acts on it, once the launcher shows and while the opening still plays: nothing laid
//! over the window takes the first click for itself (the opening's window-wide key catcher once did, so every
//! control needed two). A click or a key during the opening also ends it.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use jaxe_gui::slint::platform::{Key, PointerEventButton, WindowEvent};
use jaxe_gui::slint::{ComponentHandle, LogicalPosition};
use jaxe_gui::{App, AppWindow, Ink, Nav, Offscreen, Page};

fn click(ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let window = ui.window();
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
}

/// A sidebar page, a tab that the shoulder buttons step through.
fn side_center(ui: &AppWindow, label: &str) -> (f32, f32) {
    common::tab_center(ui, label)
}

#[test]
fn one_click_on_each_sidebar_item_opens_its_page_after_the_opening() {
    let surface = Offscreen::new(1500, 1060).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    ui.global::<App>().on_navigate(move |page| seen.borrow_mut().push(page));
    ui.show().expect("show");

    // Without motion the opening ends as it starts, as when the launcher has shown itself.
    ui.global::<Ink>().set_motion(false);
    ui.invoke_play_intro();
    surface.frame();

    let items = [
        ("Mods", Page::Mods),
        ("Tools", Page::Tools),
        ("Changelog", Page::Updates),
        ("Fixes", Page::Fixes),
        ("Play", Page::Home),
    ];
    for (label, _) in items {
        let (x, y) = side_center(&ui, label);
        assert!(x < 228.0, "{label} sits in the sidebar");
        click(&ui, x, y);
    }

    let expected: Vec<Page> = items.iter().map(|(_, page)| *page).collect();
    assert_eq!(*opened.borrow(), expected, "each item must open on its first click");
}

#[test]
fn the_fluxer_link_sits_bottom_left_below_the_pages() {
    let surface = Offscreen::new(1500, 1060).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    ui.global::<Ink>().set_motion(false);
    ui.invoke_skip_intro();
    ui.show().expect("show");
    surface.frame();

    let (fx, fy) = common::button_center(&ui, "Fluxer server");
    let (_, uy) = side_center(&ui, "Fixes");
    assert!(fx < 228.0 && fy > uy, "Fluxer at ({fx}, {fy}) must be in the sidebar below Fixes ({uy})");
    assert!(fy > 1060.0 - 160.0, "Fluxer at {fy} must sit at the bottom");
}

#[test]
fn a_click_during_the_opening_acts_and_ends_it() {
    let surface = Offscreen::new(1500, 1060).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    ui.global::<App>().on_navigate(move |page| seen.borrow_mut().push(page));
    ui.show().expect("show");

    // Layout first frame with motion still active so the opening has only begun when clicked.
    ui.invoke_play_intro();
    surface.frame();
    let (x, y) = side_center(&ui, "Tools");
    assert!(!ui.get_intro_over(), "the opening plays");
    click(&ui, x, y);

    assert_eq!(*opened.borrow(), vec![Page::Tools], "the item must open on the first click");
    assert!(ui.get_intro_over(), "the click must end the opening");
}

#[test]
fn a_click_on_the_page_or_a_key_ends_the_opening() {
    let _surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    ui.show().expect("show");
    ui.invoke_play_intro();
    // An empty spot of the top bar, right of the search.
    click(&ui, 1000.0, 30.0);
    assert!(ui.get_intro_over(), "a click on the page must end the opening");

    let ui = AppWindow::new().expect("window");
    ui.show().expect("show");
    ui.invoke_play_intro();
    let text: jaxe_gui::slint::SharedString = Key::Escape.into();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    assert!(ui.get_intro_over(), "a key must end the opening");
}

#[test]
fn a_click_on_a_control_that_is_off_ends_the_opening() {
    let _surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let played = Rc::new(RefCell::new(0));
    let seen = played.clone();
    ui.global::<App>().on_play(move || *seen.borrow_mut() += 1);
    ui.show().expect("show");
    ui.invoke_play_intro();
    // PLAY, in the launch dock, off while nothing is ready.
    assert!(!ui.global::<App>().get_ready());
    let (px, py) = common::button_center(&ui, "PLAY");
    click(&ui, px, py);
    assert_eq!(*played.borrow(), 0, "Play is off");
    assert!(ui.get_intro_over(), "the click falls through to the opening's skip");
}

#[test]
fn play_works_from_the_first_frame_of_the_opening() {
    let _surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let played = Rc::new(RefCell::new(0));
    let seen = played.clone();
    ui.global::<App>().set_ready(true);
    ui.global::<App>().on_play(move || *seen.borrow_mut() += 1);
    ui.show().expect("show");
    ui.invoke_play_intro();
    assert!(!ui.get_intro_over(), "the opening plays");
    let (px, py) = common::button_center(&ui, "PLAY");
    click(&ui, px, py);
    assert_eq!(*played.borrow(), 1, "one click on Play starts the game while the opening still plays");
    assert!(ui.get_intro_over(), "and ends the opening");
}

#[test]
fn asking_for_the_search_puts_the_cursor_in_it() {
    let surface = Offscreen::new(1500, 1060).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    ui.show().expect("show");
    ui.global::<Ink>().set_motion(false);
    ui.invoke_play_intro();
    surface.frame();
    let app = ui.global::<App>();
    let type_a = || {
        for event in [WindowEvent::KeyPressed { text: "a".into() }, WindowEvent::KeyReleased { text: "a".into() }] {
            ui.window().dispatch_event(event);
        }
    };

    type_a();
    assert_eq!(app.get_settings_query(), "", "a key goes nowhere before the search has the cursor");
    app.set_search_asked(app.get_search_asked() + 1);
    surface.frame();
    type_a();
    assert_eq!(app.get_settings_query(), "a");
}

#[test]
fn clicking_the_sidebar_fluxer_link_invokes_open_fluxer() {
    let surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    ui.global::<Ink>().set_motion(false);
    ui.invoke_skip_intro();
    let opened = Rc::new(RefCell::new(0));
    let seen = opened.clone();
    ui.global::<App>().on_open_fluxer(move || *seen.borrow_mut() += 1);
    ui.show().expect("show");
    surface.frame();

    let (fx, fy) = common::button_center(&ui, "Fluxer server");
    click(&ui, fx, fy);

    assert_eq!(*opened.borrow(), 1);
}

#[test]
fn back_closes_only_the_dialog_in_front() {
    let surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    ui.invoke_skip_intro();
    ui.show().expect("show");
    let app = ui.global::<App>();
    let weak = ui.as_weak();
    app.on_close_achievements(move || weak.unwrap().global::<App>().set_achievements_open(false));
    let weak = ui.as_weak();
    app.on_cancel_reset_achievements(move || weak.unwrap().global::<App>().set_achievements_reset_confirm(false));
    let settle = || for _ in 0..3 { surface.frame(); };
    let escape = || {
        let text: jaxe_gui::slint::SharedString = Key::Escape.into();
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    };
    let pad = || ui.global::<Nav>().set_cancel(ui.global::<Nav>().get_cancel() + 1);
    for (name, back) in [("Escape", &escape as &dyn Fn()), ("B", &pad)] {
        app.set_achievements_open(true);
        settle();
        app.set_achievements_reset_confirm(true);
        settle();
        back();
        settle();
        assert_eq!((app.get_achievements_open(), app.get_achievements_reset_confirm()), (true, false), "{name}, first");
        back();
        settle();
        assert!(!app.get_achievements_open(), "{name}, second");
    }
}
