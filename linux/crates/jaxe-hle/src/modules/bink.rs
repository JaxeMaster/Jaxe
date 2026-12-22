//! Skipping the title's Bink movies (`title.skip_bink`): finish one-shot movies and advance loops without decoding.
//! Wrappers take the movie first and at most three integer or pointer arguments, so all four argument registers pass on unchanged.
//! Wraps imports bound by the loader, not exports looked up with `GetProcAddress`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::OnceLock;
use jaxe_probe::Mutex;

use jaxe_loader::{ImportResolver, Provenance, Resolution};
use jaxe_pe::ImportSymbol;

mod planes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum SkipBink {
    Off,
    #[default]
    Intro,
    NotLooping,
    All,
}

jaxe_core::choices!(SkipBink {
    SkipBink::Off => "Play them all",
    SkipBink::Intro => "Skip the intro",
    SkipBink::NotLooping => "Skip all but loops",
    SkipBink::All => "Skip them all",
});

fn asked_mode() -> SkipBink {
    crate::settings::settings().skip_bink
}

#[repr(C)]
struct Movie {
    width: u32,
    height: u32,
    frames: u32,
    frame_num: u32,
    last_frame_num: u32,
    frame_rate: u32,
    frame_rate_div: u32,
    read_error: u32,
    open_flags: u32,
}
const _: () = assert!(std::mem::offset_of!(Movie, open_flags) == 0x20);

const WILL_LOOP: u32 = 0x80;

const INTRO: (u32, u32, u32) = (3840, 2160, 450);
const TENEBRAE_LUX_OPENING: (u32, u32, u32) = (2560, 1440, 2177);

const NAMES: [&str; 9] = [
    "BinkClose",
    "BinkWait",
    "BinkShouldSkip",
    "BinkDoFrame",
    "BinkDoFrameAsync",
    "BinkDoFrameAsyncMulti",
    "BinkDoFrameAsyncWait",
    "BinkNextFrame",
    "BinkGoto",
];
const CLOSE: usize = 0;
const NEXT_FRAME: usize = 7;
const GOTO: usize = 8;

type Export = extern "win64" fn(*mut Movie, usize, usize, usize) -> usize;

const WRAPPERS: [Export; 9] = [
    close,
    wait,
    should_skip,
    do_frame,
    do_frame_async,
    do_frame_async_multi,
    do_frame_async_wait,
    next_frame,
    goto,
];

static ORIGINALS: [AtomicUsize; 9] = [const { AtomicUsize::new(0) }; 9];
static MODE: AtomicU8 = AtomicU8::new(SkipBink::Off as u8);
static MOVIES: Mutex<Option<HashMap<usize, bool>>> = Mutex::new(None);
/// A new playthrough's opening: the movies it opens play, skipped or not, until its first story save.
static OPENING: AtomicBool = AtomicBool::new(false);

/// The title starts a new playthrough: its opening movies play until the first story save.
pub fn play_opening_movies() {
    if begin_opening(&OPENING, MODE.load(Ordering::Relaxed)) {
        tracing::info!("a new playthrough: its movies play until the first story save");
    }
}

/// A story save was written: movies are skipped again as asked.
pub(crate) fn story_saved() {
    if end_opening(&OPENING) {
        tracing::info!("the first story save: movies are skipped again");
    }
}

pub fn wrap(dll: &str, name: &str, address: usize) -> usize {
    static ASKED: OnceLock<SkipBink> = OnceLock::new();
    let mode = *ASKED.get_or_init(|| {
        let mode = asked_mode();
        if mode != SkipBink::Off {
            tracing::info!(?mode, "Bink movies are skipped");
        }
        mode
    });
    planes::wrap(dll, name, wrap_with(mode, dll, name, address))
}

fn wrap_with(mode: SkipBink, dll: &str, name: &str, address: usize) -> usize {
    let is_bink = dll
        .get(..4)
        .is_some_and(|start| start.eq_ignore_ascii_case("bink"));
    if mode == SkipBink::Off || !is_bink || address == 0 {
        return address;
    }
    let Some(i) = NAMES.iter().position(|&n| n == name) else {
        return address;
    };
    let first = ORIGINALS[i].compare_exchange(0, address, Ordering::AcqRel, Ordering::Acquire);
    if first.is_err_and(|bound| bound != address) {
        tracing::warn!(dll, name, "a second Bink DLL: its movies are not skipped");
        return address;
    }
    MODE.store(mode as u8, Ordering::Relaxed);
    WRAPPERS[i] as usize
}

fn forward(i: usize, movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    let address = ORIGINALS[i].load(Ordering::Acquire);
    // SAFETY: only a wrapper calls this, and a wrapper is only bound once
    // its original is stored; every wrapped export has this shape (see the
    // module comment).
    let original: Export = unsafe { std::mem::transmute::<usize, Export>(address) };
    original(movie, a, b, c)
}

fn movies() -> jaxe_probe::MutexGuard<'static, Option<HashMap<usize, bool>>> {
    MOVIES.lock().unwrap_or_else(|e| e.into_inner())
}

impl Movie {
    // The title holds its movie lock while catching up to a requested frame
    // (+0x2ef1dc, +0x442fa20). A loop pinned to its end can never reach frame 1.
    // BinkSetWillLoop updates open_flags at runtime, even after the skip decision.
    fn skip_frame(&mut self, export: usize, arg: usize) {
        let frame = if self.open_flags & WILL_LOOP == 0 {
            self.frames
        } else {
            match export {
                NEXT_FRAME if self.frame_num >= self.frames => 1,
                NEXT_FRAME => self.frame_num + 1,
                GOTO => (arg as u32).clamp(1, self.frames),
                _ => self.frame_num.clamp(1, self.frames),
            }
        };
        self.frame_num = frame;
        self.last_frame_num = frame;
    }
}

/// Sets `opening` unless `mode` plays every movie anyway: whether it was not set before.
fn begin_opening(opening: &AtomicBool, mode: u8) -> bool {
    mode != SkipBink::Off as u8 && !opening.swap(true, Ordering::Relaxed)
}

/// Clears `opening`: whether it was set.
fn end_opening(opening: &AtomicBool) -> bool {
    opening.swap(false, Ordering::Relaxed)
}

/// What a movie's skip is decided from as it opens: the setting, and whether a new playthrough's opening plays.
#[derive(Clone, Copy)]
struct Asked {
    mode: u8,
    opening: bool,
}

impl Asked {
    fn now() -> Self {
        Self { mode: MODE.load(Ordering::Relaxed), opening: OPENING.load(Ordering::Relaxed) }
    }
}

/// Whether `movie` is skipped, decided once, on the first call that asks.
fn decide(movies: &mut Option<HashMap<usize, bool>>, movie: *mut Movie, asked: Asked) -> bool {
    *movies.get_or_insert_with(HashMap::new).entry(movie as usize).or_insert_with(|| {
        // SAFETY: the title passes the handle the DLL opened; it points at
        // the movie structure, which starts with `Movie`.
        let m = unsafe { &*movie };
        let looping = m.open_flags & WILL_LOOP != 0;
        let Asked { mode, opening } = asked;
        let shape = (m.width, m.height, m.frames);
        let skip = if opening {
            false
        } else if mode == SkipBink::Intro as u8 {
            !looping && shape == INTRO
        } else {
            let asked = !looping || mode == SkipBink::All as u8;
            m.frames > 0 && asked && shape != TENEBRAE_LUX_OPENING
        };
        tracing::info!(
            width = m.width,
            height = m.height,
            frames = m.frames,
            looping,
            opening,
            skip,
            "Bink movie"
        );
        skip
    })
}

fn skipped(movie: *mut Movie, export: usize, arg: usize) -> bool {
    if movie.is_null() {
        return false;
    }
    let mut movies = movies();
    let skip = decide(&mut movies, movie, Asked::now());
    if skip {
        // SAFETY: the open movie is valid as above. The wrappers serialize
        // frame updates under the movies lock and bypass the decoder.
        unsafe { (*movie).skip_frame(export, arg) };
    }
    skip
}

extern "win64" fn close(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
    if let Some(movies) = movies().as_mut() {
        movies.remove(&(movie as usize));
    }
    forward(CLOSE, movie, a, b, c)
}

/// Whether an open movie will be skipped, decided now if no call has asked yet.
fn will_skip(movie: *mut Movie) -> bool {
    MODE.load(Ordering::Relaxed) != SkipBink::Off as u8
        && !movie.is_null()
        && decide(&mut movies(), movie, Asked::now())
}

fn skips(movie: *mut Movie) -> bool {
    // The wrapped decode has already recorded the decision.
    MODE.load(Ordering::Relaxed) != SkipBink::Off as u8
        && movies().as_ref().is_some_and(|m| m.get(&(movie as usize)) == Some(&true))
}

macro_rules! wrapper {
    ($name:ident, $i:expr, $skipped:expr) => {
        extern "win64" fn $name(movie: *mut Movie, a: usize, b: usize, c: usize) -> usize {
            if skipped(movie, $i, a) {
                return $skipped;
            }
            forward($i, movie, a, b, c)
        }
    };
}

// A skipped movie: no waiting, nothing to skip, decoding done at once.
wrapper!(wait, 1, 0);
wrapper!(should_skip, 2, 0);
wrapper!(do_frame, 3, 0);
wrapper!(do_frame_async, 4, 1);
wrapper!(do_frame_async_multi, 5, 1);
wrapper!(do_frame_async_wait, 6, 1);
wrapper!(next_frame, NEXT_FRAME, 0);
wrapper!(goto, GOTO, 0);

pub struct SkipMovies<'a> {
    pub inner: &'a dyn ImportResolver,
}

impl ImportResolver for SkipMovies<'_> {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        match (self.inner.resolve(dll, symbol), symbol) {
            (
                Resolution::Found {
                    address,
                    provenance: Provenance::Title,
                },
                ImportSymbol::Name { name, .. },
            ) => Resolution::Found {
                address: wrap(dll, name, address),
                provenance: Provenance::Title,
            },
            (found, _) => found,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_playthroughs_movies_play_until_its_first_story_save() {
        let all = |opening| Asked { mode: SkipBink::All as u8, opening };
        let movie = |frames| Movie {
            width: 2560,
            height: 1440,
            frames,
            frame_num: 0,
            last_frame_num: 0,
            frame_rate: 30,
            frame_rate_div: 1,
            read_error: 0,
            open_flags: 0,
        };
        let mut movies = None;
        let (mut before, mut opening, mut after) = (movie(217), movie(127), movie(256));
        assert!(decide(&mut movies, &mut before, all(false)));
        assert!(!decide(&mut movies, &mut opening, all(true)), "the new playthrough's movie plays");
        assert!(decide(&mut movies, &mut before, all(true)), "a movie keeps what it was opened with");
        assert!(decide(&mut movies, &mut after, all(false)), "skipped again after the first story save");
        assert!(!decide(&mut movies, &mut opening, all(false)), "and the opening's movie still plays to its end");
    }

    #[test]
    fn an_opening_begins_once_unless_every_movie_plays_and_ends_at_a_story_save() {
        let opening = AtomicBool::new(false);
        assert!(!begin_opening(&opening, SkipBink::Off as u8), "movies play anyway");
        assert!(!opening.load(Ordering::Relaxed));
        assert!(begin_opening(&opening, SkipBink::All as u8));
        assert!(!begin_opening(&opening, SkipBink::All as u8), "already begun");
        assert!(end_opening(&opening));
        assert!(!end_opening(&opening), "already ended");
    }
}
