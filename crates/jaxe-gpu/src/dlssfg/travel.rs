//! Sample the same viewport and time step the temporal renderer sees.
//! Keep title memory on the dispatch thread. Streaming readers only see
//! an expiry frame, so losing the camera cannot leave a permanent boost.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Default)]
struct Travel {
    previous: Option<[f32; 3]>,
    moving: bool,
    fast: u8,
}

impl Travel {
    fn sample(&mut self, position: Option<[f32; 3]>, ms: f32, reset: bool) -> bool {
        let next = position.filter(|p| p.iter().all(|v| v.is_finite()));
        let previous = std::mem::replace(&mut self.previous, next);
        let (Some(a), Some(b)) = (previous, next) else {
            self.moving = false;
            self.fast = 0;
            return false;
        };
        let distance2: f32 = (0..3).map(|i| (a[i] - b[i]).powi(2)).sum();
        // A camera cut is not fast driving. A long pause cannot establish
        // velocity either. Never turn normal daylight changes into cuts.
        let cut = distance2 >= 64.0 * 64.0;
        if reset || cut || !(1.0..=250.0).contains(&ms) {
            self.fast = 0;
            self.moving = false;
        } else {
            let speed2 = distance2 * (1000.0 / ms).powi(2);
            if speed2 >= 28.0 * 28.0 {
                self.fast = self.fast.saturating_add(1);
                self.moving |= self.fast >= 3;
            } else {
                self.fast = 0;
                self.moving &= speed2 >= 22.0 * 22.0;
            }
        }
        cut
    }
}

static UNTIL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn update(ms: f32, reset: bool) -> bool {
    let options = jaxe_core::config::driving();
    if !options.detail && !options.history {
        return false;
    }
    static STATE: Mutex<Travel> = Mutex::new(Travel {
        previous: None,
        fast: 0,
        moving: false,
    });
    let position = super::CAMERA_SOURCE
        .get()
        .and_then(|read| read())
        .map(|view| {
            let [x, y, z, _] = view.matrix[3];
            [x, y, z]
        });
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let was_moving = state.moving;
    let cut = state.sample(position, ms, reset);
    if options.detail && state.moving != was_moving {
        tracing::debug!(moving = state.moving, "driving: speed threshold changed");
    }
    if options.history && cut && !reset {
        tracing::debug!("driving: camera cut requested fresh temporal history");
    }
    let expiry = if options.detail && state.moving {
        crate::frame::current().saturating_add(3)
    } else {
        0
    };
    UNTIL.store(expiry, Relaxed);
    options.history && cut
}

pub(crate) fn moving() -> bool {
    let until = UNTIL.load(Relaxed);
    until != 0 && crate::frame::current() < until
}

#[test]
fn driving_has_hysteresis_and_a_cut_clears_detail_and_resets_history_once() {
    let mut state = Travel::default();
    let at = |x| Some([x, 0.0, 0.0]);
    for x in 0..3 {
        assert!(!state.sample(at(x as f32), 32.0, false));
        assert!(!state.moving);
    }
    assert!(!state.sample(at(3.0), 32.0, false));
    assert!(state.moving);
    assert!(!state.sample(at(4.0), 40.0, false));
    assert!(state.moving);
    assert!(state.sample(at(100.0), 32.0, false));
    assert!(!state.moving);
    assert!(!state.sample(at(100.0), 32.0, false));
    for x in 101..=103 {
        state.sample(at(x as f32), 32.0, false);
    }
    assert!(state.moving);
    state.sample(at(104.0), 50.0, false);
    assert!(!state.moving);
    assert!(!state.sample(at(f32::NAN), 32.0, false));
    assert!(!state.sample(at(0.0), 32.0, false));
    state.sample(None, 0.0, true);
    assert!(!state.moving);
}

#[test]
#[ignore = "isolated process with a private camera and card budget"]
fn camera_samples_reach_texture_requests_and_history_independently() {
    use crate::cardmem::{ask_texture_drop, set_room, streaming_band};
    static X: AtomicU64 = AtomicU64::new(0);
    super::set_camera_source(|| {
        let mut matrix = [[0.0; 4]; 4];
        matrix[3][0] = X.load(Relaxed) as f32;
        Some(super::Camera {
            matrix,
            near: 0.1,
            far: 1000.0,
            fov_degrees: 60.0,
            aspect: 1.0,
        })
    });
    let options = jaxe_core::config::driving();
    set_room(Some(1024 << 20));
    assert_eq!(streaming_band(2), 2);
    for x in 0..=3 {
        X.store(x, Relaxed);
        assert!(!update(32.0, false));
    }
    assert_eq!(streaming_band(2), if options.detail { 3 } else { 2 });
    ask_texture_drop(1);
    assert_eq!(streaming_band(2), 1);
    ask_texture_drop(0);
    set_room(Some(128 << 20));
    assert_eq!(streaming_band(2), 2);
    set_room(Some(1024 << 20));
    X.store(100, Relaxed);
    assert_eq!(update(32.0, false), options.history);
    assert_eq!(streaming_band(2), 2);
    assert!(!update(32.0, false));
}
