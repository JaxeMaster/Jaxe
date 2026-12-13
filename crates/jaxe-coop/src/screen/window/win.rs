//! Co-op's own overlay windows on Windows: one thread makes a layered, click-through,
//! never active window for each place, owned by the game's window, and keeps it in step
//! with the panels ([`super::super::feed::tick_into`]): a panel is drawn when it changes,
//! the tag's window is only moved when the tag moves.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jaxe_abi::panel::Panel;
use windows_sys::Win32::Foundation::{
    FILETIME, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC,
    HGDIOBJ, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, GetThreadTimes,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GW_HWNDPREV,
    GW_OWNER, GetClientRect, GetForegroundWindow, GetWindow, GetWindowThreadProcessId,
    HTTRANSPARENT, HWND_TOP, IsIconic, IsWindow, IsWindowVisible, MA_NOACTIVATE, MSG,
    MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW,
    QS_ALLINPUT, RegisterClassExW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
    ULW_ALPHA, UnregisterClassW, UpdateLayeredWindow, WM_CHAR, WM_KEYDOWN, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WM_NULL, WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::menu::{self, Key, Menu};
use super::raster::{CORNER_INSET, Look, corner_scale, raster, raster_bare, slid, tag_origin};
use crate::host::Place;
use crate::screen::feed::{self, Sink};

/// The thread running, its id and its signal to end.
struct Running {
    handle: JoinHandle<()>,
    id: u32,
    quit: Arc<AtomicBool>,
}

static THREAD: Mutex<Option<Running>> = Mutex::new(None);

/// The thread's CPU time (100 ns), panels drawn, windows moved, frames run.
static CPU: AtomicU64 = AtomicU64::new(0);
static DRAWN: AtomicU64 = AtomicU64::new(0);
static MOVED: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Times the windows were put back just above the game's (it rose over them).
static RESTACKED: AtomicU64 = AtomicU64::new(0);

/// How often a frame runs: while something moves (the tag, the notices), and while
/// nothing does; and while there is no game window to follow or it is minimised.
const MOVING: Duration = Duration::from_millis(16);
const STILL: Duration = Duration::from_millis(100);
const AWAY: Duration = Duration::from_millis(250);

pub(super) fn cost() -> (u64, u64, u64, u64) {
    (
        CPU.load(Ordering::Relaxed) / 10_000,
        DRAWN.load(Ordering::Relaxed),
        MOVED.load(Ordering::Relaxed),
        FRAMES.load(Ordering::Relaxed),
    )
}

/// Starts the thread unless it runs; whether it runs.
pub(super) fn start() -> bool {
    let mut running = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = running.as_ref() {
        if !r.quit.load(Ordering::Acquire) && !r.handle.is_finished() {
            return true;
        }
    }
    // One told to end and not yet ended: let it, briefly, before the next makes windows.
    if let Some(r) = running.take() {
        end(r, Duration::from_secs(1));
    }
    let quit = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let q = quit.clone();
    let handle = match std::thread::Builder::new()
        .name("coop-overlay".into())
        .spawn(move || run(q, tx))
    {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("coop: no overlay thread: {e}");
            return false;
        }
    };
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Some(id)) => {
            *running = Some(Running { handle, id, quit });
            true
        }
        _ => {
            tracing::warn!("coop: co-op's overlay windows could not start");
            quit.store(true, Ordering::Release);
            false
        }
    }
}

/// Tells the thread to end, without waiting.
pub(super) fn quit() {
    if let Some(r) = THREAD.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        r.quit.store(true, Ordering::Release);
        // SAFETY: a message to a thread's queue; none is fine if it has ended.
        unsafe { PostThreadMessageW(r.id, WM_NULL, 0, 0) };
    }
}

/// Ends the thread, waiting at most `wait`; whether it ended.
pub(super) fn stop(wait: Duration) -> bool {
    let running = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    running.is_none_or(|r| end(r, wait))
}

fn end(r: Running, wait: Duration) -> bool {
    r.quit.store(true, Ordering::Release);
    // SAFETY: as in `quit`.
    unsafe { PostThreadMessageW(r.id, WM_NULL, 0, 0) };
    let until = Instant::now() + wait;
    while !r.handle.is_finished() {
        // The windows' thread may be sending this thread a message as it ends (its windows
        // are owned by the game's, which ties the two threads' input: the menu's going
        // moves the keyboard to the game's window). Messages sent are answered here;
        // nothing posted is taken.
        // SAFETY: a peek that removes nothing.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        }
        if Instant::now() >= until {
            tracing::warn!("coop: co-op's overlay thread did not end in {wait:?}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = r.handle.join();
    true
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The thread: a window class of this load's own (a reloaded copy registers its own),
/// frames until told to end, then every window destroyed and the class let go.
fn run(quit: Arc<AtomicBool>, ready: mpsc::Sender<Option<u32>>) {
    static LOADS: AtomicU32 = AtomicU32::new(0);
    // SAFETY: plain Win32 calls on this thread; the class's procedure is in this DLL,
    // which stays loaded until the thread has let the class go (`stop` before unload).
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut module: HMODULE = std::ptr::null_mut();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            procedure as *const u16,
            &mut module,
        );
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_micros());
        let class = wide(&format!(
            "jaxe-coop-overlay-{}-{stamp:x}-{}",
            GetCurrentProcessId(),
            LOADS.fetch_add(1, Ordering::Relaxed)
        ));
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: module,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassExW(&wc) == 0 {
            let _ = ready.send(None);
            return;
        }
        let _ = ready.send(Some(GetCurrentThreadId()));
        let mut scene = Scene::new(class.as_ptr(), module);
        let began = Instant::now();
        let mut told = began;
        while !quit.load(Ordering::Acquire) {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            if quit.load(Ordering::Acquire) {
                break;
            }
            let wait = scene.frame();
            FRAMES.fetch_add(1, Ordering::Relaxed);
            CPU.store(thread_time(), Ordering::Relaxed);
            if told.elapsed() >= Duration::from_secs(60) {
                told = Instant::now();
                say_cost(began.elapsed());
            }
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, wait.as_millis() as u32, QS_ALLINPUT);
        }
        scene.destroy();
        UnregisterClassW(class.as_ptr(), module);
        CPU.store(thread_time(), Ordering::Relaxed);
        say_cost(began.elapsed());
    }
}

fn say_cost(over: Duration) {
    let (cpu_ms, drawn, moved, frames) = cost();
    let restacked = RESTACKED.load(Ordering::Relaxed);
    tracing::info!(
        "coop: overlay windows: {cpu_ms} ms of CPU in {} s ({frames} frames, {drawn} panels drawn, {moved} moves, {restacked} restacks)",
        over.as_secs()
    );
}

/// This thread's CPU time so far, in 100 ns.
fn thread_time() -> u64 {
    let ft = |f: FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    // SAFETY: four out-parameters of this thread's times.
    unsafe {
        let (mut a, mut b, mut kernel, mut user) =
            std::mem::zeroed::<(FILETIME, FILETIME, FILETIME, FILETIME)>();
        GetThreadTimes(GetCurrentThread(), &mut a, &mut b, &mut kernel, &mut user);
        ft(kernel) + ft(user)
    }
}

thread_local! {
    /// Keys the menu's window was given since the last frame, and whether its key came
    /// (to close it).
    static KEYS: std::cell::RefCell<(Vec<Key>, bool)> = const { std::cell::RefCell::new((Vec::new(), false)) };
}

/// The windows' procedure: never hit by the mouse, never activated; the menu's keys.
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let key = match w as u32 {
                0x26 => Some(Key::Up),
                0x28 => Some(Key::Down),
                0x25 => Some(Key::Left),
                0x27 | 0x09 => Some(Key::Right),
                0x0D => Some(Key::Enter),
                0x1B => Some(Key::Back),
                0x08 => Some(Key::Backspace),
                _ => None,
            };
            KEYS.with(|k| {
                let mut k = k.borrow_mut();
                match key {
                    Some(key) => k.0.push(key),
                    None if w as i32 == super::MENU_KEY => k.1 = true,
                    None => {}
                }
            });
            0
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(w as u32).filter(|c| c.is_ascii_graphic() || *c == ' ')
            {
                KEYS.with(|k| k.borrow_mut().0.push(Key::Char(c)));
            }
            0
        }
        // Keys only: the mouse goes through every window to the game's.
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // SAFETY: the default for every other message.
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

/// A panel drawn: a memory DC holding a top-down 32-bit DIB of it.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    width: u32,
    height: u32,
}

impl Picture {
    /// `panel` as `look` has it; `bare`: its text alone, see-through around it (the tag).
    fn draw(panel: &Panel, look: Look, bare: bool) -> Option<Picture> {
        let (width, height, pixels) = if bare {
            raster_bare(panel, Look::bare(look.scale()))
        } else {
            let picture = raster(panel, look);
            (
                picture.width,
                picture.height,
                picture
                    .pixels
                    .into_iter()
                    .map(|[r, g, b]| [b, g, r, 255])
                    .collect(),
            )
        };
        // SAFETY: a memory DC and a DIB section of `width` x `height` 32-bit pixels,
        // written through the bits pointer it gives, before anything reads it.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                },
                ..std::mem::zeroed()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let out =
                std::slice::from_raw_parts_mut(bits as *mut [u8; 4], (width * height) as usize);
            out.copy_from_slice(&pixels);
            let old = SelectObject(dc, bitmap as HGDIOBJ);
            Some(Picture {
                dc,
                bitmap,
                old,
                width,
                height,
            })
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: this picture's own DC and bitmap, the bitmap put back out first.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap as HGDIOBJ);
            DeleteDC(self.dc);
        }
    }
}

/// A place's window: its panel, drawn, and where it stands (screen x, y, width, height;
/// `None` hidden).
struct Window {
    hwnd: HWND,
    panel: Option<Panel>,
    changed: bool,
    picture: Option<Picture>,
    at: Option<(i32, i32, u32, u32)>,
}

impl Window {
    const NONE: Window = Window {
        hwnd: std::ptr::null_mut(),
        panel: None,
        changed: false,
        picture: None,
        at: None,
    };
}

/// The places drawn, the status before the notices under it.
const PLACES: [Place; 3] = [Place::Status, Place::Tag, Place::Toast];

fn index(place: Place) -> usize {
    match place {
        Place::Status => 0,
        Place::Tag => 1,
        Place::Toast => 2,
    }
}

struct Scene {
    class: *const u16,
    module: HMODULE,
    game: HWND,
    looked: Option<Instant>,
    windows: [Window; 3],
    tag_at: (f32, f32),
    off: f32,
    scale: f32,
    /// Co-op's menu while open: its window, its state, its picture and panel shown.
    menu: Option<Open>,
    /// Whether the menu's key was down at the last frame (a press opens it once).
    key_was_down: bool,
}

struct Open {
    hwnd: HWND,
    menu: Menu,
    picture: Option<Picture>,
    shown: Option<Panel>,
    /// Whether it has had the keyboard: losing it then (a click on the game, Alt+Tab)
    /// closes it.
    had_keyboard: bool,
}

impl Sink for Scene {
    fn show(&mut self, place: Place, panel: Panel) {
        let w = &mut self.windows[index(place)];
        w.panel = Some(panel);
        w.changed = true;
    }
    fn hide(&mut self, place: Place) {
        let w = &mut self.windows[index(place)];
        w.panel = None;
        w.changed = true;
    }
    fn move_tag(&mut self, x: f32, y: f32) {
        self.tag_at = (x, y);
    }
    fn slide(&mut self, off: f32) {
        self.off = if off.is_finite() {
            off.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }
}

struct Best {
    pid: u32,
    hwnd: HWND,
    area: i64,
}

/// This process's largest visible top-level window with no owner: the game's.
unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> i32 {
    // SAFETY: `l` is the `Best` `find_game` passes, alive for the enumeration.
    unsafe {
        let best = &mut *(l as *mut Best);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != best.pid || IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let area = i64::from(rc.right - rc.left) * i64::from(rc.bottom - rc.top);
        if best.hwnd.is_null() || area > best.area {
            best.hwnd = hwnd;
            best.area = area;
        }
        1
    }
}

/// Puts `hwnd` just above `game` (inserted under the window above it).
///
/// # Safety
/// Both are windows (or gone, when nothing happens).
unsafe fn just_above(hwnd: HWND, game: HWND) {
    // SAFETY: the caller's promise.
    unsafe {
        let above = GetWindow(game, GW_HWNDPREV);
        let after = if above.is_null() || above == hwnd {
            HWND_TOP
        } else {
            above
        };
        if above != hwnd {
            SetWindowPos(
                hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

fn find_game() -> HWND {
    // SAFETY: the callback reads `best` only during the call.
    unsafe {
        let mut best = Best {
            pid: GetCurrentProcessId(),
            hwnd: std::ptr::null_mut(),
            area: -1,
        };
        EnumWindows(Some(each), &mut best as *mut Best as LPARAM);
        best.hwnd
    }
}

impl Scene {
    fn new(class: *const u16, module: HMODULE) -> Scene {
        Scene {
            class,
            module,
            game: std::ptr::null_mut(),
            looked: None,
            windows: [Window::NONE, Window::NONE, Window::NONE],
            tag_at: (0.5, 0.5),
            off: 0.0,
            scale: 0.0,
            menu: None,
            key_was_down: false,
        }
    }

    /// One frame: the game's window followed, the feed asked, the windows put in step.
    /// How long until the next.
    unsafe fn frame(&mut self) -> Duration {
        // SAFETY: Win32 calls on this thread with its own windows and the game's.
        unsafe {
            if !self.game.is_null() && IsWindow(self.game) == 0 {
                self.drop_windows();
                self.game = std::ptr::null_mut();
            }
            if self.game.is_null() {
                if self
                    .looked
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
                {
                    return AWAY;
                }
                self.looked = Some(Instant::now());
                self.game = find_game();
                if self.game.is_null() {
                    return AWAY;
                }
            }
            // Minimised: the owned windows are hidden with it; nothing to do.
            if IsIconic(self.game) != 0 {
                return AWAY;
            }
            feed::tick_into(self);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(self.game, &mut rc);
            let mut origin = POINT { x: 0, y: 0 };
            ClientToScreen(self.game, &mut origin);
            let (cw, ch) = (rc.right.max(0) as u32, rc.bottom.max(0) as u32);
            let scale = corner_scale(GetDpiForWindow(self.game));
            if scale != self.scale {
                self.scale = scale;
                for w in &mut self.windows {
                    w.changed = true;
                }
            }
            let look = Look::corner(scale);
            let inset = look.px(CORNER_INSET);
            let mut status_below = 0;
            for place in PLACES {
                let w = &mut self.windows[index(place)];
                let drawn = std::mem::take(&mut w.changed);
                if drawn {
                    w.picture = w
                        .panel
                        .as_ref()
                        .and_then(|p| Picture::draw(p, look, place == Place::Tag));
                }
                let target = w.picture.as_ref().and_then(|p| {
                    let (pw, ph) = (p.width, p.height);
                    if pw + 2 * inset > cw || ph + 2 * inset > ch {
                        return None;
                    }
                    Some(match place {
                        Place::Status => (cw - pw - inset, inset, pw),
                        Place::Tag => {
                            let (x, y) = tag_origin(self.tag_at.0, self.tag_at.1, pw, ph, cw, ch);
                            (x, y, pw)
                        }
                        Place::Toast => {
                            if ph + inset + status_below > ch {
                                return None;
                            }
                            let (x, visible) = slid(cw - pw - inset, pw, cw, self.off)?;
                            (x, inset + status_below, visible)
                        }
                    })
                });
                if place == Place::Status {
                    status_below = match (&w.picture, target) {
                        (Some(p), Some(_)) => p.height + inset,
                        _ => 0,
                    };
                }
                let target = target.map(|(x, y, width)| {
                    let height = w.picture.as_ref().map_or(0, |p| p.height);
                    (origin.x + x as i32, origin.y + y as i32, width, height)
                });
                self.put(index(place), target, drawn);
            }
            self.keep_above();
            self.menu_step(origin, (cw, ch), look.scale());
            if self.menu.is_some() {
                return MOVING;
            }
            let moving = self.windows[index(Place::Tag)].at.is_some()
                || self.windows[index(Place::Toast)].at.is_some();
            if moving { MOVING } else { STILL }
        }
    }

    /// Puts window `i` at `target` (hidden when `None`), its picture copied again when it
    /// was `drawn` this frame or its size changed, else only moved.
    unsafe fn put(&mut self, i: usize, target: Option<(i32, i32, u32, u32)>, drawn: bool) {
        let (class, module, game) = (self.class, self.module, self.game);
        let w = &mut self.windows[i];
        // SAFETY: this thread's windows; the picture's DC is alive while `w` holds it.
        unsafe {
            let Some((x, y, width, height)) = target else {
                if w.at.take().is_some() {
                    ShowWindow(w.hwnd, SW_HIDE);
                }
                return;
            };
            let Some(picture) = w.picture.as_ref() else {
                return;
            };
            if w.hwnd.is_null() {
                w.hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    class,
                    std::ptr::null(),
                    WS_POPUP,
                    x,
                    y,
                    width as i32,
                    height as i32,
                    game,
                    std::ptr::null_mut(),
                    module,
                    std::ptr::null(),
                );
                if w.hwnd.is_null() {
                    return;
                }
            }
            let resized =
                w.at.is_none_or(|(_, _, ow, oh)| (ow, oh) != (width, height));
            if drawn || resized {
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let at = POINT { x, y };
                let size = SIZE {
                    cx: width.min(picture.width) as i32,
                    cy: height as i32,
                };
                let from = POINT { x: 0, y: 0 };
                UpdateLayeredWindow(
                    w.hwnd,
                    std::ptr::null_mut(),
                    &at,
                    &size,
                    picture.dc,
                    &from,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                if drawn { &DRAWN } else { &MOVED }.fetch_add(1, Ordering::Relaxed);
            } else if w.at.is_some_and(|(ox, oy, ..)| (ox, oy) != (x, y)) {
                SetWindowPos(
                    w.hwnd,
                    std::ptr::null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                MOVED.fetch_add(1, Ordering::Relaxed);
            }
            if w.at.is_none() {
                ShowWindow(w.hwnd, SW_SHOWNOACTIVATE);
            }
            w.at = Some((x, y, width, height));
        }
    }

    /// Puts the windows shown back just above the game's when it rose over them: owned
    /// windows follow their owner, but not when it is raised with `SWP_NOOWNERZORDER`.
    unsafe fn keep_above(&mut self) {
        // SAFETY: this thread's windows and the game's.
        unsafe {
            let menu = self.menu.as_ref().map_or(std::ptr::null_mut(), |m| m.hwnd);
            let shown = |h: HWND| {
                (!h.is_null() && h == menu)
                    || self.windows.iter().any(|w| w.at.is_some() && w.hwnd == h)
            };
            if !self.windows.iter().any(|w| w.at.is_some())
                || shown(GetWindow(self.game, GW_HWNDPREV))
            {
                return;
            }
            // Each is put just above the game's, under the one put before: the menu first,
            // so that it stays over the panels.
            let menu = (!menu.is_null()).then_some(menu);
            for hwnd in menu.into_iter().chain(
                self.windows
                    .iter()
                    .filter(|w| w.at.is_some())
                    .map(|w| w.hwnd),
            ) {
                just_above(hwnd, self.game);
            }
            RESTACKED.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Co-op's menu: opened by its key while the game has the keyboard, then fed the keys
    /// its window was given, drawn when it changes, closed by Esc, its key, or the game
    /// taking the keyboard back.
    unsafe fn menu_step(&mut self, origin: POINT, (cw, ch): (u32, u32), scale: f32) {
        // SAFETY: this thread's windows and the game's.
        unsafe {
            let front = GetForegroundWindow();
            let (keys, close) = KEYS.with(|k| {
                let mut k = k.borrow_mut();
                (std::mem::take(&mut k.0), std::mem::take(&mut k.1))
            });
            let Some(open) = self.menu.as_mut() else {
                let down =
                    front == self.game && GetAsyncKeyState(super::MENU_KEY) as u16 & 0x8000 != 0;
                let asked = super::OPEN_ASKED.swap(false, Ordering::AcqRel);
                let pressed = (down && !self.key_was_down) || asked;
                self.key_was_down = down;
                if pressed {
                    self.open_menu();
                }
                return;
            };
            open.had_keyboard |= front == open.hwnd;
            let mut keep = !close && !(open.had_keyboard && front != open.hwnd);
            for key in keys {
                keep &= open.menu.key(key);
            }
            let look = Look::corner(scale.max(1.0));
            if !keep {
                self.close_menu();
                return;
            }
            open.menu.refresh(Instant::now(), false);
            let panel = open.menu.panel();
            let drawn = open.shown.as_ref() != Some(&panel);
            if drawn {
                open.picture = Picture::draw(&panel, look, false);
                open.shown = Some(panel);
            }
            let Some(p) = open.picture.as_ref() else {
                return;
            };
            let at = POINT {
                x: origin.x + (cw as i32 - p.width as i32) / 2,
                y: origin.y + (ch as i32 - p.height as i32) / 2,
            };
            let _ = ch;
            if drawn {
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let size = SIZE {
                    cx: p.width as i32,
                    cy: p.height as i32,
                };
                UpdateLayeredWindow(
                    open.hwnd,
                    std::ptr::null_mut(),
                    &at,
                    &size,
                    p.dc,
                    &POINT { x: 0, y: 0 },
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                DRAWN.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    unsafe fn open_menu(&mut self) {
        // SAFETY: a window of this thread, owned by the game's.
        unsafe {
            // Keys only: the mouse passes through it to the game's window.
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW,
                self.class,
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                self.game,
                std::ptr::null_mut(),
                self.module,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            KEYS.with(|k| *k.borrow_mut() = (Vec::new(), false));
            let mut menu = Menu::new(menu::COOP);
            menu.refresh(Instant::now(), true);
            self.menu = Some(Open {
                hwnd,
                menu,
                picture: None,
                shown: None,
                had_keyboard: false,
            });
            ShowWindow(hwnd, SW_SHOW);
            // Over the game's window, and the panels under it.
            just_above(hwnd, self.game);
            for w in self.windows.iter().filter(|w| w.at.is_some()) {
                just_above(w.hwnd, self.game);
            }
            SetForegroundWindow(hwnd);
            tracing::info!("coop: menu opened");
        }
    }

    unsafe fn close_menu(&mut self) {
        if let Some(open) = self.menu.take() {
            // SAFETY: this thread's window; the keyboard back to the game's.
            unsafe {
                let had_keyboard = GetForegroundWindow() == open.hwnd;
                DestroyWindow(open.hwnd);
                if had_keyboard && !self.game.is_null() {
                    SetForegroundWindow(self.game);
                }
            }
            // The key that closed it is still down: it does not open it again.
            self.key_was_down = true;
        }
    }

    /// Every window destroyed (the game's window went: new ones are owned by the next);
    /// the panels kept, to be drawn again.
    fn drop_windows(&mut self) {
        // SAFETY: this thread's window.
        unsafe { self.close_menu() };
        for w in &mut self.windows {
            if !w.hwnd.is_null() {
                // SAFETY: this thread's own window.
                unsafe { DestroyWindow(w.hwnd) };
            }
            w.hwnd = std::ptr::null_mut();
            w.at = None;
            w.changed = true;
        }
    }

    fn destroy(&mut self) {
        self.drop_windows();
        for w in &mut self.windows {
            w.picture = None;
        }
    }
}
