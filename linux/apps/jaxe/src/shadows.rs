//! Directional shadows. Edit the working values in the retail cascade builder,
//! plus the four verified atlas sizing calls during startup.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use jaxe_game::hooks::Shadows;
use jaxe_gpu::d3d12x::{self, SunMaps};
use jaxe_loader::detour::{DetourError, call_site, patch};
use jaxe_game::graphics_settings::{Field, Graphics, Quality, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preset {
    maps: SunMaps,
    long: bool,
}

impl Preset {
    pub(crate) fn from_graphics(settings: &Graphics) -> Self {
        let maps = match settings.sun_shadow_quality {
            Some(Quality::High) => SunMaps::Mixed,
            Some(Quality::Ultra) => SunMaps::Ultra,
            _ => SunMaps::Native,
        };
        Self {
            maps,
            long: settings.shadow_long_shadows == Some(true),
        }
    }

    pub(crate) fn needs_hooks(self) -> bool {
        self.long || self.maps != SunMaps::Native
    }

    /// The sun programs translate under this policy. The title and the precompile
    /// step both set it here, so the step builds the objects the title will use.
    pub(crate) fn configure_translation(self) {
        if self.needs_hooks() {
            d3d12x::configure_sun_maps(self.maps, self.long);
        }
    }

    /// The policy a precompile builds with. The title places the hooks only on the
    /// verified retail executable and stays native on any other, so the step does too.
    pub(crate) fn for_precompile(graphics: &Graphics, exe: &std::path::Path) -> Self {
        let asked = Self::from_graphics(graphics);
        let retail = || {
            let mut hasher = blake3::Hasher::new();
            std::fs::File::open(exe)
                .and_then(|file| hasher.update_reader(file).map(|_| ()))
                .is_ok_and(|()| hasher.finalize().to_hex().eq_ignore_ascii_case(jaxe_game::RETAIL_BLAKE3))
        };
        if asked.needs_hooks() && retail() { asked } else { Self::default() }
    }

    /// What a precompile's stamp records of the policy; none without the hooks.
    pub(crate) fn shader_key(self) -> Option<[u8; 2]> {
        let maps = match self.maps {
            SunMaps::Native => 0,
            SunMaps::Mixed => 1,
            SunMaps::Ultra => 2,
        };
        self.needs_hooks().then_some([maps, u8::from(self.long)])
    }

    pub(crate) fn map_fields(self, fields: &mut [Field]) {
        // The title's High is the Series X base (sizing preset 2). Never pass Ultra
        // through to an unverified sizing policy or stack the title's long flag
        // on top of our outer fit. Absent settings still write nothing.
        for field in fields {
            match field.name {
                "directionalShadowQuality"
                    if field.value != Value::Quality(Quality::Low as i32) =>
                {
                    field.value = Value::Quality(Quality::High as i32);
                }
                "shadowLongShadows" if self.long => field.value = Value::Bool(false),
                _ => {}
            }
        }
    }
}

static PRESET: std::sync::OnceLock<Preset> = std::sync::OnceLock::new();
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static RESOLUTION: AtomicUsize = AtomicUsize::new(0);
static DISABLED: AtomicUsize = AtomicUsize::new(0);

const WIDTH: u32 = jaxe_gpu::d3d12x::SHADOW_TILE;
const _: () = assert!(4 * WIDTH <= 1 << 14);
const TRIM: f32 = 0.13;
const REACH: f32 = 5.;
static SIZE: AtomicUsize = AtomicUsize::new(0);
static LEVELS: AtomicUsize = AtomicUsize::new(0);
static DEPTH: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(0);
static FLAGS: AtomicUsize = AtomicUsize::new(0);
static FIT_ACTIVE: AtomicBool = AtomicBool::new(false);
static DEPTH_FACTOR: f32 = d3d12x::LONG_SHADOW_DEPTH_FACTOR;
static DEEP: AtomicBool = AtomicBool::new(false);

// Only these four callers share the verified 2:1 Series X sizing policy.
// The original helper initializes its two outputs before they are inspected.
type Size = unsafe extern "win64" fn(*mut [u32; 2], u32, u32, u8, *mut u32);
type Levels = unsafe extern "win64" fn(u32) -> u32;

unsafe extern "win64" fn size(
    out: *mut [u32; 2],
    preset: u32,
    alternate: u32,
    slot: u8,
    aux: *mut u32,
) {
    // SAFETY: all four mapped call sites use the same verified signature.
    unsafe {
        let original = std::mem::transmute::<usize, Size>(SIZE.load(Ordering::Acquire));
        original(out, preset, alternate, slot, aux);
        if !AVAILABLE.load(Ordering::Acquire) || preset != 2 || alternate != 0 || slot > 1 {
            return;
        }
        let w = 2048 >> slot;
        if *out != [w, 4 * w] {
            return;
        }
        if !aux.is_null() {
            // Primary keeps its fixed 7. Secondary uses the title's own width helper.
            if slot == 1 {
                let levels = std::mem::transmute::<usize, Levels>(LEVELS.load(Ordering::Acquire));
                *aux = levels(WIDTH);
            }
            tracing::info!(
                slot,
                width = WIDTH,
                height = WIDTH * 4,
                auxiliary = *aux,
                "sun shadow atlas requested"
            );
        }
        *out = [WIDTH, 4 * WIDTH];
    }
}

// At the call following the selector writer, EDI still holds the count.
// Keep the original three, lifting only the separate fourth-cascade restriction.
#[unsafe(naked)]
unsafe extern "win64" fn after_count() {
    core::arch::naked_asm!(
        "cmp byte ptr [rip + {ready}], 0", "je 2f",
        "cmp edi, 3", "jne 2f",
        "mov r10, [rip + {flag}]",
        "cmp byte ptr [r10], 1", "jne 2f",
        "mov byte ptr [r10], 0",
        "2:", "jmp qword ptr [rip + {next}]",
        ready=sym AVAILABLE, flag=sym FLAGS, next=sym NEXT
    );
}

// The fit inputs are world-space boxes. Obtain the horizontal view direction
// from this builder's preceding box, independent of world position and yaw.
thread_local! {
    static PREVIOUS: std::cell::Cell<Option<[f32; 2]>> = const { std::cell::Cell::new(None) };
}

fn centre(lo: &[f32; 4], hi: &[f32; 4]) -> [f32; 2] {
    [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5]
}

fn trim_bounds(lo: &mut [f32; 4], hi: &mut [f32; 4], previous: [f32; 2], sphere: &mut [f32; 4]) {
    let span = [hi[0] - lo[0], hi[1] - lo[1]];
    let mid = centre(lo, hi);
    let dx = mid[0] - previous[0];
    let dy = mid[1] - previous[1];
    let distance = dx.hypot(dy);
    if !span.iter().all(|d| d.is_finite() && *d > 0.) || !(0.1..500.).contains(&distance) {
        return;
    }
    // The title builds its light-space containment box from the sphere,
    // separately from the copies passed to the projection builder. Keep the
    // native ratio of caster radius to padded projection width. Otherwise
    // C3 discards objects in a region C2 cannot actually rasterize.
    if !sphere.iter().all(|v| v.is_finite()) || sphere[3] <= 0. {
        return;
    }
    // Retain the forward edge. Clamp the inset on wider fits so that
    // this never removes more than a quarter of the original width.
    let trim = (1.0 - 155.412 / span[0].min(span[1])).clamp(0.0, 0.25);
    let shift = span[0].min(span[1]) * trim * 0.5 / distance;
    for i in 0..2 {
        let inset = span[i] * (trim * 0.5);
        let bias = (mid[i] - previous[i]) * shift;
        sphere[i] += bias;
        lo[i] += inset + bias;
        hi[i] += bias - inset;
    }
    sphere[3] *= 1. - trim;
}

extern "win64" fn fit_middle(
    lo: &mut [f32; 4],
    hi: &mut [f32; 4],
    index: usize,
    sphere: &mut [f32; 4],
) {
    if index == 1 {
        PREVIOUS.set(Some(centre(lo, hi)));
        return;
    }
    let Some(previous) = PREVIOUS.take() else {
        return;
    };
    trim_bounds(lo, hi, previous, sphere);
}

// Preserve all original arguments including the stack arguments. The ninth is
// the address of the fit's broadcast half-depth. Only lane zero feeds the fit.
#[unsafe(naked)]
unsafe extern "win64" fn before_depth() {
    core::arch::naked_asm!(
        // At +97e579 the two by-reference inputs are distinct local float4s.
        // Observe C1, adjust C2 only. Preserve the integer arguments,
        // reserve Win64 home space and maintain 16-byte call alignment.
        "cmp r12, 1", "jne 4f", "cmp r13, 4", "jne 2f", "jmp 5f",
        "4:", "cmp r12, 2", "jne 3f", "cmp r13, 8", "jne 2f", "5:",
        "cmp byte ptr [rip + {fit_active}], 0", "je 2f",
        "lea r10, [rsp + 0x3c8]", "cmp r8, r10", "jne 2f",
        "lea r10, [rsp + 0x3b8]", "cmp r9, r10", "jne 2f",
        "push rcx", "push rdx", "push r8", "push r9",
        // The fit sphere lives at caller RSP+0x290. Account for the return
        // address and four saved registers. +0x97e657 reads it after the fit.
        "mov rcx, r8", "mov rdx, r9", "mov r8, r12", "lea r9, [rsp + 0x2b8]",
        "sub rsp, 40", "call {middle}",
        "add rsp, 40", "pop r9", "pop r8", "pop rdx", "pop rcx", "jmp 2f",
        "3:", "cmp r12, 3", "jne 2f", "cmp r13, 12", "jne 2f",
        "cmp byte ptr [rip + {active}], 0", "je 2f",
        "lea r10, [rsp + 0x388]", "cmp [rsp + 0x48], r10", "jne 2f",
        "vmovss xmm4, dword ptr [r10]",
        "vmulss xmm4, xmm4, dword ptr [rip + {factor}]",
        "vmovss dword ptr [r10], xmm4",
        "2:", "jmp qword ptr [rip + {next}]",
        middle=sym fit_middle, fit_active=sym FIT_ACTIVE, active=sym DEEP, factor=sym DEPTH_FACTOR, next=sym DEPTH
    );
}

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
struct Fit {
    middle: bool,
    outer: bool,
}

fn fit_planes(planes: &mut [[f32; 4]; 4], preset: Preset) -> Fit {
    let v = planes.map(|p| p[0]);
    if !v.iter().all(|x| x.is_finite() && *x > 0.)
        || !v.windows(2).all(|p| p[0] < p[1])
        || *planes != v.map(|d| [d; 4])
    {
        return Fit::default();
    }
    let outer = preset.long && v[3] * REACH < 2000.;
    if outer {
        planes[3] = [v[3] * REACH; 4];
    }
    // Fit C2 even with Long Shadows off, but never let a transition
    // cross the next cascade on a shorter or unusual camera.
    let middle = preset.maps != SunMaps::Native && v[2] * 3.10 < planes[3][0];
    if middle {
        planes[2] = [v[2] * 3.10; 4];
        planes[1] = [v[1] * 2.; 4];
    }
    Fit { middle, outer }
}

type Resolution = extern "win64" fn() -> u32;
type Disabled = extern "win64" fn(u32) -> u8;

// Tail jumps retain the title's return address and Win64 home space.
// The +8 in each stack offset accounts for the call's return address.
#[unsafe(naked)]
unsafe extern "win64" fn before_fit() -> u32 {
    core::arch::naked_asm!("lea rcx, [rsp + 0x188]", "jmp {}", sym fit);
}

unsafe extern "win64" fn fit(planes: *mut [[f32; 4]; 4]) -> u32 {
    // SAFETY: place publishes the verified no-argument getter first.
    let original =
        unsafe { std::mem::transmute::<usize, Resolution>(RESOLUTION.load(Ordering::Acquire)) };
    let result = original();
    // SAFETY: frame +180 through +1bf contains the four far split planes.
    let planes = unsafe { &mut *planes };
    let mut preset = PRESET.get().copied().unwrap_or_default();
    if result != WIDTH {
        preset.maps = SunMaps::Native;
    }
    let applied = if AVAILABLE.load(Ordering::Acquire) {
        fit_planes(planes, preset)
    } else {
        Fit::default()
    };
    FIT_ACTIVE.store(applied.middle, Ordering::Release);
    DEEP.store(applied.outer, Ordering::Release);
    d3d12x::set_sun_fit(applied.middle, applied.outer);
    result
}

#[unsafe(naked)]
unsafe extern "win64" fn before_publish(_mode: u32) -> u8 {
    core::arch::naked_asm!("mov rdx, rsi", "lea r8, [rsp + 0xe8]", "jmp {}", sym publish);
}

unsafe extern "win64" fn publish(mode: u32, record: *mut u8, selector: *mut i32) -> u8 {
    // SAFETY: the retail mode predicate takes ECX and returns AL.
    let original =
        unsafe { std::mem::transmute::<usize, Disabled>(DISABLED.load(Ordering::Acquire)) };
    let disabled = original(mode);
    if AVAILABLE.load(Ordering::Acquire) && disabled == 0 {
        let fit = Fit {
            middle: FIT_ACTIVE.load(Ordering::Acquire),
            outer: DEEP.load(Ordering::Acquire),
        };
        // SAFETY: the title owns the aligned record through the outer cutoff.
        unsafe { adjust(record, selector, fit) };
    }
    disabled
}

// The title rejects small casters by squared projected size. Compensate
// each enlarged cascade independently and match distant detail to C2.
unsafe fn adjust(record: *mut u8, selector: *mut i32, fit: Fit) {
    // SAFETY: the mapped publication site supplies the record and selector.
    unsafe {
        if !matches!(*selector, 3 | 4) {
            return;
        }
        let inner = record.add(0x2EB0).cast::<f32>();
        if fit.middle {
            let effective = 3.10 * (1. - TRIM);
            *inner /= effective * effective;
        }
        if fit.outer {
            let outer = record.add(0x2EB4).cast::<f32>();
            let w2 = *record.add(0x2DAC).cast::<f32>();
            let w3 = *record.add(0x2DBC).cast::<f32>();
            if (*outer).is_finite() && *outer > 0. {
                *outer /= REACH * REACH;
                if w2 > 0. && w3 > w2 && w2.is_finite() && w3.is_finite() {
                    let target = *inner * (w3 / w2).powi(2);
                    if target > 0. && target < *outer {
                        *outer = target;
                    }
                }
            }
            *selector = 4;
        }
    }
}

/// # Safety
/// The mapped retail image passed the hook table checks. No title thread is running.
pub(crate) unsafe fn place(base: usize, sites: Shadows, preset: Preset) -> Result<(), DetourError> {
    RESOLUTION.store(base + sites.fit.target(), Ordering::Release);
    DISABLED.store(base + sites.publish.target(), Ordering::Release);
    SIZE.store(base + sites.sizing[0].target(), Ordering::Release);
    LEVELS.store(base + sites.levels.target(), Ordering::Release);
    DEPTH.store(base + sites.depth.target(), Ordering::Release);
    NEXT.store(base + sites.restriction.target(), Ordering::Release);
    FLAGS.store(base + 0x84D_DF24, Ordering::Release);
    // SAFETY: the title is idle and the full hook table was checked. Until
    // all calls have been redirected, every shim forwards the original.
    unsafe {
        if preset.maps != SunMaps::Native {
            for site in sites.sizing {
                call_site(base + site.rva, site.bytes, size as *const () as usize)?;
            }
        }
        call_site(
            base + sites.depth.rva,
            sites.depth.bytes,
            before_depth as *const () as usize,
        )?;
        // The restriction writer runs inside the resolution getter, before
        // fit_planes. It must not depend on the previous frame's depth flag.
        if preset.long {
            call_site(
                base + sites.restriction.rva,
                sites.restriction.bytes,
                after_count as *const () as usize,
            )?;
        }
        call_site(
            base + sites.fit.rva,
            sites.fit.bytes,
            before_fit as *const () as usize,
        )?;
        call_site(
            base + sites.publish.rva,
            sites.publish.bytes,
            before_publish as *const () as usize,
        )?;
    }
    PRESET.set(preset).expect("sun shadows already installed");
    preset.configure_translation();
    AVAILABLE.store(true, Ordering::Release);
    Ok(())
}

/// The title takes the smaller of what the scene asks for and its own maximum, and never fewer than two. Only that
/// maximum changes, so the count is one it chooses itself. Left out with [`Preset::needs_hooks`]: those fit the third
/// and fourth cascade, which would then be missing.
///
/// # Safety
/// As [`place`].
pub(crate) unsafe fn limit_cascades(base: usize, (at, code): (usize, &[u8; 6]), most: u32) -> Result<(), DetourError> {
    // `mov ecx, most` ; `nop`, for `mov ecx, [rip + maximum]`.
    let mut new = [0xB9, 0, 0, 0, 0, 0x90];
    new[1..5].copy_from_slice(&most.to_le_bytes());
    // SAFETY: the caller's.
    unsafe { patch(base + at, code, &new) }
}

pub(crate) unsafe fn small_light_occlusion(base: usize, size: usize) -> anyhow::Result<()> {
    const MESH: usize = 0x022_7afd;
    const BOX: usize = 0x022_90b3;
    const MESH_TEST: [u8; 13] = [0xc4, 0xe2, 0x79, 0x17, 0xc0, 0x0f, 0x95, 0xc0, 0xe9, 0x67, 0xfd, 0xff, 0xff];
    const BOX_TEST: [u8; 13] = [0xc4, 0xe2, 0x79, 0x17, 0xc0, 0x0f, 0x95, 0xc0, 0xe9, 0x79, 0xfd, 0xff, 0xff];
    for (at, expected) in [(MESH, MESH_TEST), (BOX, BOX_TEST)] {
        if at + expected.len() > size || unsafe { ((base + at) as *const [u8; 13]).read() } != expected {
            anyhow::bail!("Small light visibility: unexpected code at +{at:#x}");
        }
    }
    const SET_ZERO: u8 = 0x94;
    unsafe {
        jaxe_linux::mem::patch_reporting(base + MESH + 6, BOX - MESH + 1, |code| {
            code[0] = SET_ZERO;
            code[BOX - MESH] = SET_ZERO;
        })?;
    }
    tracing::info!("Small light visibility: mesh and box tests enabled");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_precompile_for_another_executable_keeps_the_native_sun_programs() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("game.exe");
        std::fs::write(&exe, b"not the retail build").unwrap();
        let graphics = Graphics {
            sun_shadow_quality: Some(Quality::Ultra),
            shadow_long_shadows: Some(true),
            ..Graphics::default()
        };
        assert!(Preset::from_graphics(&graphics).needs_hooks());
        assert_eq!(Preset::for_precompile(&graphics, &exe), Preset::default());
        assert_eq!(Preset::for_precompile(&graphics, &dir.path().join("missing.exe")), Preset::default());
    }

    #[test]
    fn a_limit_caps_the_count_the_title_chooses() {
        // The title's choice at +0x9806be, its maximum in the page, then `mov eax, edi` ; `ret`.
        let load = [0x8B, 0x0D, 0x17, 0, 0, 0];
        let mut code = [0xCC; 48];
        let title = [&[0x57, 0x89, 0xC8, 0xBF, 2, 0, 0, 0][..], &load, &[
            0x39, 0xC8, 0x0F, 0x4C, 0xC8, 0x83, 0xF8, 0x02, 0x0F, 0x4D, 0xF9, 0x89, 0xF8, 0x5F, 0xC3,
        ]].concat();
        code[..title.len()].copy_from_slice(&title);
        code[14 + 0x17..][..4].copy_from_slice(&4u32.to_le_bytes());
        let base = jaxe_linux::mem::code(&code).unwrap().as_ptr() as usize;
        // SAFETY: the code above, which only this test runs.
        let count = |asked| unsafe { std::mem::transmute::<usize, extern "win64" fn(u32) -> u32>(base) }(asked);
        assert_eq!([1, 2, 3, 4, 5].map(count), [2, 2, 3, 4, 4]);
        // SAFETY: as above.
        unsafe { limit_cascades(base, (8, &load), 2) }.unwrap();
        assert_eq!([1, 2, 3, 4, 5].map(count), [2; 5]);
    }

    #[test]
    fn only_explicit_enhanced_quality_changes_map_layout() {
        let mut settings = Graphics { local_shadow_quality: Some(Quality::Ultra), ..Graphics::default() };
        for (quality, maps, native) in [
            (None, SunMaps::Native, None),
            (Some(Quality::Low), SunMaps::Native, Some(0)),
            (Some(Quality::Medium), SunMaps::Native, Some(2)),
            (Some(Quality::High), SunMaps::Mixed, Some(2)),
            (Some(Quality::Ultra), SunMaps::Ultra, Some(2)),
        ] {
            settings.sun_shadow_quality = quality;
            for long in [false, true] {
                settings.shadow_long_shadows = Some(long);
                let preset = Preset::from_graphics(&settings);
                assert_eq!(preset, Preset { maps, long });
                let mut fields = settings.fields();
                preset.map_fields(&mut fields);
                let get = |name| fields.iter().find(|f| f.name == name).map(|f| f.value);
                assert_eq!(get("directionalShadowQuality"), native.map(Value::Quality));
                assert_eq!(get("localShadowQuality"), Some(Value::Quality(3)));
                assert_eq!(get("shadowLongShadows"), Some(Value::Bool(false)));
            }
        }
    }

    #[test]
    fn quality_and_long_distance_move_independent_planes() {
        for maps in [SunMaps::Native, SunMaps::Mixed, SunMaps::Ultra] {
            for long in [false, true] {
                let mut planes = [3.5, 11., 40., 159.].map(|v| [v; 4]);
                let applied = fit_planes(&mut planes, Preset { maps, long });
                let enhanced = maps != SunMaps::Native;
                assert_eq!(
                    applied,
                    Fit {
                        middle: enhanced,
                        outer: long
                    }
                );
                assert_eq!(planes[0], [3.5; 4]);
                assert_eq!(planes[1], [if enhanced { 22. } else { 11. }; 4]);
                assert_eq!(planes[2], [if enhanced { 124. } else { 40. }; 4]);
                assert_eq!(planes[3], [if long { 795. } else { 159. }; 4]);
            }
        }
    }

    #[test]
    fn reject_invalid_or_overlapping_cameras() {
        let preset = Preset {
            maps: SunMaps::Mixed,
            long: false,
        };
        let mut planes = [3., 10., 50., 120.].map(|v| [v; 4]);
        let original = planes;
        assert_eq!(fit_planes(&mut planes, preset), Fit::default());
        assert_eq!(planes, original);
        for far in [[50.; 4], [159., 159., 159., 158.], [f32::INFINITY; 4]] {
            planes[3] = far;
            let original = planes;
            assert_eq!(
                fit_planes(
                    &mut planes,
                    Preset {
                        long: true,
                        ..preset
                    }
                ),
                Fit::default()
            );
            assert_eq!(planes, original);
        }
    }

    #[test]
    fn caster_cutoffs_and_fourth_selector_follow_only_their_own_fit() {
        for start in [2, 3, 4] {
            for middle in [false, true] {
                for outer in [false, true] {
                    let mut record = [0f32; 0x2EB8 / 4];
                    record[0x2DAC / 4] = 40.;
                    record[0x2DBC / 4] = 200.;
                    record[0x2EB0 / 4] = 0.01;
                    record[0x2EB4 / 4] = 50.;
                    let mut count = start;
                    // SAFETY: local aligned storage through the last cutoff.
                    unsafe {
                        adjust(
                            record.as_mut_ptr().cast(),
                            &mut count,
                            Fit { middle, outer },
                        )
                    };
                    let c2 = record[0x2EB0 / 4];
                    let c3 = record[0x2EB4 / 4];
                    assert_eq!(c2 < 0.01, middle && start >= 3);
                    assert_eq!(count, if outer && start >= 3 { 4 } else { start });
                    assert_eq!(c3, if outer && start >= 3 { c2 * 25. } else { 50. });
                }
            }
        }
    }

    #[test]
    fn fit_keeps_the_forward_edge_and_light_depth() {
        let mut lo = [-100., -100., -90., 1.];
        let mut hi = [100., 100., 110., 2.];
        let mut sphere = [0., 0., 10., 98.];
        trim_bounds(&mut lo, &mut hi, [-40., 0.], &mut sphere);
        assert!((centre(&lo, &hi)[0] - sphere[0]).abs() < 1e-5);
        assert!((sphere[3] / (hi[0] - lo[0]) - 0.49).abs() < 1e-6);
        assert_eq!(sphere[2], 10.);
        assert_eq!(hi[0], 100.);
        assert!((hi[0] - lo[0] - 155.412).abs() < 0.001);
        assert_eq!(lo[1], -hi[1]);
        assert_eq!(lo[2..], [-90., 1.]);
        assert_eq!(hi[2..], [110., 2.]);
    }

    #[test]
    fn caster_fit_tracks_diagonal_and_untrimmed_projections() {
        for width in [151.957, 175.7215, 264.] {
            let r = width * 0.5;
            let mut lo = [-2050. - r, -5300. - r, -50., 0.];
            let mut hi = [-2050. + r, -5300. + r, 100., width];
            let mut sphere = [-2050., -5300., 25., r * 0.98855];
            let original = (lo, hi, sphere);
            trim_bounds(&mut lo, &mut hi, [-2080., -5340.], &mut sphere);
            if width < 155.412 {
                assert_eq!((lo, hi, sphere), original);
            }
            for (i, mid) in centre(&lo, &hi).into_iter().enumerate() {
                assert!((mid - sphere[i]).abs() < 0.001);
                assert!(sphere[i] - sphere[3] > lo[i]);
                assert!(sphere[i] + sphere[3] < hi[i]);
                assert!((sphere[3] / (hi[i] - lo[i]) - 0.494275).abs() < 1e-5);
            }
            assert_eq!(sphere[2], 25.);
        }
    }

    #[test]
    fn invalid_caster_radius_leaves_both_inputs_alone() {
        let mut lo = [-100., -100., -90., 1.];
        let mut hi = [100., 100., 110., 2.];
        let mut sphere = [0., 0., 10., 0.];
        let original = (lo, hi, sphere);
        trim_bounds(&mut lo, &mut hi, [-40., 0.], &mut sphere);
        assert_eq!((lo, hi, sphere), original);
    }
}
