//! End-to-end integration test loading the real compiled `mods/example-mod`
//! `.so` cdylib through `jaxe_runtime::mods` (`packages::discover` -> `dlopen` ->
//! `dlsym("jaxe_mod_entry")` -> `ModRuntime`).
//!
//! Build the example cdylib first:
//! ```sh
//! cargo build --manifest-path mods/example-mod/Cargo.toml
//! cargo test -p jaxe-runtime --test native_mod_cdylib -- --ignored
//! ```

use std::path::{Path, PathBuf};
use jaxe_gpu::hud::ModCanvas;
use jaxe_runtime::mods::{HostServices, load_offline, save_enabled_override};
use jaxe_mod::input::{VK_CONTROL, VK_F7, VK_F8};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("jaxe-runtime resides under <repo>/crates/jaxe-runtime")
        .to_path_buf()
}

fn find_built_so(mod_dir: &Path, filename: &str) -> PathBuf {
    let debug = mod_dir.join("target/debug").join(filename);
    if debug.is_file() {
        return debug;
    }
    let release = mod_dir.join("target/release").join(filename);
    assert!(
        release.is_file(),
        "prebuilt {filename} not found at {} or {}; run cargo build --manifest-path {}/Cargo.toml",
        debug.display(),
        release.display(),
        mod_dir.display(),
    );
    release
}

/// `example-mod`'s status badge in the top-left corner: its green pixels.
fn shows_badge(frame: &jaxe_gpu::hud::ModFrame) -> bool {
    if frame.origin.0 > 40 || frame.origin.1 > 40 {
        return false;
    }
    let rows = frame.pixels.chunks(frame.size.0 as usize).take(75);
    rows.flatten().any(|&[r, g, b, a]| g > 215 && r < 120 && b > 120 && b < 160 && a == 255)
}

#[test]
#[ignore = "requires prebuilt mods/example-mod cdylib"]
fn loads_real_example_mod_cdylib_end_to_end() {
    let root = repo_root();
    let example_src = root.join("mods/example-mod");

    let example_so = find_built_so(&example_src, "libexample_mod.so");

    let mods_dir = tempfile::tempdir().unwrap();

    // Stage `example-mod` package.
    let ex_pkg = mods_dir.path().join("example-mod");
    std::fs::create_dir_all(&ex_pkg).unwrap();
    std::fs::copy(example_src.join("mod.toml"), ex_pkg.join("mod.toml")).unwrap();
    std::fs::copy(&example_so, ex_pkg.join("libexample_mod.so")).unwrap();

    // Mods start disabled by default until enabled in `.jaxe/state.toml`.
    // SAFETY: `mods_dir` contains only the freshly built `example-mod` ABI v1 cdylib.
    let disabled_runtime = unsafe { load_offline(mods_dir.path(), HostServices::noop()) }.unwrap();
    assert!(
        disabled_runtime.active_mod_ids().is_empty(),
        "example-mod must start disabled by default"
    );
    drop(disabled_runtime);

    // Enable `example-mod` just as the Launcher Mods page does.
    save_enabled_override(mods_dir.path(), "example-mod", true).unwrap();

    // SAFETY: `mods_dir` contains only the freshly built `example-mod` ABI v1 cdylib.
    let runtime = unsafe { load_offline(mods_dir.path(), HostServices::noop()) }.unwrap();
    assert_eq!(
        runtime.active_mod_ids(),
        vec!["example-mod".to_owned()],
        "compiled .so package must load via jaxe_mod_entry once enabled"
    );
    assert!(runtime.has_overlay());

    // Tick frames and verify `example-mod` renders its status badge.
    runtime.tick(1, false);
    runtime.tick(2, true);
    let mut canvas = ModCanvas::default();
    let mut badge = || {
        let frame = canvas.render((1920, 1080), |s| runtime.overlay(s))?;
        shows_badge(&frame).then_some(())
    };
    assert!(badge().is_some());

    // The same frame as a present paints it, on the card: the same pixels, so the same badge.
    let ctx = jaxe_gpu::vk::VkContext::global().expect("a Vulkan device");
    let mut painter = jaxe_gpu::hud::CardPainter::new(ctx).expect("the card paints the overlay exactly");
    let mut card_canvas = ModCanvas::default();
    let list = card_canvas.collect((1920, 1080), |s| runtime.overlay(s));
    let card = painter.paint(&list).unwrap().expect("the card paints a panel");
    assert!(shows_badge(&card), "the card's panel shows the badge");
    assert!(card.pixels == list.rasterize().unwrap().pixels, "the card paints the CPU's pixels");

    // Press Ctrl+F7 -> triggers `toggle_hud`, hides badge, pushes toast, persists config.
    runtime.keys(&[VK_CONTROL, VK_F7]);
    runtime.keys(&[]);
    runtime.tick(3, true);
    assert!(badge().is_none());
    assert!(
        runtime.has_active_toasts(),
        "Ctrl+F7 action must trigger a host toast"
    );
    let saved = std::fs::read_to_string(
        mods_dir
            .path()
            .join(".jaxe/config/example-mod.toml"),
    )
    .unwrap();
    assert!(
        saved.contains("enabled = false"),
        "hotkey toggle must persist enabled = false, got:\n{saved}"
    );

    // As F10's Mods page does, re-enable `enabled`, trigger `ping`, and test hotkey capture.
    let sections = runtime.settings_sections();
    let example_section = sections
        .iter()
        .find(|s| s.mod_id == "example-mod")
        .expect("example-mod must appear in settings_sections");
    let enabled_cfg = example_section
        .configs
        .iter()
        .find(|c| c.key == "enabled")
        .expect("example-mod must expose `enabled` config")
        .id;
    let ping_cfg = example_section
        .configs
        .iter()
        .find(|c| c.key == "ping")
        .expect("example-mod must expose `ping` button")
        .id;
    let toggle_action = example_section
        .hotkeys
        .iter()
        .find(|h| h.action_id == "toggle_hud")
        .expect("example-mod must expose `toggle_hud` hotkey")
        .id;

    assert!(runtime.set_config_bool(enabled_cfg, true));
    assert!(runtime.trigger_config_button(ping_cfg));

    // Rebind `toggle_hud` to F8 via live hotkey capture, then reset back to default.
    assert!(runtime.start_hotkey_capture(toggle_action));
    assert!(runtime.hotkey_capture_active());
    assert_eq!(runtime.capturing_hotkey(), Some(toggle_action));
    runtime.keys(&[VK_F8]);
    assert!(!runtime.hotkey_capture_active());
    assert!(runtime.take_settings_dirty());
    assert!(runtime.captures(VK_F8));
    runtime.keys(&[]);
    assert!(!runtime.captures(VK_F8));
    let updated_sections = runtime.settings_sections();
    let updated_ex = updated_sections
        .iter()
        .find(|s| s.mod_id == "example-mod")
        .unwrap();
    assert_eq!(updated_ex.hotkeys[0].key_display, "F8");
    assert!(runtime.reset_action_hotkey(toggle_action));
    let reset_sections = runtime.settings_sections();
    let reset_ex = reset_sections
        .iter()
        .find(|s| s.mod_id == "example-mod")
        .unwrap();
    assert_eq!(reset_ex.hotkeys[0].key_display, "Ctrl+F7");

    runtime.tick(4, true);
    assert!(badge().is_some());

    runtime.shutdown();

    let ex_log = std::fs::read_to_string(
        mods_dir
            .path()
            .join(".jaxe/logs/example-mod.log"),
    )
    .unwrap();
    assert!(ex_log.contains("example-mod initialized"), "log:\n{ex_log}");
    assert!(ex_log.contains("player ready at frame 2"), "log:\n{ex_log}");
    assert!(ex_log.contains("example-mod shutting down"), "log:\n{ex_log}");
}
