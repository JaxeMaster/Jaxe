//! The DLL writes decoded planes with the CPU (`clwb`, `+0x532f140`) and no graphics call tells of it, so each decoded frame's planes are told rewritten (#45).
//! A skipped movie decodes nothing, yet the title draws it once before it sees the movie ended: its planes are made black first.

use std::collections::HashMap;
use jaxe_probe::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{Export, Movie};

const REGISTER: usize = 0;
const DO_FRAME: usize = 1;
const DO_FRAME_ASYNC_WAIT: usize = 2;
const CLOSE: usize = 3;
const NAMES: [&str; 4] = ["BinkRegisterFrameBuffers", "BinkDoFrame", "BinkDoFrameAsyncWait", "BinkClose"];
const WRAPPERS: [Export; 4] = [register, do_frame, do_frame_async_wait, close];
static ORIGINALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// The title's `BINKFRAMEBUFFERS`, as `+0x442f760` and `+0x1bc2de0` read it: a header of six
/// words, then up to three sets of five planes (Y, cR, cB, A, H) of 16 bytes each.
const SETS_AT: usize = 0x18;
const SET: usize = 0x50;
const PLANE: usize = 0x10;
const MOST_SETS: u32 = 3;
const PLANES: usize = 5;

static PLAYING: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

pub(super) fn wrap(dll: &str, name: &str, address: usize) -> usize {
    let is_bink = dll.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("bink"));
    if !is_bink || address == 0 {
        return address;
    }
    let Some(i) = NAMES.iter().position(|&n| n == name) else {
        return address;
    };
    if ORIGINALS[i].compare_exchange(0, address, Ordering::AcqRel, Ordering::Acquire).is_err_and(|bound| bound != address) {
        tracing::warn!(dll, name, "a second Bink DLL: its decoded frames are not told to our images");
        return address;
    }
    WRAPPERS[i] as usize
}

fn forward(i: usize, movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    // SAFETY: a wrapper is bound only once its original is stored; every export here takes the
    // movie and at most three integer or pointer arguments (see `bink`'s module comment).
    let original: Export = unsafe { std::mem::transmute::<usize, Export>(ORIGINALS[i].load(Ordering::Acquire)) };
    original(movie, a, b, c)
}

fn playing() -> jaxe_probe::MutexGuard<'static, Option<HashMap<usize, usize>>> {
    PLAYING.lock().unwrap_or_else(|e| e.into_inner())
}

fn word(at: usize) -> u32 {
    // SAFETY: a field of the title's frame buffers, which stay valid while the movie is open.
    unsafe { (at as *const u32).read_volatile() }
}

fn qword(at: usize) -> u64 {
    // SAFETY: as above.
    unsafe { (at as *const u64).read_unaligned() }
}

struct Plane {
    buffer: u64,
    bytes: u64,
}

fn planes(buffers: usize, set: u32) -> impl Iterator<Item = Plane> {
    let (ya_height, crcb_height) = (word(buffers + 8), word(buffers + 0x10));
    (0..PLANES).map(move |p| {
        let at = buffers + SETS_AT + set as usize * SET + p * PLANE;
        let (buffer, pitch) = (qword(at), word(at + 0xc));
        let height = if p == 1 || p == 2 { crcb_height } else { ya_height };
        Plane { buffer, bytes: u64::from(pitch) * u64::from(height) }
    })
}

extern "win64" fn register(movie: *mut Movie, buffers: usize, b: usize, c: usize) -> usize {
    let result = forward(REGISTER, movie, buffers, b, c);
    if movie.is_null() || buffers == 0 {
        return result;
    }
    playing().get_or_insert_with(HashMap::new).insert(movie as usize, buffers);
    if super::will_skip(movie)
        && let Some(set) = black(buffers)
    {
        refresh(buffers, set);
    }
    result
}

/// Each plane's byte for a black picture: Y, cR, cB, A, H. A = 0: a skipped movie with an alpha plane covers nothing.
const BLACK: [u8; PLANES] = [0, 128, 128, 0, 0];

/// The set the title draws (`+0x14`), if the frame buffers hold it.
fn current(buffers: usize) -> Option<u32> {
    let set = word(buffers + 0x14);
    (set < word(buffers).min(MOST_SETS)).then_some(set)
}

/// Writes the set the title draws as a black picture: a skipped movie never decodes, so the title never moves on from it.
fn black(buffers: usize) -> Option<u32> {
    let set = current(buffers)?;
    for (plane, value) in planes(buffers, set).zip(BLACK) {
        if plane.buffer != 0 {
            // SAFETY: the title registered these planes with the DLL, which writes them with the CPU.
            unsafe { std::ptr::write_bytes(plane.buffer as *mut u8, value, plane.bytes as usize) };
        }
    }
    Some(set)
}

fn refresh(buffers: usize, set: u32) {
    for plane in planes(buffers, set).filter(|p| p.buffer != 0 && p.bytes != 0) {
        jaxe_gpu::rewritten_all_views(plane.buffer, plane.bytes);
    }
}

fn decoded(movie: *mut Movie) {
    let Some(buffers) = playing().as_ref().and_then(|m| m.get(&(movie as usize)).copied()) else {
        return;
    };
    if let Some(set) = current(buffers) {
        refresh(buffers, set);
    }
}

extern "win64" fn do_frame(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    let result = forward(DO_FRAME, movie, a, b, c);
    if !super::skips(movie) {
        decoded(movie);
    }
    result
}

extern "win64" fn do_frame_async_wait(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    let result = forward(DO_FRAME_ASYNC_WAIT, movie, a, b, c);
    if result as u32 != 0 && !super::skips(movie) {
        decoded(movie);
    }
    result
}

extern "win64" fn close(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    if let Some(m) = playing().as_mut() {
        m.remove(&(movie as usize));
    }
    forward(CLOSE, movie, a, b, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A title's frame buffers: `sets` sets declared, three laid out, the title on `current`. Each plane has a guard
    /// byte after it; every set's H plane is absent, as in a movie without one.
    struct Buffers {
        header: Vec<u8>,
        planes: Vec<Vec<u8>>,
    }

    const PITCH: u32 = 8;
    const HEIGHTS: [u32; 2] = [4, 2];
    const GUARD: u8 = 0x5a;
    const H: usize = 4;

    fn buffers(sets: u32, current: u32) -> Buffers {
        let mut header = vec![0u8; SETS_AT + MOST_SETS as usize * SET];
        header[0..4].copy_from_slice(&sets.to_le_bytes());
        header[8..12].copy_from_slice(&HEIGHTS[0].to_le_bytes());
        header[0x10..0x14].copy_from_slice(&HEIGHTS[1].to_le_bytes());
        header[0x14..0x18].copy_from_slice(&current.to_le_bytes());
        let mut planes = Vec::new();
        for set in 0..MOST_SETS as usize {
            for p in 0..PLANES {
                let height = if p == 1 || p == 2 {
                    HEIGHTS[1]
                } else {
                    HEIGHTS[0]
                };
                let mut plane = vec![GUARD; (PITCH * height) as usize + 1];
                let at = SETS_AT + set * SET + p * PLANE;
                let buffer = if p == H { 0 } else { plane.as_mut_ptr() as u64 };
                header[at..at + 8].copy_from_slice(&buffer.to_le_bytes());
                header[at + 0xc..at + 0x10].copy_from_slice(&PITCH.to_le_bytes());
                planes.push(plane);
            }
        }
        Buffers { header, planes }
    }

    /// The set whose planes were written black, checking that none was written in part or past its end.
    fn blackened(b: &Buffers) -> Option<usize> {
        let mut black = None;
        for (i, plane) in b.planes.iter().enumerate() {
            let (set, p) = (i / PLANES, i % PLANES);
            let (body, guard) = plane.split_at(plane.len() - 1);
            assert_eq!(guard, [GUARD], "set {set} plane {p} written past its end");
            if p == H || body.iter().all(|&v| v == GUARD) {
                continue;
            }
            let want = [0, 128, 128, 0][p];
            assert!(
                body.iter().all(|&v| v == want),
                "set {set} plane {p} holds {body:?}"
            );
            assert!(
                black.is_none_or(|s| s == set),
                "sets {black:?} and {set} both written"
            );
            black = Some(set);
        }
        if let Some(set) = black {
            for p in 0..H {
                assert_ne!(
                    b.planes[set * PLANES + p][0],
                    GUARD,
                    "set {set} plane {p} left as it was"
                );
            }
        }
        black
    }

    #[test]
    fn a_skipped_movie_s_current_set_alone_is_made_black() {
        let cases = [
            ("the first set", 3, 0, Some(0)),
            ("the last set", 3, 2, Some(2)),
            ("a set past those declared", 2, 2, None),
            ("a set past those laid out", 4, 3, None),
        ];
        for (name, sets, current, want) in cases {
            let mut b = buffers(sets, current);
            let written = black(b.header.as_mut_ptr() as usize);
            assert_eq!(written, want.map(|s| s as u32), "{name}");
            assert_eq!(blackened(&b), want, "{name}");
        }
    }

    extern "win64" fn registered(_: *mut Movie, _: usize, _: usize, _: usize) -> usize {
        1
    }

    fn movie(width: u32, height: u32, frames: u32) -> Movie {
        Movie {
            width,
            height,
            frames,
            frame_num: 0,
            last_frame_num: 0,
            frame_rate: 0,
            frame_rate_div: 0,
            read_error: 0,
            open_flags: 0,
        }
    }

    // The only test that sets the module's statics: the original export and the skip mode.
    #[test]
    fn registering_a_skipped_movie_s_frame_buffers_makes_them_black() {
        ORIGINALS[REGISTER].store(registered as Export as usize, Ordering::Release);
        super::super::MODE.store(super::super::SkipBink::Intro as u8, Ordering::Relaxed);
        // Held together: a skip is decided once for each movie's address.
        let mut cases = [
            ("the intro, skipped", movie(3840, 2160, 450), Some(1)),
            ("another movie, played", movie(1920, 1080, 450), None),
        ];
        for (name, m, want) in &mut cases {
            let (name, want) = (*name, *want);
            let mut b = buffers(3, 1);
            let result = register(m, b.header.as_mut_ptr() as usize, 0, 0);
            assert_eq!(
                result, 1,
                "{name}: the title's call answered as the DLL did"
            );
            assert_eq!(blackened(&b), want, "{name}");
        }
    }
}
