//! Query the actual presentation window without activating or resizing it.
use super::{SHOWN_IN, shown_dpi};
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, IsIconic, IsWindowVisible,
};

pub(crate) fn window_foreground() -> Option<bool> {
    let hwnd = HWND(SHOWN_IN.load(Ordering::Acquire) as *mut _);
    // SAFETY: read-only queries. A dialog in this process is not the game window.
    unsafe {
        let front = GetForegroundWindow();
        if hwnd.0.is_null() || front.0.is_null() {
            return None;
        }
        Some(front == hwnd && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool())
    }
}

fn covers(origin: POINT, client: RECT, monitor: RECT) -> bool {
    origin.x == monitor.left
        && origin.y == monitor.top
        && client.right - client.left == monitor.right - monitor.left
        && client.bottom - client.top == monitor.bottom - monitor.top
}

/// Sample on the hardware worker. A full client area alone cannot prove Independent Flip.
pub(crate) fn window_sample() -> Option<String> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    }
    let hwnd = HWND(SHOWN_IN.load(Ordering::Acquire) as *mut _);
    if hwnd.0.is_null() {
        return None;
    }
    let mut origin = POINT::default();
    let mut client = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: compare both rectangles in physical pixels and restore the worker's context.
    unsafe {
        let previous = SetThreadDpiAwarenessContext(-4);
        if previous == 0 {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let ok = GetMonitorInfoW(monitor, &mut info).as_bool()
            && GetClientRect(hwnd, &mut client).is_ok()
            && ClientToScreen(hwnd, &mut origin).as_bool();
        SetThreadDpiAwarenessContext(previous);
        if !ok {
            return None;
        }
    }
    let m = info.rcMonitor;
    Some(format!(
        "client={}x{} at {},{} monitor={}x{} at {},{} dpi={:?} covers_monitor={} window_foreground={:?}",
        client.right,
        client.bottom,
        origin.x,
        origin.y,
        m.right - m.left,
        m.bottom - m.top,
        m.left,
        m.top,
        shown_dpi().map(|d| d.0),
        covers(origin, client, m),
        window_foreground()
    ))
}

#[test]
fn secondary_monitor_needs_matching_origin_and_physical_extent() {
    let monitor = RECT {
        left: -2560,
        top: -200,
        right: 0,
        bottom: 1240,
    };
    let origin = POINT { x: -2560, y: -200 };
    let client = RECT {
        right: 2560,
        bottom: 1440,
        ..Default::default()
    };
    assert!(covers(origin, client, monitor));
    assert!(!covers(POINT::default(), client, monitor));
    assert!(!covers(
        origin,
        RECT {
            bottom: 1439,
            ..client
        },
        monitor
    ));
    assert!(!covers(
        origin,
        RECT {
            right: 1707,
            bottom: 960,
            ..client
        },
        monitor
    ));
}
