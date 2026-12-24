//! The window: its size on this screen, its colour before the page is drawn, and what it may navigate to.

use tauri::utils::config::Color;
use tauri::{App, Runtime, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::schema::schema;

/// Width, height, smallest width and smallest height in logical pixels, from the screen's work area: the sizes of the
/// PowerShell launcher, which never ask for more than the screen has.
fn sizes(width: f64, height: f64) -> [f64; 4] {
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

pub fn create<R: Runtime>(
    app: &App<R>,
    title: &str,
    theme: &str,
    preview: bool,
) -> tauri::Result<WebviewWindow<R>> {
    let area = app.primary_monitor()?.map(|m| {
        let size = m.work_area().size.to_logical::<f64>(m.scale_factor());
        (size.width, size.height)
    });
    let (width, height) = area.unwrap_or((1440.0, 900.0));
    let [width, height, min_width, min_height] = sizes(width, height);
    let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title(title)
        .decorations(false)
        .inner_size(width.max(min_width), height.max(min_height))
        .min_inner_size(min_width, min_height)
        .center()
        .background_color(background(theme))
        .on_navigation(is_own_page);
    if preview {
        window = window.initialization_script("window.__JAXE_PREVIEW__ = true;");
    }
    window.build()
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
