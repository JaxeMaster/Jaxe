use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, Unimplemented};

pub fn run(
    exe: &Path,
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Console,
    stream_budget: Option<u64>,
    card_budget: Option<u64>,
    title_args: &[String],
) -> Result<()> {
    use jaxe_hle::{HleResolver, HostPolicy};
    use jaxe_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};
    use std::sync::Arc;

    let pending_mods = execute.then(crate::mods::load_mods).flatten();
    // A title that relaunched itself: the old process must be gone first.
    jaxe_hle::modules::lifecycle::wait_for_previous();
    let cfg = jaxe_core::Config::load()?;
    if execute {
        jaxe_hle::capture_audio::start();
        if std::env::var("JAXE_IMPORT_LEDGER").as_deref() == Ok("1") {
            jaxe_gpu::on_every_report(jaxe_loader::report_missing);
        }
    }
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let prepared = jaxe_loader::prepare(&original)?;
    let hash = prepared.original_hash.to_hex();
    let build = jaxe_game::identify(&hash);
    match build {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }

    if execute {
        jaxe_loader::select_legacy_cpu();
        jaxe_gpu::session::boot("prepared");
        crate::pieces::table(&hash).map_err(anyhow::Error::msg)?;
    }

    let images = cfg.cache_subdir("images")?;
    jaxe_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    // Our replacement shaders, before the title starts.
    jaxe_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    // DirectStorage's decoded results, beside the translations.
    let decoded = cfg.cache_subdir("dstorage")?;
    if execute {
        jaxe_gpu::overlay::probe_drives(exe, &decoded);
    }
    jaxe_hle::modules::dstorage::use_cache(decoded);
    // Co-op (JAXE_COOP, launcher Multiplayer): its settings read before the title runs; off, nothing of it runs.
    jaxe_coop_shell::start();
    let image = jaxe_loader::load(&prepared, &images)?;
    if execute {
        jaxe_gpu::session::boot("mapped");
    }
    // The title's watchdog is fed while a draw or dispatch waits for its
    // pipeline (`jaxe_gpu::pipeline`, "wait for every pipeline").
    if let Some(heartbeat) = jaxe_loader::watchdog_heartbeat(image.base(), &prepared.original_hash)
    {
        jaxe_hle::modules::d3d12x::feed_watchdog_at(heartbeat);
    }
    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: one run's memory map).
    #[cfg(windows)]
    if jaxe_loader::watchdog_heartbeat(image.base(), &prepared.original_hash).is_some() {
        // SAFETY: this is the known 1.0.2.1 image, still single threaded.
        unsafe {
            shadows::apply(image.base(), image.info().size_of_image as usize);
        }
    }
    drop(prepared);
    drop(original);
    jaxe_hle::runtime::set_main_image(image.base());
    jaxe_hle::runtime::set_image_size(image.base(), image.info().size_of_image as usize);
    jaxe_hle::runtime::set_image_path(image.base(), exe);
    if let Some(mods) = pending_mods {
        mods.after_mapping();
    }
    let external_ultrawide = load_ultrawide_mod();
    jaxe_gpu_close_hook();
    jaxe_hle::settings::reset_test_thread();
    // Game speed above 30 frames a second: the title's timers step at least 1/rate of its own frame-rate setting
    // (30), so every faster frame still moved game time 33 ms (2x speed at 60). The read of that rate returns 1000
    // ("no limit"): each step is the real time since the last frame (at most 1/15 s, the title's own cap), so game
    // time follows the clock at any frame rate. `JAXE_SIM_STEP=title` leaves the title's.
    #[cfg(windows)]
    if std::env::var("JAXE_SIM_STEP").as_deref() != Ok("title") {
        use jaxe_loader::frame_rate::{Kind, SITES, apply};
        let size = image.info().size_of_image as usize;
        let sim: Vec<_> = SITES
            .into_iter()
            .filter(|s| s.kind == Kind::SimRate)
            .collect();
        // SAFETY: the image stays mapped and nothing of it has run yet.
        let done = unsafe { apply(image.base(), size, 1000, &sim) };
        println!(
            "game speed     the timers' step follows real time at any frame rate ({:?})",
            done
        );
        timers(image.base(), size);
    }
    // A size check (under 2 MB) the title asserts with int3 on bigger output sizes (crashed boot at
    // 1440p on Series X for one tester): the int3 becomes a nop, the title goes on.
    match unsafe {
        jaxe_loader::callhook::patch_bytes(
            image.base() + 0x247_af25,
            &[0x48, 0x3d, 0xff, 0xff, 0x1f, 0x00, 0x76, 0x01, 0xcc],
            &[0x48, 0x3d, 0xff, 0xff, 0x1f, 0x00, 0x76, 0x01, 0x90],
        )
    } {
        Ok(()) => println!("size check     its int3 is a nop"),
        Err(e) => tracing::debug!("size check not patched: {e}"),
    }
    jaxe_hle::modules::kernel::set_title_args(exe, title_args);
    println!(
        "mapped at      {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    // A missing manifest leaves id 0 and no storage quota.
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = jaxe_hle::runtime::Title::from_manifest(&manifest);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    jaxe_hle::modules::files::mount_at('G', title_dir);
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    jaxe_hle::modules::files::mount_at('T', &temp);
    jaxe_hle::runtime::set_title(jaxe_hle::runtime::Title { storage, ..title });
    jaxe_hle::console::set(console.model());
    println!("console        {}", jaxe_hle::console::current().name());
    jaxe_hle::cardmem::ask(card_budget.map(|mb| mb << 20));
    let dlls = jaxe_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        jaxe_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }

    let policy = match unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    let show = |name: &str, report: BindReport| {
        println!(
            "bound          {name}: {} hle, {} host, {} title, {} missing",
            report.hle,
            report.host,
            report.title,
            report.missing.len()
        );
        for m in &report.missing {
            println!("  missing      {}!{}", m.dll, m.symbol);
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    show(&exe_name, image.bind_imports(&with_dlls, policy)?);
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }
    // Native PlayStation button prompts (Cross / Circle / Square / Triangle / L1-R2 / Touchpad)
    // and PC Keyboard key-cap prompts:
    //   JAXE_PROMPTS unset: as chosen in F10 > Controls (`Prompts` in bindings.ini, default auto)
    //   JAXE_PROMPTS=auto: follow the last active physical input device
    //   JAXE_PROMPTS=playstation|ps|dualsense: force PlayStation prompts
    //   JAXE_PROMPTS=keys|keycaps|keyboard|kb: force PC keyboard key-cap prompts
    //   JAXE_PROMPTS=xbox: keep stock Xbox prompts
    {
        let style = jaxe_hle::modules::gameinput::prompt_style();
        // Key caps name the keys `bindings.ini` binds (first choice of each control) as the
        // player's layout prints them, not the stand-in pad's fixed keys.
        if matches!(
            style,
            Some(jaxe_game::prompts::Style::KeyCaps | jaxe_game::prompts::Style::Auto)
        ) {
            jaxe_game::prompts::use_bound_keys(jaxe_hle::modules::gameinput::prompt_keys());
            // Both keyboard styles keep the icon number and draw a separate driving frame.
            jaxe_game::prompts::use_driving_keys(
                jaxe_hle::modules::gameinput::prompt_keys_driving(),
            );
            jaxe_game::prompts::use_mouse_stick(
                &jaxe_hle::modules::gameinput::mnk::right_stick_mouse_keys(),
            );
        }
        if let Some(style) = style {
            let label = match style {
                jaxe_game::prompts::Style::Auto => "Automatic button icons",
                jaxe_game::prompts::Style::PlayStation => "PlayStation symbols",
                jaxe_game::prompts::Style::KeyCaps => "Keyboard key caps",
            };
            if let Some(b) = build {
                match unsafe { jaxe_game::prompts::hook::install(&image, b.key_prompts, style) } {
                    Ok(()) => {
                        println!("prompts        {label}: hook placed");
                        if style == jaxe_game::prompts::Style::Auto {
                            jaxe_hle::modules::gameinput::enable_auto_prompts();
                        }
                    }
                    Err(refused) => println!("prompts        {label}: {refused}"),
                }
            }
        }
        jaxe_hle::modules::gameinput::install_dualsense_triggers();
    }
    // Release DualSense adaptive triggers and stop pad rumble if `run` returns
    // normally or unwinds after startup (ported from the upstream implementation).
    struct PadReleaseGuard;
    impl Drop for PadReleaseGuard {
        fn drop(&mut self) {
            jaxe_hle::modules::gameinput::shutdown();
        }
    }
    let _pad_release = PadReleaseGuard;
    // Which processors title threads run on, before anything starts one.
    jaxe_hle::modules::placement::start();
    // Vignette off by default: its values made neutral around the post-processing build (game build 1.0.2.1).
    jaxe_hle::screenfx::from_env();
    // SAFETY: the mapped, bound image; no title thread runs yet.
    unsafe { jaxe_hle::screenfx::install(&hash, image.base()) };
    // The settings file before the hooks that read it.
    jaxe_hle::settings::load_for_output(
        jaxe_hle::runtime::title().settings_file(),
        external_ultrawide,
    );
    // SAFETY: mapped image before the title starts.
    unsafe { crate::no_rt::install(&hash, image.base(), image.info().size_of_image as usize) }
        .map_err(anyhow::Error::msg)?;
    // The ultrawide output built in (`jaxe-ultrawide`), when asked and the community mod did not load. Its
    // options, when it patched the title, are for the capacities hook below (the alias pool its size needs).
    let native = if external_ultrawide {
        None
    } else {
        // SAFETY: mapped image before the title starts, no external patcher active.
        unsafe { native_ultrawide(&hash, image.base(), exe) }
    };
    let ultrawide = external_ultrawide || native.is_some();
    // Under the ultrawide output the title keeps its own output size and its stock UI pool: the patches size the
    // picture and its UI themselves, and a settings file's resolution other than 3840x2160 made the title assert at
    // System Init (measured with the mod: 1920x1080 crashed every time, 3840x2160 ran).
    if ultrawide {
        jaxe_hle::settings::leave_output_size_to_title("the ultrawide output sizes the picture itself");
        tracing::info!("hook: UI memory pool left stock (the ultrawide output sizes its own UI)");
    } else if let Some(res) = jaxe_hle::settings::requested_resolution() {
        crate::hooks::custom_resolution(
            &hash,
            image.base(),
            matches!(console, Console::SeriesS),
            res,
        )
        .map_err(anyhow::Error::msg)?;
    }
    jaxe_loader::report_crashes()?;
    jaxe_loader::log_crashes_to(temp.with_file_name("crashes.log"));
    jaxe_hle::modules::kernel::report_host_aborts();
    jaxe_hle::runtime::use_console_timers();
    // Every thread's stack when the title stops for good (the stall observer).
    jaxe_hle::modules::d3d12x::stacks_at_stall(|| {
        jaxe_loader::hang_dump();
        jaxe_loader::dump_stacks();
    });
    #[cfg(feature = "diagnostics")]
    diagnostics();
    // Before any hook: it aims the title's instructions at moved arrays, and a detour's copy of some would not follow.
    crate::subrender::recording_threads(&hash, image.base());
    crate::phase_order::install(&hash, image.base());
    bvh_builder(&image, &hash)?;
    crate::hooks::constant_uploads(&hash, image.base());
    crate::hooks::fence_wait(&hash, image.base());
    let expanded = crate::hooks::capacities(&hash, image.base(), native.as_ref());
    crate::hooks::texture_records(&hash, image.base());
    // SAFETY: the title image is mapped and no title thread has started.
    unsafe {
        crate::hooks::loading_stream::install(&hash, &image);
        crate::hooks::console_preset(
            console,
            &hash,
            image.base(),
            image.info().size_of_image as usize,
            expanded,
        )?;
    }
    crate::hooks::range_allocator(&hash, image.base());
    crate::pieces::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::stream_pager(&hash, image.base(), stream_budget.map(|mb| mb << 20))
        .map_err(anyhow::Error::msg)?;
    crate::mips::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::streamed_final(&hash, image.base());
    crate::hooks::render_phases(&hash, image.base());
    crate::hooks::render_phases_create(&hash, image.base());
    crate::hooks::reflex(&hash, image.base());
    crate::hooks::global_tables(&hash, image.base());
    crate::hooks::descriptor_tables(&hash, image.base());
    crate::hooks::wait_events(&hash, image.base());
    crate::hooks::wcheap_final(&hash, image.base());
    // The moving benchmark (`JAXE_DRIVE_BENCH=1`; unset: nothing installed or started).
    // SAFETY: the image is mapped at its base and no title code runs yet.
    unsafe { jaxe_hle::benchfly::install(image.base(), &hash) };
    dlss(&hash, &image)?;
    // The upscaler can be unavailable. A failed host device leaves the
    // title unable to run any command lists, even with upscaling off.
    jaxe_gpu::require_gameplay_device().map_err(anyhow::Error::msg)?;
    jaxe_gpu::session::boot("device");
    crate::hooks::view_pool_free(&hash, image.base());
    crate::hooks::stream_band_choice(&hash, image.base());
    crate::hooks::settings(&hash, image.base());
    // SAFETY: settings are loaded and no title thread runs yet.
    unsafe { crate::fog::install(&hash, image.base(), image.info().size_of_image as usize) };
    // Full-size car paint and optional glass and water reflections (see jaxe_hle::reflections).
    // SAFETY: the mapped title image; no title thread runs yet.
    if unsafe { jaxe_hle::reflections::install(&hash, image.base()) } {
        jaxe_shader::native::enable_full_size_reflections();
        tracing::info!(
            "Ultra reflections: GI High, spatial filters, temporal resolves and glass sampling enabled"
        );
    }
    crate::hooks::first_person(&hash, image.base());
    crate::hooks::population(&hash, image.base());
    // SAFETY: the mapped image is still single-threaded. A failed write
    // must stop startup before a partly installed group can run.
    unsafe { crate::fast_sim::install(&hash, image.base(), image.info().size_of_image as usize) }?;
    // SAFETY: the title image is bound and no script or title thread has started.
    unsafe {
        crate::script_fixes::install(&hash, image.base(), image.info().size_of_image as usize)
    }?;
    crate::hooks::camera_turn_limit(&hash, image.base());
    crate::hooks::name_sets(&hash, image.base());
    crate::optional_flags::install(&hash, image.base());
    crate::readiness::install(&hash, image.base());
    crate::recycle_chains::install(&hash, image.base());
    crate::resource_slots::install(&hash, image.base());
    crate::hooks::rain_height_range(&hash, image.base());
    // Weather and season cycle fixes (JAXE_WEATHER_FIX=0 turns them off).
    crate::weather::install(&hash, image.base());
    // Free-roam rain fix (JAXE_RAIN_FIX=1 or F10 live override; ported from skuza-oss/vodka, GPL-3.0-or-later).
    crate::rain::install(
        &hash,
        image.base(),
        image.info().size_of_image as usize,
        crate::weather::installed(),
    );
    crate::copyback::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    #[cfg(feature = "diagnostics")]
    crate::hooks::mip_counts(&hash, image.base());
    #[cfg(feature = "diagnostics")]
    crate::hooks::speech(&hash, image.base());
    crate::hooks::entry_types::install(&hash, image.base());
    crate::hooks::script_objects::install(&hash, image.base());
    crate::hooks::workers::install(&hash, image.base());
    crate::hooks::video_planes(&hash, image.base());
    crate::heap_events::heap_events(&hash, image.base());
    // SAFETY: mapped and bound, the gameplay adapter has been selected and no title thread runs.
    unsafe {
        crate::native_render::install(&hash, image.base(), image.info().size_of_image as usize)
    }?;
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    jaxe_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    // Native 1:1 mouse camera aiming, map drag/zoom, and pause/shop menu cursor
    // hooks (active when `JAXE_MNK != 0` and `JAXE_NATIVE_MOUSE != 0`).
    // SAFETY: `image` is mapped and no title thread runs yet.
    unsafe { jaxe_hle::mousehook::install(image.base()) };
    jaxe_hle::mousehook::configure_store_quit(&hash, image.base());
    // SAFETY: the title image is mapped and its threads have not started.
    unsafe { jaxe_hle::settings::install_save_labels(&hash, image.base()) };
    // Safe-drill detection, for gradual mouse and keyboard triggers while drilling.
    // SAFETY: as above.
    unsafe { jaxe_hle::drillhook::install(&hash, image.base()) };
    // Waking the title's job workers at its main thread's joins (`JAXE_JOIN_WAKE`, off by default).
    // SAFETY: as above.
    unsafe { jaxe_hle::joinwake::install(&hash, image.base()) };
    // Co-op: its natives found in the title's code and its one hook, after every patch of ours (a native entry of
    // ours it meets is refused cleanly by its prologue check). Off, it returns at once.
    jaxe_coop_shell::title_mapped(image.base(), &hash);
    let _radio = if !jaxe_coop::on() {
        // SAFETY: the complete image is mapped and no title thread runs yet.
        unsafe {
            jaxe_hle::radio::install(
                &hash,
                image.base(),
                image.info().size_of_image as usize,
                title_dir,
            )
        }
    } else {
        None
    };
    jaxe_gpu::session::boot("title");
    // SAFETY: imports are bound; from here on we run title code.
    let main =
        unsafe { Arc::new(image).spawn_main(dlls, jaxe_hle::modules::placement::title_thread)? };
    let result = main.join();
    crate::script_fixes::report();
    jaxe_gpu::session::finish();
    let code = result.map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    if code == 0 {
        jaxe_gpu::session::drain_on_exit();
    }
    println!("title exited with {code}");
    Ok(())
}

/// The title's calls into the console's ray-tracing structure builder
/// (`XboxBvhBuilder.dll`) go to `jaxe_gpu::bvh`, which answers the prebuild with the host's
/// sizes and the build, rehydrate and copy calls with host structures alone (the prebuild with
/// the DLL's own when the host has no ray tracing), and the title's structure memory is the
/// layer's buffers (`crate::hooks::bvh_memory`). Only if all four imports are there and both
/// memory functions are detoured; else no import is touched (a detour placed runs the function
/// as it was), and nothing builds the title's structures.
fn bvh_builder(image: &jaxe_loader::LoadedImage, hash: &str) -> Result<()> {
    use jaxe_hle::bvh;
    const DLL: &str = "xboxbvhbuilder";
    const PREBUILD: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@";
    let imports = [
        (PREBUILD, bvh::prebuild as *const () as usize),
        (
            "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@",
            bvh::build as *const () as usize,
        ),
        (
            "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@",
            bvh::rehydrate as *const () as usize,
        ),
        (
            "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@",
            bvh::copy as *const () as usize,
        ),
    ];
    // All four first: one missing, or bound to nothing (the prebuild's is called without host
    // ray tracing), leaves every slot as it was.
    let bound = |symbol: &str| {
        image
            .bound_import(DLL, symbol)
            .is_some_and(|(_, at)| at != 0)
    };
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| !bound(symbol)) {
        tracing::warn!(
            "hook: none for the ray-tracing structure builder: no bound import {missing}"
        );
        return Ok(());
    }
    if !crate::hooks::bvh_memory(hash, image.base()) {
        tracing::warn!(
            "hook: none for the ray-tracing structure builder: its structure memory's functions are not detoured"
        );
        return Ok(());
    }
    let mut console_prebuild = 0;
    for (symbol, entry) in imports {
        let original = image.hook_import(DLL, symbol, entry)?;
        if symbol == PREBUILD {
            console_prebuild = original.unwrap_or(0);
        }
        tracing::debug!("hook: {symbol} (host ray tracing)");
    }
    bvh::now_hooked(console_prebuild);
    Ok(())
}

/// Unless `JAXE_UPSCALER=off`: the title's FidelityFX upscaler is answered
/// by DLSS or FSR (`jaxe_gpu::dlss`, `jaxe_gpu::fsr`): the four
/// FidelityFX imports go to the layer and the title's upscaler pick is
/// detoured to the FidelityFX path. Everything is checked first (the build's
/// hooks, the imports, NGX and AMD's runtime on the host device); each of
/// the two missing is said, and with neither the title is left as it is.
fn dlss(hash: &str, image: &jaxe_loader::LoadedImage) -> Result<()> {
    use jaxe_hle::dlss;
    if !dlss::wanted() {
        return Ok(());
    }
    let not_used = |why: &str| {
        println!("dlss           not used: {why}");
        dlss::not_used(why);
    };
    const DLL: &str = "amd_fidelityfx_loader_xbox";
    let Some(mode) = jaxe_game::hooks::hooks(hash).and_then(|h| h.upscaler_mode) else {
        not_used("no hooks for this build (the upscaler's pick)");
        return Ok(());
    };
    let imports = [
        (
            "ffxCreateContext",
            dlss::create_context as *const () as usize,
        ),
        (
            "ffxDestroyContext",
            dlss::destroy_context as *const () as usize,
        ),
        ("ffxDispatch", dlss::dispatch as *const () as usize),
        ("ffxQuery", dlss::query as *const () as usize),
    ];
    if let Some((missing, _)) = imports
        .iter()
        .find(|(symbol, _)| image.bound_import(DLL, symbol).is_none())
    {
        not_used(&format!("no import {missing}"));
        return Ok(());
    }
    // Each upscaler readied by itself: one missing leaves the other.
    let mut ready = false;
    for (upscaler, name, prepared) in [
        (dlss::DLSS, "DLSS", dlss::prepare()),
        (dlss::FSR, "FSR", jaxe_hle::fsr::prepare()),
        (dlss::XESS, "XeSS", jaxe_hle::xess::prepare()),
    ] {
        match prepared {
            Ok(line) => {
                println!("dlss           {name}: {line}");
                ready = true;
            }
            Err(why) => {
                println!("dlss           {name} not there: {why}");
                dlss::missing(upscaler, &why);
            }
        }
    }
    if !ready {
        not_used("neither DLSS nor FSR is there");
        return Ok(());
    }
    // The imports first: only the FidelityFX path calls them, and it is not
    // taken until the pick is detoured. The console's FidelityFX code is
    // never called.
    for (symbol, entry) in imports {
        image.hook_import(DLL, symbol, entry)?;
        tracing::debug!("hook: {symbol} (JAXE_UPSCALER)");
    }
    if crate::hooks::upscaler_mode(image.base(), &mode) {
        // Frame generation goes by the upscaler dispatch's inputs.
        crate::hooks::camera_source(hash, image.base());
        // Each generator's answer: NGX's where DLSS's prepare made it
        // ready, AMD's where its runtime loads (`jaxe_hle::ffx::prepare`).
        for line in jaxe_hle::dlssfg::prepare() {
            println!("dlss           {line}");
        }
    }
    Ok(())
}

/// The debugging aids (README): scheduled stack dumps.
#[cfg(feature = "diagnostics")]
fn diagnostics() {
    jaxe_loader::dump_stacks_on_schedule();
    jaxe_hle::modules::audio::timing_probe();
}

/// DLLs the host or our runtime provide are never taken from the title.
fn title_dll(host: &jaxe_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !jaxe_hle::registry().iter().any(|m| m.serves(dll))
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
struct LateDlls {
    host: jaxe_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: jaxe_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, jaxe_loader::LoadedImage)>>,
    lock: LoaderLock,
}

impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, jaxe_loader::BindReport),
    ) -> Result<Option<usize>> {
        use jaxe_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new =
                    jaxe_loader::load_title_dll(file, &self.title_dir, &self.cache_dir, &wanted)?;
                let hle = jaxe_hle::HleResolver::new(self.host.clone());
                let old = jaxe_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = jaxe_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                for (name, dll) in &new {
                    println!(
                        "title dll      {name} at {:#x} (loaded by the title)",
                        dll.base()
                    );
                    show(name, dll.bind_imports(&resolver, self.policy)?);
                    set_image_path(dll.base(), &self.title_dir.join(name));
                }
                // Visible before their `DllMain`s run, which may load more.
                mapped.extend(new.iter().cloned());
                new
            };
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                // SAFETY: bound above, dependencies attached first.
                let attached = unsafe { dll.attach() };
                attached
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let Some((i, error)) = failed else {
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            // As `LoadLibrary` does when a `DllMain` fails: detach what this
            // load attached (the failed one too) and unmap all of it.
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                // SAFETY: attached (or failing to) on this thread just now.
                unsafe { done.detach() };
            }
            for (_, dll) in new {
                forget_image(dll.base());
                // SAFETY: detached, and no title code holds it yet.
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

/// The Windows loader lock's shape: one thread at a time, re-entered by
/// the thread that holds it.
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

impl LoaderLock {
    fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        let result = f();
        let mut owner = lock();
        owner.1 -= 1;
        if owner.1 == 0 {
            owner.0 = None;
            self.free.notify_one();
        }
        result
    }
}

/// The ultrawide output built in: VI-Ultrawide's patches (`jaxe-ultrawide`, MIT, PicaroDL) at the title's image, for
/// the size `jaxe_hle::settings::ultrawide_requested` gives (`JAXE_ULTRAWIDE`, else the settings file's `ultrawide`).
/// Its other options (field of view, HUD scale, safe zone, loading art) are its options file's: `JAXE_ULTRAWIDE_OPTIONS`,
/// else `uw-options.ini` beside jaxe.exe. Called only when the external DLL did not load, since it
/// patches the same code. What the capacities hook sizes for this build (`hash`: the write-combined heap, the alias
/// pool) is left to it (`crate::hooks::ultrawide_sizes`). Returns the options the title was patched for, if it was.
///
/// # Safety
/// `base` is the title's mapped image, and no thread runs its code yet.
#[cfg(windows)]
unsafe fn native_ultrawide(hash: &str, base: usize, exe: &Path) -> Option<jaxe_ultrawide::Options> {
    let Some(size) = jaxe_hle::settings::ultrawide_requested() else {
        // SAFETY: the caller's image, before the first title thread.
        unsafe { jaxe_hle::fov::install(hash, base, None) };
        return None;
    };
    let options = std::env::var_os("JAXE_ULTRAWIDE_OPTIONS")
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::env::current_exe().ok()?.parent()?.join(jaxe_ultrawide::INI_NAME)))
        .unwrap_or_else(|| jaxe_ultrawide::INI_NAME.into());
    let mut o = jaxe_ultrawide::options(&options, Some(size));
    if size.is_none() {
        let resolution = jaxe_hle::settings::requested_resolution();
        o.res = o.res.map(|monitor| jaxe_ultrawide::auto_size(monitor, resolution));
    }
    let Some((w, h)) = o.res else {
        println!("ultrawide      no size (the monitor's not read): the title's own output");
        return None;
    };
    // A selected gameplay multiplier supersedes the older fixed adjustment.
    // Keep that adjustment intact on a default launch or if installation fails.
    // SAFETY: the caller's image, before the first title thread.
    if unsafe { jaxe_hle::fov::install(hash, base, o.fov) } {
        o.fov = None;
    }
    let jaxe = crate::hooks::ultrawide_sizes(hash);
    // SAFETY: the caller's.
    match unsafe { jaxe_ultrawide::patch(&o, base, exe.parent(), jaxe) } {
        Ok(n) => {
            jaxe_hle::settings::set_ultrawide_output((w, h));
            println!("ultrawide      {w}x{h}: the title patched for it ({n} patches, VI-Ultrawide's; options {})", options.display());
            tracing::info!(width = w, height = h, patches = n, "ultrawide: title patched");
            Some(o)
        }
        Err(why) => {
            println!("ultrawide      {w}x{h} not applied: {why}; the title's own output");
            tracing::warn!(width = w, height = h, why, "ultrawide: title not patched");
            None
        }
    }
}

#[cfg(not(windows))]
unsafe fn native_ultrawide(
    _hash: &str,
    _base: usize,
    _exe: &Path,
) -> Option<jaxe_ultrawide::Options> {
    None
}

// A current launcher supplies both the native size and the options file.
// Old profiles can still carry a legacy DLL path. Do not start that loader
// when the launcher explicitly selected the built-in output.
fn prefer_native_output(options: bool, requested: bool) -> bool {
    options && requested
}

#[test]
fn legacy_ultrawide_only_yields_to_an_explicit_native_launch() {
    assert!(prefer_native_output(true, true));
    assert!(!prefer_native_output(true, false));
    assert!(!prefer_native_output(false, true));
    assert!(!prefer_native_output(false, false));
}

/// `JAXE_ULTRAWIDE_DLL`: the community ultrawide mod (wider output sizes, field of view and HUD for them), loaded
/// here and not as a `dxgi.dll` beside the exe: its patcher takes the first large program image it finds and gives
/// up when it is not the title's; as a `dxgi.dll` it starts before the title is mapped and finds the AMD driver's
/// DLL instead. Loaded now, with the title mapped and none of its code run, it finds it; the wait gives its patcher
/// thread time to finish. The size comes from its own options file (`uw-options.ini`, the launcher writes it).
/// Returns whether it loaded.
fn load_ultrawide_mod() -> bool {
    let Some(path) = std::env::var_os("JAXE_ULTRAWIDE_DLL").filter(|p| !p.is_empty()) else {
        return false;
    };
    if prefer_native_output(
        std::env::var_os("JAXE_ULTRAWIDE_OPTIONS").is_some_and(|p| !p.is_empty()),
        std::env::var("JAXE_ULTRAWIDE").is_ok_and(|s| !s.trim().is_empty())
            && jaxe_hle::settings::ultrawide_requested().is_some(),
    ) {
        tracing::info!("ultrawide: using the built-in output instead of the legacy DLL");
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
        }
        let wide: Vec<u16> = std::path::Path::new(&path)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: a NUL-terminated path; the module stays loaded for the run.
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            tracing::warn!(path = %std::path::Path::new(&path).display(), error = %std::io::Error::last_os_error(), "ultrawide mod did not load");
            return false;
        }
        tracing::info!(path = %std::path::Path::new(&path).display(), "ultrawide mod loaded");
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
    cfg!(windows)
}

/// Closing jaxe's own presenting window (Alt+F4, its close button, a close message) ends the title cleanly.
fn jaxe_gpu_close_hook() {
    jaxe_hle::set_on_close(jaxe_hle::modules::lifecycle::closed_by_user);
    jaxe_hle::set_cursor_wanted(jaxe_hle::modules::lifecycle::cursor_wanted);
}

/// Debugging aid: `JAXE_TIMER_LOG=1` logs the title's timers once a
/// second (`jaxe_loader::frame_rate`): its frame time and limiter flag,
/// and each timer's two times, step in seconds and in milliseconds. Whether
/// game time keeps to the wall clock at any frame rate is read from these.
#[cfg(windows)]
fn timers(base: usize, size: usize) {
    use jaxe_loader::frame_rate::{FRAME_US, LIMITER_ON, TIMERS};
    if std::env::var("JAXE_TIMER_LOG").ok().as_deref() != Some("1") {
        return;
    }
    if TIMERS
        .iter()
        .chain([&FRAME_US, &LIMITER_ON])
        .any(|&rva| rva + 0x14 > size)
    {
        return;
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let u32_at = |rva: usize| {
            // SAFETY: inside the mapped image (checked above), title data.
            unsafe { ((base + rva) as *const u32).read_volatile() }
        };
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let timers: Vec<String> = TIMERS
                .iter()
                .map(|&t| {
                    let step = f32::from_bits(u32_at(t + 0xc));
                    format!(
                        "{} {} {step:.4} {}",
                        u32_at(t),
                        u32_at(t + 4),
                        u32_at(t + 0x10)
                    )
                })
                .collect();
            eprintln!(
                "jaxe: the title's timers at {} ms: frame_us {} limiter {} frames {}; timers (time ms, frames, step s, step ms): {}",
                start.elapsed().as_millis(),
                u32_at(FRAME_US),
                u32_at(LIMITER_ON) & 0xff,
                0,
                timers.join(" | ")
            );
        }
    });
}

#[cfg(windows)]
mod shadows;
