//! The launcher's motion: the highlight behind the sidebar glides to the tab picked, the tab's name runs through the
//! accent colours, buttons light up on hover, and all of it comes to rest in the settled look.

mod common;

use std::time::{Duration, Instant};

use jaxe_gui::slint::platform::{PointerEventButton, WindowEvent};
use jaxe_gui::slint::{ComponentHandle, LogicalPosition, Rgb8Pixel};
use jaxe_gui::{App, AppWindow, Ink, Offscreen, Page};

const WIDTH: usize = 1100;
const HEIGHT: usize = 700;

/// The red theme's accent, and the fill of the highlight behind a tab.
const ACCENT: [u8; 3] = [0xe5, 0x48, 0x4d];
const HIGHLIGHT: [u8; 3] = [0x1e, 0x1e, 0x21];

struct Stage {
    surface: Offscreen,
    ui: AppWindow,
}

impl Stage {
    fn new(motion: bool) -> Self {
        let surface = Offscreen::new(WIDTH as u32, HEIGHT as u32).expect("offscreen window");
        let ui = AppWindow::new().expect("window");
        let page = ui.as_weak();
        ui.global::<App>().on_navigate(move |to| page.unwrap().global::<App>().set_page(to));
        ui.global::<Ink>().set_motion(motion);
        ui.invoke_skip_intro();
        ui.show().expect("show");
        let stage = Stage { surface, ui };
        stage.play(Duration::from_millis(400));
        stage
    }

    fn at(&self, (x, y): (f32, f32)) {
        self.ui.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
    }

    fn click(&self, (x, y): (f32, f32)) {
        let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
        self.at((x, y));
        self.ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
        self.ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
    }

    /// Draws for `time`, and gives every frame drawn.
    fn play(&self, time: Duration) -> Vec<Vec<Rgb8Pixel>> {
        let start = Instant::now();
        let mut frames = vec![self.surface.frame()];
        while start.elapsed() < time {
            std::thread::sleep(Duration::from_millis(8));
            frames.push(self.surface.frame());
        }
        frames
    }
}

fn near(p: Rgb8Pixel, [r, g, b]: [u8; 3], by: u8) -> bool {
    p.r.abs_diff(r) <= by && p.g.abs_diff(g) <= by && p.b.abs_diff(b) <= by
}

/// The middle row of the highlight, read down the sidebar just left of the icons.
fn highlight(frame: &[Rgb8Pixel]) -> Option<f32> {
    let rows: Vec<usize> = (60..HEIGHT - 120).filter(|y| near(frame[y * WIDTH + 24], HIGHLIGHT, 1)).collect();
    Some((*rows.first()? + *rows.last()?) as f32 / 2.0)
}

fn saturated(frame: &[Rgb8Pixel], (x, y): (f32, f32)) -> usize {
    let (x0, y0) = (50, y as usize - 9);
    let _ = x;
    (y0..y0 + 18).flat_map(|y| (x0..x0 + 60).map(move |x| y * WIDTH + x))
        .filter(|&i| frame[i].r > 110 && frame[i].r > frame[i].g.saturating_add(60)).count()
}

#[test]
fn the_highlight_glides_to_the_tab_picked_and_its_name_runs_through_the_accent() {
    // Arrange
    let stage = Stage::new(true);
    let (play, fixes) = (common::tab_center(&stage.ui, "Play"), common::tab_center(&stage.ui, "Fixes"));
    let first = highlight(&stage.surface.frame()).expect("the highlight shows behind Play");
    assert!((first - play.1).abs() <= 2.0, "at {first}, Play at {}", play.1);

    // Act
    stage.click(fixes);
    let frames = stage.play(Duration::from_millis(1000));

    // Assert: it passes through the rows between, never turns back, and rests on the tab with its name in text colour.
    let path: Vec<f32> = frames.iter().filter_map(|f| highlight(f)).collect();
    assert!(path.iter().any(|&y| y > play.1 + 20.0 && y < fixes.1 - 20.0), "it never was between the tabs: {path:?}");
    assert!(path.windows(2).all(|w| w[1] >= w[0] - 1.0), "it turned back: {path:?}");
    assert!((path.last().unwrap() - fixes.1).abs() <= 2.0, "it rests at {:?}, Fixes at {}", path.last(), fixes.1);
    assert!(frames.iter().any(|f| saturated(f, fixes) > 20), "the name never took the accent");
    assert_eq!(saturated(frames.last().unwrap(), fixes), 0, "the name must settle in the text colour");

    // Chosen again, the name runs again and the highlight stays.
    stage.click(fixes);
    let again = stage.play(Duration::from_millis(300));
    assert!(again.iter().any(|f| saturated(f, fixes) > 20), "choosing the tab again must run its name again");
    assert!(again.iter().filter_map(|f| highlight(f)).all(|y| (y - fixes.1).abs() <= 2.0));
}

#[test]
fn a_long_frame_after_the_click_does_not_eat_the_motion() {
    let stage = Stage::new(true);
    let (play, fixes) = (common::tab_center(&stage.ui, "Play"), common::tab_center(&stage.ui, "Fixes"));

    // The page picked takes long to fill, and then longer to build than the whole glide.
    stage.click(fixes);
    std::thread::sleep(Duration::from_millis(60));
    stage.surface.frame();
    std::thread::sleep(Duration::from_millis(400));
    let frames = stage.play(Duration::from_millis(1000));

    let path: Vec<f32> = frames.iter().filter_map(|f| highlight(f)).collect();
    assert!(path[0] < (play.1 + fixes.1) / 2.0, "it jumped: {path:?}");
    assert!((path.last().unwrap() - fixes.1).abs() <= 2.0);
    assert!(saturated(&frames[0], fixes) > 20, "the name's run was missed");
    assert_eq!(saturated(frames.last().unwrap(), fixes), 0);
}

#[test]
fn a_slow_frame_rate_does_not_stretch_the_motion() {
    let stage = Stage::new(true);
    let fixes = common::tab_center(&stage.ui, "Fixes");
    stage.click(fixes);
    // Frames 60 ms apart or more: the first two may be waited for, and the rest have to do for the whole run.
    let last_of = |frames: usize| {
        (0..frames).map(|_| { std::thread::sleep(Duration::from_millis(60)); stage.surface.frame() }).last().unwrap()
    };

    let glided = highlight(&last_of(8)).expect("a highlight");
    assert!((glided - fixes.1).abs() <= 2.0, "the glide of 280 ms is at {glided} after 480 ms, Fixes at {}", fixes.1);
    assert_eq!(saturated(&last_of(8), fixes), 0, "the name's run of 750 ms goes on after 960 ms");
}

#[test]
fn a_page_without_a_tab_hides_the_highlight_and_the_next_tab_gets_it_at_once() {
    let stage = Stage::new(true);
    let (tools, play) = (common::tab_center(&stage.ui, "Tools"), common::tab_center(&stage.ui, "Play"));
    stage.click(tools);
    stage.play(Duration::from_millis(400));

    // Settings with no groups read has no tab of its own.
    stage.ui.global::<App>().set_page(Page::Settings);
    let hidden = stage.play(Duration::from_millis(300));
    assert_eq!(highlight(hidden.last().unwrap()), None, "no tab is selected");

    stage.click(play);
    let shown = stage.play(Duration::from_millis(400));
    let path: Vec<f32> = shown.iter().filter_map(|f| highlight(f)).collect();
    assert!(path.iter().all(|y| (y - play.1).abs() <= 2.0), "it must appear on the tab, not glide there: {path:?}");
    assert!(!path.is_empty());
}

#[test]
fn a_hovered_buttons_icon_and_label_take_the_accent_without_a_fill() {
    // Arrange: Play's "Checks" button.
    let stage = Stage::new(true);
    let (x, y) = common::button_center(&stage.ui, "Checks");
    let inked = |frame: &[Rgb8Pixel]| {
        let (x, y) = (x as usize, y as usize);
        (y - 10..y + 10).flat_map(|y| (x - 40..x + 40).map(move |x| y * WIDTH + x)).filter(|&i| near(frame[i], ACCENT, 12)).count()
    };
    assert_eq!(inked(&stage.surface.frame()), 0);

    // Act
    stage.at((x, y));
    let on = stage.play(Duration::from_millis(500));
    stage.at((5.0, 5.0));
    let off = stage.play(Duration::from_millis(500));

    // Assert: some of its middle is ink, most of it stays the button's own.
    let most = on.iter().map(|f| inked(f)).max().unwrap();
    assert!((40..800).contains(&most), "{most} of 1600 pixels in the accent");
    assert!(inked(on.last().unwrap()) >= 40, "it stays while hovered");
    assert_eq!(inked(off.last().unwrap()), 0, "it goes when the pointer leaves");
}

#[test]
fn without_motion_the_picked_tab_shows_its_settled_look_at_once() {
    let stage = Stage::new(false);
    let fixes = common::tab_center(&stage.ui, "Fixes");
    stage.click(fixes);
    let frame = stage.surface.frame();
    assert!((highlight(&frame).expect("a highlight") - fixes.1).abs() <= 2.0);
    assert_eq!(saturated(&frame, fixes), 0);
}
