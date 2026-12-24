mod native_jobs;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use jaxe_game::{frame_rate, resolution::{self, Fsr4Preset, Scaling, Upscaler}};
use jaxe_game::graphics_settings::{Graphics, Quality};

#[derive(Clone, Copy)]
pub enum Mode {
    Bind { imports: bool },
    Execute { play: bool },
}

fn check_cpu_features_with(has_avx2: bool) -> Result<()> {
    if has_avx2 {
        return Ok(());
    }
    anyhow::bail!("this CPU does not support AVX2, which Xbox Series titles require");
}

fn check_cpu_features() -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    let has_avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let has_avx2 = true;
    check_cpu_features_with(has_avx2)
}

fn attach_fsr(preset: Option<Fsr4Preset>, menu: bool) -> Option<Fsr4Preset> {
    if preset.is_none() && !menu {
        return None;
    }
    let settings = crate::settings::get();
    jaxe_hle::modules::fidelityfx::set_prefer_fsr3(
        settings.display.upscaler == jaxe_game::resolution::Upscaler::Fsr3,
    );
    let dir = settings.paths.fsr4();
    if preset.is_none() {
        jaxe_hle::modules::fidelityfx::defer_attach();
    }
    match jaxe_hle::modules::fidelityfx::ask(&dir) {
        Ok(what) => {
            println!("fsr4: {what}{}", if preset.is_some() { "" } else { " (ready for the menu to switch to)" });
            preset
        }
        Err(why) => {
            if preset.is_some() {
                println!("fsr4: {why}: the game's own upscaler runs");
            }
            None
        }
    }
}

/// The display the benchmark reports: the output the patches applied (the title's own default when
/// they refused), its render extent and the upscaler that is really in place.
struct DisplayReport {
    output: [u32; 2],
    render: [u32; 2],
    upscaler: String,
}

fn display_report(
    applied_output: Option<(u32, u32)>,
    scaling: Scaling,
    display: &crate::settings::Display,
) -> DisplayReport {
    let output = applied_output.unwrap_or_else(resolution::default_output);
    DisplayReport {
        output: output.into(),
        render: scaling.extent(output).into(),
        upscaler: crate::benchmark::provenance::upscaler_name(display, scaling.external),
    }
}

static DEPTH_OF_FIELD_DISABLED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

pub fn depth_of_field_active() -> bool {
    DEPTH_OF_FIELD_DISABLED.get().is_none()
}

fn finish_play() {
    jaxe_linux::crash::external::stage(jaxe_linux::crash::external::Stage::Exiting);
    jaxe_runtime::mods::shutdown();
    jaxe_gpu::external::clear_pre_upscale_hooks();
    jaxe_gpu::light::flush();
    crate::jaxe_menu::config::flush_hud_press();
    let generated = jaxe_gpu::vk::dlssg::generated_frames();
    if generated > 0 || !matches!(crate::settings::get().display.frame_generation, crate::settings::FrameGeneration::Off | crate::settings::FrameGeneration::Fsr) {
        tracing::info!(generated, "Frame generation: generated frames accepted for presentation");
    }
}

/// Whether this is a downtown or flight route run, which loads no mods.
fn route_run() -> bool {
    matches!(
        jaxe_runtime::settings::settings().script.as_ref().map(|s| &s.route),
        Some(jaxe_runtime::route::Route::Downtown | jaxe_runtime::route::Route::Flight(_))
    )
}

struct Discovery<'a> {
    exe: &'a Path,
    bytes: Vec<u8>,
    hash: String,
    selection: Option<jaxe_gpu::vk::context::Selection>,
    fsr_files: bool,
    route: bool,
    mode: Mode,
}

struct LaunchPlan<'a> {
    exe: &'a Path,
    hash: String,
    build: Option<jaxe_game::SupportedBuild>,
    display: DisplayPlan,
    graphics: GraphicsPlan,
    memory: MemoryPlan,
    patches: PatchPlan,
    services: ServicePlan,
}

struct DisplayPlan {
    scaling: Scaling,
    interval_ms: Option<f64>,
    output: Option<(u32, u32)>,
    menu: Option<crate::jaxe_menu::BootAppliedState>,
    shared: bool,
    xess: bool,
}

struct GraphicsPlan {
    selection: Option<jaxe_gpu::vk::context::Selection>,
    settings: &'static Graphics,
    sun: crate::shadows::Preset,
}

struct MemoryPlan {
    local_vram_mib: Option<u64>,
    integrated: bool,
    heavy_graphics: bool,
    series_s: bool,
    series_s_heavy_graphics: bool,
    workers: Option<usize>,
    decoded_store_gib: Option<u64>,
}

struct PatchPlan {
    recording: jaxe_game::recording_threads::Plan,
    tall: bool,
    shadows: jaxe_gpu::d3d12x::pro_shadows::Passes,
    small_light_occlusion: bool,
}

struct ServicePlan {
    mode: Mode,
    saves: PathBuf,
    route: bool,
    rr_dir: Option<PathBuf>,
    require_rr: bool,
}

struct Prepared {
    graphics: jaxe_gpu::frame::Active,
    title: jaxe_loader::NativeTitle,
    services: ServicePlan,
}

pub fn run(exe: &Path, mode: Mode) -> Result<()> {
    let discovery = discover(exe, mode)?;
    let (plan, bytes) = resolve(discovery)?;
    match prepare(plan, bytes)? {
        Some(session) => play(session),
        None => Ok(()),
    }
}

fn discover(exe: &Path, mode: Mode) -> Result<Discovery<'_>> {
    let settings = crate::settings::get();
    let execute = matches!(mode, Mode::Execute { .. });
    let route = execute && route_run();
    let bytes = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let hash = blake3::hash(&bytes).to_hex().to_string();
    // A pool view's hole is allocated in the title's cgroup while dumped, and the OOM cuts the core.
    if !settings.dev.dump_shared
        && let Err(why) = jaxe_linux::crash::leave_shared_memory_out_of_cores()
    {
        tracing::warn!("core dumps keep shared memory: {why}");
    }
    if execute {
        check_cpu_features()?;
        jaxe_linux::wait::supported().map_err(anyhow::Error::msg)?;
        // Before the network is cut, so programs started for mods can be given it.
        if let Some(folder) = settings.title.mods.as_deref()
            && !route
        {
            jaxe_runtime::mods::start_programs(folder);
        }
        jaxe_win32::steam_overlay::keep_sockets_on_host();
        // Must run before any thread starts.
        let network = jaxe_linux::net::isolate_loopback_only().map_err(anyhow::Error::msg)?;
        if network == jaxe_linux::net::NetworkIsolation::SocketsRefused {
            tracing::info!("this host keeps programs from a network of their own; the game's network sockets are refused instead");
        }
        // Timer slack and nice are set before any thread spawns so every thread inherits them.
        jaxe_hle::runtime::use_console_timers();
        jaxe_gpu::d3d12x::draw_probe::start(settings.dev.draw_probe.clone().map(Into::into));
    }
    crate::logging::start_writer();
    if execute {
        jaxe_win32::window::connect_display().map_err(anyhow::Error::msg).inspect_err(|_| {
            if let Some(channel) = crate::CHANNEL.get() {
                channel.send(&crate::run::channel::Message::NoDisplay);
            }
        })?;
    }
    let fsr_files = execute && settings.paths.fsr4().join(jaxe_hle::modules::fidelityfx::DLL).is_file();
    let selection = execute.then(jaxe_gpu::vk::VkContext::select).transpose()?;
    Ok(Discovery { exe, bytes, hash, selection, fsr_files, route, mode })
}

fn resolve(discovery: Discovery<'_>) -> Result<(LaunchPlan<'_>, Vec<u8>)> {
    let Discovery { exe, bytes, hash, selection, fsr_files, route, mode } = discovery;
    let settings = crate::settings::get();
    let execute = matches!(mode, Mode::Execute { .. });
    let build = jaxe_game::identify(&hash);
    let display = &settings.display;
    let saves = settings.paths.saves.to_path_buf();
    let shared = execute && settings.live_upscaling() && fsr_files;
    let xess = execute && display.upscaler == Upscaler::Xess;
    let with_menu = execute && crate::jaxe_menu::enabled();
    let scaling = display.scaling(with_menu);
    let menu = with_menu.then(|| {
        let available = Scaling { external: scaling.external.filter(|_| fsr_files || xess), ..scaling };
        crate::jaxe_menu::resolve_output(&saves, fsr_files, shared, available)
    });
    let output = match menu {
        Some(st) => st.sized.then_some((st.rx, st.ry)),
        None if execute => resolution::asked_output(),
        None => None,
    };
    let graphics = &settings.graphics;
    let adapter = selection.as_ref().and_then(|s| s.adapter());
    let memory = MemoryPlan {
        local_vram_mib: adapter.as_ref().map(|a| a.local_vram_mib),
        integrated: adapter.is_some_and(|a| a.integrated),
        heavy_graphics: graphics.needs_larger_pools(),
        series_s: settings.title.console == jaxe_gpu::console::Console::SeriesS,
        series_s_heavy_graphics: graphics.exceeds_series_s(),
        workers: settings.dev.streaming_budget.map(|w| w.get() as usize),
        decoded_store_gib: settings.dev.decoded_store_gib.map(|g| u64::from(g.get())),
    };
    let patches = PatchPlan {
        recording: resolve_recording_plan(settings, crate::settings::decided(), execute),
        tall: build.is_some() && menu.is_none() && output.is_some_and(resolution::native_tall),
        shadows: settings.rt_shadow_passes(),
        small_light_occlusion: settings.dev.small_light_occlusion,
    };
    let rr_dir = (execute && settings.amd_ray_regeneration()).then(|| settings.paths.ray_regeneration());
    let require_rr = execute && display.ray_regeneration && settings.dev.script.benchmark_flight.is_some();
    if require_rr && rr_dir.is_none() {
        anyhow::bail!("AMD Ray Regeneration unavailable for this benchmark");
    }
    let plan = LaunchPlan {
        exe, hash, build,
        display: DisplayPlan { output, menu, scaling, shared, xess, interval_ms: frame_rate::asked_interval_ms() },
        graphics: GraphicsPlan { selection, settings: graphics, sun: crate::shadows::Preset::from_graphics(graphics) },
        memory, patches,
        services: ServicePlan { mode, saves, route, rr_dir, require_rr },
    };
    Ok((plan, bytes))
}

fn resolve_recording_plan(
    settings: &crate::settings::Settings,
    decided: &crate::settings::Decided,
    execute: bool,
) -> jaxe_game::recording_threads::Plan {
    if decided.recording_stock_fallback {
        if execute {
            tracing::warn!("recording threads: unsupported title build, keeping stock 5 threads");
        }
        return jaxe_game::recording_threads::Plan::Stock;
    }
    jaxe_game::recording_threads::Plan::resolve(
        settings.experiments.recording_threads.0 as usize,
        settings.experiments.recording_async_compute,
        execute && decided.lighting_first.is_on(),
    )
}

fn prepare(plan: LaunchPlan<'_>, bytes: Vec<u8>) -> Result<Option<Prepared>> {
    let exe = plan.exe;
    let settings = crate::settings::get();
    let display = &settings.display;
    let execute = matches!(plan.services.mode, Mode::Execute { .. });
    let hash = &plan.hash;
    let label = plan.build.map_or("unknown", |build| build.label());
    println!("build          {label} ({hash})");
    let saves = &plan.services.saves;
    let data_subdir = |sub: String| -> Result<std::path::PathBuf> {
        let dir = saves.join(sub);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(dir)
    };
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    let title = jaxe_hle::runtime::Title::from_dir(title_dir);
    let storage = data_subdir(format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    jaxe_hle::modules::files::mount_at('G', title_dir);
    let temp = data_subdir(format!("{:08X}/temp", title.id))?;
    jaxe_hle::modules::files::mount_at('T', &temp);
    if execute {
        jaxe_loader::log_crashes_to(temp.with_file_name("crashes.log"))
            .map_err(anyhow::Error::msg)?;
        jaxe_win32::psm::hold_instance(&temp.with_file_name("instance.lock"))
            .map_err(anyhow::Error::msg)?;
        jaxe_win32::psm::after_suspend(finish_play);
        jaxe_win32::psm::end_on_signals().map_err(anyhow::Error::msg)?;
        let run = &settings.run;
        let smart = run.precompile == crate::settings::Precompile::Smart && !plan.services.route;
        jaxe_gpu::d3d12x::warm_objects(run.warm_objects, smart.then(|| title_dir.to_owned()));
    }
    if execute && let Some(set) = &settings.dev.title_set {
        let shadow = settings.paths.cache.join(format!("{:08X}/title-set", title.id));
        jaxe_hle::modules::title_set::setup(set, &storage, &shadow);
    }
    jaxe_hle::runtime::set_title(jaxe_hle::runtime::Title { storage, ..title });
    if execute && let Some(path) = &settings.dev.audio_capture {
        jaxe_hle::modules::audio::capture::start(path.to_path_buf());
    }
    println!("console        {}", jaxe_hle::console::current().name());

    let DisplayPlan { xess, shared, .. } = plan.display;
    jaxe_hle::modules::fidelityfx::models::choose(display.fsr4_model);
    jaxe_hle::modules::fidelityfx::set_sharpness(display.fsr_sharpness);
    if plan.services.rr_dir.is_some() {
        jaxe_gpu::external::want_fp8();
    }
    if shared {
        jaxe_hle::modules::fidelityfx::enable_switching(
            display.upscaler, display.upscaler_quality,
            settings.dlss_files(jaxe_gpu::settings::settings().ngx.is_some()),
            settings.verified_xess().then(|| settings.paths.xess()),
        ).map_err(anyhow::Error::msg)?;
    }
    let fsr4 = if xess && !shared {
        jaxe_hle::modules::fidelityfx::xess::ask(&settings.paths.xess(), &settings.paths.fsr4(), display.upscaler_quality)
            .map_err(anyhow::Error::msg)?;
        Some(display.upscaler_quality)
    } else if execute {
        attach_fsr(plan.display.scaling.external, plan.display.menu.is_some())
    } else {
        None
    };
    if let Some(selection) = plan.graphics.selection {
        if let Some(adapter) = selection.adapter().filter(|adapter| adapter.integrated) {
            crate::shared_memory::start(&adapter);
        }
        selection.activate();
        if jaxe_hle::modules::bvh_builder::enable_if_supported() {
            println!("ray tracing    host acceleration structures (XboxBvhBuilder.dll replaced)");
        } else {
            println!("ray tracing    the console's BVH, built by the game's XboxBvhBuilder.dll");
        }
    }
    let title = bind(exe, bytes, plan.services.mode)?;
    if !execute {
        return Ok(None);
    }
    let base = title.main.image_base as usize;
    let size = title.main.info.size_of_image as usize;
    let mapped = Mapped { base, size };
    let verified = plan.build.map(|build| build.verify(&mapped)).transpose()
        .map_err(|refused| anyhow::anyhow!("the hook table does not fit the mapped image: {refused}"))?;
    let hooks = verified.map(jaxe_game::hooks::VerifiedHooks::get);
    let gate_hooks = if let Some(hooks) = hooks {
        if let Some(beat) = hooks.frame_heartbeat {
            let heartbeat = unsafe { std::mem::transmute::<usize, extern "win64" fn()>(base + beat.rva) };
            jaxe_gpu::d3d12x::on_urgent_compile(heartbeat);
        }
        Some((
            hooks,
            hooks
                .gate_store
                .ok_or_else(|| anyhow::anyhow!("the hook table of this build holds no gate store"))?,
            hooks
                .bvh
                .ok_or_else(|| anyhow::anyhow!("the hook table of this build holds no structure arena"))?,
        ))
    } else {
        None
    };
    unsafe { plan.patches.recording.install(verified, base, size) }.map_err(anyhow::Error::msg)?;
    let dev = &settings.dev;
    let decided = crate::settings::decided();
    if let Some(workers) = plan.memory.workers {
        jaxe_hle::modules::dstorage::set_budget(workers);
        println!("streaming      at most {workers} workers unpack while the game simulates (dev.streaming_budget)");
    }
    if dev.fast_bcpack {
        jaxe_hle::modules::dstorage::use_fast_bcpack(true);
        println!("streaming      BCPack unpacked with fast-bcpack (dev.fast_bcpack)");
    }
    if decided.shadow_batch.is_on() {
        jaxe_gpu::d3d12x::enable_shadow_batch();
    }
    if let Some(gib) = plan.memory.decoded_store_gib {
        let dir = settings.paths.cache.join("decoded");
        jaxe_hle::modules::dstorage::open_decoded_store(dir.clone(), u64::from(gib) << 30);
        println!("streaming      unpacked textures kept in {} up to {gib} GiB (dev.decoded_store_gib)", dir.display());
    }
    if let Some(checked) = verified {
        unsafe { crate::stream_pager::startup::install(checked, &mapped, base, dev.pager_drift, plan.memory.integrated) }?;
    } else if dev.pager_drift != crate::settings::PagerDrift::Off {
        return Err(jaxe_game::hooks::HookError::UnknownBuild { blake3: plan.hash }.into());
    }
    if let Some(hooks) = hooks {
        // SAFETY: the original executable is the retail build these offsets were checked
        // on; the image is bound and no title thread runs yet.
        match unsafe {
            jaxe_game::prompts::hook::install(
                &jaxe_game::rico_image(base, &title.main.info),
                hooks.key_prompts,
            )
        } {
            Ok(()) => println!("prompts        RICO key caps: hook placed"),
            Err(refused) => println!("prompts        controller pictures: {refused}"),
        }
    } else {
        println!("prompts        controller pictures: RICO's key caps need the retail build");
    }
    jaxe_hle::require_unified_memory();
    match hooks.and_then(|h| h.mips.as_ref()) {
        // SAFETY: the supported image is mapped, `for_build` found the table's bytes in it
        // (after `finish`'s and the prompts hook's writes, which touch none of them), and no
        // title thread has run yet.
        Some(m) => match unsafe { crate::mips::install(base, m, jaxe_gpu::streamed::start, || {
            use crate::jaxe_menu::config;
            (!config::picked_lod_scale()).then(config::lod_scale)
        }) } {
            Ok(sites) => println!("streamed       the mips group placed: {sites} sites"),
            Err(crate::mips::NotPlaced::Refused(why)) => {
                println!("streamed       the mips group is not placed: {why}")
            }
            Err(crate::mips::NotPlaced::LeftIn(why)) => {
                anyhow::bail!("the mips group is left in part in the game's code: {why}")
            }
        },
        None => println!("streamed       the mips group is not placed: the hook table of this build holds none (the retail build has it)"),
    }
    let interval = plan.display.interval_ms;
    let rate = interval.map(frame_rate::title_rate);
    let done = unsafe { frame_rate::apply(base, size, rate, &frame_rate::SITES) };
    if let (Some(ms), Some(rate)) = (interval, rate) {
        let patched = done
            .iter()
            .filter(|d| **d == frame_rate::Patched::Done)
            .count();
        println!(
            "frame rate: our clock {ms} ms; the game's rate {rate} ({patched} of {} reads of its setting patched; it asks for {} us at 60 Hz)",
            done.len(),
            frame_rate::title_interval_us(rate, false)
        );
    }
    if hooks.is_some() {
        // SAFETY: the supported image is mapped and its entry point has not run.
        unsafe { jaxe_game::pad_effects::install_asked(base, size) };
        unsafe { jaxe_game::haptics::install_asked(base, size) };
        // SAFETY: as above.
        if let Err(left) = unsafe { jaxe_game::first_person::apply_asked(base, size) } {
            anyhow::bail!("first person: a failed write left the game's code patched or writable: {left}");
        }
        if settings.display.hdr {
            // SAFETY: as above.
            unsafe { jaxe_game::hdr_calibration::install(base, size) };
        }
        // SAFETY: as above.
        unsafe { jaxe_game::phone_exposure::install(base, size) };
        if let Err(left) = unsafe { jaxe_game::first_person::apply_view_key(base, size) } {
            anyhow::bail!("camera key: a failed write left the game's code patched or writable: {left}");
        }
    }
    let output = plan.display.output;
    let minimum = plan.memory.heavy_graphics.then(jaxe_game::pool_sizes::high_graphics_minimum);
    unsafe { jaxe_game::transient_pages::install(base, size) }?;
    let applied = match (plan.display.menu, output) {
        (Some(st), Some((w, h))) if st.use_vi_ultrawide => jaxe_game::ultrawide::apply_boot_patches(
            base, w, h, st.aspect_override, f64::from(st.hud_scale), st.native_pool, minimum,
        ),
        (None, Some((w, h))) if plan.patches.tall => {
            let native = fsr4.is_none_or(|preset| preset == Fsr4Preset::NativeAA);
            jaxe_game::ultrawide::apply_boot_patches(base, w, h, None, 1.0, native, minimum)
        }
        _ => None,
    }.unwrap_or_else(|| unsafe { resolution::apply_asked(base, size, output, plan.memory.series_s) });
    let ultrawide = applied.ultrawide();
    let applied_output = applied.size;
    if let Some((width, _)) = applied_output {
        jaxe_gpu::d3d12x::plan_output_width(width);
    }
    unsafe { jaxe_game::resolution::apply_even_render_size(base, size, applied_output) };
    let prepare_fsr = shared || (!xess && jaxe_hle::modules::fidelityfx::serving());
    let selected = unsafe { resolution::apply_upscaler(base, size, fsr4, display.upscaler, prepare_fsr) };
    let fsr4_applied = selected && fsr4.is_some();
    if xess && !fsr4_applied {
        anyhow::bail!("XeSS: could not enable the game upscaler interface");
    }
    let own_scale = plan.display.scaling.own.filter(|&scale| unsafe {
        resolution::apply_scale(base, size, scale, plan.display.menu.is_some())
    });
    let scaling = Scaling { external: fsr4.filter(|_| fsr4_applied), own: own_scale };
    let report = display_report(applied_output, scaling, &settings.display);
    let output = (report.output[0], report.output[1]);
    let renderer = crate::frame_input::session(
        jaxe_gpu::frame::DisplayState { listed_wide: applied.listed_wide, interval_ms: interval },
        scaling, display.upscaler, output, hooks.is_some().then_some(base),
    ).begin().context("a renderer is already active")?;
    let boot_render = scaling.reserve(output, plan.display.menu.is_some());
    let render = if shared && fsr4_applied {
        Some(output)
    } else {
        boot_render
    };
    let MemoryPlan { local_vram_mib, integrated, heavy_graphics, series_s, series_s_heavy_graphics, .. } = plan.memory;
    let slot2_hooks = hooks.and_then(|h| h.slot2.as_ref());
    let pools = (!ultrawide).then(|| jaxe_game::pool_sizes::BootSizing {
        output, render, boot_render, heavy_graphics, series_s_heavy_graphics, series_s,
    }.plan());
    let needs_64bit_pool2 = pools.as_ref().is_some_and(|p| p.requires_demand());
    let (use_slot2, slot2_reason) = if needs_64bit_pool2 && decided.slot2_demand.on.is_none() && slot2_hooks.is_some() {
        (true, "auto: pool 2 needs >4 GiB (64-bit demand heap)")
    } else {
        crate::settings::slot2_demand(
            &decided.slot2_demand,
            local_vram_mib,
            integrated,
            slot2_hooks.is_some(),
        )
    };
    let slot2_active = use_slot2 && slot2_hooks.is_some();
    let capacity = pools.map(|p| unsafe { p.apply(base, size, slot2_active) }).transpose()?;
    if slot2_active {
        unsafe { jaxe_game::pool_sizes::add_slot2_room(base, size) };
    }
    if let Some(menu) = plan.display.menu {
        crate::jaxe_menu::install(base, menu, applied, scaling, capacity);
    } else {
        crate::jaxe_menu::install_graphics(base);
    }
    // Jaxe's own pause menu adds its Exit Game row; the title's is shown only without it.
    let native_exit = plan.display.menu.is_none();
    // SAFETY: the image is mapped and relocated, and nothing of it has run yet.
    match unsafe { jaxe_game::native_pause::install(base, size, native_exit, exit_game) } {
        jaxe_game::native_pause::Outcome::Placed if native_exit => println!("pause menu     Exit Game ends the game"),
        jaxe_game::native_pause::Outcome::Placed => {}
        refused => tracing::warn!(?refused, "pause menu: the game's Exit Game is left as it is"),
    }
    let graphics = plan.graphics.settings;
    unsafe {
        jaxe_game::job_workers::install(base, size);
        jaxe_game::event_pool::install(base, size);
        jaxe_game::vehicle_lod_distances::install(base, size);
        jaxe_game::x3d_fixes::install(base, size);
        jaxe_game::task_delete_sync::install(base, size);
        jaxe_game::world_clear_sync::install(base, size);
        jaxe_game::watchdog::apply_asked(base, size);
        jaxe_game::weather::apply(base, size);
        jaxe_game::cull_area::apply(base, size);
        jaxe_game::entity_components::install(base, size);
        jaxe_game::entity_lookup::install(base, size);
        jaxe_game::leg_ik_bound::install(base, size);
        jaxe_game::console_preset::apply(base, size, graphics.preset.key());
    }
    let sun = plan.graphics.sun;
    let preset = Graphics::preset_values(graphics.preset);
    let mut launch = graphics.clone();
    launch.sharpen_enabled = graphics.sharpen_enabled.or(preset.sharpen_enabled);
    if display.title_gi_off() {
        let own = graphics
            .global_illumination_quality
            .or(preset.global_illumination_quality)
            .unwrap_or(Quality::Medium);
        crate::jaxe_menu::engine::launch_without_gi(own as u32);
        launch.global_illumination_quality = Some(Quality::Low);
    }
    let mut fields = launch.fields();
    // Let the first render targets use the requested AA. A later change in SettingsManager::set
    // rebuilds them while the first set can still be resident. Keep the menu's live check as fallback.
    if display.anti_aliasing.is_some() {
        fields.push(jaxe_game::graphics_settings::taa(crate::jaxe_menu::config::title_taa_mode()));
    }
    if let Some(sites) = hooks.and_then(|h| h.shadows) {
        if sun.needs_hooks() {
            // SAFETY: all retail sites were verified before starting title threads.
            unsafe { crate::shadows::place(base, sites, sun) }
                .map_err(|why| anyhow::anyhow!("could not install directional shadows: {why}"))?;
        }
        let cascades = settings.display.sun_shadow_cascades.0;
        if cascades != 0 {
            if sun.needs_hooks() {
                println!("sun cascades   the game's own: the chosen sun shadows need them");
            } else {
                // SAFETY: all retail sites were verified before starting title threads.
                match unsafe { crate::shadows::limit_cascades(base, sites.most, cascades) } {
                    Ok(()) => println!("sun cascades   {cascades} at most"),
                    Err(refused) => println!("sun cascades   the game's own: {refused}"),
                }
            }
        }
        sun.map_fields(&mut fields);
        tracing::info!(?sun, "directional shadows at startup");
    } else if sun.needs_hooks() {
        tracing::warn!("enhanced directional shadows require the verified retail build");
    }
    let text = match graphics.fields().len() {
        0 => format!("graphics: {:?} preset", graphics.preset),
        n => format!("graphics: {:?} preset, custom ({n} settings set over it)", graphics.preset),
    };
    tracing::info!("{text}");
    println!("{text}");
    // SAFETY: the image stays mapped and nothing of it has run yet.
    unsafe { jaxe_game::graphics_settings::apply(base, size, fields) };
    if plan.patches.small_light_occlusion {
        unsafe { crate::shadows::small_light_occlusion(base, size)? };
    }
    let shadows = plan.patches.shadows;
    shadows.configure();
    if shadows.local {
        // SAFETY: as above.
        unsafe { jaxe_game::rt_local_shadows::apply(base, size, jaxe_gpu::rt_shadow_unpack::record_for_hook, shadows.hair()) };
    }
    // SAFETY: the image stays mapped for the process.
    unsafe {
        jaxe_game::script_heap::explain_faults(
            base,
            size,
            jaxe_gpu::um::tell_now,
            jaxe_gpu::title_memory_off_limits,
        );
        jaxe_game::model_lists::explain_faults(
            base,
            size,
            jaxe_gpu::um::tell_now,
            jaxe_hle::modules::title_memory,
            jaxe_gpu::title_memory_off_limits,
        );
        jaxe_game::vehicle_pool::watch(base, size, jaxe_gpu::title_memory_off_limits);
        jaxe_game::at_pool::watch(base, size);
    }
    unsafe {
        jaxe_runtime::script_hook::install_asked(base, &title.main.info, jaxe_gpu::presents)
    };
    // Frame generation rides on the FSR 4 patch: a requested preset that did not apply never
    // generates frames, whatever the settings and the DLL say.
    let frame_generation =
        fsr4_applied && crate::benchmark::provenance::frame_generation(crate::settings::get());
    crate::run::channel::benchmark_display(
        report.output,
        report.render,
        report.upscaler,
        frame_generation,
    );
    // SAFETY: the image stays mapped and nothing of it has run yet.
    unsafe { jaxe_game::constant_heap::install(base, size) };
    jaxe_game::constant_heap::watch();
    if settings.experiments.scene_buffers {
        // SAFETY: the image stays mapped.
        match unsafe { jaxe_game::scene_buffers::watch(base, size, jaxe_gpu::um::keep_on_card) } {
            Ok(()) => println!("scene buffers  the ones nearly every draw reads are kept in video memory"),
            Err(why) => println!("scene buffers  stay in system memory: {why}"),
        }
    }
    jaxe_gpu::set_table_drain(
        jaxe_game::table_copies::drain_now,
        jaxe_game::table_copies::issued,
    );
    jaxe_gpu::set_pool_table_scan(jaxe_game::table_copies::scan_pool_writes);
    jaxe_gpu::set_table_copy_hold(
        jaxe_game::table_copies::try_rewrite,
        jaxe_game::table_copies::with_rewrite_batch,
    );
    jaxe_gpu::start_slot_map();
    jaxe_game::table_copies::set_worker_pin(jaxe_gpu::topology::pin_background_worker);
    let tables_seen = unsafe {
        jaxe_game::table_copies::watch(
            base,
            size,
            jaxe_gpu::table_copies_compact,
            jaxe_gpu::begin_table_drain,
        )
    }
    .map_err(anyhow::Error::msg)?;
    let frees_seen = unsafe { jaxe_game::title_frees::watch(base, size, jaxe_gpu::title_freed) };
    unsafe { jaxe_game::fence_polls::install(base, size, jaxe_gpu::title_fence_polled) };
    jaxe_gpu::slot_sources_seen(frees_seen, tables_seen);
    match gate_hooks {
        Some((hooks, gates, arena)) => {
            let code = |f: jaxe_game::hooks::Function| jaxe_game::gate_store::Code {
                rva: f.rva,
                bytes: f.entry,
                rip_relative: f.rip_relative,
            };
            // SAFETY: the supported image is mapped and no title code has run; `for_build`
            // found the table's bytes in it before any patcher touched the image.
            let placed = unsafe {
                jaxe_game::gate_store::install(
                    base,
                    size,
                    code(gates.store),
                    code(gates.init),
                    gates.pointer,
                    gates.counter,
                    jaxe_gpu::title_stored,
                )
            };
            if !placed {
                anyhow::bail!("the game's stores to its memory-gate word could not be hooked");
            }
            // SAFETY: as above: `for_build` found the table's bytes in the mapped image, and no
            // title thread runs yet.
            unsafe { crate::arena::place(base, &arena) }
                .map_err(|refused| anyhow::anyhow!("the game's structure arena could not be hooked: {refused}"))?;
            unsafe { native_jobs::install(base, hooks) }?;
        }
        None => tracing::warn!(
            %hash,
            "this build is not the retail one: the game's own stores to its memory-gate word are not hooked and nothing else watches them, so a wait on memory that only the game's CPU releases can stand forever"
        ),
    }
    unsafe {
        jaxe_game::spin_fixes::install(base, size);
        jaxe_game::tupdate::install(base, size);
        if hooks.is_some() {
            jaxe_game::water_order::install(base);
        }
    }
    // SAFETY: `for_build` found the table's bytes in the mapped image, and no title thread runs yet.
    match hooks.and_then(|h| h.frame_trace).map(|trace| unsafe { crate::frame_trace::place(base, &trace) }) {
        Some(Ok(())) => println!("frames         the game's frame beginnings are paced at its pace wait"),
        Some(Err(refused)) => println!("frames         the game's pace wait is not hooked, its presents are paced: {refused}"),
        None => println!("frames         its presents are paced: pacing the game's frame beginnings needs the retail build"),
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.tree_lod).map(|site| unsafe { crate::tree_lod::place(base, site) }) {
        Some(Ok(())) => println!("tree LOD       tree transition distance control available"),
        Some(Err(refused)) => println!("tree LOD       control unavailable: {refused}"),
        None => println!("tree LOD       control needs the retail build"),
    }
    let display = &settings.display;
    crate::vignette::set(display.vignette);
    jaxe_gpu::vk::compose::grade::set(display.colour_filter);
    jaxe_gpu::vk::compose::grade::set_exposure(display.exposure.get());
    if display.colour_filter {
        println!("colour filter  on");
    }
    match hooks.and_then(|h| h.vignette).map(|hook| unsafe { crate::vignette::place(base, hook) }) {
        Some(Ok(())) if !display.vignette => println!("vignette       off"),
        Some(Ok(())) => {}
        Some(Err(refused)) => println!("vignette       stays on: {refused}"),
        None => println!("vignette       stays on: turning it off needs the retail build"),
    }
    // SAFETY: the retail hook table, both spotmeter guards included, was checked above.
    match hooks.and_then(|h| h.aim_vignette).map(|guards| unsafe { crate::vignette::spotmeter::place(base, guards) }) {
        Some(Ok(())) if !crate::vignette::spotmeter::drawn() => println!("aim vignette   off (aiming and high speed)"),
        Some(Ok(())) => {}
        Some(Err(refused)) => println!("aim vignette   stays on: {refused}"),
        None => println!("aim vignette   stays on: turning it off needs the retail build"),
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.heat_haze).map(|hook| unsafe { crate::heat_haze::place(base, hook) }) {
        Some(Ok(())) => {
            crate::heat_haze::set(display.heat_haze);
            if !display.heat_haze {
                println!("heat haze      off");
            }
        }
        Some(Err(refused)) => println!("heat haze      toggle unavailable: {refused}"),
        None => println!("heat haze      toggle needs the retail build"),
    }
    let (crowd, traffic) = (display.crowd_density.get(), display.traffic_density.get());
    if (crowd, traffic) != (crate::population::OWN, crate::population::OWN) {
        // SAFETY: the retail hook table was checked above, before starting title threads.
        match hooks.and_then(|h| h.population).map(|sites| unsafe { crate::population::place(base, sites, crowd, traffic) }) {
            Some(Ok(())) => println!("density        crowd {crowd}%, traffic {traffic}%"),
            Some(Err(refused)) => println!("density        stays the game's own: {refused}"),
            None => println!("density        stays the game's own: changing it needs the retail build"),
        }
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.rain).map(|globals| unsafe { crate::rain::place(base, globals) }) {
        Some(Ok(())) => {
            crate::rain::set(display.rain_fix);
            println!("rain fix       {}", if display.rain_fix { "on" } else { "off" });
        }
        Some(Err(refused)) => println!("rain fix       unavailable: {refused}"),
        None => println!("rain fix       off: it needs the retail build"),
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    if let Some(hook) = hooks.and_then(|h| h.world_markers)
        && let Err(refused) = unsafe { crate::world_markers::place(base, hook) }
    {
        println!("world markers  interpolation unavailable: {refused}");
    }
    if !display.depth_of_field {
        const NO_STORE: [u8; 6] = [0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00];
        let left_out = hooks.and_then(|h| h.depth_of_field).map(|hook| unsafe {
            jaxe_loader::detour::patch(base + hook.mode_store, hook.mode_store_code, &NO_STORE)
        });
        match left_out {
            Some(Ok(())) => {
                let _ = DEPTH_OF_FIELD_DISABLED.set(());
                println!("depth of field off");
            }
            Some(Err(refused)) => println!("depth of field stays on: {refused}"),
            None => println!("depth of field stays on: turning it off needs the retail build"),
        }
    }
    // SAFETY: the retail hook table was checked above, before starting title threads.
    match hooks.and_then(|h| h.glass_scene).map(|hook| unsafe { crate::glass_scene::place(base, hook) }) {
        Some(Ok(())) => println!("glass          under water it keeps the scene copy the game makes for it"),
        Some(Err(refused)) => println!("glass          under water it gets the game's black: {refused}"),
        None => println!("glass          under water it gets the game's black: keeping the scene copy needs the retail build"),
    }
    if use_slot2 {
        match slot2_hooks {
            Some(s) => {
                // SAFETY: `for_build` found the table's bytes in the mapped image, which no write
                // above touches, and no title thread runs yet.
                unsafe { crate::slot2::place(base, s) }
                    .map_err(|refused| anyhow::anyhow!("slot 2 on demand could not be hooked: {refused}"))?;
                println!(
                    "slot2          on demand: the heap's 5 allocator functions and 2 calls placed ({slot2_reason}, local_vram_mib={local_vram_mib:?})"
                );
            }
            None => println!("slot2          experiments.slot2_demand needs the retail build: left as it is"),
        }
    } else {
        println!("slot2          full heap ({slot2_reason}, local_vram_mib={local_vram_mib:?})");
    }
    if dev.marks {
        match hooks.and_then(|h| h.render_phases) {
            Some(phases) => {
                let mapped = Mapped { base, size };
                if let Err(why) = phases.verify(&mapped) {
                    tracing::warn!(%why, "render phases: prologue mismatch; marks will report phase=\"none\"");
                } else {
                    // SAFETY: the retail image is mapped, `phases.verify` matched `phases.invoke`
                    // bytes above, phase records passed to `frame_render_phase_invoke` are
                    // readable through `phases.id + 4`, and no title thread runs yet.
                    match unsafe {
                        jaxe_game::render_phases::install(
                            base,
                            phases.invoke.rva,
                            phases.invoke.entry,
                            phases.invoke.rip_relative,
                            phases.id,
                            phases.names,
                        )
                    } {
                        Ok(()) => println!("render phases  hooked ({} labels)", phases.names.len()),
                        Err(why @ jaxe_game::render_phases::InstallError::WrittenButUnprotected(_)) => {
                            tracing::warn!(%why, "render phases: detour is active and the game's code page stays writable for this run; phase tracking stays enabled");
                        }
                        Err(why) => tracing::warn!(%why, "render phases: detour refused; marks will report phase=\"none\""),
                    }
                }
            }
            None => tracing::warn!(%hash, "render phases: no hook table for this build; marks will report phase=\"none\""),
        }
    }
    let mut line = format!("\"{}\"", exe.file_name().unwrap_or_default().to_string_lossy());
    for arg in jaxe_hle::runtime::title_args() {
        line.push(' ');
        line.push_str(arg);
    }
    jaxe_win32::crt::set_command_line(&line);
    let route_run = plan.services.route;
    let mods = settings.title.mods.as_deref();
    if let Some(mods_root) = mods {
        if route_run {
            if crate::mods_folder::has_enabled_mods(mods) {
                tracing::info!(folder = %mods_root.display(), "mods: skipped on downtown/flight route run");
            }
        } else {
            // SAFETY: all built-in patches are in place and no title thread has started.
            if let Err(why) = unsafe {
                jaxe_runtime::mods::load(
                    mods_root,
                    exe,
                    base,
                    &title.main.info,
                    jaxe_runtime::mods::HostServices {
                        play_clip: jaxe_hle::modules::audio::sink::play_mod_clip,
                        open_stream: jaxe_hle::modules::audio::sink::open_mod_stream,
                        register_pcm_tap: jaxe_hle::modules::apu::register_mod_pcm_tap,
                        unregister_pcm_tap: jaxe_hle::modules::apu::unregister_mod_pcm_tap,
                        clear_pcm_taps: jaxe_hle::modules::apu::clear_mod_pcm_taps,
                        register_vfs_override: jaxe_hle::modules::dstorage::register_mod_override,
                        unregister_vfs_override: jaxe_hle::modules::dstorage::unregister_mod_override,
                        clear_vfs_overrides: jaxe_hle::modules::dstorage::clear_mod_overrides,
                        register_pre_upscale: jaxe_gpu::external::register_pre_upscale_hook,
                        unregister_pre_upscale: jaxe_gpu::external::unregister_pre_upscale_hook,
                        clear_pre_upscale: jaxe_gpu::external::clear_pre_upscale_hooks,
                        notify_vram_write: crate::stream_pager::vram::written,
                        exit_game: Some(|why| jaxe_win32::psm::end_title(why)),
                        graphics: true,
                    },
                )
            } {
                tracing::error!(
                    folder = %mods_root.display(),
                    %why,
                    "mods: failed to load; continuing without mods"
                );
            }
        }
    }
    Ok(Some(Prepared { title, graphics: renderer, services: plan.services }))
}

fn bind(exe: &Path, bytes: Vec<u8>, mode: Mode) -> Result<jaxe_loader::NativeTitle> {
    use jaxe_hle::{HleResolver, HostPolicy};
    let (execute, imports) = match mode {
        Mode::Bind { imports } => (false, imports),
        Mode::Execute { .. } => (true, false),
    };
    let resolver = HleResolver::new(HostPolicy::none());
    fn wanted(dll: &str) -> bool {
        HostPolicy::default().allows(dll) || !jaxe_hle::registry().iter().any(|m| m.serves(dll))
    }
    // SAFETY: nothing else maps at the images' ranges; they stay mapped for the process.
    let title = unsafe { jaxe_loader::map_native_title(exe, &bytes, &wanted)? };
    drop(bytes);
    crate::run::channel::benchmark_title_loaded(&title.main.info)?;
    let base = title.main.image_base as usize;
    jaxe_hle::runtime::set_main_image(base);
    jaxe_hle::runtime::set_image_path(base, exe);
    println!(
        "mapped at      {base:#x} (preferred {:#x})",
        title.main.info.image_base
    );
    rico::keyboard_events::start(base);
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    for dll in &title.dlls {
        println!("title dll      {} at {:#x}", dll.name, dll.image_base as usize);
        jaxe_hle::runtime::set_image_path(dll.image_base as usize, &title_dir.join(&dll.name));
    }
    let with_dlls = jaxe_loader::NativeTitleDlls {
        inner: &resolver,
        dlls: &title.dlls,
    };
    let with_dlls = jaxe_hle::modules::bink::SkipMovies { inner: &with_dlls };
    let reports = title.bind(&with_dlls)?;
    let mut missing: Vec<&str> = Vec::new();
    for (name, bound) in &reports {
        println!(
            "bound          {name}: {} hle/title, {} win32, {} missing",
            bound.hle,
            bound.win32,
            bound.missing.len()
        );
        for m in &bound.missing {
            println!("  missing      {m}");
            missing.push(m);
        }
        if imports {
            for (import, by) in &bound.bound {
                println!("  import       {name}\t{import}\t{by}");
            }
        }
    }
    let imported: Vec<&str> = title.main.info.imports.iter().map(|m| m.dll.as_str()).collect();
    let mapped: Vec<&str> = title.dlls.iter().map(|d| d.name.as_str()).collect();
    let absent = absent_title_dlls(&imported, &mapped, &missing);
    if !absent.is_empty() {
        let message = format!(
            "{} not in {}, and Jaxe does not provide {}: the package is incomplete; copy \
             every file of the package next to the executable",
            absent.join(", "),
            title_dir.display(),
            if absent.len() == 1 { "it" } else { "them" },
        );
        println!("missing dlls   {message}");
        if execute {
            anyhow::bail!("the game's own DLLs are missing: {message}");
        }
    }
    // SAFETY: bound above; no title code has run.
    unsafe { title.finish()? };
    // SAFETY: the title, mapped, its TLS set up by `finish`.
    unsafe { jaxe_loader::remember_title_tls(base, &title.main.info) };
    // Keep IMAGE_PATHS in step when the loader forgets a module path (unload),
    // so a reused base never resolves to the previous module's path.
    jaxe_win32::loader::set_forget_hook(jaxe_hle::runtime::forget_image);
    let late_dir = title_dir.to_path_buf();
    jaxe_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        if !wanted(file) {
            return Ok(None);
        }
        let resolver = HleResolver::new(HostPolicy::none());
        let chain = jaxe_hle::modules::bink::SkipMovies { inner: &resolver };
        // SAFETY: the title calls `LoadLibrary` on a thread with a TEB, after `finish`.
        let loaded = unsafe { jaxe_loader::load_late(file, &late_dir, &wanted, &chain, false) }
            .map_err(|e| format!("{e:#}"))?;
        Ok(loaded.map(|(base, new)| {
            for dll in new {
                println!("title dll      {} at {:#x} (loaded by the game)", dll.name, dll.base);
                println!(
                    "bound          {}: {} hle/title, {} win32, {} missing",
                    dll.name,
                    dll.bound.hle,
                    dll.bound.win32,
                    dll.bound.missing.len()
                );
                for m in &dll.bound.missing {
                    println!("  missing      {m}");
                }
                jaxe_hle::runtime::set_image_path(dll.base, &late_dir.join(&dll.name));
            }
            base
        }))
    }));
    let (tls_images, callbacks) = jaxe_loader::tls_summary();
    println!("tls            {tls_images} images with static TLS, {callbacks} TLS callbacks");
    Ok(title)
}

fn play(Prepared { title, graphics: _graphics, services }: Prepared) -> Result<()> {
    title.main.promote_code_pages();
    let base = title.main.image_base as usize;
    let entry = base + title.main.info.entry_rva as usize;
    let stack = usize::try_from(title.main.info.stack_reserve).unwrap_or(usize::MAX).max(8 << 20);
    let dlls: Vec<(String, usize, u32)> = title
        .dlls
        .iter()
        .map(|d| (d.name.clone(), d.image_base as usize, d.info.entry_rva))
        .collect();
    let accounts = jaxe_gpu::start_memory_accounts()
        .inspect_err(|why| tracing::warn!(%why, "card memory: could not start the reporting thread"))
        .ok();
    let marks = jaxe_gpu::start_marks();
    if matches!(services.mode, Mode::Execute { play: true }) || jaxe_gpu::light::allocations_enabled() {
        crate::light::install(crate::settings::get().run.performance_history);
    }
    let ServicePlan { rr_dir, require_rr, .. } = services;
    let main = std::thread::Builder::new()
        .name("title main".into())
        .stack_size(stack)
        .spawn(move || -> Result<Result<u32, u32>> {
            let _registered = jaxe_linux::thread::register_current(
                jaxe_linux::thread::Class::Title { priority: 0 },
                "title main",
            )
            .map_err(anyhow::Error::msg)?;
            let (low, high) = stack_bounds();
            let teb = jaxe_loader::TebPeb::enter(low, high)?;
            let ran = jaxe_win32::thread::run_catching_exit(|| -> Result<u32> {
                for (name, dll_base, entry_rva) in &dlls {
                    jaxe_loader::run_module_tls_callbacks(*dll_base, jaxe_loader::DLL_PROCESS_ATTACH);
                    if *entry_rva == 0 {
                        jaxe_loader::module_attached(*dll_base);
                        continue;
                    }
                    // SAFETY: the DLL's entry point, its imports bound; `reserved` non-null as for a
                    // DLL loaded with the executable.
                    let dll_main: extern "win64" fn(usize, u32, usize) -> i32 =
                        unsafe { std::mem::transmute(dll_base + *entry_rva as usize) };
                    if dll_main(*dll_base, jaxe_loader::DLL_PROCESS_ATTACH, 1) == 0 {
                        anyhow::bail!("{name}'s DllMain refused DLL_PROCESS_ATTACH");
                    }
                    jaxe_loader::module_attached(*dll_base);
                    println!("attached       {name}");
                }
                if let Some(rr_dir) = rr_dir {
                    if let Err(why) = jaxe_hle::modules::fidelityfx::rr::attach(&rr_dir) {
                        if require_rr {
                            anyhow::bail!("AMD Ray Regeneration unavailable: {why}");
                        }
                        tracing::warn!(%why, "AMD Ray Regeneration unavailable");
                    }
                }
                if let Some(what) = jaxe_hle::modules::fidelityfx::attach().map_err(|why| anyhow::anyhow!("upscaler: {why}"))? {
                    println!("upscaler: {what}");
                }
                jaxe_loader::run_module_tls_callbacks(base, jaxe_loader::DLL_PROCESS_ATTACH);
                jaxe_loader::module_attached(base);
                println!(
                    "entry          {entry:#x} on a thread with TEB {:#x}, stack {} MiB",
                    teb.teb_base() as usize,
                    stack >> 20
                );
                jaxe_linux::crash::external::stage(jaxe_linux::crash::external::Stage::Running);
                // SAFETY: the image's entry point, its imports bound; it is title code from here.
                let start: extern "win64" fn() -> u32 = unsafe { std::mem::transmute(entry) };
                Ok(start())
            });
            let ended = match ran {
                Ok(returned) => Ok(returned?),
                Err(code) => {
                    jaxe_win32::thread::retire_current_thread(code);
                    Err(code)
                }
            };
            drop(teb);
            Ok(ended)
        })?;
    let code = match main
        .join()
        .ok()
        .ok_or_else(|| anyhow::anyhow!("title main thread panicked"))??
    {
        Ok(code) => code,
        Err(code) => {
            println!("title main thread ended with ExitThread({code}); the game runs on");
            loop {
                std::thread::park();
            }
        }
    };
    finish_play();
    crate::stream_pager::startup::seal_for_exit();
    drop(marks);
    drop(accounts);
    drop(title);
    println!("game exited with {code}");
    println!("{}", jaxe_gpu::um::virtual_alloc_report());
    Ok(())
}

struct Mapped {
    base: usize,
    size: usize,
}

impl jaxe_game::hooks::Image for Mapped {
    fn bytes_at(&self, rva: usize, len: usize) -> Option<&[u8]> {
        if rva.checked_add(len)? > self.size {
            return None;
        }
        // SAFETY: the image of `size` bytes stays mapped for the process.
        Some(unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) })
    }
}

fn package_dll(dll: &str) -> bool {
    let lower = dll.to_ascii_lowercase();
    let runtime = lower.starts_with("vcruntime140") || lower.starts_with("msvcp140");
    let system = lower == "combase.dll"
        || jaxe_win32::claims(dll)
        || (jaxe_hle::HostPolicy::default().allows(dll) && !runtime);
    !system && !jaxe_hle::registry().iter().any(|m| m.serves(dll))
}

fn absent_title_dlls(imported: &[&str], mapped: &[&str], missing: &[&str]) -> Vec<String> {
    let mut absent: Vec<String> = Vec::new();
    for &dll in imported {
        let unbound = missing.iter().any(|m| {
            m.split_once('!').is_some_and(|(from, _)| from.eq_ignore_ascii_case(dll))
        });
        if unbound
            && package_dll(dll)
            && !mapped.iter().any(|m| m.eq_ignore_ascii_case(dll))
            && !absent.iter().any(|a| a.eq_ignore_ascii_case(dll))
        {
            absent.push(dll.to_owned());
        }
    }
    absent
}

fn stack_bounds() -> (usize, usize) {
    // SAFETY: reads this thread's own attributes into a zeroed struct, then frees them.
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return (0, 0);
        }
        let (mut addr, mut size) = (std::ptr::null_mut(), 0);
        libc::pthread_attr_getstack(&attr, &mut addr, &mut size);
        libc::pthread_attr_destroy(&mut attr);
        (addr as usize, addr as usize + size)
    }
}

/// The title's own pause menu Exit Game: the clean shutdown its window's close button takes.
fn exit_game() {
    jaxe_win32::psm::end_title("Exit Game in the pause menu");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reported_display_follows_what_the_patches_applied() {
        use jaxe_game::resolution::{Fsr4Preset, RenderScale, Upscaler};

        let half = RenderScale::new(0.5).ok();
        let cases = [
            ("the game's upscaler at half render scale", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::Quality, half, true), ([1920, 1080], [960, 540], "title")),
            ("fsr4 quality applied", Some((1920, 1080)), Some((Fsr4Preset::Quality, true)), (Upscaler::Fsr4, Fsr4Preset::Quality, None, true), ([1920, 1080], [1280, 720], "fsr4:quality")),
            ("an applied preset beats the manual scale", Some((1920, 1080)), Some((Fsr4Preset::Quality, true)), (Upscaler::Fsr3, Fsr4Preset::Quality, half, true), ([1920, 1080], [1280, 720], "fsr3:quality")),
            ("requested but the patch did not apply", Some((1920, 1080)), Some((Fsr4Preset::Quality, false)), (Upscaler::Fsr4, Fsr4Preset::Quality, half, true), ([1920, 1080], [960, 540], "title")),
            ("off renders at the output size over a scale", Some((1920, 1080)), None, (Upscaler::Off, Fsr4Preset::Quality, half, true), ([1920, 1080], [1920, 1080], "off")),
            ("the pause-menu page sets the game's upscaler quality", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::Balanced, None, true), ([1920, 1080], [1128, 634], "title")),
            ("the game's upscaler stops at half", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::UltraPerformance, None, true), ([1920, 1080], [960, 540], "title")),
            ("without the page the quality does not apply", Some((1920, 1080)), None, (Upscaler::Title, Fsr4Preset::Balanced, None, false), ([1920, 1080], [1280, 720], "title")),
            ("the output was refused", None, None, (Upscaler::Off, Fsr4Preset::Quality, None, true), ([3840, 2160], [3840, 2160], "off")),
        ];
        for (case, applied, fsr4, (upscaler, quality, render_scale, menu), (output, render, name)) in cases {
            let mut settings = crate::settings::Settings::default();
            settings.display.upscaler = upscaler;
            settings.display.upscaler_quality = quality;
            settings.display.render_scale = render_scale;
            settings.title.menu = menu;
            let actual = fsr4.and_then(|(preset, ok): (_, bool)| ok.then_some(preset));
            let scaling = Scaling { external: actual, ..settings.display.scaling(menu) };
            let report = display_report(applied, scaling, &settings.display);
            assert_eq!(
                (report.output, report.render, report.upscaler.as_str()),
                (output, render, name),
                "case {case}"
            );
        }
    }

    #[test]
    fn boot_render_size_follows_active_upscaler_and_scale_precedence() {
        use jaxe_game::resolution::{Fsr4Preset::*, RenderScale};
        let uhd = (3840, 2160);
        let wide = (7680, 2160);
        for (output, menu, quality, manual, external, want) in [
            (uhd, false, Quality, None, None, None),
            (uhd, true, NativeAA, None, None, Some(uhd)),
            (uhd, true, UltraQuality, None, None, Some((2952, 1660))),
            (uhd, true, Quality, None, None, Some((2560, 1440))),
            (uhd, true, Performance, None, None, Some((1920, 1080))),
            (uhd, false, Quality, Some(1.0), None, Some(uhd)),
            (uhd, false, Quality, Some(0.5), None, Some((2560, 1440))),
            (wide, false, Quality, Some(0.5), None, Some((5120, 1440))),
            (wide, true, Performance, None, None, Some((3840, 1080))),
            (wide, true, UltraQuality, Some(0.5), None, Some((3840, 1080))),
            (uhd, true, NativeAA, None, Some(Quality), Some((2560, 1440))),
            (uhd, false, Quality, Some(1.0), Some(Quality), Some((2560, 1440))),
            (uhd, true, Performance, Some(0.5), Some(NativeAA), Some(uhd)),
        ] {
            let mut display = crate::settings::Settings::default().display;
            display.upscaler = if external.is_some() { Upscaler::Fsr4 } else { Upscaler::Title };
            display.upscaler_quality = external.unwrap_or(quality);
            display.render_scale = manual.map(|s| RenderScale::new(s).unwrap());
            assert_eq!(display.scaling(menu).reserve(output, menu), want, "{output:?} {menu} {quality:?} {manual:?} {external:?}");
        }
    }

    #[test]
    fn unknown_build_falls_back_only_for_automatic_rdna2_default_and_rejects_explicit_requests() {
        use crate::run::driver::{AMD, Driver, Gpu};
        use crate::settings::{Decided, Family, Launch, RecordingThreads, Settings, Switch};
        use jaxe_game::recording_threads::Plan;
        use jaxe_gpu::settings::Card;

        let radv = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let rx_6750_xt = [Gpu {
            sysfs: PathBuf::new(),
            vendor: AMD,
            device: "0x73df".into(),
            revision: String::new(),
            boot: true,
            memory: 12 << 30,
        }];

        // Automatic RDNA 2 default on an unknown build falls back to Plan::Stock and installs cleanly.
        let mut auto_rdna2 = Settings::default();
        auto_rdna2.apply_gpu_defaults(&jaxe_core::config::Origins::default(), Some(Card { vendor: AMD, device: 0x73df }));
        let auto_decided = Decided::at_launch(&Launch {
            settings: &auto_rdna2,
            driver: &radv,
            gpus: &rx_6750_xt,
            recording_defaulted: true,
            retail_build: false,
        });
        let auto_plan = resolve_recording_plan(&auto_rdna2, &auto_decided, true);
        assert!(matches!(auto_plan, Plan::Stock));
        assert!(unsafe { auto_plan.install(None, 0, 0) }.is_ok());

        // Explicit lighting_first on an unknown build keeps Plan::LightingFirst and hits the unsupported-build error.
        let mut lighting = Settings::default();
        lighting.experiments.lighting_first = Switch::On;
        lighting.apply_gpu_defaults(&jaxe_core::config::Origins::default(), Some(Card { vendor: AMD, device: 0x73df }));
        let lighting_decided = Decided::at_launch(&Launch {
            settings: &lighting,
            driver: &radv,
            gpus: &rx_6750_xt,
            recording_defaulted: true,
            retail_build: false,
        });
        let lighting_plan = resolve_recording_plan(&lighting, &lighting_decided, true);
        assert!(matches!(lighting_plan, Plan::LightingFirst));
        assert!(unsafe { lighting_plan.install(None, 0, 0) }.is_err());

        // Explicit recording_threads on an unknown build keeps Plan::Expanded and hits the unsupported-build error.
        let mut explicit_threads = Settings::default();
        explicit_threads.experiments.recording_threads = RecordingThreads(6);
        explicit_threads.experiments.recording_async_compute = false;
        let explicit_decided = Decided::at_launch(&Launch {
            settings: &explicit_threads,
            driver: &radv,
            gpus: &rx_6750_xt,
            recording_defaulted: false,
            retail_build: false,
        });
        let explicit_plan = resolve_recording_plan(&explicit_threads, &explicit_decided, true);
        assert!(matches!(explicit_plan, Plan::Expanded { threads: 6, keep_async: false }));
        assert!(unsafe { explicit_plan.install(None, 0, 0) }.is_err());
    }
}
