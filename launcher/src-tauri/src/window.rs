//! The window: its place on the screen, its colour before the page is drawn, and what it may navigate to.

#[cfg(windows)]
pub mod files;

use std::path::PathBuf;

use tauri::utils::config::Color;
use tauri::{
    App, AppHandle, Manager, Monitor, PhysicalPosition, PhysicalSize, Runtime, Url, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

use crate::install::Install;
use crate::play::place::{self, Fit, Place, Screen};
use crate::schema::schema;

/// Width, height, smallest width and smallest height in logical pixels, from the screen's work area: the sizes of the
/// PowerShell launcher, which never ask for more than the screen has.
pub fn sizes(width: f64, height: f64) -> [f64; 4] {
    [
        (width * 0.88).floor().min(1480.0),
        (height * 0.95).floor(),
        width.min(1020.0),
        height.min(660.0),
    ]
}

/// The background of a theme, Red's for an unknown one.
fn background(theme: &str) -> Color {
    let themes = &schema().themes;
    let find = |name: &str| themes.iter().find(|t| t.name.eq_ignore_ascii_case(name));
    find(theme)
        .or_else(|| find("Red"))
        .and_then(|t| t.colors.bg.parse().ok())
        .unwrap_or(Color(17, 17, 18, 255))
}

/// The launcher's own pages: Tauri's address on each system, and the dev server in a debug build.
fn is_own_page(url: &Url) -> bool {
    match (url.scheme(), url.host_str()) {
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost")) => true,
        ("http", Some("127.0.0.1")) => cfg!(debug_assertions) && url.port() == Some(1420),
        _ => url.as_str() == "about:blank",
    }
}

/// The screens' work areas, the main screen first. Without one that is known the first is a usual one.
fn screens<R: Runtime>(app: &App<R>) -> tauri::Result<Vec<Screen>> {
    let screen = |monitor: &Monitor| {
        let area = monitor.work_area();
        Screen {
            x: area.position.x.into(),
            y: area.position.y.into(),
            width: area.size.width.into(),
            height: area.size.height.into(),
            scale: monitor.scale_factor(),
        }
    };
    let main = app.primary_monitor()?.as_ref().map(screen);
    let others = app.available_monitors()?;
    let others = others
        .iter()
        .map(screen)
        .filter(|other| Some(*other) != main);
    let mut screens: Vec<Screen> = main.into_iter().chain(others).collect();
    if screens.is_empty() {
        screens.push(Screen {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
            scale: 1.0,
        });
    }
    Ok(screens)
}

pub fn create<R: Runtime>(
    app: &App<R>,
    title: &str,
    theme: &str,
    preview: bool,
) -> tauri::Result<WebviewWindow<R>> {
    let install = if preview { None } else { Install::find() };
    let file = install.map(|install| install.root.join("winpos.json"));
    let screens = screens(app)?;
    let saved = file.as_deref().and_then(place::read);
    let fit = place::fit(saved, &screens).expect("there is a screen");
    let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title(title)
        .decorations(false)
        // Shown once it is in its place.
        .visible(false)
        .inner_size(fit.width / screens[0].scale, fit.height / screens[0].scale)
        .min_inner_size(fit.min[0], fit.min[1])
        .background_color(background(theme))
        .on_navigation(is_own_page);
    if preview {
        window = window.initialization_script("window.__JAXE_PREVIEW__ = true;");
    }
    let window = window.build()?;
    // In another place it is still a window.
    let frame = settle(&window, &fit).unwrap_or_default();
    window.show()?;
    if let Some(file) = file {
        let main = screens[0].scale;
        app.manage(Kept { file, frame, main });
    }
    Ok(window)
}

/// What is needed to save the window's place.
struct Kept {
    file: PathBuf,
    frame: Frame,
    /// The main screen's scaling.
    main: f64,
}

/// Saves the window's place, when it is asked to close and when the launcher ends itself.
pub fn remember<R: Runtime>(app: &AppHandle<R>) {
    if let Some(kept) = app.try_state::<Kept>()
        && let Some(window) = app.get_webview_window("main")
        && let Some(place) = now(&window, kept.frame, kept.main)
    {
        // A place that cannot be saved is no reason to stay open.
        let _ = place::write(&kept.file, place);
    }
}

/// How far the visible part is inside the window, at 100 %: left, top, right, bottom. A window without a title bar has
/// borders to resize it by that cannot be seen.
type Frame = [f64; 4];

/// Moves the window to its place and returns its frame.
fn settle<R: Runtime>(window: &WebviewWindow<R>, fit: &Fit) -> tauri::Result<Frame> {
    let position = |frame: Frame, scale: f64| {
        let [x, y] = [fit.x - frame[0] * scale, fit.y - frame[1] * scale];
        PhysicalPosition::new(x.round() as i32, y.round() as i32)
    };
    // First onto the screen, whose scaling may change the size; then the size, then the exact place.
    window.set_position(position([0.0; 4], 1.0))?;
    window.set_size(PhysicalSize::new(
        fit.width.round() as u32,
        fit.height.round() as u32,
    ))?;
    let frame = frame(window)?;
    window.set_position(position(frame, window.scale_factor()?))?;
    if fit.maximized {
        #[cfg(windows)]
        keep_place(window);
        window.maximize()?;
    }
    Ok(frame)
}

fn frame<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<Frame> {
    let (outer, inner) = (window.outer_position()?, window.inner_position()?);
    let (whole, visible) = (window.outer_size()?, window.inner_size()?);
    let (left, top) = (f64::from(inner.x - outer.x), f64::from(inner.y - outer.y));
    let right = f64::from(whole.width) - f64::from(visible.width) - left;
    let bottom = f64::from(whole.height) - f64::from(visible.height) - top;
    let scale = window.scale_factor()?;
    Ok([left, top, right, bottom].map(|length| length / scale))
}

/// The window's place now, or while it is maximized or minimized the one it would go back to.
fn now<R: Runtime>(window: &WebviewWindow<R>, frame: Frame, main: f64) -> Option<Place> {
    let [left, top, right, bottom] = restored(window)?;
    let scale = window.scale_factor().ok()?;
    let [x, y] = [left + frame[0] * scale, top + frame[1] * scale];
    Some(Place {
        x: x / main,
        y: y / main,
        width: (right - x) / scale - frame[2],
        height: (bottom - y) / scale - frame[3],
        maximized: window.is_maximized().ok()?,
    })
}

/// Tells Windows that the hidden window's place now is the one to go back to from maximized. By itself it only notes
/// that when it maximizes a window that is shown; else it keeps the place it had picked for the new window.
#[cfg(windows)]
fn keep_place<R: Runtime>(window: &WebviewWindow<R>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_HIDE, SetWindowPlacement, WINDOWPLACEMENT,
    };
    let Ok(handle) = window.hwnd() else { return };
    // SAFETY: the structure has its size set as the calls need, and the window was just made.
    unsafe {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..std::mem::zeroed()
        };
        if GetWindowPlacement(handle.0, &mut placement) != 0 {
            placement.showCmd = SW_HIDE as u32;
            SetWindowPlacement(handle.0, &placement);
        }
    }
}

/// Left, top, right and bottom of the whole window in physical pixels.
#[cfg(windows)]
fn restored<R: Runtime>(window: &WebviewWindow<R>) -> Option<[f64; 4]> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT};
    let handle = window.hwnd().ok()?.0;
    // SAFETY: both structures have their size set as the calls need, and the window exists while it is asked to close.
    let (placement, monitor) = unsafe {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..std::mem::zeroed()
        };
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..std::mem::zeroed()
        };
        let screen = MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST);
        if GetWindowPlacement(handle, &mut placement) == 0
            || GetMonitorInfoW(screen, &mut monitor) == 0
        {
            return None;
        }
        (placement, monitor)
    };
    // These count from the work area's corner, which a task bar at the left or the top moves.
    let x = monitor.rcWork.left - monitor.rcMonitor.left;
    let y = monitor.rcWork.top - monitor.rcMonitor.top;
    let rect = placement.rcNormalPosition;
    Some([rect.left + x, rect.top + y, rect.right + x, rect.bottom + y].map(f64::from))
}

#[cfg(not(windows))]
fn restored<R: Runtime>(window: &WebviewWindow<R>) -> Option<[f64; 4]> {
    let (at, size) = (window.outer_position().ok()?, window.outer_size().ok()?);
    let [x, y] = [at.x, at.y].map(f64::from);
    Some([x, y, x + f64::from(size.width), y + f64::from(size.height)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_fits_the_screen() {
        assert_eq!(sizes(1920.0, 1032.0), [1480.0, 980.0, 1020.0, 660.0]);
        // 1366x768 at 150 %: smaller than the usual smallest window.
        assert_eq!(sizes(910.0, 480.0), [800.0, 456.0, 910.0, 480.0]);
    }

    #[test]
    fn every_theme_has_a_background() {
        assert_eq!(background("gold"), Color(0x13, 0x12, 0x0f, 255));
        assert_eq!(background("Nope"), Color(0x11, 0x11, 0x12, 255));
        assert!(
            schema()
                .themes
                .iter()
                .all(|t| t.colors.bg.parse::<Color>().is_ok())
        );
    }

    #[test]
    fn only_the_launchers_own_pages_open_in_the_window() {
        let own = |s: &str| is_own_page(&s.parse().unwrap());
        assert!(own("tauri://localhost/") && own("http://tauri.localhost/index.html"));
        for other in [
            "https://example.com/",
            "file:///C:/x.html",
            "http://127.0.0.1:8080/",
            "https://localhost/",
        ] {
            assert!(!own(other), "{other}");
        }
    }
}
