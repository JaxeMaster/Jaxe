#![allow(unsafe_code)]

pub mod config;
pub mod display;
pub mod engine;
pub mod f10;
pub mod gameplay_fov;
pub mod gpu_caps;
mod graphics;
pub mod hook;
pub mod menu;
pub mod native_extent;
mod rows;
pub mod shared;
pub mod sys;
pub mod ultrawide;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use jaxe_game::resolution::{self, Output, Upscaler};
use jaxe_probe::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct BootAppliedState {
    pub upscaler: i32,
    pub fsr_missing: bool,
    pub quality: i32,
    pub aspect: i32,
    pub rx: u32,
    pub ry: u32,
    /// Whether `rx`x`ry` is forced on the title: false when it keeps its own modes.
    pub sized: bool,
    pub aspect_override: Option<f32>,
    pub use_vi_ultrawide: bool,
    pub hud_scale: f32,
    pub native_pool: bool,
}

static LOG_LOCK: Mutex<()> = Mutex::new(());
static START_TIME: OnceLock<Instant> = OnceLock::new();
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
struct Boot {
    state: BootAppliedState,
    mode: resolution::AppliedOutput,
    scaling: resolution::Scaling,
    capacity: Option<jaxe_game::pool_sizes::Capacity>,
}

static BOOT: OnceLock<Boot> = OnceLock::new();

pub fn enabled() -> bool {
    crate::settings::get().title.menu
}

pub fn boot_state() -> Option<BootAppliedState> {
    BOOT.get().map(|b| b.state)
}

fn resize(w: u32, h: u32) -> Option<(&'static resolution::AppliedOutput, f64)> {
    let boot = BOOT.get()?;
    let hud = f64::from(config::hud_scale());
    if !jaxe_gpu::d3d12x::takes_output_width(w) || !ultrawide::fits(boot.capacity, (w, h), ultrawide::running_scale(boot)) {
        return None;
    }
    Some((&boot.mode, hud))
}

pub fn output_changes_live(w: u32, h: u32) -> bool {
    resize(w, h).is_some_and(|(mode, hud)| mode.fits(w, h, hud))
}

pub fn apply_live_output(w: u32, h: u32) -> bool {
    let aspect = config::aspect_ratio_value(config::aspect_ratio());
    resize(w, h).is_some_and(|(mode, hud)| mode.apply(w, h, aspect, hud))
}

pub(crate) fn data_dir() -> PathBuf {
    DATA_DIR
        .get()
        .cloned()
        .unwrap_or_else(sys::exe_dir)
}

pub(crate) fn elapsed_s() -> f64 {
    START_TIME.get_or_init(Instant::now).elapsed().as_secs_f64()
}

pub(crate) fn log(line: &str) {
    tracing::info!(target: "jaxe_menu", "{line}");
    let _g = LOG_LOCK.lock();
    let t = elapsed_s();
    let path = data_dir().join("jaxe-menu.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[t={t:6.2}s] {line}");
    }
}

/// The backend this boot runs for the menu's `ups`: an FSR pick without FSR running is Native, since the menu's
/// scale for anything but the title's own upscaler is 1.0 (`ultrawide::internal_scale`).
fn booted_upscaler(ups: i32, fsr_active: bool) -> i32 {
    let fsr = ups == Upscaler::Fsr3 as i32 || ups == Upscaler::Fsr4 as i32;
    if fsr && !fsr_active { Upscaler::Off as i32 } else { ups }
}

fn menu_output(output: Option<Output>, aspect_override: Option<f32>) -> Option<(u32, u32)> {
    let (base_w, base_h) = match output {
        Some(Output::Size(w, h)) => (w, h),
        None if aspect_override.is_none() => return resolution::automatic_output(),
        _ => {
            let (w, h) = jaxe_win32::window::screen_size().unwrap_or((1920, 1080));
            if resolution::native_tall((w, h)) { (w, h) } else { (w.max(1280), h.max(720)) }
        }
    };
    let (mut rx, mut ry) = if let Some(ar) = aspect_override {
        let cur_ar = (base_w as f32) / (base_h as f32);
        if (cur_ar - ar).abs() < 0.06 {
            (base_w, base_h)
        } else if cur_ar > ar {
            (((base_h as f32) * ar).round() as u32, base_h)
        } else {
            (base_w, ((base_w as f32) / ar).round() as u32)
        }
    } else {
        (base_w, base_h)
    };
    rx = (rx.max(640) + 1) & !1;
    ry = (ry.max(360) + 1) & !1;
    Some((rx, ry))
}

/// The output the title will start with, for the shader steps before it.
pub fn planned_output() -> Option<(u32, u32)> {
    let display = &crate::settings::get().display;
    if enabled() {
        menu_output(display.output, config::aspect_ratio_value(display.aspect_ratio.row()))
    } else {
        resolution::asked_output()
    }
}

pub fn resolve_output(data_dir: &Path, fsr_files: bool, shared: bool, scaling: resolution::Scaling) -> BootAppliedState {
    let _ = START_TIME.set(Instant::now());
    let _ = DATA_DIR.set(data_dir.to_path_buf());
    config::load();
    let display = &crate::settings::get().display;
    let aspect_idx = config::aspect_ratio();
    let res_preset = config::output_res_preset();
    let aspect_override = config::aspect_ratio_value(aspect_idx);
    let size = menu_output(display.output, aspect_override);
    let sized = size.is_some();
    let (rx, ry) = size.unwrap_or_else(resolution::default_output);

    let ups = config::upscaler_backend();
    let qual = config::upscaler_quality();
    match scaling.external {
        Some(preset) => log(&format!(
            "boot: Vulkan upscaler (method={}, quality={})",
            gpu_caps::name(gpu_caps::upscaler(ups)),
            preset.name()
        )),
        None if display.fidelityfx().preset().is_some() => log(&format!(
            "boot: display.upscaler asks for AMD FSR but there is no {} under paths.deps -> Native 1.0x",
            jaxe_hle::modules::fidelityfx::DLL
        )),
        None => {}
    }

    let is_stock_16_9 = resolution::MODES.contains(&(rx, ry))
        && aspect_override.is_none_or(|a| (a - (16.0 / 9.0)).abs() < 0.02);
    let use_vi_ultrawide = sized && !is_stock_16_9;
    let booted = booted_upscaler(ups, scaling.external.is_some());
    let native_pool = shared || scaling.scale() >= 1.0;
    log(&format!(
        "boot: {} -> {} (aspect={}, preset={}, native_pool={native_pool})",
        if use_vi_ultrawide { "VI-Ultrawide mode" } else { "stock 16:9 mode" },
        if sized { format!("{rx}x{ry}") } else { "the game's modes".to_owned() },
        config::aspect_ratio_name(aspect_idx),
        config::output_res_name(res_preset)
    ));
    BootAppliedState {
        upscaler: booted,
        fsr_missing: !fsr_files,
        quality: qual,
        aspect: aspect_idx,
        rx,
        ry,
        sized,
        aspect_override,
        use_vi_ultrawide,
        hud_scale: config::hud_scale(),
        native_pool,
    }
}

pub fn install_graphics(image_base: usize) {
    menu::install_pages(image_base);
    // Without the menu, config.toml's values still reach the title's settings.
    config::seed();
    if config::small_objects_scale() != 1.0 || config::title_gi_off() || config::overrides() != 0 {
        engine::install(image_base);
        engine::mark_engine_dirty(config::overrides());
    }
}

pub fn install(image_base: usize, mut state: BootAppliedState, output: resolution::AppliedOutput, scaling: resolution::Scaling, capacity: Option<jaxe_game::pool_sizes::Capacity>) {
    state.sized = output.size.is_some();
    (state.rx, state.ry) = output.size.unwrap_or_else(resolution::default_output);
    state.use_vi_ultrawide = output.ultrawide();
    state.upscaler = booted_upscaler(state.upscaler, scaling.external.is_some());
    if let Some(preset) = scaling.external {
        state.quality = shared::quality_index(preset);
    }
    let _ = BOOT.set(Boot { state, mode: output, scaling, capacity });
    engine::mark_engine_dirty(config::overrides());
    log(&format!(
        "jaxe-menu native (Jaxe fast) installing at image_base={image_base:#x}; data_dir={} ({})",
        data_dir().display(),
        config::summary()
    ));
    hook::install_at(image_base);
    f10::install();
}

#[cfg(test)]
mod tests {
    use super::*;
    use jaxe_game::resolution::Upscaler as B;

    #[test]
    fn the_backend_a_boot_records_renders_at_the_scale_that_runs() {
        let cases = [
            ("FSR 4 without its files", B::Fsr4, false, B::Off),
            ("FSR 3 without its files", B::Fsr3, false, B::Off),
            ("FSR 4 running", B::Fsr4, true, B::Fsr4),
            ("the game's own", B::Title, false, B::Title),
        ];
        for (name, ups, fsr_active, want) in cases {
            let booted = booted_upscaler(ups as i32, fsr_active);
            assert_eq!(booted, want as i32, "case {name}");
            for quality in 0..6 {
                // Without FSR the menu's scale is what runs; the recorded backend must give that scale too.
                if !fsr_active {
                    assert_eq!(
                        ultrawide::internal_scale(booted, quality),
                        ultrawide::internal_scale(ups as i32, quality),
                        "case {name}, quality {quality}"
                    );
                }
            }
        }
    }
}
