# jaxe launcher (Tauri)

The next jaxe launcher: a Rust backend and a TypeScript window in Microsoft Edge WebView2. It is meant to replace the
PowerShell launcher, `release/jaxe.ps1`. Until then both can be used on the same install and the same `jaxe.ini`, and
`jaxe.ps1` stays the reference for what a setting does.

**State:** all pages, tools and command-line parameters of `jaxe.ps1` are here, tested on macOS and Windows 11, mostly by
running the functions of `jaxe.ps1` on the same input. Playing the game with it is hardly tested yet.
[PORTING.md](PORTING.md) says where each part is, what is different on purpose, and which
[checks on Windows](PORTING.md#checks-on-windows) are open. Until they are done, use it with a copy of an install. It is
not in the release zip.

## Run it

You need [Rust](https://rustup.rs), Node.js 24 or newer and pnpm. In this folder:

```sh
pnpm install
pnpm tauri dev                 # the app, reloading as you edit
pnpm tauri build --no-bundle   # src-tauri/target/release/jaxe-launcher
pnpm dev                       # the window alone, in a browser at http://127.0.0.1:1420
```

The app looks for an install (a folder with `jaxe.ps1`) in the folders above its own, and for `release/` in this
repository. Set `JAXE_LAUNCHER_ROOT` to use another one. Without a `jaxe.ini` there, the first start makes one with
settings picked for the PC.

It takes the parameters of `jaxe.ps1`, such as `-NoGui`, `-Tune 60` or `-NoGui -PreviewLaunch`. A program with a window
does not keep a command prompt waiting, so a script that needs its end or its exit code (0 done or cancelled, 1 failed)
starts it like this:

```bat
start "" /wait jaxe-launcher.exe -NoGui
echo %ERRORLEVEL%
```

```powershell
$p = Start-Process .\jaxe-launcher.exe -ArgumentList '-NoGui' -PassThru; $null = $p.Handle; $p.WaitForExit(); $p.ExitCode
```

`Start-Process -Wait` would also wait for the game that `-NoGui` starts. What it prints goes into a file with
`start "" /b /wait jaxe-launcher.exe -NoGui -PreviewLaunch > plan.txt` in a command prompt, and with
`.\jaxe-launcher.exe -NoGui -PreviewLaunch | Set-Content plan.txt` in PowerShell, where `>` writes nothing.

**Coding assistants.** With `-Mcp Read`, `Settings` or `Play` the program is an MCP server on standard input and output, for
Claude Code, Codex and others. Players add it on the System page. [MCP.md](MCP.md) says what an assistant can do and see.

**Preview.** In a browser, and on macOS, the window runs on sample data with no backend and is labelled *Preview*. On
macOS, setting `JAXE_LAUNCHER_ROOT` turns the backend on, to work on a copy of an install. In a browser's console,
`jaxePreview` plays the other programs: `jaxePreview.outside({ VSync: "On" })`, `jaxePreview.state("missing")`,
`jaxePreview.failSaves("busy")`, or `failSaves("refused", "Extra")` for saves of one setting only.
`pnpm build && pnpm vite preview` serves the built page under the content security policy it has in the app.

## Test it

```sh
pnpm build                                  # type check and build
pnpm test                                   # the window: schema, search, texts, rows, saving
cd src-tauri && cargo test                  # the backend
cargo clippy --all-targets -- -D warnings   # also with --target x86_64-pc-windows-msvc
```

Many tests compare with `release/jaxe.ps1` and need PowerShell: `pwsh` (7) or Windows PowerShell 5.1 on the path, or
`JAXE_PWSH` set to one. They take the functions out of the script by its syntax tree (`tools/source.ps1`), give them and
this launcher the same made-up installs, PCs and answers, and compare files, messages and results. They never run the
script as a whole, and no test uses the network. PowerShell 7 writes files a little differently from 5.1 (no byte-order
mark, the system's line ends), which the tests even out; run them on Windows with 5.1 as well.

## After a change to `jaxe.ps1`

```sh
pnpm sync
```

This writes `schema/settings.json` (defaults, pages, rows, choices, themes, tools, fixes, key bindings, switches),
`schema/addons.json` (versions, addresses and hashes of the add-ons) and `src/locales/*.json` from `release/jaxe.ps1` and
`release/launcher/*.ps1`. `schema/controls.json` (the game's actions, their standard keys and the controller's buttons)
comes from the engine's `gameinput/mnk.rs` and `padcfg.rs`, so run it after a change to those too. Do not edit those files by hand. English is the fallback for every text a language does not
have. Texts only this launcher has are in `src/strings/`, one file for each area.

`src/translations/de.json` is written by hand: German for those texts and for what `lang-de.ps1` lacks. A new text needs
its German there, and one that `lang-de.ps1` got meanwhile has to go; `pnpm test` names both.

New defaults, rows, choices and texts come along by themselves. A change to what a function does has to be made here too;
the tests above fail until it is.

## After a change to the look

Colours, sizes, distances and times are variables in `src/styles/theme.css`, so that a theme reaches all of them. What a
theme can set is in `schema/theme.json`, by hand, with its texts in `src/strings/themes.json`. After a change to either,
`node tools/themes.mjs` writes `schema/theme.schema.json` and the tables of [THEMES.md](THEMES.md).

The built-in themes have two looks. The styles and `theme.css` are Legacy, which is the PowerShell launcher's. Redline, the
default, sets the values of `schema/looks.json` over them, and `src/styles/redline.css` has the rest. Which one is picked
is in `%LOCALAPPDATA%\jaxe\themes\.look`: `jaxe.ps1` drops keys it does not know when it saves `jaxe.ini`.

## Where things are

| Folder | What |
|---|---|
| `schema/` | One description of all settings, read by the window, the search and the backend; the add-ons; `controls.json`, the game's keys and buttons; `theme.json`, everything a theme can set; `looks.json`, what Redline sets |
| `src/areas/`, `src-tauri/src/<area>/` | What the launcher does, by area: `hardware`, `launch`, `start`, `play`, `fixes`, `addons`, `neural`, `saves`, `shaders`, `transfer`, `controls`, `tune`, `updates`, `reports`, `themes`, `mcp`. The same name on both sides |
| `src/shell/` | Sidebar, title bar, help panel, launch dock, questions, keyboard |
| `src/pages/`, `src/controls/` | Pages and setting rows, and what they are made of |
| `src/state/` | Schema, values, rules of the rows, saving, search, languages; no DOM, so Node tests them as they are |
| `src/strings/`, `src/locales/`, `src/translations/` | Texts: this launcher's own, the generated ones, and German for what those lack |
| `src/theme/`, `src/styles/` | Themes, UI scale, styles. `theme.css` has every value a theme can change, `layout.css` its layouts, `background.css` its picture, `redline.css` the look Redline, `small.css` the small windows, `contrast.css` Windows contrast themes |
| `themes/` | Example themes. [THEMES.md](THEMES.md) says how to make one |
| `src/bridge/` | The way to the backend, and the preview's stand-in for it |
| `src-tauri/src/` | `ini` the file format, `settings` its rules, `store` the file on disk, `backend` and `actions` what the window can ask for, `job` and `ui` long work and its questions, `files`, `net`, `process` the outside world |
| `tools/` | PowerShell for `pnpm sync` and the comparing tests; `themes.mjs` |

How the two sides talk:

- **Facts** go to the window: what the backend found out (the PC, the game, the add-ons), by name. Each area's
  `refresh` works them out again after a change of settings and after each job.
- **Actions** go to the backend: `app.run("<area>.<name>", input)`. Quick ones answer at once.
- **Jobs** are for long work and for everything that asks the player. One runs at a time. A job reports steps, asks
  questions and can be cancelled; the dock and the dialogs show it. Without a window (`-NoGui`) the same code asks in
  message boxes or takes the careful answer.

## Rules

- Files, processes and the network belong to Rust. The window sends names from fixed lists, choices, numbers and typed
  text, never a path, an address or a command line, and the backend checks them again. Lists of files to choose from stay
  in Rust; the window gets labels and an id. Advanced switches that name files are the one exception, and Rust asks
  about them in a dialog of Windows before it saves them.
- Private keys (`TesterKey` and others) never reach the window, a log or an error text. `src-tauri/src/schema.rs` decides
  which settings do, `reports/private.rs` what a report may hold.
- A save changes only the lines of the settings that changed; when a value from an older version would hide the change,
  outdated values are brought up to date with it. Unknown keys, comments and the other launcher's newer changes stay.
  The file is replaced in one step, with the byte-order mark and line ends `Save-Settings` writes.
- What is downloaded is checked against a pinned SHA-256 or the release's own list before it is used.
- Files of the player are replaced as a whole or not at all, and a link is never followed when something is deleted.
- Nothing pretends: a control that has no effect is absent or says so.
- Read [Decisions to keep](PORTING.md#decisions-to-keep) before changing how something behaves.

## Licence

GPL-3.0-or-later, like the rest of jaxe. The structure, the build setup, the save queue in `src/state/settings.ts` and
the text matching and the way of ranking in `src/state/search.ts` come from the launcher of
[vicity](https://github.com/saka-at/vicity) (GPL-3.0-or-later). Backend files that take parts from there name them at
their top. The icons are Microsoft's Fluent UI
System Icons under the MIT licence, see `src/icons/LICENSE.txt`. Fluxer's logo is by Fluxer Platform AB under CC BY-SA
4.0, see `src/icons/FLUXER.txt`. Segoe UI and Cascadia Mono come with Windows and are not shipped.
