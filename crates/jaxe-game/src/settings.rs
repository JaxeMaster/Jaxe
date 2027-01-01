//! The title's graphics settings the layer offers the player (the
//! settings file and the menu over the game, `jaxe_hle::settings`):
//! where each lies in the title's settings block, its type, the values
//! offered, and when a change reaches the picture.
//!
//! The block (0x6F8 bytes) is the one `frame_settings_mgr_apply` takes
//! and makes current: a profile part at +0x10 and the system part at
//! +0x450, whose graphics part is at +0x460, its advanced graphics part
//! at +0x4E0 and its video part at +0x628. Offsets here are of the
//! block, as read in the title's code.

/// The size of a settings block.
pub const BLOCK_SIZE: usize = 0x6F8;

/// Named preset identifier in the title's settings block.
pub const PRESET_AT: usize = 0x6F0;
pub const PS5_PRO_PRESET: u32 = 0xCAFE_BABE;

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One byte, 0 or 1.
    Bool,
    U32,
    I32,
    F32,
}

/// What an option sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A field of the title's settings block, at this offset.
    Field { at: usize, kind: Kind },
    /// The render size while an upscaler of ours answers the title's, as
    /// a part of the output size (`apps/jaxe` `fsr_render_size`).
    UpscalerScale,
    /// The driver's low latency mode (`jaxe_gpu::reflex`): 0 off, 1 on,
    /// 2 on with boost.
    Reflex,
    /// What answers the title's upscaler (`jaxe_gpu::dlss`): 0 the
    /// title's own, 1 DLSS, 2 FSR.
    Upscaler,
    /// The upscaled picture's sharpening (`jaxe_gpu::sharpen`): 0 off
    /// to 1.
    Sharpening,
    /// Fraction of the game's per-frame lens flare intensity.
    LensFlareIntensity,
    /// Live exposure brightness offset in EV (`jaxe_gpu::planes`): -2.0 to +2.0.
    Exposure,
    /// Field-of-view multiplier for ultrawide/native camera rendering.
    FovScale,
    FootFov,
    VehicleFov,
    FirstPersonFov,
    VehicleHeight,
    FollowDelay,
    /// The window as a borderless one over its monitor (`jaxe_gpu::host::ask_borderless`):
    /// 0 off, 1 on.
    Borderless,
    /// The pictures frame generation makes to each of the title's frames
    /// (`jaxe_gpu::dlssfg`): 0 none, 1 to 3.
    FrameGeneration,
    /// What generates them (`jaxe_gpu::dlssfg`): 1 DLSS, 2 FSR.
    FrameGenerator,
    /// The FSR upscaler's version (`jaxe_gpu::fsr::ask_version`), its digits as the value: 31 FSR 3.1, 41 FSR 4.1.
    /// Taken at the title's frame reset, which a change asks for.
    FsrVersion,
    /// The menu's one frame generation line (`jaxe_gpu::dlssfg::ask_line`): 0 off, 1 XeSS 2x, 2 FSR 3.1 2x.
    FrameGen,
    /// The ultrawide output's size (`jaxe_hle::settings::ultrawide_requested`), taken at the start: jaxe patches the
    /// title for it (`jaxe-ultrawide`). 0 off, 1 the monitor's, then the sizes.
    Ultrawide,
    /// AMD Anti-Lag 2 (`jaxe_gpu::antilag::ask`): 0 off, 1 on. Taken at the next frame start.
    AntiLag,
    /// The levels below the title's choice every streamed texture is asked
    /// for (`jaxe_gpu::cardmem` `ask_texture_drop`): 0 to 2.
    TextureDetail,
    /// The title's first-person view (`jaxe_hle::firstperson`): 0 off,
    /// 1 on.
    FirstPerson,
    /// The DualSense (PS5) effects of jaxe's own HID reader (`jaxe_hle::modules::gameinput::set_dualsense_effects`):
    /// adaptive triggers, R2 notch and haptics, off or on live; the plain rumble stays. The launcher's
    /// "DualSense (PS5)" Off does not load them at all (the pad is then read as any other).
    DualSense,
    /// Reflections at the full render size at global illumination quality
    /// High (`jaxe_hle::reflections`, ported from larp PR #46, GPL-3.0-or-later):
    /// 0 the title's half size, 1 full size for car paint.
    FullSizeReflections,
    /// Trace glass at full size with FullSizeReflections and High GI.
    FullSizeGlass,
    /// Trace water at full size with FullSizeReflections and High GI.
    FullSizeWater,
    /// Optional screen-space lighting tier, selected once before device setup.
    ScreenLighting,
    /// Live override of the launcher free-roam rain fix (ported from
    /// `skuza-oss/vodka`, GPL-3.0-or-later): default follows `JAXE_RAIN_FIX`.
    RainFix,
    /// The colour of the F10 menu and the F1 panel (`jaxe_gpu::overlay::ask_colour`): 1 to 8 the launcher's skins
    /// (Sunset, Purple, Red, Blue, Green, Gold, Pink, Slate); the default, the skin the launcher started with.
    /// Live: the next drawing of the menu or the panel.
    InterfaceColour,
    /// Display language for the layer's menu, overlay and advisor
    /// (`jaxe_core::i18n`): index into `LANGUAGE_TAGS`, or `None` for auto.
    Language,
    /// A size, two u32 fields of the title's settings block: the width at
    /// `width_at`, the height at `height_at`. Its choices' values are
    /// [`size`]'s.
    OutputSize { width_at: usize, height_at: usize },
}

impl Target {
    /// The title stores one flag. The startup hook selects finer grids separately.
    pub const FOG_RESOLUTION: Self = Self::Field { at: 0x5e8, kind: Kind::Bool };

    pub const fn is_lens(self) -> bool {
        matches!(self, Self::FovScale | Self::FootFov | Self::VehicleFov | Self::FirstPersonFov)
    }

    /// The text of what the layer does with one of its own options left
    /// at default. Most fields inherit the title's value.
    pub const fn layer_default(self) -> Option<&'static str> {
        match self {
            Self::FOG_RESOLUTION => Some("75%"),
            Target::Field { .. } | Target::OutputSize { .. } => None,
            Target::Upscaler => Some("DLSS where the card has it, else FSR"),
            Target::UpscalerScale => Some("performance"),
            Target::LensFlareIntensity => Some("1.0"),
            Target::Sharpening => Some("off"),
            Target::Exposure => Some("0.0 EV"),
            Target::FovScale => Some("1.0"),
            Target::FootFov | Target::VehicleFov | Target::FirstPersonFov => Some("global"),
            Target::VehicleHeight => Some("0 m"),
            Target::FollowDelay => Some("1.5 s"),
            Target::Borderless => Some("as the window is (Alt+Enter switches)"),
            Target::Reflex => Some("on"),
            Target::FrameGeneration => Some("off"),
            Target::FrameGenerator => Some("DLSS where the card has it, else FSR"),
            Target::FsrVersion => Some("auto"),
            Target::FrameGen => Some("as the launcher started it"),
            Target::Ultrawide => Some("as the launcher started it"),
            Target::AntiLag => Some("as the launcher started it"),
            Target::InterfaceColour => Some("as the launcher started it"),
            Target::TextureDetail => Some("full"),
            Target::Language => Some("English"),
            Target::FirstPerson => Some("off"),
            Target::DualSense => Some("on"),
            Target::ScreenLighting => Some("off"),
            Target::FullSizeReflections | Target::FullSizeGlass | Target::FullSizeWater => {
                Some("off")
            }
            Target::RainFix => Some("as the launcher started it"),
        }
    }

    /// Whether it sets fields of the title's settings block (else it is one
    /// of the layer's own options).
    pub const fn in_block(self) -> bool {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => true,
            Target::UpscalerScale
            | Target::Reflex
            | Target::Upscaler
            | Target::LensFlareIntensity
            | Target::Sharpening
            | Target::Exposure
            | Target::FootFov
            | Target::VehicleFov
            | Target::FirstPersonFov
            | Target::VehicleHeight
            | Target::FollowDelay
            | Target::FovScale
            | Target::Borderless
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::FsrVersion
            | Target::FrameGen
            | Target::Ultrawide
            | Target::AntiLag
            | Target::InterfaceColour
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::DualSense
            | Target::FullSizeReflections
            | Target::FullSizeGlass
            | Target::FullSizeWater
            | Target::ScreenLighting
            | Target::RainFix
            | Target::Language => false,
        }
    }
}

/// A size as one number, a [`Choice`]'s value for [`Target::OutputSize`]:
/// width x 65536 + height. Both sides are below 65536, so the number is
/// below 2^32 and an f64 holds it exactly; [`size_of`] gives the two back.
pub const fn size(width: u32, height: u32) -> f64 {
    (width as u64 * 65536 + height as u64) as f64
}

/// The width and the height of a number made by [`size`].
pub fn size_of(v: f64) -> (u32, u32) {
    let n = v as u64;
    ((n >> 16) as u32, (n & 0xFFFF) as u32)
}

/// When a changed value reaches the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// While it runs: the title does not list the field among those
    /// whose change needs a restart (`frame_settings_needs_restart_cmp`),
    /// and the change goes the way the title's own changes go (its
    /// settings manager's set, then its commit at the manager's update).
    Now,
    /// While it runs, by the title's frame reset: the title lists the
    /// field among those whose change it keeps apart
    /// (`frame_settings_needs_restart_cmp`). Its settings manager's set
    /// puts such a change into its restart-pending block and asks for a
    /// frame reset; at the next frame boundary the render thread commits
    /// the block, gives the alias pool back, runs the 48 callbacks that
    /// make the targets, pools and passes again from the current
    /// settings, and builds the pool anew (the frame reset).
    /// The change goes to the same set as one that takes
    /// effect at once.
    Reset,
    /// At the next start, for the reason given: the field's only reader
    /// runs once.
    Start(&'static str),
}

/// Why a field the title does not list for a restart still waits for one:
/// its readers are not at the settings manager's commit but where the
/// resources are made (at the title's start, or in a callback of its frame
/// reset), and since the field is not listed, no frame reset follows a
/// change of it. The running title would then go on with part of it at the
/// old value and part at the new: `rt_local_shadows` changed in play, then
/// any later frame reset, made the title read 33 slices of a shadow target
/// made once with 1 (a crash at title+0x4EAB97E, game 930.048.020). Also
/// given to a field no reader was found of, where it can size something.
/// Found by DexterZoo.
pub const MADE_ONCE: &str = "the game makes what depends on it once, at start";

/// The page of the menu and the section of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Fields whose effect was read in the title's code, and the layer's
    /// own option.
    Picture,
    /// Fields the title reads whose effect on this host is not known.
    Untested,
    /// The game's own options (HUD, captions, camera, aiming, sound,
    /// accessibility, world), as its own menus set them.
    Game,
}

/// One value offered: its text in the file and the menu, and the number
/// stored (as the field's kind; for one of the layer's own options, as its
/// [`Target`] says).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    pub text: &'static str,
    pub value: f64,
}

/// One option of the file and the menu.
#[derive(Debug, Clone, Copy)]
pub struct Setting {
    /// The file's key (ours, not the title's).
    pub key: &'static str,
    pub page: Page,
    pub label: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
    pub target: Target,
    pub choices: &'static [Choice],
    pub when: When,
    /// An environment variable that sets the same thing and wins over
    /// the file.
    pub env: Option<&'static str>,
}

const FOV_CHOICES: &[Choice] = &[
    c("0.8", 0.8), c("0.85", 0.85), c("0.9", 0.9), c("0.95", 0.95), c("1.0", 1.0),
    c("1.05", 1.05), c("1.1", 1.1), c("1.15", 1.15), c("1.2", 1.2), c("1.25", 1.25),
    c("1.3", 1.3), c("1.35", 1.35), c("1.4", 1.4), c("1.45", 1.45), c("1.5", 1.5),
    c("1.55", 1.55), c("1.6", 1.6), c("1.65", 1.65), c("1.7", 1.7), c("1.75", 1.75),
    c("1.8", 1.8), c("1.85", 1.85), c("1.9", 1.9), c("1.95", 1.95), c("2.0", 2.0),
];

const fn c(text: &'static str, value: f64) -> Choice {
    Choice { text, value }
}

const SWITCH: &[Choice] = &[c("off", 0.0), c("on", 1.0)];
/// The title's quality levels (its enum table 0x146D70D18 also has
/// Custom 4 and Special 5, which are not offered).
const QUALITY: &[Choice] = &[
    c("low", 0.0),
    c("medium", 1.0),
    c("high", 2.0),
    c("ultra", 3.0),
];

// The rows with these texts are more of the game's own graphics fields, at
// their offsets in its settings block. Added by DexterZoo. None of them was
// tested in depth or measured on a PC. The game sets each one itself for the
// console it is told it runs on (Series S or Series X); `default` leaves
// that native value in place.
const GFX_ABOUT: &str = "The game's own setting. Not tested in depth or measured. Default keeps the game's native value for Series S or X.";
const FSR_ABOUT: &str = "Counts only where the game's own FSR runs; this layer answers with the PC's FSR. Not tested or measured. Default keeps the native value.";
const ANISO: &[Choice] = &[
    c("off", 0.0),
    c("2x", 2.0),
    c("4x", 4.0),
    c("8x", 8.0),
    c("16x", 16.0),
];
const SHARP: &[Choice] = &[
    c("0", 0.0),
    c("0.2", 0.2),
    c("0.4", 0.4),
    c("0.6", 0.6),
    c("0.8", 0.8),
    c("1", 1.0),
];
const LEVEL4: &[Choice] = &[
    c("0", 0.0),
    c("1", 1.0),
    c("2", 2.0),
    c("3", 3.0),
    c("4", 4.0),
];

const fn field(at: usize, kind: Kind) -> Target {
    Target::Field { at, kind }
}

const fn untested(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    at: usize,
    kind: Kind,
    choices: &'static [Choice],
    when: When,
) -> Setting {
    Setting {
        key,
        page: Page::Untested,
        label,
        about,
        target: field(at, kind),
        choices,
        when,
        env: None,
    }
}

/// One of the game's own options, on its own page. Added by DexterZoo.
const fn game(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    at: usize,
    kind: Kind,
    choices: &'static [Choice],
    when: When,
) -> Setting {
    Setting {
        key,
        page: Page::Game,
        label,
        about,
        target: field(at, kind),
        choices,
        when,
        env: None,
    }
}

/// Every option, in the order of the file and the menu. Left out of the
/// title's graphics, advanced graphics and video parts: what the layer's
/// presentation decides on this host (adapter and output, the other
/// resolutions, refresh rate, the window, triple buffering) and the HDR
/// fields (the layer presents HDR10 from `JAXE_HDR` and
/// `JAXE_HDR_PAPER_WHITE`, and places SDR content at that white).
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "language",
        page: Page::Picture,
        label: "Language",
        about: "Display language for the menu, performance overlay and advisor. Takes effect immediately.",
        target: Target::Language,
        choices: &[
            c("en", 0.0),
            c("de", 1.0),
            c("fr", 2.0),
            c("pl", 3.0),
            c("tr", 4.0),
            c("zh-CN", 5.0),
            c("zh-TW", 6.0),
        ],
        when: When::Now,
        env: Some("JAXE_LANGUAGE"),
    },
    Setting {
        key: "interface_colour",
        page: Page::Picture,
        label: "Interface colour",
        about: "The colour of this menu and of the F1 panel: the launcher's theme, or one of its colours. Changes at once.",
        target: Target::InterfaceColour,
        choices: &[
            c("sunset", 1.0),
            c("purple", 2.0),
            c("red", 3.0),
            c("blue", 4.0),
            c("green", 5.0),
            c("gold", 6.0),
            c("pink", 7.0),
            c("slate", 8.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "resolution",
        page: Page::Picture,
        label: "Resolution",
        about: "Output size the title renders at: its window, its back buffers and the targets sized from the output (the render size is a part of it).",
        // video.resolutionFullscreen: frame_settings_fill_device_cfg copies
        // it into the device config and takes the mode of that size from
        // the title's own fixed list (these five sizes; one not in it
        // becomes a listed one there, while the frame resets take the
        // setting as it is). rdev_init makes the window and the back
        // buffers at the config's size, once; nothing makes the back
        // buffers again for a changed size.
        target: Target::OutputSize {
            width_at: 0x654,
            height_at: 0x658,
        },
        choices: &[
            c("3840x2160", size(3840, 2160)),
            c("2560x1440", size(2560, 1440)),
            c("1920x1080", size(1920, 1080)),
            c("1664x936", size(1664, 936)),
            c("1280x720", size(1280, 720)),
            // The layer consumes these before the ordinary output setting is applied.
            c("auto", 0.0),
            c("2560x1080", size(2560, 1080)),
            c("3440x1440", size(3440, 1440)),
            c("3840x1600", size(3840, 1600)),
            c("5120x2160", size(5120, 2160)),
            c("3840x1080", size(3840, 1080)),
            c("5120x1440", size(5120, 1440)),
        ],
        when: When::Start(
            "the title makes its window and back buffers at this size once, at start",
        ),
        env: Some("JAXE_RESOLUTION"),
    },
    Setting {
        key: "ultrawide",
        page: Page::Picture,
        label: "Ultrawide",
        about: "Auto keeps the monitor aspect ratio and limits height to the selected resolution. Choose a fixed size to override Resolution, or off for 16:9.",
        target: Target::Ultrawide,
        choices: &[
            c("off", 0.0),
            c("auto", 1.0),
            c("2560x1080", 2.0),
            c("3440x1440", 3.0),
            c("3840x1600", 4.0),
            c("5120x2160", 5.0),
            c("3840x1080", 6.0),
            c("5120x1440", 7.0),
        ],
        when: When::Start("the ultrawide output takes its size once, at start"),
        env: None,
    },
    Setting {
        key: "frame_rate",
        page: Page::Picture,
        label: "Frame-rate cap",
        about: "Frames a second the title aims for: the frame interval it asks for and the least step of its game clock.",
        // video.frameRateLimit: frame_settings_apply_display_q makes the
        // target interval and the game timer's least step from it at
        // every apply.
        target: field(0x660, Kind::U32),
        // 0: no cap (the title then paces by its sync interval, at the display's refresh with 1). The layer's own
        // cap (`jaxe_gpu::frame::ask_cap`) follows the line, so the rates that are no whole fraction of the display
        // (40, 45, 70, 75) hold too.
        choices: &[
            c("0", 0.0),
            c("15", 15.0),
            c("20", 20.0),
            c("30", 30.0),
            c("40", 40.0),
            c("45", 45.0),
            c("60", 60.0),
            c("70", 70.0),
            c("75", 75.0),
            c("90", 90.0),
            c("120", 120.0),
            c("240", 240.0),
        ],
        when: When::Now,
        env: Some("JAXE_FRAME_RATE"),
    },
    Setting {
        key: "upscaler",
        page: Page::Picture,
        label: "Upscaler",
        about: "What upscales the picture: NVIDIA DLSS, or AMD FSR (FSR 4 on the AMD cards that have it, else FSR 3.1), in place of the title's own, which renders at two thirds of the output size (off).",
        target: Target::Upscaler,
        choices: &[c("off", 0.0), c("dlss", 1.0), c("fsr", 2.0), c("xess", 3.0)],
        when: When::Reset,
        env: Some("JAXE_UPSCALER"),
    },
    Setting {
        key: "upscaler_mode",
        page: Page::Picture,
        label: "Render resolution",
        about: "Render size while the upscaler works, each side as a part of the output's: native 1.0 (anti-aliasing only), ultra quality 0.77, quality 0.667, balanced 0.58, performance 0.5, ultra performance 0.333, to the nearest multiple of 16 pixels.",
        target: Target::UpscalerScale,
        choices: &[
            c("native", 1.0),
            c("ultra quality", 0.77),
            c("quality", 2.0 / 3.0),
            c("balanced", 0.58),
            c("performance", 0.5),
            c("ultra performance", 1.0 / 3.0),
        ],
        when: When::Reset,
        env: Some("JAXE_UPSCALER_SCALE"),
    },
    Setting {
        key: "fsr_version",
        page: Page::Picture,
        label: "FSR technology",
        about: "Which AMD FSR upscales: FSR 3.1 (analytical, any card) or FSR 4.1 (machine learning), or off (the game's own upscaler). Default: as the launcher started it, the newest FSR the driver offers.",
        target: Target::FsrVersion,
        // off: the title's own upscaler in place of FSR (`jaxe_gpu::dlss::ask_upscaler`), at the frame reset too.
        choices: &[c("off", 0.0), c("3.1", 31.0), c("4.1", 41.0)],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "upscaler_sharpening",
        page: Page::Picture,
        label: "Upscaler sharpening",
        about: "Sharpening of the upscaled picture: FSR's own under FSR, NVIDIA Image Scaling's under DLSS, none with the title's own upscaler. The title's own sharpening never runs with an upscaler.",
        target: Target::Sharpening,
        choices: &[
            c("off", 0.0),
            c("0.1", 0.1),
            c("0.2", 0.2),
            c("0.3", 0.3),
            c("0.4", 0.4),
            c("0.5", 0.5),
            c("0.6", 0.6),
            c("0.7", 0.7),
            c("0.8", 0.8),
            c("0.9", 0.9),
            c("1", 1.0),
        ],
        when: When::Now,
        env: Some("JAXE_SHARPENING"),
    },
    Setting {
        key: "lens_flare_intensity",
        page: Page::Picture,
        label: "Lens flare intensity",
        about: "Scales flares and light halos. 0% leaves lamps and beams lit. 100% keeps the selected preset. Build 1.0.2.1 only.",
        target: Target::LensFlareIntensity,
        choices: &[
            c("0.0", 0.0),
            c("0.05", 0.05),
            c("0.1", 0.1),
            c("0.15", 0.15),
            c("0.2", 0.2),
            c("0.25", 0.25),
            c("0.3", 0.3),
            c("0.35", 0.35),
            c("0.4", 0.4),
            c("0.45", 0.45),
            c("0.5", 0.5),
            c("0.55", 0.55),
            c("0.6", 0.6),
            c("0.65", 0.65),
            c("0.7", 0.7),
            c("0.75", 0.75),
            c("0.8", 0.8),
            c("0.85", 0.85),
            c("0.9", 0.9),
            c("0.95", 0.95),
            c("1.0", 1.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "exposure",
        page: Page::Picture,
        label: "Exposure (EV)",
        about: "Live brightness offset in EV for the finished picture (-2.0 to +2.0 EV). Works immediately without restarting.",
        target: Target::Exposure,
        choices: &[
            c("-2.0", -2.0),
            c("-1.5", -1.5),
            c("-1.0", -1.0),
            c("-0.75", -0.75),
            c("-0.5", -0.5),
            c("-0.25", -0.25),
            c("0.0", 0.0),
            c("+0.25", 0.25),
            c("+0.5", 0.5),
            c("+0.75", 0.75),
            c("+1.0", 1.0),
            c("+1.5", 1.5),
            c("+2.0", 2.0),
        ],
        when: When::Now,
        env: Some("JAXE_EXPOSURE"),
    },
    Setting {
        key: "fov_scale",
        page: Page::Picture,
        label: "Field of view",
        about: "Camera multiplier. Restart to enable. Default restores the ultrawide options file.",
        target: Target::FovScale,
        choices: FOV_CHOICES,
        when: When::Now,
        env: Some("JAXE_FOV_SCALE"),
    },
    Setting {
        key: "foot_fov",
        page: Page::Picture,
        label: "On-foot FOV",
        about: "Third person on foot. Default uses the global field of view.",
        target: Target::FootFov,
        choices: FOV_CHOICES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "vehicle_fov",
        page: Page::Picture,
        label: "Vehicle FOV",
        about: "Third person in vehicles. Default uses the global field of view.",
        target: Target::VehicleFov,
        choices: FOV_CHOICES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "first_person_fov",
        page: Page::Picture,
        label: "First-person FOV",
        about: "First person on foot and in vehicles. Default uses the global field of view.",
        target: Target::FirstPersonFov,
        choices: FOV_CHOICES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "vehicle_camera_height",
        page: Page::Picture,
        label: "Vehicle camera height (m)",
        about: "Raise or lower the third-person vehicle view. Large offsets may clip.",
        target: Target::VehicleHeight,
        choices: &[c("-0.3", -0.3), c("-0.15", -0.15), c("0", 0.0), c("0.15", 0.15), c("0.3", 0.3), c("0.5", 0.5)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "vehicle_follow_delay",
        page: Page::Picture,
        label: "Vehicle follow delay (s)",
        about: "In Auto, wait this long after mouse look before allowing camera follow.",
        target: Target::FollowDelay,
        choices: &[c("0", 0.0), c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("3", 3.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "borderless",
        page: Page::Picture,
        label: "Borderless fullscreen",
        about: "The window as a borderless one over its whole monitor (on), or a window with its frame (off). Alt+Enter switches too.",
        target: Target::Borderless,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("JAXE_BORDERLESS"),
    },
    Setting {
        key: "display_mode",
        page: Page::Picture,
        label: "Display mode",
        about: "A window with its frame, or the picture over the whole monitor (borderless; fullscreen is the same borderless picture, as in the launcher). Switches at once; Alt+Enter too.",
        // The menu's line for the borderless option above (which the menu does not list): windowed 0, the others
        // borderless (`jaxe_gpu::host::ask_borderless`). Shared with the launcher's display mode.
        target: Target::Borderless,
        choices: &[
            c("windowed", 0.0),
            c("borderless", 1.0),
            c("fullscreen", 2.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "anti_lag",
        page: Page::Picture,
        label: "AMD Anti-Lag 2",
        about: "The driver starts each frame as late as the card can take it, so the pad's moves show sooner. AMD cards; it pauses while XeSS frame generation runs.",
        target: Target::AntiLag,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "frame_generation",
        page: Page::Picture,
        label: "Frame generation",
        about: "Pictures generated between the title's frames: up to five with ANR, three with DLSS or one with FSR. Needs DLSS or FSR upscaling.",
        target: Target::FrameGeneration,
        choices: &[c("off", 0.0), c("2x", 1.0), c("3x", 2.0), c("4x", 3.0), c("5x", 4.0), c("6x", 5.0)],
        when: When::Now,
        env: Some("JAXE_FRAME_GENERATION"),
    },
    Setting {
        key: "frame_generator",
        page: Page::Picture,
        label: "Frame generator",
        about: "What generates the pictures between the title's frames: DLSS, FSR or native ANR selected at launch.",
        target: Target::FrameGenerator,
        choices: &[c("dlss", 1.0), c("fsr", 2.0), c("anr", 3.0)],
        when: When::Now,
        env: Some("JAXE_FRAME_GENERATOR"),
    },
    Setting {
        key: "frame_gen",
        page: Page::Picture,
        label: "Frame generation",
        about: "One picture generated between each two of the title's: Intel XeSS 2x or AMD FSR 3.1 2x, or off. Smoother motion from about 40 real fps. XeSS switches live when the launcher started it; FSR always does.",
        target: Target::FrameGen,
        choices: &[c("off", 0.0), c("xess 2x", 1.0), c("fsr 3.1 2x", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "reflex",
        page: Page::Picture,
        label: "NVIDIA Reflex",
        about: "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. Boost also holds the card at its highest clock. NVIDIA cards.",
        target: Target::Reflex,
        choices: &[c("off", 0.0), c("on", 1.0), c("boost", 2.0)],
        when: When::Now,
        env: Some("JAXE_REFLEX"),
    },
    Setting {
        key: "texture_detail",
        page: Page::Picture,
        label: "Texture detail",
        about: "Streamed textures one or two levels coarser than the title asks for, at every distance: each level down takes about three quarters off the nearest textures' memory on the card. For a card whose memory fills (the VRAM row of the F3 panel).",
        target: Target::TextureDetail,
        choices: &[
            c("full", 0.0),
            c("1 level down", 1.0),
            c("2 levels down", 2.0),
        ],
        when: When::Now,
        env: Some("JAXE_TEXTURE_DETAIL"),
    },
    Setting {
        key: "volumetrics_raymarch_resolution_unclamped",
        page: Page::Picture,
        label: "Fog resolution",
        about: "Fog defaults to 75% of render resolution. Both 75% and 100% smooth fog edges. Lower values reduce GPU work. Restart to apply.",
        target: Target::FOG_RESOLUTION,
        // Keep the existing file values for the two original grid sizes.
        choices: &[c("off", 0.0), c("on", 1.0), c("75%", 75.0), c("100%", 100.0)],
        when: When::Start("fog grid size is selected at startup"),
        env: None,
    },
    Setting {
        key: "screen_lighting",
        page: Page::Picture,
        label: "Experimental lighting",
        about: "Off keeps normal lighting. Low, Medium and High disable ray tracing. Use an upscaler, SDR and no frame generation. Medium adds reflections and High adds scattering. Restart to apply.",
        target: Target::ScreenLighting,
        choices: &[c("off", 0.0), c("low", 1.0), c("medium", 2.0), c("high", 3.0)],
        when: When::Start("lighting and ray tracing are selected at startup"),
        env: None,
    },
    Setting {
        key: "full_size_reflections",
        page: Page::Picture,
        label: "Full-size reflections",
        about: "At High GI, trace car paint at full render size. Glass and water have separate switches. May lower FPS. Build 1.0.2.1 only.",
        target: Target::FullSizeReflections,
        choices: SWITCH,
        when: When::Start("reflection settings are applied at startup"),
        env: None,
    },
    Setting {
        key: "full_size_glass",
        page: Page::Picture,
        label: "Full-size glass reflections",
        about: "Needs full-size reflections and High GI. Glass loses reflected shadows and may look blocky. May lower FPS. Build 1.0.2.1 only.",
        target: Target::FullSizeGlass,
        choices: SWITCH,
        when: When::Start("reflection settings are applied at startup"),
        env: None,
    },
    Setting {
        key: "full_size_water",
        page: Page::Picture,
        label: "Full-size water reflections",
        about: "With full-size reflections and High GI, trace water at full render size. May lower FPS. Build 1.0.2.1 only.",
        target: Target::FullSizeWater,
        choices: SWITCH,
        when: When::Start("reflection settings are applied at startup"),
        env: None,
    },
    Setting {
        key: "rain_fix",
        page: Page::Picture,
        label: "Rain Fix override (F10)",
        about: "Default follows the launcher. On or Off overrides it immediately. Missions and cutscenes keep their own rain.",
        target: Target::RainFix,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "first_person",
        page: Page::Picture,
        label: "First-person view",
        about: "Shows the live view. Edit the saved choice or confirm Off to return to third person. Game build 1.0.2.1.",
        target: Target::FirstPerson,
        choices: SWITCH,
        when: When::Now,
        env: Some("JAXE_FIRST_PERSON"),
    },
    Setting {
        key: "dualsense",
        page: Page::Picture,
        label: "DualSense (PS5) effects",
        about: "Adaptive triggers, R2 notch and haptics on a DualSense. Off releases them at once; rumble stays. Shared with the launcher.",
        target: Target::DualSense,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "scaling_mode",
        page: Page::Picture,
        label: "Render scale (title's)",
        about: "The title's own render size as a part of the output size; while DLSS or FSR upscales its size is used instead.",
        // advancedGraphics.scalingMode: frame_render_ratio_by_mode_q.
        target: field(0x594, Kind::I32),
        choices: &[
            c("1/1", 0.0),
            c("1/2", 1.0),
            c("2/3", 2.0),
            c("3/4", 3.0),
            c("4/5", 4.0),
            c("5/6", 5.0),
            c("7/8", 6.0),
            c("9/10", 7.0),
            c("11/12", 8.0),
            c("14/15", 9.0),
            c("29/30", 10.0),
        ],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "taa",
        page: Page::Picture,
        label: "Temporal anti-aliasing",
        about: "The title's temporal anti-aliasing: 0 turns it off, above 0 on (1 is the title's default).",
        // graphics.taa: frame_settings_apply_sharpen_taa_fsr (> 0, == 1).
        target: field(0x4CC, Kind::I32),
        choices: &[c("0", 0.0), c("1", 1.0), c("2", 2.0)],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur",
        page: Page::Picture,
        label: "Motion blur",
        about: "The title's motion blur.",
        // advancedGraphics.motionBlur: frame_settings_apply_motion_blur.
        target: field(0x56C, Kind::Bool),
        choices: SWITCH,
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur_limit",
        page: Page::Picture,
        label: "Motion blur limit",
        about: "Longest blur, the limit of the motion blur's length (the title's default is 16).",
        // advancedGraphics.motionBlurLimit: read every frame by
        // frame_settings_apply_motion_blur.
        target: field(0x570, Kind::F32),
        choices: &[
            c("4", 4.0),
            c("8", 8.0),
            c("12", 12.0),
            c("16", 16.0),
            c("24", 24.0),
            c("32", 32.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "motion_blur_scale",
        page: Page::Picture,
        label: "Motion blur scale",
        about: "Strength of the motion blur, a factor on its length (the title's default is 1).",
        target: field(0x574, Kind::F32),
        choices: &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "gamma",
        page: Page::Picture,
        label: "Gamma",
        about: "The picture's gamma, 2.4 at the title's default of 15 (gamma x 0.0533 + 1.6).",
        // graphics.gamma: frame_render_settings_init_q at the renderer's
        // start, and frame_settings_listener_gamma_q, a listener of the
        // settings manager's, at every apply that changes it.
        target: field(0x490, Kind::U32),
        choices: &[
            c("0", 0.0),
            c("1", 1.0),
            c("2", 2.0),
            c("3", 3.0),
            c("4", 4.0),
            c("5", 5.0),
            c("6", 6.0),
            c("7", 7.0),
            c("8", 8.0),
            c("9", 9.0),
            c("10", 10.0),
            c("11", 11.0),
            c("12", 12.0),
            c("13", 13.0),
            c("14", 14.0),
            c("15", 15.0),
            c("16", 16.0),
            c("17", 17.0),
            c("18", 18.0),
            c("19", 19.0),
            c("20", 20.0),
            c("21", 21.0),
            c("22", 22.0),
            c("23", 23.0),
            c("24", 24.0),
            c("25", 25.0),
            c("26", 26.0),
            c("27", 27.0),
            c("28", 28.0),
            c("29", 29.0),
            c("30", 30.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "sync_interval",
        page: Page::Picture,
        label: "Sync interval",
        about: "Display refreshes a frame; it sets the frame rate only while the frame-rate cap is 0.",
        // video.vSync: frame_settings_target_fps.
        target: field(0x664, Kind::U32),
        choices: &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)],
        when: When::Reset,
        env: None,
    },
    untested(
        "desired_fps",
        "Desired frame rate",
        "A frame rate the title keeps beside the cap; no reader of it was found.",
        0x49c,
        Kind::U32,
        &[c("30", 30.0), c("40", 40.0), c("60", 60.0)],
        When::Now,
    ),
    untested(
        "directional_shadow_quality",
        "Sun shadow quality",
        "Quality of the sun's shadows.",
        0x4a0,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "global_illumination_quality",
        "Global illumination quality",
        "Quality of the global illumination.",
        0x4a8,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "graphics_quality_preset",
        "Graphics quality preset",
        "The title's graphics preset number; no reader of it was found.",
        0x4ac,
        Kind::F32,
        &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)],
        When::Now,
    ),
    untested(
        "lighting_quality",
        "Lighting quality",
        "Quality of the lighting.",
        0x4b4,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "local_shadow_quality",
        "Local shadow quality",
        "Quality of the shadows of local lights.",
        0x4b8,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "mirror_quality",
        "Mirror quality",
        "Quality of mirror reflections.",
        0x4bc,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "particle_quality",
        "Particle quality",
        "Quality of particles.",
        0x4c0,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "reflection_quality",
        "Reflection quality",
        "Quality of reflections.",
        0x4c4,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "subsurface_scatter_quality",
        "Subsurface scattering",
        "Quality of subsurface scattering (skin and the like).",
        0x4c8,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "tessellation",
        "Tessellation",
        "Tessellation level.",
        0x4d0,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "texture_quality",
        "Texture quality",
        "Texture quality; no reader of it was found.",
        0x4d4,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "volumetrics_quality",
        "Volumetrics quality",
        "Quality of volumetric effects (fog, light shafts).",
        0x4d8,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "water_quality",
        "Water quality",
        "Quality of water.",
        0x4dc,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "async_compute_enabled",
        "Asynchronous compute",
        "Lets the title run work on its asynchronous compute queue.",
        0x4f0,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "alpha_transmission",
        "Light through thin surfaces",
        "Quality of light through thin surfaces (leaves, cloth).",
        0x4f4,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "bvh_quality",
        "Ray-tracing structure quality",
        "Quality of the ray-tracing structures.",
        0x4f8,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "damage_models_enabled",
        "Damage models",
        "Damage models of vehicles and objects.",
        0x4fc,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    untested(
        "decal_quality",
        "Decal quality",
        "Quality of decals.",
        0x500,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "decoration_resolution_shift",
        "Decoration texture shift",
        "Resolution of decoration textures, as a power-of-two shift down.",
        0x504,
        Kind::I32,
        &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)],
        When::Reset,
    ),
    untested(
        "deepsurface_quality",
        "Deep surface quality",
        "Quality of deep surfaces (snow, mud, sand that deforms).",
        0x508,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "directional_screen_space_shadow_quality",
        "Sun screen-space shadows",
        "Quality of the sun's screen-space shadows.",
        0x50c,
        Kind::F32,
        &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)],
        When::Now,
    ),
    untested(
        "fur_display_quality",
        "Fur display quality",
        "Quality of fur.",
        0x514,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "grass_lod",
        "Grass detail distance",
        "Distance scale of grass detail.",
        0x518,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "hair_gpu_memory_budget",
        "Hair memory budget",
        "Memory budget of hair on the card.",
        0x51c,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "hair_simulation_quality",
        "Hair simulation quality",
        "Quality of the hair simulation.",
        0x520,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "lod_scale",
        "Object detail distance",
        "Distance scale of object detail.",
        0x524,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_global",
        "Texture distance, all",
        "Texture detail distance scale, all textures.",
        0x528,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_mat_high",
        "Texture distance, high mat.",
        "Texture detail distance scale, high-detail materials.",
        0x52c,
        Kind::F32,
        &[
            c("0.0625", 0.0625),
            c("0.125", 0.125),
            c("0.1875", 0.1875),
            c("0.25", 0.25),
            c("0.375", 0.375),
            c("0.5", 0.5),
            c("1", 1.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_mat_med",
        "Texture distance, medium mat.",
        "Texture detail distance scale, medium-detail materials.",
        0x530,
        Kind::F32,
        &[
            c("0.125", 0.125),
            c("0.25", 0.25),
            c("0.375", 0.375),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("2", 2.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_mat_low",
        "Texture distance, low mat.",
        "Texture detail distance scale, low-detail materials.",
        0x534,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_buildings",
        "Texture distance, buildings",
        "Texture detail distance scale, buildings.",
        0x538,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_objects",
        "Texture distance, objects",
        "Texture detail distance scale, objects.",
        0x53c,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_hd",
        "Texture distance, HD models",
        "Texture detail distance scale, high-detail models.",
        0x540,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_orphan_hd",
        "Texture distance, lone HD",
        "Texture detail distance scale, high-detail models without a parent.",
        0x544,
        Kind::F32,
        &[
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_lod",
        "Texture distance, distant",
        "Texture detail distance scale, distant models.",
        0x548,
        Kind::F32,
        &[
            c("0.5", 0.5),
            c("1", 1.0),
            c("1.5", 1.5),
            c("2", 2.0),
            c("3", 3.0),
            c("4", 4.0),
            c("8", 8.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_slod1",
        "Texture distance, far 1",
        "Texture detail distance scale, far models, level 1.",
        0x54c,
        Kind::F32,
        &[
            c("1", 1.0),
            c("2", 2.0),
            c("3", 3.0),
            c("4", 4.0),
            c("6", 6.0),
            c("8", 8.0),
            c("16", 16.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_slod2",
        "Texture distance, far 2",
        "Texture detail distance scale, far models, level 2.",
        0x550,
        Kind::F32,
        &[
            c("2", 2.0),
            c("4", 4.0),
            c("6", 6.0),
            c("8", 8.0),
            c("12", 12.0),
            c("16", 16.0),
            c("32", 32.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_slod3",
        "Texture distance, far 3",
        "Texture detail distance scale, far models, level 3.",
        0x554,
        Kind::F32,
        &[
            c("4", 4.0),
            c("8", 8.0),
            c("12", 12.0),
            c("16", 16.0),
            c("24", 24.0),
            c("32", 32.0),
            c("64", 64.0),
        ],
        When::Now,
    ),
    untested(
        "tex_lod_scale_slod4",
        "Texture distance, far 4",
        "Texture detail distance scale, far models, level 4.",
        0x558,
        Kind::F32,
        &[
            c("8", 8.0),
            c("16", 16.0),
            c("24", 24.0),
            c("32", 32.0),
            c("48", 48.0),
            c("64", 64.0),
            c("128", 128.0),
        ],
        When::Now,
    ),
    untested(
        "small_cull_threshold",
        "Small object cull size",
        "Size under which small objects are not drawn.",
        0x55c,
        Kind::F32,
        &[
            c("0", 0.0),
            c("0.5", 0.5),
            c("1", 1.0),
            c("2", 2.0),
            c("4", 4.0),
        ],
        When::Now,
    ),
    untested(
        "max_tex_upgrades_per_frame",
        "Texture upgrades a frame",
        "Texture detail upgrades the streamer makes a frame at most.",
        0x560,
        Kind::I32,
        &[
            c("1", 1.0),
            c("2", 2.0),
            c("5", 5.0),
            c("10", 10.0),
            c("20", 20.0),
            c("40", 40.0),
        ],
        When::Now,
    ),
    untested(
        "texture_streaming_quality",
        "Texture streaming quality",
        "Quality of texture streaming.",
        0x564,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "lens_flares_screen_res_div_exponent",
        "Lens flare resolution shift",
        "Resolution of lens flares, as a power-of-two division of the screen.",
        0x568,
        Kind::I32,
        &[
            c("0", 0.0),
            c("1", 1.0),
            c("2", 2.0),
            c("3", 3.0),
            c("4", 4.0),
        ],
        When::Start(MADE_ONCE),
    ),
    untested(
        "ped_max_texture_quality",
        "People texture limit",
        "Highest texture quality of people.",
        0x57c,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "ped_prop_max_texture_quality",
        "People props texture limit",
        "Highest texture quality of people's props.",
        0x580,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "pom_quality",
        "Parallax occlusion quality",
        "Quality of parallax occlusion mapping.",
        0x584,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "rt_directional_shadows",
        "Ray-traced sun shadows",
        "Ray-traced shadows of the sun.",
        0x588,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "rt_local_shadows",
        "Ray-traced local shadows",
        "Ray-traced shadows of local lights.",
        0x58c,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "rt_lod_light_shadows",
        "Ray-traced distant lights",
        "Ray-traced shadows of distant lights.",
        0x590,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "rt_dynamic_shadows",
        "Ray-traced moving shadows",
        "Ray-traced shadows of moving objects.",
        0x591,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "shadow_alpha_shadow_quality",
        "See-through shadow quality",
        "Quality of shadows of see-through surfaces.",
        0x59c,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "shadow_alpha_tinted_shadows",
        "Tinted see-through shadows",
        "Tinted shadows of see-through surfaces.",
        0x5a0,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "shadow_grass_shadows",
        "Grass shadows",
        "Quality of grass shadows.",
        0x5a4,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "shadow_long_shadows",
        "Long shadows",
        "Long shadows.",
        0x5a8,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "shadow_particle_shadows",
        "Particle shadows",
        "Shadows of particles.",
        0x5a9,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "shadow_soft_shadows",
        "Soft shadows",
        "Soft shadows.",
        0x5ac,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "sharpen_intensity",
        "Sharpening strength (adv.)",
        "A second sharpening strength, of the advanced part; no reader of it was found.",
        0x5b4,
        Kind::F32,
        &[
            c("0", 0.0),
            c("0.25", 0.25),
            c("0.5", 0.5),
            c("0.75", 0.75),
            c("1", 1.0),
            c("1.25", 1.25),
            c("1.5", 1.5),
            c("2", 2.0),
        ],
        When::Now,
    ),
    untested(
        "ssro_sample_count",
        "Screen-space samples",
        "Samples of the screen-space reflection and occlusion.",
        0x5b8,
        Kind::I32,
        &[c("1", 1.0), c("2", 2.0), c("4", 4.0), c("8", 8.0)],
        When::Now,
    ),
    untested(
        "transfer_queues_enabled",
        "Transfer queues",
        "Lets the title use its transfer queues.",
        0x5c4,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "tree_quality",
        "Tree quality",
        "Quality of trees.",
        0x5c8,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "tree_tessellation_enabled",
        "Tree tessellation",
        "Tessellation of trees.",
        0x5cc,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    untested(
        "ambient_lighting_quality",
        "Ambient light quality",
        GFX_ABOUT,
        0x494,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "anisotropic_filtering",
        "Game's texture filtering",
        GFX_ABOUT,
        0x498,
        Kind::U32,
        ANISO,
        When::Reset,
    ),
    untested(
        "hair_quality",
        "Hair quality",
        GFX_ABOUT,
        0x4b0,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "terrain_quality",
        "Terrain quality",
        GFX_ABOUT,
        0x5bc,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "terrain_shadow_quality",
        "Terrain shadows",
        GFX_ABOUT,
        0x5c0,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "water_reflection_quality",
        "Water reflections",
        GFX_ABOUT,
        0x5fc,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "water_refraction_quality",
        "Water refraction",
        GFX_ABOUT,
        0x600,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "particle_lighting_quality",
        "Lighting of particles",
        GFX_ABOUT,
        0x578,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "scattering_volume_quality",
        "Scattering in the air",
        GFX_ABOUT,
        0x598,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "sharpen_enabled",
        "Game's own sharpening",
        GFX_ABOUT,
        0x5b0,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    untested(
        "fsr_sharpen",
        "Game FSR's sharpening",
        FSR_ABOUT,
        0x510,
        Kind::F32,
        SHARP,
        When::Now,
    ),
    untested(
        "fsr_quality",
        "Game FSR's quality",
        FSR_ABOUT,
        0x4a4,
        Kind::U32,
        LEVEL4,
        When::Reset,
    ),
    untested(
        "imposter_quality",
        "Imposter quality",
        "Quality of imposters (flat stand-ins for distant objects).",
        0x5d0,
        Kind::I32,
        QUALITY,
        When::Now,
    ),
    untested(
        "vehicle_lod_bias",
        "Vehicle detail bias",
        "Detail bias of vehicles.",
        0x5d4,
        Kind::F32,
        &[
            c("-1", -1.0),
            c("-0.5", -0.5),
            c("0", 0.0),
            c("0.5", 0.5),
            c("1", 1.0),
        ],
        When::Now,
    ),
    untested(
        "vehicle_max_texture_quality",
        "Vehicle texture limit",
        "Highest texture quality of vehicles.",
        0x5d8,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "vehicle_hd_count",
        "High-detail vehicles",
        "Vehicles in high detail at once.",
        0x5dc,
        Kind::I32,
        &[
            c("0", 0.0),
            c("1", 1.0),
            c("2", 2.0),
            c("3", 3.0),
            c("4", 4.0),
            c("6", 6.0),
            c("8", 8.0),
        ],
        When::Start(MADE_ONCE),
    ),
    untested(
        "volumetrics_lighting_quality",
        "Volumetric lighting quality",
        "Quality of the lighting of volumetric effects.",
        0x5e0,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "volumetrics_raymarch_quality",
        "Volumetric raymarch quality",
        "Sets the sampling quality for fog, haze and clouds.",
        0x5e4,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "water_lighting_quality",
        "Water lighting quality",
        "Quality of the lighting of water.",
        0x5ec,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "water_reflection_res_x",
        "Water reflection width",
        "Width of the water reflection.",
        0x5f0,
        Kind::I32,
        &[
            c("256", 256.0),
            c("512", 512.0),
            c("1024", 1024.0),
            c("2048", 2048.0),
        ],
        When::Start(MADE_ONCE),
    ),
    untested(
        "water_reflection_res_y",
        "Water reflection height",
        "Height of the water reflection.",
        0x5f4,
        Kind::I32,
        &[
            c("128", 128.0),
            c("256", 256.0),
            c("512", 512.0),
            c("1024", 1024.0),
        ],
        When::Start(MADE_ONCE),
    ),
    untested(
        "water_reflection_ssr",
        "Water screen-space reflection",
        "Screen-space reflections on water.",
        0x5f8,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "water_simulation_quality",
        "Water simulation quality",
        "Quality of the water simulation.",
        0x604,
        Kind::I32,
        QUALITY,
        When::Reset,
    ),
    untested(
        "water_surface_wave_sim_quality",
        "Water wave simulation",
        "Quality of the water surface wave simulation.",
        0x608,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "water_tessellation_quality",
        "Water tessellation",
        "Tessellation of water.",
        0x60c,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "weapon_max_texture_quality",
        "Weapon texture limit",
        "Highest texture quality of weapons.",
        0x610,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "world_height_shadow_quality",
        "Height-map shadow quality",
        "Quality of the world height-map shadows.",
        0x614,
        Kind::F32,
        &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)],
        When::Now,
    ),
    untested(
        "map_msaa",
        "Map multisampling",
        "Multisampling of the map.",
        0x618,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "vrs_enabled",
        "Variable-rate shading",
        "Variable-rate shading.",
        0x619,
        Kind::Bool,
        SWITCH,
        When::Start(MADE_ONCE),
    ),
    untested(
        "timecycle_quality",
        "Time-of-day quality",
        "Quality of the time-of-day effects.",
        0x61c,
        Kind::I32,
        QUALITY,
        When::Start(MADE_ONCE),
    ),
    untested(
        "manual_mip_bias",
        "Texture level bias",
        "Texture level bias added by hand (below 0 sharper, above 0 blurrier).",
        0x620,
        Kind::F32,
        &[
            c("-2", -2.0),
            c("-1", -1.0),
            c("-0.5", -0.5),
            c("0", 0.0),
            c("0.5", 0.5),
            c("1", 1.0),
        ],
        When::Start(MADE_ONCE),
    ),
    game(
        "game_player_vitals",
        "Health gauges",
        GAME_ABOUT,
        0x318,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_wanted_stars",
        "Wanted stars",
        GAME_ABOUT,
        0x319,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_heat_indicators",
        "Heat gauges",
        GAME_ABOUT,
        0x31a,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_money",
        "Money",
        GAME_ABOUT,
        0x31b,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_ammo",
        "Ammo",
        GAME_ABOUT,
        0x36d,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_vehicle_names",
        "Vehicle name",
        GAME_ABOUT,
        0x31c,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_area_name",
        "Area name",
        GAME_ABOUT,
        0x372,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_objective",
        "Objective",
        GAME_ABOUT,
        0x379,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_help",
        "Help texts",
        GAME_ABOUT,
        0x377,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_tips",
        "Tips",
        GAME_ABOUT,
        0x378,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_phone_notifications",
        "Phone notifications",
        GAME_ABOUT,
        0x37b,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_threat_indicators",
        "Threat markers",
        GAME_ABOUT,
        0x36e,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_central_messages",
        "Messages in the middle",
        GAME_ABOUT,
        0x3d9,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_mini_scoreboard",
        "Small scoreboard",
        GAME_ABOUT,
        0x3d8,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_activity_stats",
        "Activity results",
        GAME_ABOUT,
        0x3da,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_radar_mode",
        "Radar",
        GAME_ABOUT,
        0x330,
        Kind::I32,
        ONMINOFF,
        When::Now,
    ),
    game(
        "game_radar_size",
        "Radar size",
        GAME_ABOUT,
        0x33c,
        Kind::I32,
        RADARSIZE,
        When::Now,
    ),
    game(
        "game_compass_mode",
        "Compass",
        GAME_ABOUT,
        0x334,
        Kind::I32,
        ONMINOFF,
        When::Now,
    ),
    game(
        "game_gps",
        "GPS line",
        GAME_ABOUT,
        0x338,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_altimeter",
        "Altimeter",
        GAME_ABOUT,
        0x344,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_radar_blip_size",
        "Radar icons",
        GAME_ABOUT,
        0x2fc,
        Kind::I32,
        NORMALLARGE,
        When::Now,
    ),
    game(
        "game_map_blip_size",
        "Map icons",
        GAME_ABOUT,
        0x300,
        Kind::I32,
        NORMALLARGE,
        When::Now,
    ),
    game(
        "game_reticle_type",
        "Crosshair",
        GAME_ABOUT,
        0x388,
        Kind::I32,
        RETICLE,
        When::Now,
    ),
    game(
        "game_reticle_opacity",
        "Crosshair opacity",
        GAME_ABOUT,
        0x390,
        Kind::F32,
        TEN,
        When::Now,
    ),
    game(
        "game_reticle_aim_opacity",
        "Crosshair, aiming",
        GAME_ABOUT,
        0x394,
        Kind::F32,
        TEN,
        When::Now,
    ),
    game(
        "game_reticle_messages",
        "Crosshair messages",
        GAME_ABOUT,
        0x399,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_subtitles",
        "Subtitles",
        GAME_ABOUT,
        0x360,
        Kind::I32,
        MODE5,
        When::Now,
    ),
    game(
        "game_subtitles_background",
        "Subtitles' background",
        GAME_ABOUT,
        0x364,
        Kind::I32,
        SUBBACK,
        When::Now,
    ),
    game(
        "game_subtitles_speaker",
        "Who speaks",
        GAME_ABOUT,
        0x370,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_closed_captions",
        "Described sounds",
        GAME_ABOUT,
        0x368,
        Kind::I32,
        CAPTIONS,
        When::Now,
    ),
    game(
        "game_world_prompts",
        "Buttons in the world",
        GAME_ABOUT,
        0x3f1,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_corner_prompts",
        "Buttons in the corner",
        GAME_ABOUT,
        0x3f2,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_minigame_prompts",
        "Mini-game buttons",
        GAME_ABOUT,
        0x3f0,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_door_markers",
        "Door markers",
        GAME_ABOUT,
        0x3f4,
        Kind::I32,
        ONMINOFF,
        When::Now,
    ),
    game(
        "game_vehicle_prompts",
        "Vehicle buttons",
        GAME_ABOUT,
        0x3f8,
        Kind::I32,
        OFFMINON,
        When::Now,
    ),
    game(
        "game_interaction_markers",
        "Interaction markers",
        GAME_ABOUT,
        0x3fc,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_prompt_pinning",
        "Pinned prompts",
        GAME_ABOUT,
        0x3fd,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_units",
        "Distances and speeds",
        GAME_ABOUT,
        0x414,
        Kind::I32,
        UNITS,
        When::Now,
    ),
    game(
        "game_temperature",
        "Temperature unit",
        GAME_ABOUT,
        0x41c,
        Kind::I32,
        UNITS,
        When::Now,
    ),
    game(
        "game_clock",
        "Clock",
        GAME_ABOUT,
        0x420,
        Kind::I32,
        CLOCK,
        When::Now,
    ),
    game(
        "game_colorblind",
        "Colour-blind mode",
        GAME_ABOUT,
        0x2d8,
        Kind::I32,
        MODE4,
        When::Now,
    ),
    game(
        "game_contrast_player",
        "High contrast, player",
        GAME_ABOUT,
        0x2f4,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_contrast_allies",
        "High contrast, allies",
        GAME_ABOUT,
        0x2f5,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_contrast_threat",
        "High contrast, threats",
        GAME_ABOUT,
        0x2f6,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_pitch_foot",
        "Camera height on foot",
        GAME_ABOUT,
        0x90,
        Kind::I32,
        LOWHIGH,
        When::Now,
    ),
    game(
        "game_pitch_vehicle",
        "Camera height in vehicle",
        GAME_ABOUT,
        0x94,
        Kind::I32,
        LOWHIGH,
        When::Now,
    ),
    game(
        "game_follow_pitch_foot",
        "Camera follow on foot",
        GAME_ABOUT,
        0xa0,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_follow_pitch_vehicle",
        "Camera follow in vehicle",
        GAME_ABOUT,
        0xc4,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_camera_bob",
        "Camera sway",
        GAME_ABOUT,
        0xd8,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_head_bob",
        "Head bob, first person",
        GAME_ABOUT,
        0xfc,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_auto_level",
        "Auto-level, first person",
        GAME_ABOUT,
        0xf8,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_fov",
        "First-person view angle",
        GAME_ABOUT,
        0xf0,
        Kind::U32,
        FOV,
        When::Now,
    ),
    game(
        "game_blur_strength",
        "Motion blur strength",
        GAME_ABOUT,
        0x13c,
        Kind::U32,
        FIVE,
        When::Now,
    ),
    game(
        "game_hit_effects",
        "Hit effects",
        GAME_ABOUT,
        0x144,
        Kind::U32,
        FIVE,
        When::Now,
    ),
    game(
        "game_blood",
        "Blood",
        GAME_ABOUT,
        0x2e0,
        Kind::I32,
        LOWHIGH,
        When::Now,
    ),
    game(
        "game_look_h",
        "Look, left-right",
        GAME_ABOUT,
        0x188,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_look_v",
        "Look, up-down",
        GAME_ABOUT,
        0x18c,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_aim_h",
        "Aim, left-right",
        GAME_ABOUT,
        0x190,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_aim_v",
        "Aim, up-down",
        GAME_ABOUT,
        0x194,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_look_accel",
        "Look acceleration",
        GAME_ABOUT,
        0x198,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_aim_accel",
        "Aim acceleration",
        GAME_ABOUT,
        0x19c,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_fp_look_h",
        "1st person look, side",
        GAME_ABOUT,
        0x1c8,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_fp_look_v",
        "1st person look, up-down",
        GAME_ABOUT,
        0x1cc,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_fp_aim_h",
        "1st person aim, side",
        GAME_ABOUT,
        0x1d0,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_fp_aim_v",
        "1st person aim, up-down",
        GAME_ABOUT,
        0x1d4,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_fp_look_accel",
        "1st person look accel.",
        GAME_ABOUT,
        0x1d8,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_fp_aim_accel",
        "1st person aim accel.",
        GAME_ABOUT,
        0x1dc,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_lock_on",
        "Aiming on foot",
        GAME_ABOUT,
        0x248,
        Kind::I32,
        LOCKON,
        When::Now,
    ),
    game(
        "game_aim_assist",
        "Aim assist",
        GAME_ABOUT,
        0x24c,
        Kind::U32,
        LEVEL4,
        When::Now,
    ),
    game(
        "game_aim_mode",
        "Aim button",
        GAME_ABOUT,
        0x294,
        Kind::I32,
        HOLDTAP,
        When::Now,
    ),
    game(
        "game_invert_look",
        "Inverted look",
        GAME_ABOUT,
        0x208,
        Kind::I32,
        INVERT,
        When::Now,
    ),
    game(
        "game_invert_move",
        "Inverted movement",
        GAME_ABOUT,
        0x20c,
        Kind::I32,
        INVERT,
        When::Now,
    ),
    game(
        "game_dead_zone_left",
        "Left stick dead zone",
        GAME_ABOUT,
        0x218,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_dead_zone_right",
        "Right stick dead zone",
        GAME_ABOUT,
        0x21c,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_vibration",
        "Game's vibration",
        GAME_ABOUT,
        0x230,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_hold_assist",
        "Hold assist",
        GAME_ABOUT,
        0x26c,
        Kind::U32,
        SWITCH,
        When::Now,
    ),
    game(
        "game_hold_delay",
        "Hold delay",
        GAME_ABOUT,
        0x270,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_volume",
        "Overall volume",
        GAME_ABOUT,
        0x30,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_volume_sfx",
        "Effects volume",
        GAME_ABOUT,
        0x34,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_volume_music",
        "Music volume",
        GAME_ABOUT,
        0x40,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_volume_dialogue",
        "Voices volume",
        GAME_ABOUT,
        0x3c,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_volume_ui",
        "Interface volume",
        GAME_ABOUT,
        0x38,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_gps_audio",
        "GPS voice",
        GAME_ABOUT,
        0x58,
        Kind::I32,
        GPSAUDIO,
        When::Now,
    ),
    game(
        "game_mono",
        "Mono sound",
        GAME_ABOUT,
        0x51,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_narration",
        "Menus read aloud",
        NARRATION_ABOUT,
        0x428,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_narration_volume",
        "Reading voice volume",
        NARRATION_ABOUT,
        0x42c,
        Kind::U32,
        TEN,
        When::Now,
    ),
    game(
        "game_narration_speed",
        "Reading voice speed",
        NARRATION_ABOUT,
        0x430,
        Kind::I32,
        MODE8,
        When::Now,
    ),
    game(
        "game_no_tinnitus",
        "No ringing in the ears",
        GAME_ABOUT,
        0x50,
        Kind::Bool,
        SWITCH,
        When::Now,
    ),
    game(
        "game_voice_budget",
        "Sounds at once",
        WORLD_ABOUT,
        0x6a8,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_ambisonic_budget",
        "Surround ambience",
        WORLD_ABOUT,
        0x6ac,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_environment_groups",
        "Sound in places",
        WORLD_ABOUT,
        0x6b0,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_environment_metrics",
        "Echo computing",
        WORLD_ABOUT,
        0x6b4,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_ped_density",
        "People in the streets",
        WORLD_ABOUT,
        0x6d0,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_vehicle_density",
        "Traffic",
        WORLD_ABOUT,
        0x6d4,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_ai_behavior",
        "AI, behaviour",
        WORLD_ABOUT,
        0x688,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_ai_components",
        "AI, components",
        WORLD_ABOUT,
        0x68c,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_ai_motion",
        "AI, movement",
        WORLD_ABOUT,
        0x690,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_ai_timeslicing",
        "AI, time slices",
        WORLD_ABOUT,
        0x694,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
    game(
        "game_physics",
        "Physics quality",
        WORLD_ABOUT,
        0x6e8,
        Kind::I32,
        QUALITY,
        When::Start(WORLD_RESTART),
    ),
];

// The game's own options, at their offsets in its settings block, and the
// numbers of its lists as its own tables hold them. Found and added by
// DexterZoo. Lists whose names in the game are not known go by number.
const GAME_ABOUT: &str = "The game's own option. Not tested in depth. Default leaves what you have in the game; if nothing changes at once, restart.";
// These budgets can affect resource allocation. No live resize is verified.
const WORLD_RESTART: &str = "apply world and sound budgets when the game starts";
const WORLD_ABOUT: &str = "The game's own level. Default keeps the game's choice. Changes take effect at the next start. Performance has not been measured.";
const NARRATION_ABOUT: &str = "The game reads its menus aloud. Not tested in depth on a PC. Default leaves what you have in the game.";
const FIVE: &[Choice] = &[
    c("0", 0.0),
    c("1", 1.0),
    c("2", 2.0),
    c("3", 3.0),
    c("4", 4.0),
    c("5", 5.0),
];
const FOV: &[Choice] = &[
    c("0", 0.0),
    c("1", 1.0),
    c("2", 2.0),
    c("3", 3.0),
    c("4", 4.0),
    c("5", 5.0),
    c("6", 6.0),
    c("7", 7.0),
    c("8", 8.0),
    c("9", 9.0),
    c("10", 10.0),
    c("11", 11.0),
    c("12", 12.0),
    c("13", 13.0),
];
const TEN: &[Choice] = &[
    c("0", 0.0),
    c("1", 1.0),
    c("2", 2.0),
    c("3", 3.0),
    c("4", 4.0),
    c("5", 5.0),
    c("6", 6.0),
    c("7", 7.0),
    c("8", 8.0),
    c("9", 9.0),
    c("10", 10.0),
];
const LOWHIGH: &[Choice] = &[c("low", 0.0), c("medium", 1.0), c("high", 2.0)];
const ONMINOFF: &[Choice] = &[c("on", 0.0), c("minimal", 1.0), c("off", 2.0)];
const OFFMINON: &[Choice] = &[c("off", 0.0), c("minimal", 1.0), c("on", 2.0)];
const RADARSIZE: &[Choice] = &[c("small", 0.0), c("normal", 1.0)];
const NORMALLARGE: &[Choice] = &[c("normal", 0.0), c("large", 1.0)];
const RETICLE: &[Choice] = &[
    c("complex", 0.0),
    c("simple", 1.0),
    c("dot", 2.0),
    c("off", 3.0),
];
const MODE4: &[Choice] = &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)];
const MODE5: &[Choice] = &[
    c("0", 0.0),
    c("1", 1.0),
    c("2", 2.0),
    c("3", 3.0),
    c("4", 4.0),
];
const MODE8: &[Choice] = &[
    c("1", 0.0),
    c("2", 1.0),
    c("3", 2.0),
    c("4", 3.0),
    c("5", 4.0),
    c("6", 5.0),
    c("7", 6.0),
    c("8", 7.0),
];
const UNITS: &[Choice] = &[c("0", 0.0), c("1", 1.0), c("2", 2.0)];
const CLOCK: &[Choice] = &[c("12h", 1.0), c("24h", 2.0)];
const SUBBACK: &[Choice] = &[c("off", 0.0), c("transparent", 1.0), c("solid", 2.0)];
const CAPTIONS: &[Choice] = &[c("off", 0.0), c("1", 1.0), c("2", 2.0), c("full", 3.0)];
const LOCKON: &[Choice] = &[c("assisted", 0.0), c("assisted free", 1.0), c("free", 2.0)];
const HOLDTAP: &[Choice] = &[c("hold", 0.0), c("tap", 1.0)];
const INVERT: &[Choice] = &[
    c("off", 0.0),
    c("vertical", 1.0),
    c("horizontal", 2.0),
    c("both", 3.0),
];
const GPSAUDIO: &[Choice] = &[
    c("on", 0.0),
    c("phone", 1.0),
    c("voice", 2.0),
    c("off", 3.0),
];

#[cfg(test)]
mod made_once_tests {
    use super::{MADE_ONCE, SETTINGS, Target, When};

    /// The fields read where resources are made (the title's start, or a
    /// callback of its frame reset), or that may size one with no reader
    /// found, and that are not in the title's restart list
    /// (`frame_settings_needs_restart_cmp`). By DexterZoo.
    const MADE: &[usize] = &[
        0x4D8, 0x4DC, 0x4F0, 0x4F8, 0x51C, 0x568, 0x57C, 0x580, 0x588, 0x58C, 0x590, 0x591, 0x59C,
        0x5A0, 0x5A8, 0x5A9, 0x5C4, 0x5D8, 0x5DC, 0x5F0, 0x5F4, 0x5F8, 0x608, 0x60C, 0x610, 0x618,
        0x619, 0x61C, 0x620,
    ];

    /// A field made once never changes in play, and only those wait with
    /// [`MADE_ONCE`].
    #[test]
    fn a_field_made_once_waits_for_the_next_start() {
        for s in SETTINGS {
            let Target::Field { at, .. } = s.target else {
                continue;
            };
            if MADE.contains(&at) {
                assert_eq!(
                    s.when,
                    When::Start(MADE_ONCE),
                    "{}: made once, at start",
                    s.key
                );
            } else {
                assert_ne!(s.when, When::Start(MADE_ONCE), "{}: not made once", s.key);
            }
        }
        let made = SETTINGS
            .iter()
            .filter(|s| s.when == When::Start(MADE_ONCE))
            .count();
        assert_eq!(made, MADE.len());
    }
}

#[cfg(test)]
mod full_size_reflections_tests {
    use super::{SETTINGS, Target, When};

    #[test]
    fn full_size_reflections_are_a_switch_of_the_menu_and_the_file_read_at_start() {
        let s = SETTINGS
            .iter()
            .find(|s| s.key == "full_size_reflections")
            .expect("full_size_reflections is no option");
        assert_eq!((s.target, s.env), (Target::FullSizeReflections, None));
        assert_eq!(
            s.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(),
            [("off", 0.0), ("on", 1.0)]
        );
        assert!(matches!(s.when, When::Start(_)));
        assert!(!s.target.in_block());
        assert_eq!(s.target.layer_default(), Some("off"));
    }

    #[test]
    fn glass_and_water_are_independent_startup_switches_off_by_default() {
        for (key, target) in [
            ("full_size_glass", Target::FullSizeGlass),
            ("full_size_water", Target::FullSizeWater),
        ] {
            let option = SETTINGS
                .iter()
                .find(|s| s.key == key)
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!((option.target, option.env), (target, None));
            assert!(matches!(option.page, super::Page::Picture));
            assert_eq!(option.target.layer_default(), Some("off"));
            assert!(!option.target.in_block());
            assert!(matches!(option.when, When::Start(_)));
            assert_eq!(option.choices, super::SWITCH);
        }
    }

    #[test]
    fn rain_fix_is_a_live_override_following_the_launcher_default() {
        let s = SETTINGS
            .iter()
            .find(|s| s.key == "rain_fix")
            .expect("rain_fix is no option");
        assert_eq!((s.target, s.env), (Target::RainFix, None));
        assert_eq!(
            s.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(),
            [("off", 0.0), ("on", 1.0)]
        );
        assert_eq!(s.when, When::Now);
        assert!(!s.target.in_block());
        assert_eq!(s.target.layer_default(), Some("as the launcher started it"));
    }
}
