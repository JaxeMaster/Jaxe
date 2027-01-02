//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first suspends it (its suspend
//! routines run, and it has a second to save) and then ends the process.
//! Closing the title's window does the same here; a new launch then starts
//! `jaxe` again, which waits for this process to be gone.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR, w};

use crate::{HleModule, hle_export};

type Routine = extern "system" fn(quiesced: u8, context: *mut c_void);

/// Registration id, routine and context of each suspend routine.
static ROUTINES: Mutex<Vec<(usize, Routine, usize)>> = Mutex::new(Vec::new());

fn routines() -> MutexGuard<'static, Vec<(usize, Routine, usize)>> {
    ROUTINES.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the console lets suspend routines run before it ends the title.
const SUSPEND_DEADLINE: Duration = Duration::from_secs(1);

const ERROR_INVALID_PARAMETER: u32 = 87;

pub extern "system" fn RegisterAppStateChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    let Some(routine) = routine else {
        return ERROR_INVALID_PARAMETER;
    };
    if registration.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    routines().push((id, routine, context as usize));
    // SAFETY: checked non-null; the title passes room for its registration.
    unsafe { registration.write(id) };
    0
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    routines().retain(|&(id, ..)| id != registration);
}

/// The window procedure a title window had before ours.
const TITLE_PROC: PCWSTR = w!("jaxe.wndproc");

pub extern "system" fn CreateWindowExW(
    ex_style: u32,
    class: PCWSTR,
    name: PCWSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExW(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// See [`CreateWindowExW`].
pub extern "system" fn CreateWindowExA(
    ex_style: u32,
    class: PCSTR,
    name: PCSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExA(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// A console title sizes its window to its render target (
/// the title: 3840x2160 on a Series X), which can exceed the host's screen.
/// A top-level window larger than the work area is shrunk to fit, keeping
/// its proportions, and centred; what it shows is scaled to it (the swap
/// chain stretches).
fn fit(parent: HWND, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let mut area = RECT::default();
    // SAFETY: `area` receives the primary monitor's work area.
    let known =
        unsafe { wm::SystemParametersInfoW(wm::SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) };
    let fitted = fit_into(&area, width, height);
    if !parent.is_null() || known == 0 || fitted == (width, height) {
        return (x, y, width, height);
    }
    tracing::debug!(width, height, to = ?fitted, "title window: fitted to the screen");
    let (w, h) = fitted;
    let left = area.left + (area.right - area.left - w) / 2;
    let top = area.top + (area.bottom - area.top - h) / 2;
    (left, top, w, h)
}

/// `width` x `height` scaled down to fit `area`, or unchanged if it fits
/// (or is `CW_USEDEFAULT`).
fn fit_into(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 || aw <= 0 || ah <= 0 || (width <= aw && height <= ah) {
        return (width, height);
    }
    let scale = f64::min(
        f64::from(aw) / f64::from(width),
        f64::from(ah) / f64::from(height),
    );
    (
        (f64::from(width) * scale) as i32,
        (f64::from(height) * scale) as i32,
    )
}

/// True while the user is moving or resizing the window via its frame.
static MOUSE_DRAGGING: AtomicBool = AtomicBool::new(false);

pub(crate) fn mouse_dragging() -> bool {
    MOUSE_DRAGGING.load(Ordering::Relaxed)
}

fn client_xy(lparam: LPARAM) -> (i32, i32) {
    let bits = lparam as usize;
    let x = ((bits & 0xffff) as u16) as i16;
    let y = (((bits >> 16) & 0xffff) as u16) as i16;
    (i32::from(x), i32::from(y))
}

fn client_size(hwnd: HWND) -> Option<(i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is the title window inside `window_proc`.
    if unsafe { wm::GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    (w > 0 && h > 0).then_some((w, h))
}

fn wheel_client_xy(hwnd: HWND) -> Option<(i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    let mut pt = POINT::default();
    // SAFETY: queries live cursor screen position and converts it to `hwnd` client space.
    unsafe {
        if wm::GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 {
            return None;
        }
    }
    Some((pt.x, pt.y))
}

fn release_drag_capture(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: releases window capture only when this window currently holds it.
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
}

pub(super) fn foreground_receives_key_messages() -> bool {
    // SAFETY: query only the property installed by hook on our title window.
    unsafe {
        let hwnd = wm::GetForegroundWindow();
        !hwnd.is_null() && !wm::GetPropW(hwnd, TITLE_PROC).is_null()
    }
}

/// Puts our procedure in front of the title's.
fn hook(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: a window this thread just created. The title's procedure is
    // stored before ours can run.
    unsafe {
        let title = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, title as *mut c_void);
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, window_proc as *const () as isize);
        // The title's top-level window is where the picture is shown (even though the title leaves it hidden): our
        // procedure in front of it is the one that sees the mouse on the map and in menus (the wheel's zoom, drags,
        // hover, clicks), which a window of the layer's never passed on.
        if wm::GetParent(hwnd).is_null()
            && (wm::GetWindowLongPtrW(hwnd, wm::GWL_STYLE) as u32) & wm::WS_CHILD == 0
        {
            jaxe_gpu::note_title_window(hwnd);
        }
    }
    super::theme::apply(hwnd);
    super::gameinput::register_raw_mouse(hwnd);
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // A user close (close button, Alt+F4, window or taskbar menu); a
    // console title never sees one, nor a WM_CLOSE from it.
    if (message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_CLOSE as usize)
        || message == wm::WM_CLOSE
        || message == wm::WM_DESTROY
    {
        super::gameinput::on_window_unfocused(hwnd);
        // Gone from the screen at once; the process ends a moment later, once compiled pipelines are on disk.
        // SAFETY: our own window, on its thread.
        unsafe { wm::ShowWindow(hwnd, wm::SW_HIDE) };
        end_title("window closed", Box::new(|| {}));
        return 0;
    }
    // Alt or F10 puts a window into menu mode: the system runs a modal menu
    // loop on the thread that owns the window, which is the title's. The
    // title then stops (no frames, no input) until a key ends the loop, and
    // nothing shows it, since the window has no menu bar;
    // the title aborts itself about half a minute later. A console has no window
    // menu. The mouse still opens it from the title bar.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // Alt+Enter is the layer's (a console title has no such key): the
    // window the picture is shown in becomes a borderless one over its
    // monitor, or goes back.
    if message == wm::WM_SETTINGCHANGE {
        super::theme::apply_for_setting(hwnd, lparam);
    }
    if jaxe_gpu::alt_enter(hwnd, message, wparam, lparam) {
        return 0;
    }
    // Fast path for high-polling-rate raw mouse packets (1000-8000 Hz) during
    // captured gameplay: skip all non-raw-input checks and Win32 queries.
    if message == wm::WM_INPUT && super::gameinput::mouse_captured() {
        super::gameinput::on_raw_input(hwnd, lparam);
        return 0;
    }
    if message == wm::WM_MOUSEWHEEL {
        super::gameinput::mnk::wheel_scroll(hwnd, ((wparam >> 16) as u16 as i16).into());
    }
    let _ = super::gameinput::mnk::note_button(message, wparam);
    if matches!(message, wm::WM_KEYDOWN | wm::WM_KEYUP) {
        let down = message == wm::WM_KEYDOWN;
        super::gameinput::mnk::note_key(wparam as u8, down, down && lparam & (1 << 30) != 0);
    }
    if super::gameinput::mnk::capturing_rebind()
        && matches!(
            message,
            wm::WM_LBUTTONDOWN
                | wm::WM_RBUTTONDOWN
                | wm::WM_MBUTTONDOWN
                | wm::WM_XBUTTONDOWN
                | wm::WM_MOUSEWHEEL
        )
    {
        return 0;
    }
    let menu_open = crate::settings::menu_open();
    if menu_open {
        use crate::settings::camera_slider;
        match message {
            wm::WM_LBUTTONDOWN => camera_slider::start(client_xy(lparam), client_size(hwnd)),
            wm::WM_MOUSEMOVE if wparam & 1 != 0 => {
                camera_slider::move_to(client_xy(lparam).0, false)
            }
            wm::WM_LBUTTONUP => camera_slider::move_to(client_xy(lparam).0, true),
            wm::WM_KILLFOCUS | wm::WM_CANCELMODE => camera_slider::clear(),
            _ => {}
        }
    }
    if !super::gameinput::native_mouse_enabled()
        && super::gameinput::mouse::handle_window_message(hwnd, message, wparam, lparam)
    {
        return 0;
    }
    if matches!(message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN) && !menu_open {
        super::gameinput::camera_key_down(wparam as u8, lparam);
    }
    match message {
        wm::WM_SETCURSOR => {
            if (lparam & 0xffff) == wm::HTCLIENT as isize {
                // SAFETY: plain cursor calls on the window's thread.
                unsafe {
                    if !cursor_wanted() {
                        wm::SetCursor(std::ptr::null_mut());
                    } else if !menu_open && super::gameinput::is_map_dragging() {
                        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_SIZEALL));
                    } else {
                        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW));
                    }
                }
                return 1;
            }
        }
        wm::WM_INPUT => {
            if super::gameinput::mouse_captured() {
                super::gameinput::on_raw_input(hwnd, lparam);
                return 0;
            }
        }
        wm::WM_KILLFOCUS => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            super::gameinput::mnk::forget_buttons();
            release_drag_capture(hwnd);
            super::gameinput::on_window_unfocused(std::ptr::null_mut());
        }
        wm::WM_NCDESTROY => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            super::gameinput::mnk::forget_buttons();
            release_drag_capture(hwnd);
            super::gameinput::on_window_unfocused(hwnd);
        }
        wm::WM_ENTERSIZEMOVE | wm::WM_NCLBUTTONDOWN => {
            MOUSE_DRAGGING.store(true, Ordering::Relaxed);
        }
        wm::WM_EXITSIZEMOVE => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
        }
        wm::WM_MOUSEMOVE if !menu_open && !super::gameinput::mouse_captured() => {
            let (x, y) = client_xy(lparam);
            super::gameinput::on_ui_mouse_move(hwnd, x, y, client_size(hwnd));
        }
        wm::WM_LBUTTONDOWN => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            if !menu_open {
                let (x, y) = client_xy(lparam);
                let size = client_size(hwnd);
                if super::gameinput::on_client_lbutton_down(hwnd, x, y, size) {
                    return 0;
                }
                if crate::mousehook::is_map_active() && super::gameinput::menu_mouse_enabled() {
                    // SAFETY: holds drag mouse events if the cursor leaves client bounds.
                    unsafe { SetCapture(hwnd) };
                }
            }
        }
        wm::WM_LBUTTONUP => {
            super::gameinput::on_lbutton_up(hwnd);
            if !super::gameinput::is_ui_map_button_held() {
                release_drag_capture(hwnd);
            }
        }
        wm::WM_RBUTTONDOWN if !menu_open => {
            let (x, y) = client_xy(lparam);
            super::gameinput::on_ui_rbutton_down(hwnd, x, y, client_size(hwnd));
        }
        wm::WM_RBUTTONUP => {
            super::gameinput::on_rbutton_up();
        }
        wm::WM_MBUTTONDOWN if !menu_open => {
            let (x, y) = client_xy(lparam);
            super::gameinput::on_ui_mbutton_down(hwnd, x, y, client_size(hwnd));
            if crate::mousehook::is_map_active() && super::gameinput::menu_mouse_enabled() {
                // SAFETY: holds drag mouse events if the cursor leaves client bounds.
                unsafe { SetCapture(hwnd) };
            }
        }
        wm::WM_MBUTTONUP => {
            super::gameinput::on_mbutton_up(hwnd);
            if !super::gameinput::is_ui_map_button_held() {
                release_drag_capture(hwnd);
            }
        }
        wm::WM_XBUTTONDOWN if !menu_open => {
            let button = ((wparam >> 16) & 0xffff) as u16;
            super::gameinput::on_ui_xbutton_down(button);
        }
        wm::WM_XBUTTONUP => {
            let button = ((wparam >> 16) & 0xffff) as u16;
            super::gameinput::on_ui_xbutton_up(button);
        }
        wm::WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as u16) as i16;
            if !menu_open && super::gameinput::mouse_captured() {
                super::gameinput::on_mouse_wheel(delta);
                return 0;
            } else if !menu_open
                && crate::mousehook::is_menu_or_paused()
                && super::gameinput::menu_mouse_enabled()
            {
                if let Some((x, y)) = wheel_client_xy(hwnd) {
                    super::gameinput::refresh_ui_cursor(x, y, client_size(hwnd));
                }
                super::gameinput::on_ui_mouse_wheel(delta);
                return 0;
            }
        }
        wm::WM_KEYDOWN if (lparam & (1 << 30)) == 0 && !menu_open => match wparam as u32 {
            // A key the player bound does only that. `[` and `]` are letter keys on some layouts.
            0x77 | 0x7A | 0xDB | 0xDD if super::gameinput::key_is_bound(wparam as u8, lparam) => {}
            0x77 if super::gameinput::native_mouse_enabled() => {
                // VK_F8 toggles vehicle camera auto-center bypass.
                let next = crate::mousehook::toggle_vehicle_auto_center();
                jaxe_gpu::overlay::flash(crate::mousehook::auto_center_notice(next));
                return 0;
            }
            0x7A if super::gameinput::native_mouse_enabled() => {
                // VK_F11 toggles manual mouse capture override (F1/F10 stay as they are).
                super::gameinput::toggle_user_mouse_capture(hwnd);
                return 0;
            }
            0xDB if super::gameinput::native_mouse_enabled() => {
                // '[' decreases sensitivity.
                super::gameinput::adjust_mouse_sensitivity(1.0 / 1.15);
                return 0;
            }
            0xDD if super::gameinput::native_mouse_enabled() => {
                // ']' increases sensitivity.
                super::gameinput::adjust_mouse_sensitivity(1.15);
                return 0;
            }
            _ => {}
        },
        wm::WM_ACTIVATE => {
            let active = wparam & 0xffff != wm::WA_INACTIVE as usize;
            if !active {
                MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            }
        }
        wm::WM_ACTIVATEAPP if wparam == 0 => {
            release_drag_capture(hwnd);
            super::gameinput::on_window_unfocused(std::ptr::null_mut());
        }
        wm::WM_MOVE | wm::WM_SIZE => {
            super::gameinput::refresh_cursor_clip(hwnd);
        }
        _ => {}
    }
    // SAFETY: the procedure `hook` stored, called the way the system would.
    unsafe {
        let title = wm::GetPropW(hwnd, TITLE_PROC);
        if message == wm::WM_NCDESTROY {
            wm::RemovePropW(hwnd, TITLE_PROC);
        }
        let title = std::mem::transmute::<*mut c_void, wm::WNDPROC>(title);
        wm::CallWindowProcW(title, hwnd, message, wparam, lparam)
    }
}

/// Both window procedures leave the map to its native reticle once it follows the mouse.
pub fn cursor_wanted() -> bool {
    use super::gameinput;
    if gameinput::mouse_captured() {
        return false;
    }
    if crate::settings::menu_open() {
        return true;
    }
    if !gameinput::native_mouse_enabled() {
        return false;
    }
    if crate::mousehook::is_map_active() {
        return !(gameinput::map_reticle_active()
            && gameinput::map_mouse_cursor_active()
            && gameinput::menu_mouse_enabled());
    }
    crate::mousehook::menu_or_paused_cause_with_map(false).is_some()
}

/// A user close of the layer's own presenting window ends the title as a close of its window does.
pub fn closed_by_user() {
    end_title("window closed", Box::new(|| {}));
}

/// Suspends the title as the console does when it ends it, runs `then`
/// (once), then ends the process. Returns at once; later calls do nothing.
pub(crate) fn end_title(why: &'static str, then: Box<dyn FnOnce() + Send>) {
    crate::settings::activity::flush();
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let suspend = routines().clone();
    tracing::info!(routines = suspend.len(), "title: suspending ({why})");
    // Whoever comes first (the routines or the deadline) runs `then`; the
    // other waits for it, so the process never ends halfway through.
    let then = std::sync::Arc::new(Mutex::new(Some(then)));
    let finish = move |how: &str, suspended: bool| {
        let mut then = then.lock().unwrap_or_else(|e| e.into_inner());
        tracing::info!("title: ending ({how})");
        if let Some(then) = then.take() {
            then();
        }
        end(suspended);
    };
    let late = finish.clone();
    // Not on the calling thread: titles hand the suspend to their window
    // thread and wait for it inside the routine.
    std::thread::spawn(move || {
        jaxe_tracy::thread_name("jaxe: title suspend routines");
        super::placement::title_thread();
        for (_, routine, context) in suspend {
            routine(1, context as *mut c_void);
        }
        finish("suspended", true);
    });
    std::thread::spawn(move || {
        std::thread::sleep(SUSPEND_DEADLINE);
        late("did not finish suspending in time", false);
    });
}

/// Set in the environment of a relaunched `jaxe`: an inherited handle
/// of the process it replaces.
const RELAUNCHED_FROM: &str = "JAXE_RELAUNCHED_FROM";

/// Starts `jaxe` again with `args` (after the title has suspended); the
/// new process waits until this one has ended.
pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = std::process::Command::new(exe);
        command.args(&args);
        if duplicated {
            command.env(RELAUNCHED_FROM, (me as usize).to_string());
        }
        command.spawn()
    });
    match spawned {
        Ok(child) => tracing::info!(pid = child.id(), ?args, "relaunch: started"),
        Err(e) => tracing::warn!(%e, "relaunch: failed, the title just ends"),
    }
}

/// In a relaunched `jaxe`: waits (30 s at most) for the process it
/// replaces to be gone, so the two never share the title's files.
pub fn wait_for_previous() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let Some(handle) = std::env::var(RELAUNCHED_FROM)
        .ok()
        .and_then(|h| h.parse::<usize>().ok())
    else {
        return;
    };
    // SAFETY: removing our own variable before any other thread reads it.
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = handle as HANDLE;
    // SAFETY: the inherited process handle the previous process gave us.
    unsafe {
        WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
    }
}

fn end(suspended: bool) {
    jaxe_gpu::session::finish();
    super::gameinput::shutdown();
    super::xgamesave::written();
    // Compiled host pipelines kept for the next run.
    jaxe_gpu::pipeline::save_pipeline_cache();
    if suspended {
        jaxe_gpu::session::drain_on_exit();
    }
    // TerminateProcess skips LLVM's CRT exit callback. Only the instrumented
    // build links the profiling runtime. Flush after title suspension.
    #[cfg(jaxe_train)]
    {
        unsafe extern "C" {
            fn __llvm_profile_write_file() -> i32;
        }
        // SAFETY: build_pgo links compiler-rt and only one shutdown wins.
        if unsafe { __llvm_profile_write_file() } == 0 {
            tracing::info!("training profile flushed");
        } else {
            tracing::error!("training profile flush failed");
        }
    }
    // SAFETY: ends this process, as the console ends a suspended title.
    unsafe {
        jaxe_core::logging::flush();
        TerminateProcess(GetCurrentProcess(), 0)
    };
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "lifecycle",
        dlls: &[
            "api-ms-win-core-psm-appnotify-*",
            "ext-ms-win-rtcore-ntuser-window-*",
        ],
        exports: vec![
            hle_export!(RegisterAppStateChangeNotification),
            hle_export!(UnregisterAppStateChangeNotification),
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
        ],
    }
}

#[cfg(test)]
fn test_input_window(size: (i32, i32)) -> HWND {
    use std::ptr::{null, null_mut};
    // SAFETY: this test thread owns the message-only window. Forward unhandled
    // events to the original procedure without installing a shutdown hook.
    let hwnd = unsafe {
        let hwnd = wm::CreateWindowExW(
            0, w!("STATIC"), null(), wm::WS_POPUP, 0, 0, size.0, size.1, wm::HWND_MESSAGE,
            null_mut(), null_mut(), null(),
        );
        assert!(!hwnd.is_null());
        let proc = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, proc as *mut c_void);
        hwnd
    };
    assert_eq!(client_size(hwnd), Some(size));
    hwnd
}

/// Deliver a drag on an invisible window through the production input handler.
#[cfg(test)]
pub(crate) fn test_menu_drag(size: (i32, i32), start: i32, end: i32, y: i32, preview: impl FnOnce()) {
    let hwnd = test_input_window(size);
    let xy = |x: i32| ((y << 16) | (x & 0xffff)) as isize;
    window_proc(hwnd, wm::WM_LBUTTONDOWN, 1, xy(start));
    window_proc(hwnd, wm::WM_MOUSEMOVE, 1, xy(end));
    preview();
    window_proc(hwnd, wm::WM_LBUTTONUP, 0, xy(end));
    // SAFETY: created above, owned by this thread.
    unsafe { wm::DestroyWindow(hwnd) };
}

#[test]
fn a_hotkey_the_player_bound_does_only_what_it_is_bound_to() {
    use super::gameinput;
    use gameinput::mnk;
    use std::ptr::{null, null_mut};
    const NAME: &str = "modules::lifecycle::a_hotkey_the_player_bound_does_only_what_it_is_bound_to";
    const ENV: [(&str, &str); 2] = [("JAXE_MNK", "1"), ("JAXE_NATIVE_MOUSE", "1")];
    if mnk::alone(NAME, None, &ENV).is_none() {
        return;
    }
    // SAFETY: system class, invisible message-only window on this thread, the default procedure
    // as the title's.
    let hwnd = unsafe {
        let name = w!("STATIC");
        let parent = wm::HWND_MESSAGE;
        let hwnd =
            wm::CreateWindowExW(0, name, null(), 0, 0, 0, 0, 0, parent, null_mut(), null_mut(), null());
        assert!(!hwnd.is_null());
        wm::SetPropW(hwnd, TITLE_PROC, wm::DefWindowProcW as *const () as *mut c_void);
        hwnd
    };
    // F8, F11, [ and ]: scan code and virtual key.
    let hotkeys = [(0x42, 0x77), (0x57, 0x7A), (0x1A, 0xDB), (0x1B, 0xDD)];
    let state = || {
        (
            mnk::current().mouse_sensitivity,
            crate::mousehook::vehicle_auto_center_mode_for_tests(),
            gameinput::user_wants_capture_for_tests(),
        )
    };
    for bound in [false, true] {
        for (scan, vk) in hotkeys {
            let keys = if bound { vec![vk] } else { vec![b'F'] };
            mnk::update(|b| {
                b.set_keys_for("Y", keys.clone());
            })
            .unwrap();
            let before = state();
            window_proc(hwnd, wm::WM_KEYDOWN, vk.into(), 1 | (scan << 16));
            assert_eq!(state() == before, bound, "{vk:#x} bound={bound}");
        }
    }
    // Another key bound leaves the hotkeys alone, and so does a letter at a bound place.
    mnk::update(|b| {
        b.set_keys_for("Y", vec![0xDD]);
    })
    .unwrap();
    let before = state();
    window_proc(hwnd, wm::WM_KEYDOWN, 0xDB, 1 | (0x1A << 16));
    assert_ne!(state(), before);
    // SAFETY: created above, owned by this thread.
    unsafe {
        wm::RemovePropW(hwnd, TITLE_PROC);
        wm::DestroyWindow(hwnd)
    };
}

#[cfg(test)]
fn deliver_cursor(hwnd: HWND) -> wm::HCURSOR {
    let mut msg = wm::MSG::default();
    // SAFETY: the live message-only window belongs to this thread.
    unsafe {
        let id = wm::WM_SETCURSOR;
        assert_ne!(wm::PeekMessageW(&mut msg, hwnd, id, id, wm::PM_REMOVE), 0);
        assert_eq!(window_proc(hwnd, msg.message, msg.wParam, msg.lParam), 1);
        wm::GetCursor()
    }
}

#[test]
fn map_reticle_replaces_the_pointer_until_returning_to_the_menu() {
    use super::gameinput;
    const NAME: &str = concat!(
        "modules::lifecycle::",
        "map_reticle_replaces_the_pointer_until_returning_to_the_menu"
    );
    let env = [("JAXE_MNK", "1"), ("JAXE_NATIVE_MOUSE", "1")];
    if gameinput::mnk::alone(NAME, None, &env).is_none() {
        return;
    }
    let hwnd = test_input_window((800, 600));
    // SAFETY: shared system cursor, and this thread owns the window and its queue.
    let arrow = unsafe { wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW) };
    assert!(!arrow.is_null());
    let cursor = || {
        window_proc(hwnd, wm::WM_SETCURSOR, hwnd as usize, wm::HTCLIENT as isize);
        unsafe { wm::GetCursor() }
    };
    gameinput::apply_effective_capture(hwnd, true, false);
    assert!(deliver_cursor(hwnd).is_null());
    crate::mousehook::with_test_map(|update| {
        update(true, true);
        assert!(crate::mousehook::is_map_active());
        gameinput::apply_effective_capture(hwnd, false, false);
        assert_eq!(deliver_cursor(hwnd), arrow, "no mouse input yet");
        window_proc(hwnd, wm::WM_MOUSEMOVE, 0, (300 << 16) | 600);
        assert_eq!(gameinput::take_map_cursor_if_moved(), Some([0.75, 0.5]));
        update(false, true);
        assert_eq!(cursor(), arrow, "unsupported map helpers");
        update(true, false);
        assert_eq!(cursor(), arrow, "reticle still inactive");
        update(true, true);
        assert!(cursor().is_null(), "two pointers on the map");
        assert!(!cursor_wanted(), "fallback window must agree");
        assert!(deliver_cursor(hwnd).is_null(), "stationary pointer");
        window_proc(hwnd, wm::WM_MOUSEMOVE, 0, (150 << 16) | 400);
        assert_eq!(gameinput::take_map_cursor_if_moved(), Some([0.5, 0.25]));
        window_proc(hwnd, wm::WM_MOUSEWHEEL, 120 << 16, 0);
        assert_eq!(gameinput::take_map_zoom_wheel_delta().abs(), 120);
        window_proc(hwnd, wm::WM_LBUTTONDOWN, 1, (150 << 16) | 400);
        window_proc(hwnd, wm::WM_LBUTTONUP, 0, (150 << 16) | 400);
        assert!(gameinput::test_map_confirm(), "click reaches the pad");
        window_proc(hwnd, wm::WM_LBUTTONDOWN, 1, (150 << 16) | 400);
        window_proc(hwnd, wm::WM_MOUSEMOVE, 1, (160 << 16) | 425);
        assert!(gameinput::is_map_dragging());
        let drag = gameinput::take_map_drag_step().unwrap();
        assert_eq!((drag.dx_px, drag.dy_px), (25, 10));
        assert!(deliver_cursor(hwnd).is_null());
        window_proc(hwnd, wm::WM_LBUTTONUP, 0, (160 << 16) | 425);
        assert!(deliver_cursor(hwnd).is_null());
        crate::settings::set_menu_open(true);
        assert_eq!(cursor(), arrow, "F10 over the map");
        crate::settings::set_menu_open(false);
        assert!(cursor().is_null());
        update(true, false);
        assert_eq!(deliver_cursor(hwnd), arrow, "reticle lost");
        update(true, true);
        assert!(deliver_cursor(hwnd).is_null());
        window_proc(hwnd, wm::WM_KILLFOCUS, 0, 0);
        assert_eq!(deliver_cursor(hwnd), arrow, "focus lost");
        update(true, true);
        assert_eq!(cursor(), arrow, "wait for fresh mouse input");
        window_proc(hwnd, wm::WM_MOUSEMOVE, 0, (300 << 16) | 600);
        update(true, true);
        assert!(deliver_cursor(hwnd).is_null());
        gameinput::mnk::update(|b| b.menu_mouse = false).unwrap();
        assert_eq!(cursor(), arrow, "menu mouse switched off");
        gameinput::mnk::update(|b| b.menu_mouse = true).unwrap();
        assert!(cursor().is_null());
        update(true, true);
        // SAFETY: the window belongs to this thread. An unchanged map must not
        // queue another cursor change that could mask a missing one on unbind.
        let mut msg = wm::MSG::default();
        let id = wm::WM_SETCURSOR;
        assert_eq!(unsafe { wm::PeekMessageW(&mut msg, hwnd, id, id, 0) }, 0);
    });
    assert_eq!(
        deliver_cursor(hwnd),
        arrow,
        "return to pause without moving"
    );
    assert!(cursor_wanted());
    window_proc(hwnd, wm::WM_MOUSEMOVE, 0, (300 << 16) | 200);
    assert_eq!(
        gameinput::take_menu_hover_cursor_if_moved(),
        Some([0.25, 0.5])
    );
    // SAFETY: created above, owned by this thread.
    unsafe { wm::DestroyWindow(hwnd) };
}

#[test]
fn menu_release_on_input_thread_restores_window_cursor() {
    use super::gameinput;
    use std::ptr::{null, null_mut};

    // Keep global capture, the settings menu and the bindings file out of other tests.
    if std::env::var_os("JAXE_TEST_CURSOR_CHILD").is_none() {
        let file = std::env::temp_dir().join(format!("jaxe-cursor-{}.ini", std::process::id()));
        std::fs::File::create_new(&file).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "modules::lifecycle::menu_release_on_input_thread_restores_window_cursor",
            ])
            .env("JAXE_TEST_CURSOR_CHILD", "1")
            .env("JAXE_MNK_BINDINGS", &file)
            .env("JAXE_MNK", "1")
            .env("JAXE_NATIVE_MOUSE", "1")
            .output()
            .unwrap();
        std::fs::remove_file(file).unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        let errors = String::from_utf8_lossy(&result.stderr);
        assert!(
            result.status.success() && output.contains("1 passed"),
            "{output}{errors}"
        );
        return;
    }

    fn count() -> i32 {
        // SAFETY: balanced probe of this thread's display count.
        unsafe {
            wm::ShowCursor(1);
            wm::ShowCursor(0)
        }
    }
    // SAFETY: system class, invisible message-only window on this thread.
    let hwnd = unsafe {
        wm::CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            wm::HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!hwnd.is_null());
    // SAFETY: shared system cursor.
    let arrow = unsafe { wm::LoadCursorW(null_mut(), wm::IDC_ARROW) };
    assert!(!arrow.is_null());
    // Route F8 through the actual window handler, including the repeat and menu guards.
    // SAFETY: forward unhandled keys to this message-only window's original procedure.
    unsafe {
        let proc = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, proc as *mut c_void);
    }
    let mode = || std::env::var("JAXE_VEHICLE_AUTO_CENTER").unwrap();
    crate::settings::set_menu_open(false);
    window_proc(hwnd, wm::WM_KEYDOWN, 0x77, 0);
    let first = mode();
    window_proc(hwnd, wm::WM_KEYDOWN, 0x77, 1 << 30);
    assert_eq!(mode(), first);
    crate::settings::set_menu_open(true);
    window_proc(hwnd, wm::WM_KEYDOWN, 0x77, 0);
    assert_eq!(mode(), first);
    crate::settings::set_menu_open(false);
    window_proc(hwnd, wm::WM_KEYDOWN, 0x77, 0);
    assert_ne!(mode(), first);
    let initial = count();
    for polled in [false, true, true] {
        crate::settings::set_menu_open(false);
        assert!(gameinput::on_client_lbutton_down(hwnd, 0, 0, None));
        assert!(deliver_cursor(hwnd).is_null());
        crate::settings::set_menu_open(true);
        let release = || gameinput::apply_effective_capture(null_mut(), false, false);
        if polled {
            std::thread::spawn(release).join().unwrap();
        } else {
            release();
        }
        assert_eq!(deliver_cursor(hwnd), arrow);
        assert_eq!(
            count(),
            initial,
            "window cursor display count, polled={polled}"
        );
    }
    // SAFETY: created above, owned by this thread.
    unsafe { wm::DestroyWindow(hwnd) };
}
