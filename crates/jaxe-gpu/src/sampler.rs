//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        // `JAXE_ANISOTROPY_ALL=1`: trilinear samplers (linear in, out and between mips, no comparison or
        // min/max reduction) filter anisotropically too, as a driver's forced 16x does: ground, roads and walls
        // seen at a flat angle stay sharp. Point, comparison (shadow) and reduction samplers stay as they are.
        let forced = anisotropy_all()
            && anisotropy_floor().is_some()
            && self.mag == 1
            && self.min == 1
            && self.mip == 2
            && self.mode == 0
            && !(2..=7).contains(&self.compare);
        let aniso = self.mag >= 2 || self.min >= 2 || forced;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: crate::barriers::legacy::filter(D3D12_FILTER((reduction << 7 | filter) as i32)),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                raised(self.anisotropy.clamp(if forced { 2 } else { 1 }, 16), true, anisotropy_floor())
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// The host's level bias for the console description's two, its LOD bias
/// (word 11) and its secondary LOD bias (word 12): their sum, within what
/// the host takes.
///
/// The console's sampler has both: `LOD_BIAS` (bits 0-13 of word 2, signed
/// 5.8) and `LOD_BIAS_SEC` (bits 14-19, signed 1.4), each added to the
/// computed level. The second holds no more than -2 to 1.9375, so a larger
/// one stops there as the hardware's field does. A word that is no number
/// is no bias.
///
/// The second is where the title puts the bias of its upscaler. When that
/// bias changes (`log2` of the render size over the output's, less one:
/// -1.58 at the console's own two thirds, -2 at half), the title makes its
/// samplers again, those it marks for the bias with the value in this word
/// and nothing in the first (read in its code: +0x12B96B0 stores its one
/// bias at +0x30 of the description). Left out, every texture is sampled
/// as the render size would sample it, not the output's, and the upscaler
/// has a level or two less to work with.
fn upscaler_bias() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_UPSCALER_BIAS").map_or(true, |v| v.trim() == "1"))
}

fn level_bias(first: f32, second: f32) -> f32 {
    /// `LOD_BIAS_SEC`'s range: six bits, four of them fraction.
    const SECOND: (f32, f32) = (-2.0, 31.0 / 16.0);
    let number = |v: f32| if v.is_finite() { v } else { 0.0 };
    let sum = number(first) + number(second).clamp(SECOND.0, SECOND.1);
    sum.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    describe(words, upscaler_bias(), false)
}

/// Reduce the extra detail requested from distant textures without changing
/// the material's own LOD bias, point sampling or shadow comparisons.
fn stable_mip_bias(words: &[u32; 27], extra: f32) -> f32 {
    if extra.is_finite()
        && matches!(words[1], 1 | 3)
        && matches!(words[2], 1 | 3)
        && words[3] == 2
        && words[5] == 0
        && !(2..=7).contains(&words[16])
    {
        extra.max(-0.5)
    } else {
        extra
    }
}

fn stable_mips() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_STABLE_MIPS").as_deref() == Ok("1"))
}

fn describe(words: &[u32; 27], secondary: bool, road: bool) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    let extra = if !secondary {
        0.0
    } else if road {
        f(12).max(0.0)
    } else if stable_mips() {
        stable_mip_bias(words, f(12))
    } else {
        f(12)
    };
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        // The protected copy drops sharpening only. Keep the primary word and
        // positive adjustments. JAXE_UPSCALER_BIAS=0 restores primary bias alone.
        bias: level_bias(f(11), extra),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

// Road-only sampling follows Prosecco's dedicated sampler approach for
// the four layers identified by Vodka #4431 and #5267. The neutral host
// word (0) selects the original sampler in jaxe-shader's opt/road.rs.
// Keep 2047, the out-of-range clamp target, as the normal fallback.
pub(crate) const ROAD_SOURCE: u32 = 75;
pub(crate) const ROAD_SLOT: u32 = 2046;
pub(crate) const ROAD_WORD: u32 = 0x10a;

pub(crate) fn protect_road() -> bool {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        // Match emit::by_hash::protected_road. With no secondary bias the
        // two descriptors are identical, so leave the selector at zero.
        upscaler_bias()
            && std::env::var("JAXE_ROAD_GRADIENTS").map_or(true, |v| v == "protected")
    });
    *ENABLED
}

pub(crate) fn road_slot(count: u32) -> Option<u32> {
    (count > ROAD_SOURCE && count <= ROAD_SLOT).then_some(ROAD_SLOT)
}

pub(crate) fn road_normals(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    describe(words, upscaler_bias(), true)
}

#[cfg(test)]
mod tests {
    use super::{console, level_bias};

    /// A console description with these two bias words and nothing else.
    fn described(first: f32, second: f32) -> [u32; 27] {
        let mut words = [0u32; 27];
        words[11] = first.to_bits();
        words[12] = second.to_bits();
        words
    }

    #[test]
    fn stable_mips_limit_extra_sharpening_only_for_filtered_color() {
        let mut words = described(0.25, -2.0);
        words[1..4].copy_from_slice(&[1, 1, 2]);
        assert_eq!(super::stable_mip_bias(&words, -2.0), -0.5);
        assert_eq!(super::stable_mip_bias(&words, -0.25), -0.25);
        assert_eq!(super::stable_mip_bias(&words, 1.0), 1.0);
        for (index, value) in [(1, 0), (2, 0), (3, 1), (5, 2), (16, 4)] {
            let mut other = words;
            other[index] = value;
            assert_eq!(super::stable_mip_bias(&other, -2.0), -2.0);
        }
    }

    #[test]
    fn road_normals_keep_the_primary_and_only_remove_extra_sharpening() {
        for extra in [-2.0, -1.58, -1.0, 0.0, 0.5, f32::NAN] {
            let words = described(0.25, extra);
            let mut plain = super::describe(&words, true, false);
            let protected = super::describe(&words, true, true);
            assert_eq!(plain.MipLODBias, level_bias(0.25, extra));
            plain.MipLODBias = 0.25 + extra.max(0.0);
            assert_eq!(protected, plain);
            assert_eq!(super::describe(&words, false, true).MipLODBias, 0.25);
        }
        for count in [0, 75, 2047, 2048] {
            assert_eq!(super::road_slot(count), None);
        }
        for count in [76, 128, 2046] {
            assert_eq!(super::road_slot(count), Some(2046));
        }
    }

    #[test]
    fn sharpening_and_road_protection_default_on_and_respect_overrides() {
        // The production switches are cached once per process.
        if let Ok(case) = std::env::var("JAXE_TEST_ROAD_CHILD") {
            let words = described(0.5, -1.5);
            let (bias, protected) = match case.as_str() {
                "default" | "explicit" => (-1.0, true),
                "gradients" | "disabled" => (-1.0, false),
                "primary" | "rollback" => (0.5, false),
                _ => panic!("unknown sampler case"),
            };
            assert_eq!(console(&words).MipLODBias, bias);
            assert_eq!(super::protect_road(), protected);
            assert_eq!(super::road_normals(&words).MipLODBias, 0.5);
            assert_eq!(console(&described(0.0, 0.0)).MipLODBias, 0.0);
            return;
        }
        for (case, secondary, gradients) in [
            ("default", None, None),
            ("explicit", Some("1"), Some("protected")),
            ("gradients", None, Some("auto")),
            ("disabled", None, Some("0")),
            ("primary", Some("0"), None),
            ("rollback", Some("0"), Some("auto")),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("JAXE_TEST_ROAD_CHILD", case)
                .env_remove("JAXE_UPSCALER_BIAS")
                .env_remove("JAXE_ROAD_GRADIENTS");
            if let Some(value) = secondary {
                child.env("JAXE_UPSCALER_BIAS", value);
            }
            if let Some(value) = gradients {
                child.env("JAXE_ROAD_GRADIENTS", value);
            }
            let output = child.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{case}: {stdout} {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(level_bias(0.0, -1.585), -1.585);
        assert_eq!(level_bias(0.5, -1.5), -1.0);
    }

    #[test]
    fn a_bias_stays_within_what_the_hardware_and_the_host_take() {
        // The second stops at its field's ends.
        assert_eq!(level_bias(0.0, -2.585), -2.0);
        assert_eq!(level_bias(0.0, 3.0), 1.9375);
        // The sum stops at the host's.
        assert_eq!(level_bias(-15.0, -2.0), -16.0);
        assert_eq!(level_bias(15.0, 1.0), 15.99);
        // A word that is no number is none.
        assert_eq!(level_bias(f32::NAN, -2.0), -2.0);
        assert_eq!(level_bias(0.5, f32::INFINITY), 0.5);
    }
}

/// `JAXE_ANISOTROPY=<2..16>` (off unless set): samplers the title made
/// anisotropic filter at this level at least (the console build asks for 2x
/// to 8x): sharper ground and road textures at flat angles; other samplers
/// stay as they are.
pub(crate) fn anisotropy_floor() -> Option<u32> {
    static FLOOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        let floor = parse_floor(std::env::var("JAXE_ANISOTROPY").ok().as_deref());
        if let Some(n) = floor {
            tracing::info!(
                n,
                "samplers: anisotropic ones filter at {n}x at least (JAXE_ANISOTROPY)"
            );
        }
        floor
    })
}

/// `JAXE_ANISOTROPY_ALL=1` (with `JAXE_ANISOTROPY`): trilinear samplers filter anisotropically too.
pub(crate) fn anisotropy_all() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_ANISOTROPY_ALL").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("samplers: trilinear ones filter anisotropically too (JAXE_ANISOTROPY_ALL)");
        }
        on
    })
}

fn parse_floor(text: Option<&str>) -> Option<u32> {
    let n: u32 = text?.trim().trim_end_matches(['x', 'X']).parse().ok()?;
    (2..=16).contains(&n).then_some(n)
}

/// The level a sampler filters at on the host: the title's `level`, raised
/// to `floor` when the sampler is anisotropic (its filter says so and its
/// level is over 1).
pub(crate) fn raised(level: u32, anisotropic: bool, floor: Option<u32>) -> u32 {
    match floor {
        Some(n) if anisotropic && level > 1 => level.max(n).min(16),
        _ => level,
    }
}
