//! Where the window was when it closed: `winpos.json`, which both launchers read and write. `window.rs` moves the
//! window; everything here is only numbers.

use std::path::Path;
use std::{fs, io};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::files;
use crate::window::sizes;

/// A screen's work area in physical pixels, and how much larger than at 100 % it shows things.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

/// The visible part of the window. The size is at 100 % (as WPF counts, one pixel of a screen without scaling); the
/// place counts all screens as if they had the main screen's scaling, which is how WPF sees them.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Place {
    #[serde(rename = "WinX")]
    pub x: f64,
    #[serde(rename = "WinY")]
    pub y: f64,
    #[serde(rename = "WinW")]
    pub width: f64,
    #[serde(rename = "WinH")]
    pub height: f64,
    #[serde(rename = "WinMax", default, deserialize_with = "truth")]
    pub maximized: bool,
}

fn truth<'de, D: serde::Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
    Ok(Value::deserialize(from)? == true)
}

/// The window on a screen that exists. Pixels are physical, the smallest size is at 100 %.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub min: [f64; 2],
    pub maximized: bool,
}

/// The saved place, if there is one of this window: `Ui` was another before the launcher had this look.
pub fn read(file: &Path) -> Option<Place> {
    let bytes = fs::read(file).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let own = value["Ui"]
        .as_str()
        .is_some_and(|ui| ui.eq_ignore_ascii_case("wpf"));
    serde_json::from_value(value).ok().filter(|_| own)
}

pub fn write(file: &Path, place: Place) -> io::Result<()> {
    // `[int]` rounds halves to the even number.
    let whole = |value: f64| value.round_ties_even() as i32;
    let value = json!({
        "WinX": whole(place.x),
        "WinY": whole(place.y),
        "WinW": whole(place.width),
        "WinH": whole(place.height),
        "WinMax": place.maximized,
        "Ui": "wpf",
    });
    let text = format!("\u{feff}{value:#}\r\n")
        .replace("\r\n", "\n")
        .replace('\n', "\r\n");
    files::write_whole(file, text.as_bytes())
}

/// Puts the window on the screen that has most of the saved place, else on the main one, which is the first. All of
/// it is inside the work area.
pub fn fit(saved: Option<Place>, screens: &[Screen]) -> Option<Fit> {
    let main = screens.first()?;
    let shared = |screen: &Screen| {
        let Some(place) = saved else { return 0.0 };
        let along = |from: f64, length: f64, start: f64, room: f64| {
            let from = from * main.scale;
            ((from + length * main.scale).min(start + room) - from.max(start)).max(0.0)
        };
        along(place.x, place.width, screen.x, screen.width)
            * along(place.y, place.height, screen.y, screen.height)
    };
    let most = screens
        .iter()
        .max_by(|a, b| shared(a).total_cmp(&shared(b)));
    let screen = most.filter(|screen| shared(screen) > 0.0).unwrap_or(main);
    let room = [screen.width / screen.scale, screen.height / screen.scale];
    let [width, height, min_width, min_height] = sizes(room[0], room[1]);
    let wanted = saved.map_or([width, height], |place| [place.width, place.height]);
    let width = wanted[0].max(min_width).min(room[0]) * screen.scale;
    let height = wanted[1].max(min_height).min(room[1]) * screen.scale;
    let (right, bottom) = (screen.width - width, screen.height - height);
    let (x, y) = saved.map_or((right / 2.0, bottom / 2.0), |place| {
        (
            place.x * main.scale - screen.x,
            place.y * main.scale - screen.y,
        )
    });
    Some(Fit {
        x: screen.x + x.min(right).max(0.0),
        y: screen.y + y.min(bottom).max(0.0),
        width,
        height,
        min: [min_width, min_height],
        maximized: saved.is_some_and(|place| place.maximized),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    const MAIN: Screen = Screen {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1032.0,
        scale: 1.0,
    };

    fn at(x: f64, y: f64, width: f64, height: f64) -> Place {
        Place {
            x,
            y,
            width,
            height,
            maximized: false,
        }
    }

    fn bounds(saved: Option<Place>, screens: &[Screen]) -> [f64; 4] {
        let fit = fit(saved, screens).unwrap();
        [fit.x, fit.y, fit.width, fit.height]
    }

    #[test]
    fn the_first_window_is_in_the_middle_of_the_main_screen() {
        assert_eq!(bounds(None, &[MAIN]), [220.0, 26.0, 1480.0, 980.0]);
        assert_eq!(fit(None, &[]), None);
    }

    #[test]
    fn a_saved_window_comes_back_where_it_was() {
        assert_eq!(
            bounds(Some(at(100.0, 40.0, 1200.0, 800.0)), &[MAIN]),
            [100.0, 40.0, 1200.0, 800.0]
        );
        // At 150 % the same numbers are half again as many pixels.
        let scaled = Screen {
            width: 2880.0,
            height: 1548.0,
            scale: 1.5,
            ..MAIN
        };
        let place = Some(at(100.0, 40.0, 1200.0, 800.0));
        assert_eq!(bounds(place, &[scaled]), [150.0, 60.0, 1800.0, 1200.0]);
    }

    #[test]
    fn a_window_that_no_screen_has_room_for_is_brought_back() {
        // Past the right edge, larger than the screen, smaller than the window can be.
        assert_eq!(
            bounds(Some(at(1500.0, 900.0, 1200.0, 800.0)), &[MAIN]),
            [720.0, 232.0, 1200.0, 800.0]
        );
        assert_eq!(
            bounds(Some(at(-50.0, -50.0, 5000.0, 5000.0)), &[MAIN]),
            [0.0, 0.0, 1920.0, 1032.0]
        );
        assert_eq!(
            bounds(Some(at(10.0, 10.0, 200.0, 100.0)), &[MAIN]),
            [10.0, 10.0, 1020.0, 660.0]
        );
        // The second screen it was on is not connected any more.
        assert_eq!(
            bounds(Some(at(2500.0, 100.0, 1200.0, 800.0)), &[MAIN]),
            [720.0, 100.0, 1200.0, 800.0]
        );
    }

    #[test]
    fn a_window_stays_on_the_second_screen_with_that_screens_scaling() {
        let left = Screen {
            x: -2560.0,
            width: 2560.0,
            height: 1400.0,
            scale: 2.0,
            ..MAIN
        };
        let place = Some(at(-2400.0, 100.0, 1100.0, 660.0));
        assert_eq!(
            bounds(place, &[MAIN, left]),
            [-2400.0, 80.0, 2200.0, 1320.0]
        );
        assert_eq!(fit(place, &[MAIN, left]).unwrap().min, [1020.0, 660.0]);
    }

    #[test]
    fn what_is_written_is_read_again() {
        let test = testing::ctx("place");
        let file = test.install.root.join("winpos.json");
        assert_eq!(read(&file), None);
        let place = Place {
            maximized: true,
            ..at(-7.6, 12.0, 1480.0, 980.5)
        };
        write(&file, place).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "\u{feff}{\r\n  \"WinX\": -8,\r\n  \"WinY\": 12,\r\n  \"WinW\": 1480,\r\n  \"WinH\": 980,\r\n  \
             \"WinMax\": true,\r\n  \"Ui\": \"wpf\"\r\n}\r\n"
        );
        let whole = at(-8.0, 12.0, 1480.0, 980.0);
        let place = Place {
            maximized: true,
            ..whole
        };
        assert_eq!(read(&file), Some(place));
    }

    #[test]
    fn a_file_without_a_whole_place_of_this_window_is_not_used() {
        let test = testing::ctx("place-old");
        for text in [
            "",
            "not json",
            "[]",
            r#"{"WinX":1,"WinY":2,"WinW":900,"WinH":700}"#,
            r#"{"WinX":1,"WinY":2,"WinW":900,"WinH":700,"Ui":"forms"}"#,
            r#"{"WinX":1,"WinY":null,"WinW":900,"WinH":700,"Ui":"wpf"}"#,
            r#"{"WinX":1,"WinY":2,"WinW":900,"Ui":"wpf"}"#,
        ] {
            assert_eq!(read(&test.file("jaxe/winpos.json", text)), None, "{text}");
        }
        let text = r#"{"WinX":1.0,"WinY":2,"WinW":900,"WinH":700,"WinMax":null,"Ui":"WPF"}"#;
        let place = read(&test.file("jaxe/winpos.json", text));
        assert_eq!(place, Some(at(1.0, 2.0, 900.0, 700.0)));
    }
}
