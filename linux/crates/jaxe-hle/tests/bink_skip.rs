//! A separate process isolates the installed settings and Bink import table.

use jaxe_hle::modules::bink;
use jaxe_hle::settings::{self, Settings, SkipBink, Speakers};

type Export = extern "win64" fn(*mut u32, usize, usize, usize) -> usize;

extern "win64" fn unexpected_decode(_: *mut u32, _: usize, _: usize, _: usize) -> usize {
    usize::MAX
}

fn bind(name: &str) -> Export {
    let address = bink::wrap(
        "Bink2Scarlett.dll",
        name,
        unexpected_decode as Export as usize,
    );
    // SAFETY: the tested imports use the four-register Bink ABI, with a pointer
    // to the movie header first. The fallback above has the same ABI.
    unsafe { std::mem::transmute::<usize, Export>(address) }
}

#[test]
fn skipped_loop_reaches_early_frames_after_the_last_frame() {
    settings::install(Settings {
        skip_bink: SkipBink::All,
        add_ons: false,
        text_entry: |_| None,
        frame_generation: false,
        dlss: None,
        mute: false,
        speakers: Speakers::Auto,
        keyboard_mouse: false,
        keyboard_to_title: false,
        background_gamepad: false,
        mouse_sensitivity: Default::default(),
        mouse_aim_sensitivity: Default::default(),
        mouse_capture: false,
        fly: None,
        fly_where: false,
        keys: Default::default(),
    });
    let next = bind("BinkNextFrame");
    let start = bind("BinkDoFrameAsyncMulti");
    let wait = bind("BinkDoFrameAsyncWait");
    let seek = bind("BinkGoto");
    // Width, height, frame count, current and last frame, rate, divisor, error, flags.
    let mut movie = [1280u32, 720, 64, 1, 0, 30, 1, 0, 0];
    assert_eq!(next(movie.as_mut_ptr(), 0, 0, 0), 0);
    assert_eq!(&movie[3..5], &[64, 64]);

    // BinkSetWillLoop can change the flag after the first skip decision.
    movie[8] |= 0x80;
    for expected in [1, 2, 3] {
        assert_eq!(next(movie.as_mut_ptr(), 0, 0, 0), 0);
        assert_eq!(start(movie.as_mut_ptr(), 0, 0, 0), 1);
        assert_eq!(wait(movie.as_mut_ptr(), u32::MAX as usize, 0, 0), 1);
        assert_eq!(&movie[3..5], &[expected, expected]);
    }
    assert_eq!(seek(movie.as_mut_ptr(), 63, 0, 0), 0);
    assert_eq!(&movie[3..5], &[63, 63]);
    movie[8] &= !0x80;
    assert_eq!(seek(movie.as_mut_ptr(), 1, 0, 0), 0);
    assert_eq!(&movie[3..5], &[64, 64]);
}
