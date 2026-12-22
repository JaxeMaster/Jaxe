//! ABI v1.6 `window`: the pointer over the title window and the picture it shows. `ctx` is the
//! mod's pinned [`input::Client`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use jaxe_gpu::frame::Samples;
use jaxe_mod::window::{SAMPLE_SHOWN_MAX, WindowApi, WindowPoint};

use super::input::Client;

/// How long a sample waits for a present to read before giving up.
const PATIENCE: Duration = Duration::from_secs(1);

/// # Safety
/// `client` must stay pinned and outlive every copy of the returned table.
pub(super) unsafe fn api(client: &Client) -> WindowApi {
    WindowApi {
        ctx: std::ptr::from_ref(client) as usize,
        set_cursor_hidden: set_cursor_hidden_ffi,
        sample_shown: sample_shown_ffi,
    }
}

// SAFETY: `ctx` is a live pinned `Client` address when non-zero.
unsafe fn client<'a>(ctx: usize) -> Option<&'a Client> {
    (ctx != 0).then(|| unsafe { &*(ctx as *const Client) })
}

unsafe extern "C" fn set_cursor_hidden_ffi(ctx: usize, hidden: bool) {
    // SAFETY: the host passes the mod's pinned `Client` as `ctx`.
    if let Some(client) = unsafe { client(ctx) } {
        client.set_cursor_hidden(hidden);
    }
}

/// One caller's points in window pixels and the window size they were checked against, waiting
/// for the next present to read them.
struct Ask {
    points: Vec<[u32; 2]>,
    window: (u32, u32),
    reply: Arc<Reply>,
}

#[derive(Default)]
struct Reply {
    /// `Some` once answered: the RGBA bytes, or `None` when nothing was read.
    rgba: Mutex<Option<Option<Vec<u8>>>>,
    ready: Condvar,
}

impl Reply {
    fn send(&self, rgba: Option<Vec<u8>>) {
        *self.rgba.lock().unwrap_or_else(|e| e.into_inner()) = Some(rgba);
        self.ready.notify_all();
    }

    fn wait(&self, patience: Duration) -> Option<Vec<u8>> {
        let rgba = self.rgba.lock().unwrap_or_else(|e| e.into_inner());
        let (mut rgba, _) = self
            .ready
            .wait_timeout_while(rgba, patience, |rgba| rgba.is_none())
            .unwrap_or_else(|e| e.into_inner());
        rgba.take().flatten()
    }
}

static ASKS: Mutex<Vec<Ask>> = Mutex::new(Vec::new());
/// Set while `ASKS` holds anything, so a present with no ask pays one load.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Hands every waiting ask to the present being prepared, whose title frame is `extent`.
pub(super) fn prepare(samples: &mut Vec<Samples>, extent: Option<(u32, u32)>) {
    if !ASKED.load(Ordering::Acquire) {
        return;
    }
    let asks = {
        let mut asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        ASKED.store(false, Ordering::Release);
        std::mem::take(&mut *asks)
    };
    let picture = jaxe_core::picture::shown();
    let window = jaxe_core::picture::window();
    for ask in asks {
        let at = match (extent, picture, window) {
            (Some(frame), Some(picture), Some(window)) if window == ask.window => ask
                .points
                .iter()
                .map(|&point| texel_at(point, window, picture, frame))
                .collect::<Vec<_>>(),
            // The window changed size since the points were checked, or nothing to read.
            _ => {
                ask.reply.send(None);
                continue;
            }
        };
        let texels: Vec<[u32; 2]> = at.iter().flatten().copied().collect();
        if texels.is_empty() {
            ask.reply.send(Some(answer(&at, &[])));
            continue;
        }
        let reply = ask.reply;
        samples.push(Samples::new(
            texels,
            Box::new(move |rgba| reply.send(rgba.map(|rgba| answer(&at, rgba)))),
        ));
    }
}

/// Where window pixel `point` of a `window`-sized window falls in the title's `frame`, the picture
/// covering `picture` (left, top, right, bottom as fractions) of the window; `None` in the bars
/// around it. A pixel goes by its centre.
fn texel_at(point: [u32; 2], window: (u32, u32), picture: [f32; 4], frame: (u32, u32)) -> Option<[u32; 2]> {
    let axis = |at: u32, size: u32, lo: f32, hi: f32, texels: u32| {
        let f = (f64::from(at) + 0.5) / f64::from(size);
        let (lo, hi) = (f64::from(lo), f64::from(hi));
        if f < lo || f >= hi || texels == 0 {
            return None;
        }
        let texel = ((f - lo) / (hi - lo) * f64::from(texels)).floor() as u32;
        Some(texel.min(texels - 1))
    };
    Some([
        axis(point[0], window.0, picture[0], picture[2], frame.0)?,
        axis(point[1], window.1, picture[1], picture[3], frame.1)?,
    ])
}

/// The caller's bytes: each texel read, opaque, in order, and black with alpha 0 for points in
/// the bars. `rgba` holds 4 bytes per `Some` in `at`.
fn answer(at: &[Option<[u32; 2]>], rgba: &[u8]) -> Vec<u8> {
    let mut read = rgba.as_chunks::<4>().0.iter();
    at.iter()
        .flat_map(|texel| match texel.and_then(|_| read.next()) {
            Some(px) => [px[0], px[1], px[2], 0xff],
            None => [0; 4],
        })
        .collect()
}

/// Asks the next present for `points` of a window checked to be `window` in size, waiting at
/// most `patience`.
fn sample(points: Vec<[u32; 2]>, window: (u32, u32), patience: Duration) -> Option<Vec<u8>> {
    let reply = Arc::new(Reply::default());
    {
        let mut asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        asks.push(Ask { points, window, reply: reply.clone() });
        ASKED.store(true, Ordering::Release);
    }
    let rgba = reply.wait(patience);
    if rgba.is_none() {
        // Gave up: take the ask back if no present took it.
        let mut asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        asks.retain(|ask| !Arc::ptr_eq(&ask.reply, &reply));
        if asks.is_empty() {
            ASKED.store(false, Ordering::Release);
        }
    }
    rgba
}

/// Why a caller may not wait for a present here: it runs on one of the title's threads, or hands
/// the title's work or a present to the GPU, which would then wait for itself.
fn may_wait() -> bool {
    jaxe_loader::title_read::win32_tid() == 0 && !jaxe_gpu::frame::frame_work_here()
}

unsafe extern "C" fn sample_shown_ffi(
    ctx: usize,
    points: *const WindowPoint,
    count: u32,
    out_rgba: *mut u8,
    out_width: *mut u32,
    out_height: *mut u32,
) -> bool {
    // SAFETY: the host passes the mod's pinned `Client` as `ctx`.
    let Some(client) = (unsafe { client(ctx) }) else {
        return false;
    };
    if client.is_closed() || count > SAMPLE_SHOWN_MAX {
        return false;
    }
    if count > 0 && (points.is_null() || !points.is_aligned() || out_rgba.is_null()) {
        return false;
    }
    if (!out_width.is_null() && !out_width.is_aligned()) || (!out_height.is_null() && !out_height.is_aligned()) {
        return false;
    }
    let Some(window) = jaxe_core::picture::window() else {
        return false;
    };
    let rgba = if count == 0 {
        Vec::new()
    } else {
        // SAFETY: checked non-null and aligned; the caller lends `count` points.
        let given = unsafe { std::slice::from_raw_parts(points, count as usize) };
        let Some(points) = in_window(given, window) else {
            return false;
        };
        if !may_wait() {
            return false;
        }
        let Some(rgba) = sample(points, window, PATIENCE) else {
            return false;
        };
        rgba
    };
    // SAFETY: the caller lends `count * 4` writable bytes at `out_rgba` when `count > 0`, and
    // optional aligned `u32`s at `out_width` and `out_height`.
    unsafe {
        if !rgba.is_empty() {
            std::ptr::copy_nonoverlapping(rgba.as_ptr(), out_rgba, rgba.len());
        }
        if !out_width.is_null() {
            out_width.write(window.0);
        }
        if !out_height.is_null() {
            out_height.write(window.1);
        }
    }
    true
}

/// The points as unsigned pixels when all lie inside a `window`-sized window.
fn in_window(points: &[WindowPoint], window: (u32, u32)) -> Option<Vec<[u32; 2]>> {
    points
        .iter()
        .map(|p| {
            let x = u32::try_from(p.x).ok().filter(|&x| x < window.0)?;
            let y = u32::try_from(p.y).ok().filter(|&y| y < window.1)?;
            Some([x, y])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::input::InputState;
    use super::*;

    #[test]
    fn the_pointer_hides_while_a_mod_asks_unless_one_asks_it_visible_and_closing_drops_the_ask() {
        let state = InputState::new();
        let (a, b) = (state.client(1), state.client(2));
        // SAFETY: both clients outlive their tables in this test.
        let (wa, wb) = unsafe { (api(&a), api(&b)) };
        let hide = |table: &WindowApi, hidden| unsafe { (table.set_cursor_hidden)(table.ctx, hidden) };

        assert!(!state.cursor_hidden());
        hide(&wa, true);
        assert!(state.cursor_hidden());
        hide(&wb, true);
        hide(&wa, false);
        assert!(state.cursor_hidden(), "b still asks");

        // A visible request from any mod wins, and hiding comes back once it is dropped.
        b.set_cursor_visible(true);
        assert!(!state.cursor_hidden());
        b.set_cursor_visible(false);
        assert!(state.cursor_hidden());

        b.close();
        assert!(!state.cursor_hidden(), "a closed mod's ask goes with it");
        hide(&wb, true);
        assert!(!state.cursor_hidden(), "a closed mod cannot ask again");

        hide(&wa, true);
        state.clear();
        assert!(!state.cursor_hidden());
        // SAFETY: a zero ctx is refused before any dereference.
        unsafe { set_cursor_hidden_ffi(0, true) };
        assert!(!state.cursor_hidden());
    }

    #[test]
    fn window_pixels_land_on_the_frame_texel_under_their_centre_and_bars_land_nowhere() {
        // A 2560x1440 window showing a 1280x720 frame pillarboxed to its middle half: one window
        // pixel per texel across, two down.
        let (window, picture, frame) = ((2560, 1440), [0.25, 0.0, 0.75, 1.0], (1280, 720));
        let cases = [
            ([0, 0], None),
            ([639, 700], None),
            ([640, 0], Some([0, 0])),
            ([641, 1], Some([1, 0])),
            ([642, 2], Some([2, 1])),
            ([643, 3], Some([3, 1])),
            ([1919, 1439], Some([1279, 719])),
            ([1920, 10], None),
            ([2559, 1439], None),
        ];
        for (point, want) in cases {
            assert_eq!(texel_at(point, window, picture, frame), want, "{point:?}");
        }
        // The whole window: pixel for texel at the same size.
        assert_eq!(texel_at([10, 20], (1920, 1080), [0.0, 0.0, 1.0, 1.0], (1920, 1080)), Some([10, 20]));
    }

    #[test]
    fn answers_put_each_read_texel_back_in_its_points_place_and_bars_read_clear() {
        let at = [Some([4, 4]), None, Some([0, 0]), None];
        let read = [10, 20, 30, 7, 40, 50, 60, 9];
        assert_eq!(
            answer(&at, &read),
            [10, 20, 30, 0xff, 0, 0, 0, 0, 40, 50, 60, 0xff, 0, 0, 0, 0],
        );
        assert_eq!(answer(&[None, None], &[]), [0; 8]);
    }

    #[test]
    fn points_outside_the_window_refuse_the_whole_call() {
        let p = |x, y| WindowPoint { x, y };
        assert_eq!(in_window(&[p(0, 0), p(99, 49)], (100, 50)), Some(vec![[0, 0], [99, 49]]));
        for bad in [p(100, 0), p(0, 50), p(-1, 0), p(0, -1)] {
            assert_eq!(in_window(&[p(1, 1), bad], (100, 50)), None, "{:?}", (bad.x, bad.y));
        }
    }

    #[test]
    fn a_waiting_sample_is_answered_by_the_next_present_and_gives_up_when_none_comes() {
        jaxe_core::picture::publish([0.0, 0.0, 1.0, 1.0], (64, 32));

        // The next present once something asks, as the presenter prepares it.
        fn next_present() -> Vec<Samples> {
            while !ASKED.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            let mut samples = Vec::new();
            prepare(&mut samples, Some((32, 16)));
            samples
        }

        // A present that reads: the waiting caller gets its bytes back in its own order.
        let presenter = std::thread::spawn(|| {
            let mut samples = next_present();
            let request = samples.pop().expect("one request");
            assert_eq!(request.texels, [[31, 15], [0, 0]]);
            request.answer(Some(&[1, 2, 3, 4, 5, 6, 7, 8]));
        });
        let rgba = sample(vec![[63, 31], [0, 0]], (64, 32), Duration::from_secs(10));
        presenter.join().unwrap();
        assert_eq!(rgba, Some(vec![1, 2, 3, 0xff, 5, 6, 7, 0xff]));

        // A present that drops the request answers nothing, without the caller's wait running out.
        let presenter = std::thread::spawn(|| assert_eq!(next_present().len(), 1));
        let asked = std::time::Instant::now();
        assert_eq!(sample(vec![[1, 1]], (64, 32), Duration::from_secs(10)), None);
        presenter.join().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(10));

        // Points checked against another window size are not read.
        let presenter = std::thread::spawn(|| assert!(next_present().is_empty()));
        let asked = std::time::Instant::now();
        assert_eq!(sample(vec![[1, 1]], (128, 64), Duration::from_secs(10)), None);
        presenter.join().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(10));

        // No present at all: the caller gives up and its ask is gone.
        assert_eq!(sample(vec![[1, 1]], (64, 32), Duration::from_millis(20)), None);
        assert!(ASKS.lock().unwrap().is_empty());
        assert!(!ASKED.load(Ordering::Acquire));
    }
}
