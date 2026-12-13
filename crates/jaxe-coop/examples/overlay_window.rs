//! Co-op's own overlay windows over a stand-in game window, with no game: a status panel,
//! a name tag going round in a circle, notices sliding in and out. Shows
//! the look, measures what the windows' thread costs, then ends it as a reload would and
//! checks nothing of it is left.
//!
//! `cargo run --example overlay_window [-- SECONDS [X Y] [menu]]` (`menu`: co-op's menu open)
//! (default 20 s, at 100, 100 of the
//! desktop). The stand-in is shown without being activated: it takes no focus.

#[cfg(windows)]
fn main() {
    stand_in::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}

#[cfg(windows)]
mod stand_in {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use jaxe_abi::panel::{Band, Panel, Row, Span, Tone};
    use jaxe_coop::control::Overlay;
    use jaxe_coop::screen::feed::{self, Feed, Slid, Tag};
    use jaxe_coop::screen::window;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
        GetClassNameW, GetWindowThreadProcessId, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW,
        RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        ShowWindow, TranslateMessage, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
    };

    static START: OnceLock<Instant> = OnceLock::new();

    fn t() -> f32 {
        START.get_or_init(Instant::now).elapsed().as_secs_f32()
    }

    fn span(column: u16, text: &str, tone: Tone) -> Span {
        Span {
            column,
            text: text.into(),
            tone,
        }
    }

    fn line(name: &str, value: &str, tone: Tone) -> Row {
        Row {
            band: Band::Plain,
            spans: vec![span(1, name, Tone::Dim), span(16, value, tone)],
        }
    }

    fn status() -> Option<Panel> {
        let ping = format!("{} ms", 20 + (t() as u32 % 7));
        Some(Panel {
            columns: 34,
            rows: vec![
                Row {
                    band: Band::Title,
                    spans: vec![span(1, "CO-OP host - coop overlay", Tone::Heading)],
                },
                line("player", "Kite", Tone::Text),
                line("state", "connected", Tone::Now),
                line("ping", &ping, Tone::Value),
                Row {
                    band: Band::Rule,
                    spans: vec![],
                },
                line("crowd", "host's", Tone::Value),
                line("clock", "13:42", Tone::Fixed),
            ],
        })
    }

    fn tag() -> Option<Tag> {
        let a = t() * std::f32::consts::TAU / 6.0;
        let metres = (12.0 + 8.0 * a.sin()).round() as u32;
        Some(Tag {
            text: format!("Kite  {metres} m  {} ms", 20 + (t() as u32 % 7)),
            x: 0.5 + 0.25 * a.cos(),
            y: 0.55 + 0.2 * a.sin(),
        })
    }

    /// A notice every 6 s: in over 0.3 s, 3 s on the screen, out over 0.3 s.
    fn toast(last: u64) -> Option<Slid> {
        let n = (t() / 6.0) as u64 + 1;
        let into = t() % 6.0;
        let off = match into {
            x if x < 0.3 => 1.0 - x / 0.3,
            x if x < 3.3 => 0.0,
            x if x < 3.6 => (x - 3.3) / 0.3,
            _ => return None,
        };
        let text = format!("Kite joined ({n})");
        Some(Slid {
            number: n,
            panel: (n != last).then(|| jaxe_coop::screen::menu::toast_panel(&[text])),
            off,
        })
    }

    unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// This process's windows of co-op's overlay classes.
    fn owned_windows() -> u32 {
        unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> i32 {
            unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let mut class = [0u16; 64];
                let len =
                    GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
                if pid == GetCurrentProcessId()
                    && String::from_utf16_lossy(&class[..len]).starts_with("jaxe-coop-overlay-")
                {
                    *(l as *mut u32) += 1;
                }
            }
            1
        }
        let mut n = 0u32;
        unsafe { EnumWindows(Some(each), &mut n as *mut u32 as LPARAM) };
        n
    }

    pub fn main() {
        let arg = |n: usize, default: i32| {
            std::env::args()
                .nth(n)
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        let seconds = arg(1, 20).max(1) as u64;
        let (x, y) = (arg(2, 100), arg(3, 100));
        START.get_or_init(Instant::now);
        // The stand-in game: a window of this process, 1280 x 720, slate blue.
        let game = unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let class = wide("coop-overlay-example-game");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(std::ptr::null()),
                hbrBackground: CreateSolidBrush(0x0050_3c28),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let title = wide("stand-in game");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                x,
                y,
                1296,
                759,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                wc.hInstance,
                std::ptr::null(),
            );
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // Above every other window, still without focus, so that it can be seen.
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            hwnd
        };
        println!("stand-in game window {game:?} at {x}, {y}");
        assert!(!game.is_null(), "no stand-in window");
        feed::set_feed(Feed { status, tag, toast });
        window::set(Overlay::Window);
        assert!(window::active(), "the overlay thread did not start");
        if std::env::args().any(|a| a == "menu") {
            window::open_menu();
        }
        let until = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < until {
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let up = owned_windows();
        let (cpu_ms, drawn, moved, frames) = window::cost();
        println!(
            "{seconds} s: {cpu_ms} ms of CPU on the overlay thread ({:.2}% of one core), {frames} frames, {drawn} panels drawn, {moved} moves, {up} windows",
            cpu_ms as f64 / (seconds as f64 * 10.0)
        );
        let ended = window::stop(Duration::from_secs(2));
        let left = owned_windows();
        println!("stopped: thread ended {ended}, overlay windows left {left}");
        assert!(ended && left == 0, "the overlay was not torn down");
        unsafe { DestroyWindow(game) };
    }
}
