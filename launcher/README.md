# jaxe launcher (Tauri)

The next jaxe launcher: a Rust backend and a TypeScript window in Microsoft Edge WebView2. It grows beside the
PowerShell launcher, `release/jaxe.ps1`, until it can replace it. Until then `jaxe.ps1` stays the reference and the only
one that starts the game. Both work on the same `jaxe.ini`.

**Works now:** the window, every page in the sidebar, search, help, themes, languages, and all settings of **Graphics**
and **System**. The other pages show what is saved or what they will hold, and say that they are not ported yet.
[PORTING.md](PORTING.md) lists every part of the old launcher and its state.

It is not in the release zip.

## Run it

You need [Rust](https://rustup.rs), Node.js 24 or newer and pnpm. In this folder:

```sh
pnpm install
pnpm tauri dev                 # the app, reloading as you edit
pnpm tauri build --no-bundle   # src-tauri/target/release/jaxe-launcher
pnpm dev                       # the window alone, in a browser at http://127.0.0.1:1420
```

The app looks for an install (a folder with `jaxe.ps1`) in the folders above its own, and for `release/` in this
repository. Set `JAXE_LAUNCHER_ROOT` to use another one. It never creates `jaxe.ini`: the PowerShell launcher picks
settings for the PC at its first start, and only while that file does not exist.

**Preview.** In a browser, and on macOS, the window runs on sample data with no backend and is labelled *Preview*. On
macOS, setting `JAXE_LAUNCHER_ROOT` turns the backend on, so saving can be tried on a copy of an install. In a
browser's console, `jaxePreview` plays the other programs: `jaxePreview.outside({ VSync: "On" })`,
`jaxePreview.state("missing")`, `jaxePreview.failSaves("busy")`. `pnpm build && pnpm vite preview` serves the built page
under the content security policy it has in the app.

## Test it

```sh
pnpm build                            # type check and build
pnpm test                             # schema, search, texts, saving, permissions; compares with jaxe.ps1
cd src-tauri && cargo test            # jaxe.ini; compares with jaxe.ps1
```

Two of the tests read or run code of `release/jaxe.ps1` and need PowerShell: `pwsh` (7) or Windows PowerShell 5.1 on the
path, or `JAXE_PWSH` set to one.

- `tests/sync.test.mjs`: the generated files below are what the source gives now.
- `src-tauri/tests/parity.rs`: `Load-Settings` and `Save-Settings` themselves, run on old, odd and unknown content, read
  the same values and write the same bytes as this launcher. PowerShell 7 writes no byte-order mark and the system's
  line ends, so the test gives its files the form of 5.1; run it on Windows with 5.1 as well.

## After a change to `jaxe.ps1`

```sh
pnpm sync
```

This writes `schema/settings.json` (defaults, pages, rows, choices, themes, tools, fixes, key bindings, switches) and
`src/locales/*.json` from `release/jaxe.ps1` and `release/launcher/*.ps1`. Do not edit those files by hand. English is
the fallback for every text a language does not have. Texts only this launcher has are in `src/strings.ts`.

`schema/ported.json` names the pages whose settings can be changed here. The window and the backend both read it: a page
that is not in it gets no controls, and the backend refuses its keys.

## Where things are

| Folder | What |
|---|---|
| `schema/` | One description of all settings, read by the window, the search and the backend |
| `src/shell/` | Sidebar, title bar, help panel, launch dock, keyboard |
| `src/pages/` | Pages, setting rows, search results, the two guides |
| `src/controls/` | Toggle, segments, slider, drop-down, swatches, dialog, toast, tooltip |
| `src/state/` | Schema, values, saving, search, languages; no DOM, so Node tests them as they are |
| `src/theme/`, `src/styles/` | Themes, UI scale, styles. `small.css` has the small windows, `contrast.css` Windows contrast themes |
| `src/bridge/` | The way to the backend, and the preview's stand-in for it |
| `src-tauri/src/` | `ini` the file format, `settings` its rules, `store` the file on disk, `backend` the window's commands |
| `tools/` | Reading `jaxe.ps1`: from its syntax tree, without running the launcher |

## Rules

- Files, processes and the network belong to Rust. The window sends names from fixed lists (a setting and one of its
  choices, `community`, `bindings`), never a path, an address or a command line. The backend checks them again. The one
  free text is the setting *Advanced switches*: it is only saved, on one line and without scripted input.
- Private keys (`TesterKey` and others) never reach the window. `src-tauri/src/schema.rs` decides which do.
- A save changes only the lines of the settings that changed; when a value from an older version would hide the change,
  outdated values are brought up to date with it. Unknown keys, comments and the other launcher's newer changes stay.
  The file is replaced in one step, with the byte-order mark and line ends `Save-Settings` writes.
- Nothing pretends: a control that has no effect yet is absent or says so.

## Licence

GPL-3.0-or-later, like the rest of jaxe. The structure, the build setup, the save queue in `src/state/settings.ts` and
the text matching in `src/state/search.ts` come from the launcher of [vicity](https://github.com/saka-at/vicity)
(GPL-3.0-or-later). The icons are Microsoft's Fluent UI System Icons under the MIT licence, see
`src/icons/LICENSE.txt`. Segoe UI and Cascadia Mono come with Windows and are not shipped.
