//! Mesh-to-mesh transitions. The title fades over [end - width, end].
//! CPU visibility and GPU batch construction both use the same +0x188
//! method, while the per-view selector reads the original model directly.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{Band, DEFAULT, MAX_DISTANCE, current_multiplier, is_tree};

const MAX_WIDTH: f32 = 80.0;
const HALF: f32 = MAX_WIDTH / 2.0;

pub(super) static BANDS: AtomicUsize = AtomicUsize::new(0);
pub(super) static LEVEL: AtomicUsize = AtomicUsize::new(0);

// CS613 fades the coarse mesh in over the first half, then fades the
// fine mesh out over the second. Zero means leave the native band alone.
fn target_width(multiplier: f32) -> f32 {
    if multiplier <= DEFAULT {
        0.
    } else if multiplier <= 2. {
        24. * (multiplier - DEFAULT)
    } else if multiplier <= 5. {
        24. + 12. * (multiplier - 2.)
    } else if multiplier <= 7. {
        60. + 5. * (multiplier - 5.)
    } else {
        (70. + (multiplier - 7.) * (10. / 3.)).min(MAX_WIDTH)
    }
}

// Widen around the original midpoint. The skipped meshes have no interval
// to reserve. Leave at least half the remaining distance to the last cutoff
// for the coarse mesh, without moving that cutoff or the billboard ramp.
fn widen(ends: &mut Band, widths: &mut Band, last: usize, target: f32) {
    if !(1..=3).contains(&last) {
        return;
    }
    let end = ends.0[0];
    let width = widths.0[0];
    let terminal = ends.0[last];
    let cap = f32::from(MAX_DISTANCE);
    if !(width > 0.
        && width < target
        && width <= end
        && end <= cap
        && terminal.is_finite()
        && terminal > end)
    {
        return;
    }
    let extra = (target - width) * 0.5;
    let before = extra.min(end - width);
    let after = extra.min((terminal - end) * 0.5).min(cap - end);
    ends.0[0] = end + after;
    widths.0[0] = width + before + after;
}

// Keep the native batch slots contiguous. CS613 walks the ends in
// order, so the intermediate meshes have no distance interval. Negative
// zero tags the otherwise unused width for the second fade export.
fn endpoints(ends: &mut Band, widths: &mut Band, last: usize) {
    for i in 1..last {
        ends.0[i] = ends.0[0];
        widths.0[i] = -0.0;
    }
}

type Bands = extern "win64" fn(usize, *mut Band, *mut Band) -> u32;

pub(super) extern "win64" fn bands(this: usize, ends: *mut Band, widths: *mut Band) -> u32 {
    // SAFETY: the checked prologue belongs to the original +0x188 method.
    let original = unsafe { std::mem::transmute::<usize, Bands>(BANDS.load(Ordering::Acquire)) };
    let last = original(this, ends, widths);
    let multiplier = current_multiplier();
    if multiplier > DEFAULT && (1..=3).contains(&last) && unsafe { is_tree(this) } {
        // SAFETY: the original initialized both distinct aligned output vectors
        // in the caller's scratch space. Neither is shared model storage.
        let (ends, widths) = unsafe { (&mut *ends, &mut *widths) };
        widen(ends, widths, last as usize, target_width(multiplier));
        if last >= 2 {
            endpoints(ends, widths, last as usize);
        }
    }
    last
}

// Bound the view query only while selecting this tree model. Keep the
// original view restrictions and eligibility masks, including missing LODs.
#[derive(Clone, Copy, Default)]
struct Query {
    view: usize,
    model: usize,
    pad: f32,
    ratio: f32,
}

thread_local! {
    static QUERY: Cell<Query> = const { Cell::new(Query { view: 0, model: 0, pad: 0.0, ratio: 1.0 }) };
}

pub(super) fn select(
    model: usize,
    view: usize,
    multiplier: f32,
    live: f32,
    run: impl FnOnce() -> usize,
) -> usize {
    let ratio = if multiplier > DEFAULT && model != 0 && live.is_finite() && live > 0. {
        live.recip()
    } else {
        1.0
    };
    let query = Query {
        view,
        model,
        pad: if model != 0 {
            0.5 * target_width(multiplier)
        } else {
            0.
        },
        ratio,
    };
    let saved = QUERY.replace(query);
    let result = run();
    QUERY.set(saved);
    result
}

fn distance(view: usize, model: usize, d: f32, far: bool) -> f32 {
    let q = QUERY.get();
    if (q.pad > 0.0 || q.ratio != 1.0)
        && model != 0
        && view != 0
        && q.model == model
        && q.view == view
        && (0.0..=f32::from(MAX_DISTANCE) + HALF).contains(&d)
    {
        // The level getter uses the live scale. Include the union of
        // live and corrected bands even when a threshold hits the cap.
        if far {
            (d + q.pad) / q.ratio.min(1.0)
        } else {
            (d - q.pad).max(0.0) / q.ratio.max(1.0)
        }
    } else {
        d
    }
}

type Level = extern "win64" fn(usize, f32, usize, u32, u32, f32) -> u32;

fn level() -> Level {
    // SAFETY: both verified calls have the same target and argument layout.
    unsafe { std::mem::transmute::<usize, Level>(LEVEL.load(Ordering::Acquire)) }
}

// The view getter reads the authored model, independently of bands().
// Match the contiguous mesh lists used by the title at 0x5579cf7.
// Keep level zero and non-mesh results (including cull) intact.
fn endpoint(view: usize, model: usize, level: u32) -> u32 {
    let q = QUERY.get();
    if q.pad <= 0. || model == 0 || q.model != model || q.view != view || !(1..=2).contains(&level)
    {
        return level;
    }
    // SAFETY: select scoped this exact model to the live tree getter.
    let present =
        |i: u32| unsafe { ((model + 0x50 + 8 * i as usize) as *const usize).read_unaligned() != 0 };
    if !(0..=level).all(present) {
        return level;
    }
    (level + 1..=3)
        .take_while(|&i| present(i))
        .last()
        .unwrap_or(level)
}

pub(super) extern "win64" fn near(
    view: usize,
    d: f32,
    model: usize,
    index: u32,
    flags: u32,
    scale: f32,
) -> u32 {
    let selected = level()(
        view,
        distance(view, model, d, false),
        model,
        index,
        flags,
        scale,
    );
    endpoint(view, model, selected)
}

pub(super) extern "win64" fn far(
    view: usize,
    d: f32,
    model: usize,
    index: u32,
    flags: u32,
    scale: f32,
) -> u32 {
    let selected = level()(
        view,
        distance(view, model, d, true),
        model,
        index,
        flags,
        scale,
    );
    endpoint(view, model, selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selector_retains_the_world_band_when_the_view_moves() {
        for live in [0.7, 0.8, 1.0, 1.5] {
            select(1, 2, DEFAULT, live, || {
                assert_eq!(distance(2, 1, 150., false), 150.);
                assert_eq!(distance(2, 1, 150., true), 150.);
                assert_eq!(endpoint(2, 1, 1), 1);
                0
            });
            select(1, 2, 5., live, || {
                assert!(distance(2, 1, 150., false) / live <= 120.);
                assert!(distance(2, 1, 150., true) / live >= 180.);
                0
            });
        }
    }

    #[test]
    fn nonlinear_ticks_leave_the_terminal_lane_alone() {
        for (slider, expected) in [
            (1., 5.),
            (2., 24.),
            (3., 36.),
            (4., 48.),
            (5., 60.),
            (7., 70.),
            (10., 80.),
        ] {
            let mut ends = Band([100., 125., 150., 500.]);
            let mut widths = Band([5., 5., 20., -1.]);
            widen(&mut ends, &mut widths, 3, target_width(slider));
            assert_eq!(widths.0[0], expected);
            assert_eq!(ends.0[0] - expected * 0.5, 97.5);
            assert_eq!((ends.0[3], widths.0[3]), (500., -1.));
            if slider == DEFAULT {
                assert_eq!(ends.0, [100., 125., 150., 500.]);
                assert_eq!(widths.0, [5., 5., 20., -1.]);
            }
        }
    }

    #[test]
    fn direct_band_fits_near_the_camera_the_terminal_mesh_and_the_cap() {
        for (end, width, terminal, start, finish) in [
            (5., 2.5, 100., 0., 43.75),
            (100., 5., 120., 57.5, 110.),
            (495., 5., 9998., 452.5, 500.),
            (120., 20., 400., 70., 150.),
        ] {
            let mut ends = Band([end, terminal, 0., 0.]);
            let mut widths = Band([width, -1., 0., 0.]);
            widen(&mut ends, &mut widths, 1, target_width(10.));
            assert_eq!(ends.0[0], finish);
            assert_eq!(ends.0[0] - widths.0[0], start);
            assert_eq!((ends.0[1], widths.0[1]), (terminal, -1.));
        }
    }

    #[test]
    fn view_padding_tracks_the_scoped_model_and_restores_nested_calls() {
        select(1, 2, 10., 1., || {
            assert_eq!(distance(2, 1, 120., false), 80.);
            assert_eq!(distance(2, 1, 120., true), 160.);
            assert_eq!(distance(2, 1, 4., false), 0.);
            assert_eq!(distance(3, 1, 120., true), 120.);
            assert_eq!(distance(2, 3, 120., true), 120.);
            select(0, 2, 10., 1., || {
                assert_eq!(distance(2, 1, 120., true), 120.);
                0
            });
            assert_eq!(distance(2, 1, 120., false), 80.);
            0
        });
        assert_eq!(distance(2, 1, 120., false), 120.);
    }
}

#[test]
fn first_to_last_keeps_the_first_fade_and_terminal_cutoff() {
    for last in 1..=3 {
        let mut ends = Band([130., 190., 300., 500.]);
        let mut widths = Band([40., 25., 20., -1.]);
        let before = (ends.0, widths.0);
        endpoints(&mut ends, &mut widths, last);
        assert_eq!((ends.0[0], widths.0[0]), (130., 40.));
        for i in 1..last {
            assert_eq!(ends.0[i], 130.);
            assert_eq!(widths.0[i].to_bits(), (-0.0f32).to_bits());
        }
        assert_eq!(ends.0[last..], before.0[last..]);
        assert_eq!(widths.0[last..], before.1[last..]);
    }
}

#[test]
fn secondary_views_keep_their_own_mesh_range_and_endpoints() {
    let mut data = [0usize; 14];
    data[10..=13].fill(1);
    let model = data.as_ptr() as usize;
    for id in [10, 22, 35, 47, 83, u32::MAX] {
        let header = [0, 0, id];
        let view = header.as_ptr() as usize;
        for slider in [1., 2., 5., 10.] {
            // SAFETY: the synthetic view spans the ID field.
            let multiplier = unsafe { super::view_multiplier(view, slider) };
            let active = id == 35 && slider > DEFAULT;
            assert_eq!(multiplier, if active { slider } else { DEFAULT });
            select(model, view, multiplier, 0.8, || {
                for level in [1, 2] {
                    assert_eq!(endpoint(view, model, level), if active { 3 } else { level });
                }
                for far in [false, true] {
                    assert_eq!(distance(view, model, 100., far) != 100., active);
                }
                0
            });
        }
    }
    // SAFETY: a missing view always takes the stock path.
    assert_eq!(unsafe { super::view_multiplier(0, 10.) }, DEFAULT);
}

#[test]
fn direct_query_stops_at_missing_mesh_and_preserves_cull() {
    for last in 1..=3 {
        let mut data = [0usize; 14];
        data[10..=10 + last].fill(1);
        let model = data.as_ptr() as usize;
        select(model, 12, 3., 1., || {
            assert_eq!(endpoint(12, model, 0), 0);
            assert_eq!(endpoint(12, model, 1), last as u32);
            assert_eq!(endpoint(12, model, 4), 4);
            assert_eq!(endpoint(11, model, 1), 1);
            0
        });
        select(model, 12, 1., 1., || {
            assert_eq!(endpoint(12, model, 1), 1);
            0
        });
    }
}
