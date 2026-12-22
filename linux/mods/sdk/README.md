# C++ mods for Jaxe

`jaxe-mod` builds C++ into a Linux library that Jaxe's native mod host starts through
`jaxe_mod_entry`, ABI v1 of [`crates/jaxe-mod`](../../crates/jaxe-mod). It needs
GCC or Clang with C++17; the mod itself needs no Rust. A mod is trusted native code: it runs
in the title's process with your permissions. Build and load only code you trust.

Build the tool from the repository root, or install it on your `PATH`:

```sh
cargo run --release -p jaxe-mod-sdk -- --help
cargo install --locked --path mods/sdk    # then: jaxe-mod --help
```

## Start a mod

```sh
jaxe-mod new MyMod                 # a script; --kind tick for a periodic function
jaxe-mod build MyMod               # writes MyMod/build/MyMod.so and checks it
```

A project is a folder named after the mod, with no manifest:

| Path | What it is |
| --- | --- |
| `src/` | Every `.cpp`, `.cc` and `.cxx` file under it is compiled. `src/` and `src/original/` are include folders. |
| `reference/` | Files kept for reading, never compiled (`port` puts Windows-only files here). |
| `build/MyMod.so` | The library. `build/include/` holds the headers it was built with; point your editor at it. |

Start from the closest template or example:

| Starting point | Template | Example | How it runs |
| --- | --- | --- | --- |
| A Script Hook-style loop | `script` | [`examples/hola`](examples/hola/src/main.cpp) | A fiber on the title's script thread, on its own 1 MiB stack. `jaxe::wait(ms)` gives each frame back. |
| A per-frame or periodic callback | `tick` | [`examples/pulse`](examples/pulse/src/main.cpp) | Called on the script thread on the first frame, then after the milliseconds it returns. |

The examples are projects: `jaxe-mod build mods/sdk/examples/hola`.

## Install

Copy `build/MyMod.so` into your mods folder (**Jaxe Launcher → Mods**, `title.mods` in
`config.toml`) and enable it there: a new mod starts disabled. The host takes the mod's id from the
file name (see [`mods.md`](../mods.md) for the folder layout):

- `MyMod.ini` beside the library is the path `jaxe::ini_path` holds; read your settings there.
- `.jaxe/logs/MyMod.log` receives `jaxe::log` lines.
- `.jaxe/data/MyMod/` is the mod's own folder, `jaxe::host->data_dir`.

To ship a name, version and author, put the library in a `MyMod/` folder with a `mod.toml` whose
`library = "MyMod.so"`; `jaxe::ini_path` then points into that folder. Beside the `mod.toml`, an
`icon.svg` (or `icon.png`) is the mod's tile on the Mods page, and a `README.md` with an `images/`
folder of PNG or JPEG pictures is shown there too (see [`mods.md`](../mods.md#icon-readme-and-pictures)).

Mods load when the title starts; a rebuilt library takes effect at the next start. They do not
load on downtown or flight route runs.

## Port an existing mod

Work on a copy, in a new project outside the original's folder. `audit` and `port` only read
the original and never run its build.

```sh
jaxe-mod audit "/path/to/Windows Mod"
jaxe-mod port "/path/to/Windows Mod" MyMod --entry OriginalLoop
cat MyMod/PORTING.txt
jaxe-mod build MyMod
```

`port` copies the C and C++ sources and headers to `src/original/`, keeping their relative
paths. It skips hidden entries, symbolic links, build output folders (`build`, `out`, `bin`,
`obj`, `debug`, `release`, `x64`, `target` and the like) and everything that is not C or C++.
`DllMain`, `pch` and `stdafx` files go to `reference/`. Copy the assets your mod needs yourself.

`src/main.cpp` starts the original's entry: `--entry` names a global `void()` function,
`ScriptMain` by default. With `--kind tick --entry OnTick --interval 250` it calls `void OnTick()`
every 250 ms instead (0, the default, is every frame). `PORTING.txt` lists the files left out of
the build and every line that calls Windows or Script Hook functions, with what to use instead.
It is a text scan: matches in comments count too. Everything with a C++ extension under `src/`
is compiled, so move whatever should not be built (Windows UI, tools, tests) to `reference/`.

| Windows or Script Hook | Jaxe |
| --- | --- |
| `DllMain`, attach and detach | `JAXE_SCRIPT` or `JAXE_TICK`. A mod is never unloaded. |
| `scriptRegister(ScriptMain)` | `JAXE_SCRIPT(ScriptMain)` |
| `WAIT(ms)`, `Sleep` in the loop | `jaxe::wait(ms)`, from a script only |
| `nativeInit`, `nativePush64`, `nativeCall` | `jaxe::invoke(jaxe::native("NAMESPACE::NAME"), {args...}, out)`; a float argument is `jaxe::cell(value)` |
| `drawRect`, `drawText`, `showNotification` | `jaxe::rect`, `jaxe::text` (on every frame), `jaxe::notify`; images through an overlay callback |
| `GetAsyncKeyState`, keyboard handlers, XInput | `jaxe::host->input` (`is_key_down`, `pad_state`), or actions and `on_key` in your own entry |
| Threads that call the title | A script or the tick function only. Other threads may log, play audio and send events. |
| Direct3D, ImGui | `jaxe::rect` and `jaxe::text`, or an overlay callback |
| `.ini` and folder APIs | `jaxe::ini_path` and `jaxe::host->data_dir`, UTF-8 and case-sensitive; or typed settings through `host->config` in your own entry |
| `VirtualProtect`, detours, patches | `host->hooks` in your own entry; `jaxe::host->memory` reads and writes title memory |

Code ported from Windows also meets a 32-bit `long` turned 64-bit, a 4-byte `wchar_t` and the
System V calling convention: call a function in the title through `jaxe::host->memory.call_win64`.
Keep exceptions inside your code; the entry points catch what a script or tick function throws.

## The headers

- [`jaxe_mod.h`](../../crates/jaxe-mod/include/jaxe_mod.h) is the C view of the whole
  ABI: the host table and its sub-tables (actions, settings, natives, memory, hooks, input,
  audio, events, world), the callbacks and the overlay. It matches the Rust types field for field
  (the `jaxe-mod` crate's tests compare them), and the Rust doc comments are the contract.
  The thread each callback runs on is in [`mods.md`](../mods.md).
- [`jaxe_mod.hpp`](include/jaxe_mod.hpp) adds the two entry points and the `jaxe::`
  helpers. Both entry points keep the host table in `jaxe::host` and refuse a host whose ABI
  version differs or whose table is shorter than the header's.

Actions, typed settings and staged hooks can only be registered inside `jaxe_mod_entry`. For
those, define it yourself with `JAXE_MOD_EXPORT`, in one translation unit, register what you
need through `host`, and end with `return jaxe::start_script(host, callbacks, ScriptMain);`
(or `start_tick`). Returning `false` refuses to start and discards what you staged. The entry
points take the tick callback; if you fill `callbacks->overlay` yourself, call
`jaxe::draw(surface)` in it to keep `jaxe::rect` and `jaxe::text`. Never let an
exception or a `longjmp` leave a callback.

## Build and check

`build` compiles with `-std=c++17 -O2 -fPIC -shared -fvisibility=hidden
-fvisibility-inlines-hidden`, `-fno-gnu-unique` with GCC, and `-Wl,-z,defs,-z,now,-z,relro`:
only the entry point is exported, no variable is shared with another mod, and a symbol left
unresolved (a Windows call, a missing source) fails the build instead of the title's start.
`--cxx clang++` picks the compiler; flags after `--` are added, as in
`jaxe-mod build MyMod -- -DMY_OPTION -lz`.

`jaxe-mod check MyMod.so` reads a library without loading it and tells which entry the host
would call: `jaxe_mod_entry`, or a legacy `jaxe_mod_v2` or `jaxe_mod_v1` it starts through
its compatibility shim.
It refuses a library that is not a Linux x86-64 shared object, exports no entry the host knows,
exports one that is not a function, exports only an entry the host no longer starts
(`jaxe_mod_load_v1`), or has GNU unique symbols. It cannot tell whether a
mod works with your build of the title: test it with a copy of your save, then read
`.jaxe/logs/MyMod.log` and the run log, which names a library the host could not load or that
refused to start.
