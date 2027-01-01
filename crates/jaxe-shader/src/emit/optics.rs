//! Developer-only controls for the optical passes. The settings are frozen on first
//! translation so a shader and its persistent cache key always use the same options.
use std::sync::OnceLock;

/// Verified container IDs, also used to label GPU recording traces.
pub fn pass(hash: u64) -> Option<&'static str> {
    Some(match hash {
        0x78f54f95839e3adf => "CS_BloomDownsampleKarisTAAHistory",
        0x84cab312955c0693 => "CS_BloomDownsampleKarisWithOpticalMask",
        0x93cbd0fbe56c13e3 => "CS_BloomDownsampleKaris",
        0xf6862e90ad2e032d => "CS_BloomDownsampleSimple",
        0x9c15f00bc28065f6 | 0x4a88a9732b2f30c4 | 0x2d1a812e23c2b70f | 0x782e8e19cfa21ce1
        | 0x06796b9a23b4a7b1 | 0xa9983f75e1e974a1 | 0x4c9cd93d98b9347f | 0x6697dff15287e544
        | 0xd1934235b4c1a802 | 0xb461734931c923ed | 0x5b919f378a79b1a1 | 0xdafaedf3b3cf3c09
        | 0x7a071f906f98311b | 0x542917a7b1af4dcd | 0x5e197ce95da2d6ad | 0xe510f34f4e2abadb
        | 0xe71c92f2a86c8760 | 0xfb251bdc3c450bd3 | 0xb90ad53ea8b086b0 | 0xc5c4a7e31b5aa399
        | 0x13f18b271bfdaca6 | 0x4fed4bf6248dbea2 | 0xab8bd5a9904baf76 | 0x1ac5f63486c4698b
        | 0x95233550c259a69e | 0x20ab5ea44cad8dca | 0x7398df71d31fc190 | 0x4c97c2ac777ebc3c
        | 0x0d6e8ac93ccea91b | 0x962a7cfc5520cf4f | 0x2dc1a06791036e46 | 0x8d0899ce5fcf72a7 => {
            "CS_GatherRaymarchedLocalLightsClassified"
        }
        0x308ea2eba12a6cdb => "CS_GatherRaymarchedLocalLights",
        0x022eb4531da1421b => "CS_GenerateRayCoords",
        0x2cfa4a6ad9ef005a => "CS_HorizonVehicleLightCulling",
        0xcf0742ec8079a6eb => "CS_HorizonVehicleLightOcclusionCulling",
        0xf802d53d26885280 => "CS_LODLightShadowUpsample",
        0xb0f711280e298008 => "CS_RTDistantLODLightShadow",
        0x9aa61fc93f91d095 => "CS_RaytracingResolve",
        0xd9978c76c746d809 => "CS_ReconstructRaymarchClassifiedFull",
        0x982f3cccd5c04294 => "CS_ReconstructRaymarchClassifiedNoAlpha",
        0xe1a4af1d3785a7ab => "CS_ReconstructRaymarch_High",
        0xdb967f7b25eba39a => "CS_ReconstructRaymarch_Low",
        0xd511f57ab09c0a90 => "ClearHistogramDepthWeightedCS",
        0xe622b718b6d9b057 => "ComputeAverageDepthWeightedLuminanceFromHistogramCS",
        0x647d1f745d5a8a3a => "ComputeAverageLuminanceFromHistogramCS",
        0x214cae4f6e1ef745 => "ComputeSceneHistogramDepthWeightedCS",
        0x9b75e0fbdd13c3aa => "PS_CalculateGhosts",
        0x7c649c422f6208e4 => "PS_Composite",
        0x3ded230430ee2590 => "PS_DistantLights",
        0x98d64e449af39d03 => "PS_DistantQuadLodLights",
        0x3a5886cfcc7b91e8 => "PS_DownSampleBloomFilterKarisWithOpticalMask",
        0x98bd9f9ae5f9c7e3 => "PS_DownSampleBloomFilterKaris",
        0xc50fa56473d9f0cc => "PS_DownSampleBloomFilter",
        0x4273011b11446435 => "PS_FlareMask",
        0x691ab0d539b9f51e => "PS_GlareBlurPass_0",
        0x1fce7acf22f4114c => "PS_GlareBlurPass_1",
        0x09232bae5a0a5570 => "PS_GlareBlurPass_2",
        0x33752667e35cad09 => "PS_GlareBlurPass_3",
        0x357225cb9dbd788c => "PS_GlareBlurPass_4",
        0x839fde69821ee364 => "PS_GlareBlurPass_5",
        0x736a6cca2e05cb59 => "PS_GlareBlurPass_6",
        0x5760126ef26add10 => "PS_GlareBlurPass_7",
        0x91ab4f26e3c6f348 => "PS_HorizonVehicleLight",
        0xd141233c6ef29641 => "PS_MaskedGlareBlurPass_0",
        0x006794232f2fade3 => "PS_MaskedGlareBlurPass_1",
        0xf31b34d5d5e2350b => "PS_MaskedGlareBlurPass_2",
        0x22526786097531d7 => "PS_MaskedGlareBlurPass_3",
        0x8829e7675ec570c8 => "PS_MaskedGlareBlurPass_4",
        0x0cfb15a83018861d => "PS_MaskedGlareBlurPass_5",
        0x36764dfea1cdca71 => "PS_MaskedGlareBlurPass_6",
        0xc2d6b48c105719e2 => "PS_MaskedGlareBlurPass_7",
        0x5460ce5f3b925eee => "PS_UpSampleBloomFilterBlend",
        0xaa234683ca380edb => "PS_corona",
        0x5afa4ba534cd6ba7 => "PS_corona_eye_retroreflection",
        0x030a7ff7dd829f61 => "PS_corona_simple_reflection",
        0x8157a974717876a9 => "VS_DistantLights3d",
        0xf99dde99a70a0c43 => "VS_DistantQuadLodLights",
        0x64df8c0ffc4ab29d => "VS_FlareMaskMultiStar",
        0x06411d5a37ed0cfa => "VS_FlareMaskSingleStar",
        0xb8fc3874094e2b6d => "VS_HorizonVehicleLight",
        0x9453de2c1f865e27 => "VS_corona",
        0xcc6fad3e96a90a14 => "VS_corona_eye_retroreflection",
        0xd52c2286c6b43156 => "VS_corona_nofade",
        0x79aa9a1b175acc95 => "VS_corona_simple_reflection",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Rule {
    /// Scale RGB of the first render target only. None leaves the original instructions.
    pub gain: Option<u8>,
    /// Weight the source samples of a streak, before they spread across the view.
    pub focus: bool,
    pub jitter: bool,
    pub bloom: bool,
}

impl Rule {
    pub const NATIVE: Self = Self {
        gain: None,
        focus: false,
        jitter: false,
        bloom: false,
    };
}

/// One selection for shader keys, translation and the final picture replacement.
pub fn focused() -> bool {
    static FOCUSED: OnceLock<bool> = OnceLock::new();
    *FOCUSED.get_or_init(|| match std::env::var("JAXE_FOCUSED_FLARES").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        // A direct launch defaults to Focused. Keep earlier scripts which
        // explicitly select Soft or tune the individual glare passes working.
        _ => {
            std::env::var("JAXE_SOFT_BLOOM").as_deref() != Ok("1")
                && ["JAXE_STARBURST", "JAXE_LENS_GHOSTS", "JAXE_MASKED_GLARE", "JAXE_UNMASKED_GLARE"]
                    .iter()
                    .all(|key| std::env::var(key).ok().and_then(|v| percent(&v)).is_none())
        }
    })
}

struct Options {
    focused: bool,
    masked: u8,
    unmasked: u8,
    ghosts: u8,
    jitter: bool,
    bloom: bool,
}

fn percent(value: &str) -> Option<u8> {
    value.parse().ok().filter(|&v| v <= 100)
}

impl Options {
    fn read() -> Self {
        let gain = |key| std::env::var(key).ok().and_then(|v| percent(&v));
        let on = |key| std::env::var(key).as_deref() == Ok("1");
        let focused = focused();
        let stars = gain("JAXE_STARBURST").unwrap_or(if focused { 65 } else { 100 });
        Self {
            focused,
            masked: gain("JAXE_MASKED_GLARE").unwrap_or(stars),
            unmasked: gain("JAXE_UNMASKED_GLARE").unwrap_or(stars),
            ghosts: gain("JAXE_LENS_GHOSTS").unwrap_or(if focused { 0 } else { 100 }),
            jitter: on("JAXE_GLARE_PRECISION"),
            bloom: on("JAXE_BLOOM_PRECISION"),
        }
    }

    fn rule(&self, name: &str) -> Rule {
        let mut rule = Rule::NATIVE;
        let gain = match name {
            "PS_CalculateGhosts" => self.ghosts,
            "PS_DownSampleBloomFilter" => {
                rule.bloom = self.bloom;
                100
            }
            n if n.starts_with("PS_MaskedGlareBlurPass_") => {
                rule.focus = self.focused && self.masked != 0;
                self.masked
            }
            n if n.starts_with("PS_GlareBlurPass_") => {
                rule.focus = self.focused && self.unmasked != 0;
                rule.jitter = self.jitter;
                self.unmasked
            }
            _ => 100,
        };
        rule.gain = (gain < 100).then_some(gain);
        rule
    }
}

pub(super) fn rule(hash: u64) -> Rule {
    static OPTIONS: OnceLock<Options> = OnceLock::new();
    pass(hash).map_or(Rule::NATIVE, |name| {
        OPTIONS.get_or_init(Options::read).rule(name)
    })
}

#[test]
fn separates_optical_families() {
    let opts = Options {
        focused: false,
        masked: 60,
        unmasked: 80,
        ghosts: 0,
        jitter: true,
        bloom: true,
    };
    let get = |h| opts.rule(pass(h).unwrap());
    assert_eq!(
        get(0xd141233c6ef29641),
        Rule {
            gain: Some(60),
            ..Rule::NATIVE
        }
    );
    assert_eq!(
        get(0x691ab0d539b9f51e),
        Rule {
            gain: Some(80),
            focus: false,
            jitter: true,
            bloom: false
        }
    );
    assert_eq!(
        get(0x9b75e0fbdd13c3aa),
        Rule {
            gain: Some(0),
            ..Rule::NATIVE
        }
    );
    assert_eq!(
        get(0xc50fa56473d9f0cc),
        Rule {
            bloom: true,
            ..Rule::NATIVE
        }
    );
    for hash in [0x4273011b11446435, 0x84cab312955c0693, 0xaa234683ca380edb] {
        assert_eq!(get(hash), Rule::NATIVE);
    }
    let focused = Options { focused: true, ..opts };
    for name in ["PS_MaskedGlareBlurPass_0", "PS_GlareBlurPass_7"] {
        assert!(focused.rule(name).focus);
    }
    for name in ["PS_FlareMask", "PS_corona", "PS_Composite", "PS_CalculateGhosts"] {
        assert!(!focused.rule(name).focus);
    }
    assert_eq!(percent("100"), Some(100));
    assert_eq!(percent("101"), None);
    assert_eq!(percent("-1"), None);
}

// Coefficients of sin(2*pi*x) / x in descending powers of x*x, through x^13.
pub(super) const SINE: [f32; 7] = [
    3.819_952_5,
    -15.094_643,
    42.058_693,
    -76.705_86,
    81.605_25,
    -41.341_7,
    std::f32::consts::TAU,
];

#[test]
fn glare_quadrants_track_double_precision() {
    for step in -32768..=32768 {
        let part = step as f32 / 65536.0;
        for cosine in [false, true] {
            let size = part.abs();
            let x = if cosine {
                0.25 - size
            } else {
                size.min(0.5 - size).copysign(part)
            };
            let y = SINE.into_iter().reduce(|v, k| v.mul_add(x * x, k)).unwrap() * x;
            let angle = f64::from(part) * std::f64::consts::TAU;
            let expected = if cosine { angle.cos() } else { angle.sin() };
            assert!((f64::from(y) - expected).abs() < 3.0e-7);
        }
    }
}
