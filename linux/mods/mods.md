# Native Linux Mods for Jaxe

Jaxe loads native Linux x86-64 shared libraries (`.so`) built against ABI v1 (`jaxe-mod` in Rust or `crates/jaxe-mod/include/jaxe_mod.h` in C/C++). Mod selection lives in the **Jaxe Launcher → Mods** tab, while live typed settings and cross-mod hotkey rebinds live on the **Mods** page of the F10 menu.

> **Security note:** Native mods execute arbitrary code in-process with your user privileges. Only install mods from sources you trust.

---

## Using Mods

### 1. Configure the Mods Folder

Mods load from `~/.local/share/Jaxe/mods`; **Mods → Mods folder → Open** in the launcher opens it. Another folder is set with:

- **Config file** (`~/.config/Jaxe/config.toml`):

  ```toml
  [title]
  mods = "/path/to/mods"
  ```

- **CLI (single run):** `--set title.mods=/path/to/mods`

When nothing in the folder is enabled, the mod subsystem stays inactive with zero frame overhead.

**Mods → Install from zip** in the launcher puts a mod there for you, or updates it: see [Install, update, remove](#4-install-update-remove).

### 2. Folder Layout

Each mod is either a package folder containing `mod.toml` + its `.so`, or a loose `.so` placed directly in `<title.mods>`:

```text
<title.mods>/
├── example-mod/
│   ├── mod.toml
│   └── libexample_mod.so
├── quick-test.so                  # optional loose .so (mod id = "quick-test")
└── .jaxe/                      # created and managed automatically by Jaxe
    ├── state.toml                 # enabled/disabled overrides per mod
    ├── hotkeys.toml               # per-action hotkey rebinds
    ├── config/
    │   └── <mod-id>.toml          # persisted typed settings per mod
    ├── previous/
    │   └── <mod-id>/              # the copy Restore brings back
    ├── data/
    │   └── <mod-id>/              # persistent mod-owned data directory
    └── logs/
        └── <mod-id>.log           # asynchronous per-mod log output
```

Dot-prefixed entries (such as `.jaxe/`) are skipped during discovery. Symlinked package directories and libraries resolving outside their package folder are rejected. A failing manifest, missing dependency, failed `dlopen`, or refused init is isolated to that mod (and its dependents) and shown in the Launcher's **Mods** tab (and logs) without stopping other mods. A library built for another host of the same mod interface loads as it is, if it exports exactly one `<host>_mod_entry` (or the older `<host>_mod_v2` / `<host>_mod_v1`); the `<host>:` events it sends and hears are then this host's `jaxe:` events.

### 3. Managing Mods, Settings, and Hotkeys

- **Enable / disable mods (Jaxe Launcher → Mods):** See every mod in the folder (name, version, author, description, or why it does not load: switched off, made for Windows, part of VISE, or what failed at the last start) and toggle it on or off. Newly discovered mods start disabled by default; toggles save to `.jaxe/state.toml` and take effect on the next launch.
- **Live settings and hotkeys (F10 → Mods):** While a loaded mod has settings or hotkeys, the F10 menu has a **Mods** page with each mod's typed settings (`bool`, `int`, `float`, `choice`, `button`) and hotkeys under its own name:
  - **Hotkeys:** Shows each registered action with its current keyboard and gamepad bindings. Any binding shared by two or more actions is flagged with `[Conflict]`; all conflicting actions still fire until rebound. Select a hotkey row to capture a new key combo or gamepad chord (`Esc` cancels, `Backspace` clears), persisted to `.jaxe/hotkeys.toml`.
  - **Settings:** Edit typed settings live, persisted immediately to `.jaxe/config/<mod-id>.toml`. `Y` or `Home` puts the selected setting or hotkey back to its default.

### 4. Install, Update, Remove

All of it is on **Jaxe Launcher → Mods** and waits while the game runs.

- **Install from zip:** The zip holds one mod: its folder, or the files of that folder at the top. It is unpacked and checked before the mods folder changes, and nothing in it is run. A zip is refused if it holds no Linux mod, a library that is cut short, made for another processor or without a mod entry, more than one mod (a `mod.toml` or `.so` beside the mod's own folder counts as another), links, or names that lead out of its folder. A new mod starts switched off, even if its `mod.toml` says `enabled = true`.
- **Update:** A zip updates the mod with the same `name` and `library`, wherever its folder is, or with the same folder name and the same `name` (or `library`, if one has no `name`). A different mod whose zip uses a folder name that is taken, such as `release/`, goes to a folder named after its library, switched off, or is refused if that is taken too. The mod keeps its switch, its settings under `.jaxe/`, and every file in its folder that the zip does not have. A file that the zip does have is replaced, so keep a mod's settings in files that you do not ship.
- **Remove and Restore:** Remove switches the mod off and moves its folder to `.jaxe/previous/<mod-id>/`. An update puts the older copy there too. Restore swaps the two copies, so using it again undoes it. A folder that held only settings is swapped the same way. If the switch can't be saved, Remove changes nothing. There is one previous copy per mod, and a newer one takes its place. Delete, on a removed mod, deletes that copy for good.
- **Get Kerosene:** Downloads the ready-built Kerosene that this Jaxe knows, checks its SHA-256, installs it like any zip and switches it on. An older one gets an Update button instead.

---

## Writing a Native Mod (ABI v1)

Working native mods live alongside this guide:

- [`mods/example-mod/`](example-mod/) — Minimal Rust mod with `declare_mod!`, typed settings (`bool`, `float`, `choice`, `button`), a hotkey action (`Ctrl+F7`), toasts, an overlay badge, and `tick`.
- [`mods/kerosene/`](kerosene/) — Kerosene, a C++ mod menu written for Windows, ported: natives, script fibers, overlay, input and detours over the C ABI.

### Package Manifest (`mod.toml`)

```toml
name = "Example Mod"             # optional; defaults to folder name (mod-id)
version = "0.1.0"                # optional
author = "Author"                # optional
description = "One-line summary."# optional
library = "libexample_mod.so"    # required: plain filename ending in .so in this folder
requires = ["other-mod"]         # optional: dependency mod-ids loaded first
enabled = false                  # optional; default false (overridden by .jaxe/state.toml)
abi = "1.4"                      # optional: the mod interface it needs (ABI_MINOR in jaxe-mod)
```

Unknown fields are rejected, except that a mod whose `abi` is newer than Jaxe's mod interface fails as needing a newer Jaxe. `library` must be a plain filename inside the package folder with no path separators.

### Rust Quickstart (`jaxe-mod`)

Create a standalone `cdylib` crate (`[workspace]` table keeps it independent of Jaxe's root workspace):

```toml
[package]
name = "my-mod"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
jaxe-mod = { path = "/path/to/Jaxe/crates/jaxe-mod" }

[workspace]
```

Implement `NativeMod` and export `jaxe_mod_entry` with `declare_mod!`:

```rust
use jaxe_mod::overlay::Overlay;
use jaxe_mod::{Host, LogLevel, NativeMod, declare_mod};

struct MyMod {
    host: Host,
}

impl NativeMod for MyMod {
    const HAS_OVERLAY: bool = false; // set true only when drawing in `overlay()`

    fn init(host: Host) -> Result<Self, String> {
        host.log(LogLevel::Info, "my-mod loaded");
        Ok(Self { host })
    }

    fn register(&self, host: Host) -> Result<(), String> {
        // `self` now has a stable heap address until `shutdown` finishes.
        let _user = std::ptr::from_ref(self) as usize;
        let _ = host;
        Ok(())
    }

    fn tick(&self, _frame: u32, _dt: f64, _player_ready: bool) {}

    fn overlay(&self, _surface: &Overlay) {}

    fn shutdown(&self) {
        self.host.log(LogLevel::Info, "my-mod stopped");
    }
}

declare_mod!(MyMod);
```

Build with:

```sh
cargo build --release --manifest-path /path/to/my-mod/Cargo.toml
```

### C / C++ Quickstart (`jaxe_mod.h`)

Include `crates/jaxe-mod/include/jaxe_mod.h` and export `jaxe_mod_entry`:

```c
#include "jaxe_mod.h"

static const jaxe_host_api_t *g_host = NULL;

static void on_tick(uintptr_t user, uint32_t frame, double dt, bool player_ready) {
    (void)user;
    (void)frame;
    (void)dt;
    (void)player_ready;
}

static void on_shutdown(uintptr_t user) {
    (void)user;
    if (g_host) {
        g_host->log(g_host->ctx, JAXE_LOG_INFO, JAXE_UTF8_LIT("c-mod stopped"));
    }
}

bool jaxe_mod_entry(const jaxe_host_api_t *host, jaxe_mod_callbacks_t *callbacks) {
    if (!host || !callbacks ||
        host->abi_version != JAXE_MOD_ABI_VERSION ||
        host->size < sizeof(jaxe_host_api_t) ||
        callbacks->size < sizeof(jaxe_mod_callbacks_t)) {
        return false;
    }

    g_host = host;
    host->log(host->ctx, JAXE_LOG_INFO, JAXE_UTF8_LIT("c-mod loaded"));
    callbacks->tick = on_tick;
    callbacks->shutdown = on_shutdown;
    return true;
}
```

Compile as a Linux shared library:

```sh
cc -shared -fPIC -O2 -Icrates/jaxe-mod/include my_mod.c -o libmy_mod.so
```

### Host Services Summary

`Host` / `jaxe_host_api_t` exposes:

- **Core:** `title_base`, `title_image_size`, `title_timestamp`, `mod_id`, `data_dir`, `log`, `toast`.
- **Actions (`host.actions()`):** Named hotkey actions (keyboard + gamepad chords, optional input consumption) surfaced in **F10 → Mods**. Registration is valid during `jaxe_mod_entry` only.
- **Config (`host.config()`):** Typed settings (`bool`, `int`, `float`, `choice`, `button`) persisted automatically and editable live in **F10 → Mods**. Registration is valid during `jaxe_mod_entry` only.
- **Natives (`host.natives()`):** `resolve`, `exists`, `invoke` (up to 32 args / 16 result cells), and `on_script_thread`.
- **Memory (`host.memory()`):** Guarded `read`, `write`, `is_readable`, `find_pattern`, `call_win64`, `title_tls_block`, `win32_tid`.
- **Hooks (`host.hooks()`):** Pre-boot `stage_patch`, `stage_entry`, `stage_call` (init only) and runtime `install_detour`, `remove_detour`, `trampoline_for`, `alloc_near_stub`. Hook callbacks use standard Linux System V ABI (`void fn(uintptr_t user, jaxe_regs_t *regs)`). Conflicting patches or detours across mods are rejected and logged with a structured collision record; multiple entry/call hooks at the same site chain in load order. Other mods and the host also call hooked natives, under a guard that can abandon the call: a Rust mod that does its work inside one uses `gate::Gate` and `native_hook!`.
- **Input (`host.input()`):** Exclusive mod `focus`, 1-frame auto-lapsing `block_title`, key/pad/pointer polling, cursor visibility, and window focus queries.
- **Audio (`host.audio()`):** 8-slot clip channels, streaming PCM, 3D spatial voices, and APU PCM taps.
- **Events (`host.events()`):** Cross-mod pub/sub bus (`EVENT_DEFERRED`, `EVENT_EXCLUDE_SELF`).
- **World (`host.world()`):** File read watchers (`watch_files`), DirectStorage VFS overrides (`register_vfs_override`), and pre-upscale Vulkan render hooks (`register_pre_upscale`).

### Thread-Safety & ABI Rules

| Callback / API | Thread | Notes |
|---|---|---|
| `jaxe_mod_entry` (`init` + `register`) | Main loader thread (serial, pre-boot) | Only phase where `actions.register`, `config.register_*`, and `hooks.stage_*` succeed. |
| `tick`, action callbacks, config `on_change` / button callbacks, deferred events | Title script thread | **Only** thread where `natives.invoke` is permitted (`natives.on_script_thread() == true`). |
| `overlay` | HUD compositing thread | `Overlay` pointer is borrowed only for the callback; leave `overlay = None` (`HAS_OVERLAY = false`) when unused. |
| `on_key`, `on_mouse`, `on_gamepad` | Input thread | Skipped while a hotkey rebind is being captured or another mod holds exclusive focus. |
| `FileWatcher` (`on_open`, `before_read`, `after_read`, `on_close`) | Title I/O & DirectStorage threads | Can run concurrently across multiple threads. |
| `shutdown` | Shutdown thread | Stop worker threads and unregister watchers before returning. `HostApi` stays pinned until after `shutdown` returns. |

- **Never unwind across `extern "C"` boundaries:** `declare_mod!` wraps `NativeMod` callbacks in `catch_unwind` automatically; wrap any standalone `extern "C"` callbacks (actions, configs, hooks, events, file watchers) in `catch_unwind` in Rust or `noexcept` / `try { ... } catch (...)` in C++.
- **No hot-unloading:** Libraries stay mapped (`RTLD_NOW | RTLD_LOCAL`, no `dlclose`); enabling or disabling a mod in the Launcher's **Mods** tab takes effect on the next launch.
