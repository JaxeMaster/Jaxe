//! Apply vehicle height before camera publication and lens scaling at the viewport.
//! The camera keeps its own lens, including any transient aim or impact response.
//! Viewport layout reference: skuza-oss/vodka#2541 (bfe5806), build 1.0.2.1.

use jaxe_game::settings::Target;
use jaxe_loader::callhook::{self, Regs};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

const RETAIL: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
// The director builds a fresh stack pose and passes it to the publisher.
// It computes motion and copies that pose into the active camera before
// the viewport builder makes its own copy. Only move the source pose.
const PUBLISH_CALL: usize = 0x00c6_cb20;
const PUBLISH_CAMERA: usize = 0x00f5_1cb0;
const VIEWPORT_CALL: usize = 0x04a2_484c;
const VALIDATE_VIEW: usize = 0x04a2_48b0;
const VERTICAL_DEGREES: usize = 0x50;
// The fourth row of the packed viewport transform contains x, y, z and
// the two cell indices. Z is in metres, independent of the XY cells.
const EYE_Z: usize = 0x38;
static FOOT: AtomicU32 = AtomicU32::new(0);
static VEHICLE: AtomicU32 = AtomicU32::new(0);
static FIRST: AtomicU32 = AtomicU32::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(0);
static CHOICE: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
static ACTIVE: OnceLock<Camera> = OnceLock::new();

struct Camera {
    base: usize,
    fallback: f32,
}

fn requested() -> Option<f32> {
    let v = f32::from_bits(CHOICE.load(Ordering::Relaxed));
    v.is_finite().then_some(v)
}

pub(super) fn global_scale() -> f32 {
    requested().unwrap_or_else(|| ACTIVE.get().map_or(1.0, |camera| camera.fallback))
}

pub(super) fn available() -> bool {
    ACTIVE.get().is_some()
}

pub(super) fn ask(value: Option<f64>) {
    let v = value
        .filter(|v| v.is_finite())
        .map_or(f32::NAN, |v| v.clamp(0.8, 2.0) as f32);
    CHOICE.store(v.to_bits(), Ordering::Relaxed);
}

pub(super) fn set_override(target: Target, value: Option<f64>) {
    // Zero is outside the lens range and is also the neutral height.
    let slot = match target {
        Target::FootFov => &FOOT,
        Target::VehicleFov => &VEHICLE,
        Target::FirstPersonFov => &FIRST,
        Target::VehicleHeight => &HEIGHT,
        _ => return,
    };
    let range = if target == Target::VehicleHeight {
        -0.3..=0.5
    } else {
        0.8..=2.0
    };
    let value = value.filter(|v| range.contains(v)).unwrap_or_default() as f32;
    slot.store(value.to_bits(), Ordering::Relaxed);
}

#[derive(Default, Clone, Copy)]
struct Overrides {
    foot: f32,
    vehicle: f32,
    first: f32,
    height: f32,
}

impl Overrides {
    fn load() -> Self {
        let read = |slot: &AtomicU32| f32::from_bits(slot.load(Ordering::Relaxed));
        Self {
            foot: read(&FOOT),
            vehicle: read(&VEHICLE),
            first: read(&FIRST),
            height: read(&HEIGHT),
        }
    }

    fn needs_vehicle(self) -> bool {
        self.foot != 0.0 || self.vehicle != 0.0 || self.height != 0.0
    }

    fn active(self) -> bool {
        self.first != 0.0 || self.needs_vehicle()
    }

    fn view(self, global: f32, first: bool, vehicle: bool) -> (f32, f32) {
        let (scale, height) = if first {
            (self.first, 0.0)
        } else if vehicle {
            (self.vehicle, self.height)
        } else {
            (self.foot, 0.0)
        };
        (if scale == 0.0 { global } else { scale }, height)
    }
}

pub(super) fn status() -> String {
    ACTIVE.get().map_or_else(String::new, |camera| {
        format!("FOV ×{:.2}", requested().unwrap_or(camera.fallback))
    })
}

// Scaling the visible height at unit distance keeps the title's zoom ratios.
// Leave tight scopes alone and blend the multiplier in up to a normal view.
fn vertical(native: f32, scale: f32) -> f32 {
    if scale == 1.0
        || native <= 20.0
        || !(0.0..130.0).contains(&native)
        || !(0.5..=2.0).contains(&scale)
    {
        return native;
    }
    let weight = ((native - 20.0) / 30.0).min(1.0);
    let extent = (native.to_radians() * 0.5).tan() * (1.0 + weight * (scale - 1.0));
    (2.0 * extent.atan()).to_degrees().min(130.0)
}

// SAFETY: base is the supported image with the gameplay director active.
unsafe fn gameplay_view(base: usize, overrides: Overrides, global: f32) -> (f32, f32) {
    // SAFETY: both callbacks check the director before consulting the seat.
    unsafe {
        let first = overrides.active()
            && (crate::firstperson::selected()
                || crate::mousehook::first_person_aim_in(base));
        let vehicle =
            !first && overrides.needs_vehicle() && crate::mousehook::player_in_vehicle(base);
        overrides.view(global, first, vehicle)
    }
}

unsafe extern "C" fn publish_height(regs: *mut Regs) {
    let Some(camera) = ACTIVE.get() else { return };
    let overrides = Overrides::load();
    if overrides.height == 0.0 || crate::benchfly::on() {
        return;
    }
    // SAFETY: the verified call passes the director's writable stack pose
    // in RCX. No pointer into it survives this call.
    unsafe {
        let pose = (*regs).rcx as *mut u8;
        if pose.is_null() || !crate::mousehook::gameplay_camera_in(camera.base) {
            return;
        }
        let (_, height) = gameplay_view(camera.base, overrides, 1.0);
        if height == 0.0 {
            return;
        }
        let native = pose.add(VERTICAL_DEGREES).cast::<f32>().read_unaligned();
        if native > 20.0 && native < 130.0 {
            let z = pose.add(EYE_Z).cast::<f32>();
            let raised = z.read_unaligned() + height;
            if raised.is_finite() {
                z.write_unaligned(raised);
            }
        }
    }
}

unsafe extern "C" fn viewport(regs: *mut Regs) {
    let Some(camera) = ACTIVE.get() else { return };
    // The detached benchmark owns its lens, camera transform and pose checks.
    if crate::benchfly::on() {
        return;
    }
    let global = requested().unwrap_or(camera.fallback);
    let overrides = Overrides::load();
    if global == 1.0 && overrides.first == 0.0 && overrides.foot == 0.0 && overrides.vehicle == 0.0 {
        return;
    }
    // SAFETY: installation checks the full build and the exact viewport call.
    // The title passes its temporary frame as the first argument. No address
    // into the frame is kept after this callback.
    unsafe {
        let frame = (*regs).rcx as *mut u8;
        if frame.is_null() || !crate::mousehook::gameplay_camera_in(camera.base) {
            return;
        }
        let (scale, _) = gameplay_view(camera.base, overrides, global);
        apply_lens(frame, scale);
    }
}

// SAFETY: frame is the writable temporary passed to the verified viewport call.
unsafe fn apply_lens(frame: *mut u8, scale: f32) {
    // SAFETY: only the temporary lens changes here. Its eye already
    // includes the published height, so never add the offset again.
    unsafe {
        let lens = frame.add(VERTICAL_DEGREES).cast::<f32>();
        let native = lens.read_unaligned();
        let adjusted = vertical(native, scale);
        if native.to_bits() != adjusted.to_bits() {
            lens.write_unaligned(adjusted);
        }
    }
}

/// # Safety
/// The original image identified by hash is mapped at base. No title thread runs yet.
pub unsafe fn install(hash: &str, base: usize, fallback: Option<f64>) -> bool {
    if requested().is_none() && !Overrides::load().active() {
        return false;
    }
    if !hash.eq_ignore_ascii_case(RETAIL) || base == 0 || available() {
        tracing::warn!("camera multiplier unavailable on this build");
        return false;
    }
    // SAFETY: the verified image above and the caller's startup guarantee.
    // redirect_call also verifies the destination before changing anything.
    if let Err(error) =
        unsafe { callhook::redirect_call(base + VIEWPORT_CALL, base + VALIDATE_VIEW, viewport) }
    {
        tracing::warn!(%error, "camera multiplier unavailable");
        return false;
    }
    // SAFETY: same startup guarantee. Both callbacks stay inert until
    // ACTIVE is set, including if this second redirect fails.
    if let Err(error) =
        unsafe { callhook::redirect_call(base + PUBLISH_CALL, base + PUBLISH_CAMERA, publish_height) }
    {
        tracing::warn!(%error, "camera height unavailable");
        return false;
    }
    let fallback = fallback.filter(|v| (0.5..=2.0).contains(v)).unwrap_or(1.0) as f32;
    ACTIVE.set(Camera { base, fallback }).is_ok()
}

#[cfg(test)]
pub(crate) fn test_camera(fallback: f32) -> impl Fn(f32) -> f32 {
    // This fixture runs only in the isolated menu test child.
    // SAFETY: an unsupported build must be rejected before using the image.
    assert!(!unsafe { install("unknown", 1, None) });
    assert!(!available());
    let base = crate::mousehook::test_gameplay_image();
    ACTIVE.set(Camera { base, fallback }).ok().unwrap();
    |native| {
        let mut frame = [0u8; VERTICAL_DEGREES + 4];
        frame[VERTICAL_DEGREES..].copy_from_slice(&native.to_ne_bytes());
        // SAFETY: Regs contains only integers. The temporary frame includes the
        // full lens field and the synthetic image stays alive in the child.
        unsafe {
            let mut regs: Regs = std::mem::zeroed();
            regs.rcx = frame.as_mut_ptr() as u64;
            viewport(&mut regs);
        }
        f32::from_ne_bytes(frame[VERTICAL_DEGREES..].try_into().unwrap())
    }
}

/// Only for the isolated driver test, while its seat and director are live.
#[cfg(test)]
pub(crate) unsafe fn test_vehicle_view(base: usize) -> impl Fn() -> (f32, f32) {
    ACTIVE.set(Camera { base, fallback: 1.0 }).ok().unwrap();
    || {
        let mut frame = [0.0_f32; VERTICAL_DEGREES / 4 + 1];
        frame[VERTICAL_DEGREES / 4] = 50.0;
        frame[EYE_Z / 4] = 10.0;
        // SAFETY: the isolated process owns the camera image and this frame.
        unsafe {
            let mut regs: Regs = std::mem::zeroed();
            let mut source = frame;
            regs.rcx = source.as_mut_ptr() as u64;
            publish_height(&mut regs);
            let active = source;
            frame = active;
            regs.rcx = frame.as_mut_ptr() as u64;
            viewport(&mut regs);
            assert_eq!(active[EYE_Z / 4], frame[EYE_Z / 4], "active and viewport eye");
            assert_eq!(active[VERTICAL_DEGREES / 4], 50.0);
        }
        (frame[VERTICAL_DEGREES / 4], frame[EYE_Z / 4])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_lens_preserves_the_published_eye() {
        let settings = Overrides {
            foot: 0.8,
            vehicle: 1.2,
            first: 1.4,
            height: 0.3,
        };
        for (first, vehicle, scale, height) in [
            (false, false, 0.8, 0.0),
            (false, true, 1.2, 0.3),
            (true, false, 1.4, 0.0),
            (true, true, 1.4, 0.0),
        ] {
            let view = settings.view(1.1, first, vehicle);
            assert_eq!(view, (scale, height));
            for native in [15.0_f32, 50.0] {
                let mut frame = [0x55; VERTICAL_DEGREES + 4];
                frame[EYE_Z..EYE_Z + 4].copy_from_slice(&12.0_f32.to_ne_bytes());
                frame[VERTICAL_DEGREES..].copy_from_slice(&native.to_ne_bytes());
                let mut expected = frame;
                if native > 20.0 {
                    expected[VERTICAL_DEGREES..]
                        .copy_from_slice(&vertical(native, scale).to_ne_bytes());
                }
                // SAFETY: this fixture covers the entire transform and lens.
                unsafe { apply_lens(frame.as_mut_ptr(), view.0) };
                assert_eq!(
                    frame, expected,
                    "orientation, cell and clip planes must be untouched"
                );
            }
        }
        assert_eq!(Overrides::default().view(1.1, false, true), (1.1, 0.0));
    }

    #[test]
    fn scopes_reset_and_bad_lenses_pass_through() {
        for original in [0.0, 15.0, 20.0, 135.0, f32::INFINITY, f32::NAN] {
            assert_eq!(vertical(original, 1.25).to_bits(), original.to_bits());
        }
        for original in [25.0, 44.0, 50.0, 90.0] {
            assert_eq!(vertical(original, 1.0), original);
            assert!(vertical(original, 1.25) > original);
            assert!(vertical(original, 0.8) < original);
        }
        assert_eq!(vertical(125.0, 2.0), 130.0);
        let half = |f: f32| (f.to_radians() / 2.0).tan();
        assert!((half(vertical(50.0, 1.25)) / half(50.0) - 1.25).abs() < 0.00001);
    }
}
