//! Experimental per-draw shading for RX 6000. The caller restores 1x1 before
//! any other command, including indirect draws and UI, can inherit this rate.
use super::{DEPTH_WRITE, HostList, Quad, State, This};
use std::sync::atomic::{AtomicU8, Ordering};
use windows::Win32::Graphics::Direct3D12::*;

static MODE: AtomicU8 = AtomicU8::new(0);

fn select(request: &str, rdna2: bool, supported: bool) -> u8 {
    if !rdna2 || !supported {
        return 0;
    }
    match request.trim() {
        "1" | "2x1" => 1,
        "2" | "2x2" => 2,
        _ => 0,
    }
}

pub(crate) fn init(device: &ID3D12Device, rdna2: bool) {
    let request = std::env::var("JAXE_VRS").unwrap_or_default();
    let automatic = (request.is_empty() || request.eq_ignore_ascii_case("auto"))
        && crate::cardmem::rx6000::enabled();
    if !rdna2 || (!automatic && request.is_empty()) {
        return;
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS6::default();
    // SAFETY: the feature id, data structure and size agree.
    let supported = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS6,
            (&raw mut options).cast(),
            std::mem::size_of_val(&options) as u32,
        )
    }
    .is_ok()
        && options.VariableShadingRateTier.0 >= D3D12_VARIABLE_SHADING_RATE_TIER_1.0;
    let mode = select(&request, rdna2, supported);
    AUTO.store(automatic && supported, Ordering::Relaxed);
    MODE.store(mode, Ordering::Relaxed);
    tracing::info!(
        mode,
        automatic,
        rdna2,
        supported,
        "JAXE_VRS indexed geometry shading"
    );
}

static AUTO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(all(test, feature = "bench"))]
pub(crate) fn test_auto_mode(enable: bool) -> u8 {
    AUTO.store(enable, Ordering::Relaxed);
    MODE.load(Ordering::Relaxed)
}

// The meter estimates queue occupancy. Require submission backpressure as well
// as long frames, then use a wider recovery threshold to avoid rapid changes.
fn next_mode(mode: u8, streak: &mut u8, busy: f64, ms: f64, stood: f64) -> u8 {
    // Only Auto reaches this point. Losing the meter breaks a sustained
    // run and returns eligible draws to their native shading rate.
    if !busy.is_finite() {
        *streak = 0;
        return 0;
    }
    let change = if mode == 0 {
        busy >= 96.0 && ms >= 28.0 && stood >= 1.0
    } else {
        busy < 85.0 || ms < 21.0 || stood < 0.25
    };
    if !change {
        *streak = 0;
        return mode;
    }
    *streak += 1;
    if *streak >= if mode == 0 { 3 } else { 6 } {
        *streak = 0;
        return 1 - mode;
    }
    mode
}

pub(crate) fn sample(busy: f64, ms: f64, stood: f64) {
    if !AUTO.load(Ordering::Relaxed) {
        return;
    }
    static STREAK: std::sync::Mutex<u8> = std::sync::Mutex::new(0);
    let mut streak = STREAK.lock().unwrap_or_else(|e| e.into_inner());
    let mode = MODE.load(Ordering::Relaxed);
    let next = next_mode(mode, &mut streak, busy, ms, stood);
    if mode != next {
        MODE.store(next, Ordering::Relaxed);
        tracing::info!(next, busy, ms, stood, "RX 6000 automatic VRS changed");
    }
}

#[test]
fn unavailable_queue_load_clears_auto_pressure_and_restores_native_shading() {
    let mut streak = 2;
    assert_eq!(next_mode(0, &mut streak, f64::NAN, 33., 2.), 0);
    assert_eq!(streak, 0);
    assert_eq!(next_mode(0, &mut streak, 100., 33., 2.), 0);
    assert_eq!(next_mode(1, &mut streak, f64::NAN, 33., 2.), 0);
    assert_eq!(streak, 0);
}

#[test]
fn automatic_shading_needs_sustained_gpu_waits() {
    let mut count = 0;
    for _ in 0..5 {
        assert_eq!(next_mode(0, &mut count, 100.0, 33.0, 0.0), 0);
    }
    for _ in 0..2 {
        assert_eq!(next_mode(0, &mut count, 99.0, 33.0, 4.0), 0);
    }
    assert_eq!(next_mode(0, &mut count, 99.0, 33.0, 4.0), 1);
    for _ in 0..5 {
        assert_eq!(next_mode(1, &mut count, 70.0, 17.0, 0.0), 1);
    }
    assert_eq!(next_mode(1, &mut count, 70.0, 17.0, 0.0), 0);
}

#[inline]
pub(super) fn begin(state: &mut State, list: &HostList, indices: u32) -> bool {
    let mode = MODE.load(Ordering::Relaxed);
    if mode == 0
        || indices < 96
        || state.depth == 0
        || state.depth_state != DEPTH_WRITE
        || state.targets.len() < 2
        || state.viewports.len() != 1
        || state.viewports[0].Width < 640.0
        || state.viewports[0].Height < 360.0
    {
        return false;
    }
    let Some(p) = crate::pipeline::host_pipeline(state.pipeline as This) else {
        return false;
    };
    if !p.coarse_geometry || !matches!(state.quad_class(p), Quad::Whole) {
        return false;
    }
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(mode, "JAXE_VRS first eligible indexed draw"));
    let rate = if mode == 1 {
        D3D12_SHADING_RATE_2X1
    } else {
        D3D12_SHADING_RATE_2X2
    };
    // SAFETY: open graphics list on a VRS-capable host. No rate image or combiners.
    unsafe { list.list7.RSSetShadingRate(rate, None) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coarse_shading_requires_explicit_request_and_capable_rdna2() {
        for value in ["", "0", "on", "4x4"] {
            assert_eq!(select(value, true, true), 0);
        }
        for (request, mode) in [("1", 1), ("2x1", 1), ("2", 2), ("2x2", 2)] {
            assert_eq!(select(request, false, true), 0);
            assert_eq!(select(request, true, false), 0);
            assert_eq!(select(request, true, true), mode);
        }
    }
}
