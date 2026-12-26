# Porting the PowerShell launcher

What `release/jaxe.ps1` does, where it does it, and where the new launcher does it. Line numbers are those of `jaxe.ps1`
at `af5bd66` unless another file is named; the function names outlive them. The **Here** column names the folder under
`src-tauri/src` (and mostly also `src/areas`) that has it. The **vicity** column names the module of
[vicity's launcher](https://github.com/saka-at/vicity) (`launcher/src-tauri/src`, or `launcher/src` for `.ts`) that
ported the same thing. The projects have diverged: settings, launch and game code here come from `jaxe.ps1` itself.

**Done** means: ported and tested, mostly by running the functions of `jaxe.ps1` on the same input and comparing, on
macOS and on Windows 11. What still needs the real game, a mouse or another PC is in
[Checks on Windows](#checks-on-windows). **Open**: not started.

## Pages

| Page | In `jaxe.ps1` | Here | vicity | Status |
|---|---|---|---|---|
| Play | 10011–10818: folder `Update-Folder`, hardware card, profiles `Update-ProfCardTexts`, quick setup `New-ActionCard`, saved setups `Get-ProfileSlots`, last session `Get-LastSession` | `play`, `hardware`, `tune` | `game`, `hardware`, `tools` (slots), `start` | **Done** |
| Graphics | 10819 | `src/pages` | – | **Done**, 25 settings |
| Detail | 10850 | `src/pages` | `detail.ts`, `depth.ts` | **Done**, 36 settings |
| Frame generation | 10898 | `src/pages`, `Get-LinkedFrameGen` 885 in `src/state/values.ts` | `launch` | **Done**, 7 settings |
| Neural | 10909–11220, visibility `Test-NeuralRow` 12395, `Update-NeuralView` 12404, `Show-AmdNrSetup` 11017 | `neural` | – | **Done**, 26 settings |
| Frame warp | 11222 | `src/pages` | – | **Done**, 9 settings |
| Controls | 11235 | `src/pages`; the keys in `controls` | `inputs.ts` | **Done**, 3 settings. New: [the keys and the controller](#different-on-purpose), changed on the page |
| Mods | 11255, `Get-Vise` 2750, `Get-Sixm` 3031 and `launcher/mod-catalog.ps1` with `Remove-Addon` 246 | `addons` | `addons`, `mods`, `modstatus.ts` | **Done**, 17 settings |
| System | 11277, `Reset-Tab` 11314 | `src/pages` | – | **Done**, 17 settings |
| Tools | 11347–12033 | see below | see below | **Done** |
| Changelog | 12035, `Get-ReleaseNotes` 7917 | `updates` | `update` | **Done** |
| Fixes | 12103–12373: `Test-Fix` 12256, `Set-FixSetting` 12236, `Update-FlickerCard` 12124 | `fixes` | – | **Done**, 16 fixes and the flicker test |

## The window

| Part | In `jaxe.ps1` | Here | vicity | Status |
|---|---|---|---|---|
| Window, title bar, sidebar | 9506–9670, `launcher/styles.ps1`, `launcher/navigation.ps1`; `winpos.json`, 13542–13599 | `window.rs`, `src/shell` | `winfit` | **Done** |
| Themes, UI scale | `Set-UiTheme` 8705, `Get-UiScaleWanted` 12743 | `src/theme` | – | **Done**, all seven. New: a second look, Redline, which is the default, and [themes of your own](THEMES.md) in `themes` |
| Languages | 7515–7692, `launcher/lang-*.ps1` | `src/locales`, `src/strings`, `src/translations` | `i18n`, `i18n.ts` | **Done**, all eleven, generated. German is complete, with a file of its own for new texts and for what `lang-de.ps1` lacks. The others show those in English |
| Rows, help hints | 9792–10017, `launcher/settings-rows.ps1` | `src/pages`, `src/controls` | – | **Done** |
| Search | 12375–12618 | `src/state/search.ts` | `search.ts` | **Done** |
| Help panel | 12620–12739 | `src/shell/inspector.ts` | – | **Done** |
| Launch dock | 12759–13034: `Update-PlayState`, `Set-DockSummary`, `Show-Tier` | `src/shell/dock.ts`, `launch` | `launch` | **Done** |
| While the game runs | `Set-GameRunningLook` 12789, `Update-GameRunning` 12837 | `start/follow.rs` | `game` | **Done** |
| Version and update buttons | `Show-ReleaseSelector` 5903, `Check-Update` 6206 | `updates` | `update` | **Done** |
| Keyboard | 13109 | `src/shell/keyboard.ts` | – | **Done**: F5, Ctrl+F, Ctrl+K (new), Ctrl+Tab, 1–8, Esc |
| Gamepad | 13151–13205 | `src/areas/play/gamepad.ts` | – | **Done** |
| Dialogs, toast | 8844–8952, 9767 | `src/controls`, `src/shell/jobs.ts` | – | **Done** |
| Key bindings guide | `Show-ControlsGuide` 9156 | `src/pages/guides.ts` | – | **Done**. It lists the standard keys and says so when the player has others |
| Switches guide | `Show-SwitchesGuide` 9236 | `src/pages/guides.ts`, `launch/facts.rs` | – | **Done** |
| ReBAR details | 8969–9155, `Get-RebarDetails` 1097 | `hardware/rebar.rs` | `pcsetup` | **Done** |
| Discord presence | `Initialize-DiscordPresence` 13207, `launcher/discord.ps1` | `play/discord.rs`, `play/presence.rs` | – | **Done** |
| Crash questions after a run | 13279–13544 | `reports/crash.rs` | `reports` | **Done** |

## Behind the window

| Part | In `jaxe.ps1` | Here | vicity | Status |
|---|---|---|---|---|
| `jaxe.ini` | `$Defaults` 434, `Get-UserSwitches` 509, `Load-Settings` 514, `Save-Settings` 559 | `ini`, `settings`, `store` | `settings`, `persistence.ts` | **Done** |
| First start | 7510–7522 | `hardware/auto.rs` | `hardware` | **Done** |
| Hardware | `Get-Hardware` 384, `Get-GpuGeneration` 347, `Get-CpuLayout` 277 | `hardware` | `hardware` | **Done** |
| Automatic settings, profiles | `Reset-AutoSettings` 662, `Get-Profile` 809 | `hardware/auto.rs`, `launch/profile.rs` | `hardware`, `launch` | **Done** |
| Switches for the engine | `Get-Launch` 1506–2215 and the `Set-*Policy` functions before it | `launch` | `launch`, `arguments.ts`; `tools/parity.ps1` | **Done**, compared over 19,000 combinations of settings and PCs |
| Settings changed in the game | `Sync-FromGame` 2239, `Set-GameSettings` 2347 | `start/sync.rs`, `start/game_settings.rs` | `game`, `launch` | **Done** |
| Start | `Start-Game` 4987–5312, `Use-Engine` 58, `Select-PlayEngine` 81 | `start` | `start`, `addons`, `fetch`, `verify` | **Done** |
| After a failed start | `Get-PlayRecovery` 4720, `Get-LaunchDiagnosis` 7121 | `start/recovery.rs`, `reports/diagnosis.rs` | `start`, `reports` | **Done** |
| VISE, FasterMP, Kerosene, Agility SDK, radio, mods | 2495–3308, 4480–4530 | `addons` | `addons`, `remove_addon`, `transaction` | **Done** |
| OptiScaler, XeSS, AMD-NR, ANR | 3309–4479, `Update-PlayPackages` 4037 | `neural` | `addons` | **Done** |
| Saves | 5358–5853 | `saves` | `saves`, `savesafe`, `safefs`, `savecat` | **Done** |
| Updates | 5854–6256 | `updates` | `update`, `update/readiness` | **Done** for an install. What a release contains is packaging, see below |
| Reports | 6319–7120 | `reports` | `reports` | **Done** |
| Coding assistants | – | `mcp`, see [MCP.md](MCP.md) | – | New |
| Tester login | not in `jaxe.ps1` | `reports/login.rs` | – | **Done**, needs the relay of #659, see below |

## Tools

In the order of the page. All of them run.

| Group | Tool | In `jaxe.ps1` | Here | vicity |
|---|---|---|---|---|
| Saves | Save Profiles | `Show-IdentityPicker` 11360, 5412–5502 | `saves` | – |
| Saves | Import Saves from Other Launchers | `Show-SavePicker` 5805 | `saves` | `savesafe` |
| Saves | Restore Save Backup | `Show-SavePicker -Restore` 5805 | `saves` | `saves`, `savesafe` |
| Saves | Import Save Folder | in its `Add-Tool` call, `Import-SaveFrom` 5723 | `saves` | `savesafe` |
| Saves | Import Save | `Import-Save` 5376 | `saves` | `savesafe` |
| Saves | Load Save Preset | `Load-SavePreset` 5367 | `saves` | `savecat` |
| Saves | Reset Game Settings | `Reset-GameSettings` 6280 | `saves` | `tools` |
| Settings | Preview Launch | `Start-ReviewedPlay` 11407, `Get-LaunchPreview` 4923 | `start` | – |
| Settings | Resume Previous Launch | `Start-ReviewedPlay -Replay`, `Restore-PlayRecipe` 4897 | `start` | – |
| Settings | Export Bindings | `Invoke-BindingTransfer` 11420 | `transfer` | – |
| Settings | Import Bindings | `Invoke-BindingTransfer -Import` | `transfer` | – |
| Settings | Portable Profile | `Invoke-PortableTransfer` 11662 | `transfer` | – |
| Settings | Export Settings | `Write-LauncherSettings` 6288 | `transfer` | `tools` |
| Settings | Import Settings | `Import-LauncherSettings` 6295 | `transfer` | `tools` |
| Settings | Reset All Settings | in its `Add-Tool` call | `transfer` | `tools` |
| Settings | Start Benchmark Preset | `Start-Benchmark` 4591 | `tune` | `bench` |
| Settings | Create Desktop Shortcut | `New-DesktopShortcut` 6257 | `transfer` | – |
| Settings | Copy Launch Info | in its `Add-Tool` call | `launch` | `tools` |
| Shaders | Compile Shaders | `Start-Compile` 7223 | `shaders` | `shaders` |
| Shaders | Shader Archive | `Invoke-PortableTransfer -Shaders`, `Initialize-ShaderTransfer` 11459 | `shaders/archive.rs` | – |
| Shaders | Update Shaders | `Invoke-ShaderUpdate` 6067 | `shaders` | – |
| Shaders | Install Local Shaders | `Invoke-ShaderUpdate -Folder` | `shaders` | – |
| Shaders | Roll Back Shaders | `Invoke-ShaderUpdate -Rollback` | `shaders` | – |
| Shaders | Cache Storage | `Show-CacheInventory` 11759 | `shaders` | – |
| Shaders | Repair Pipelines | `Repair-Pipelines` 5313 | `shaders` | `shaders` |
| Shaders | Fix Shaders | `Reset-Shaders` 5347 | `shaders` | `shaders` |
| Shaders | Shader Cache Folder | in its `Add-Tool` call, `Merge-Tree` 466 | `shaders` | `tools` |
| Mods and add-ons | Delete Mod | `Show-DeleteMod` 11806 | `addons` | – |
| Mods and add-ons | Mod Order | `Show-ModOrder` 11838, `Get-ModRules` 11785 | `addons` | `mods` |
| Mods and add-ons | Open Mods Folder | in its `Add-Tool` call | `addons` | `mods` |
| Mods and add-ons | Open VISE Scripts Folder | in its `Add-Tool` call | `addons` | `mods` |
| Mods and add-ons | Get XeSS | `Get-Xess` 4461 | `neural` | `addons` |
| Mods and add-ons | Get AMD-NR Suite | `Invoke-AmdNrPackageDownload` 10969, `Get-AmdNr` 4052 | `neural` | – |
| Mods and add-ons | Get AMD-NR Mochi | the same, `Get-AmdNrMochi` 4056 | `neural` | – |
| Mods and add-ons | Get AMD-NR Launcher | the same, `Get-AmdNrLauncher` 4060 | `neural` | – |
| Mods and add-ons | Open AMD-NR Folder | in its `Add-Tool` call | `neural` | – |
| Mods and add-ons | Get ANR FG | `Get-Anr` 4471 | `neural` | `addons` |
| Mods and add-ons | Get Custom Radio | `Get-Radio` 4480, `Install-Radio` 4486 | `addons` | – |
| Mods and add-ons | Update Multiplayer | `Update-Sixm` 3119 | `addons` | `addons` |
| Mods and add-ons | Update VISE | `Update-ViseNow` 2766 | `addons` | `addons` |
| Mods and add-ons | Update Kerosene | `Update-Kerosene` 3247 | `addons` | – |
| Mods and add-ons | Update DirectX | `Update-Agility` 3297 | `addons` | – |
| Mods and add-ons | AMD Fluid Motion Frames | in its `Add-Tool` call | `addons` | – |
| Diagnostics and support | Save Logs | `Save-Logs` 6821 | `reports` | `reports` |
| Diagnostics and support | Open Logs | in its `Add-Tool` call | `reports` | `reports` |
| Diagnostics and support | Send Feedback | `Show-FeedbackDialog` 9451 | `reports` | `reports` |
| Diagnostics and support | Tester Key | `Show-TesterKeyDialog` 9478; here *Tester Login*, see below | `reports` | – |
| Diagnostics and support | Switch Version | `Show-ReleaseSelector` 5903 | `updates` | `update` |
| Diagnostics and support | Check Updates | `Check-Update` 6206 | `updates` | `update` |

*Tune* and *Detect best settings* are on Play: `Invoke-Tune` 712 (`tune`) and `Reset-AutoSettings` 662
(`hardware/auto.rs`). So is the page file, `Set-Pagefile32` 10465 (`hardware/pagefile.rs`).

## Command line and environment

`src-tauri/src/cli.rs` reads the parameters the way PowerShell does: any case, `-Name:value`, unique beginnings. One it
does not know is an error.

| Parameter | What it does | In `jaxe.ps1` | vicity | Status |
|---|---|---|---|---|
| `-NoGui` | Starts the game with the saved settings, without a window | 7531 | `start` | **Done** |
| `-Tune <fps>` | Runs Tune for that frame rate | 7525 | `tune` | **Done**, always without a window |
| `-Benchmark` | With `-NoGui`: runs the benchmark preset | 7537 | `bench` | **Done** |
| `-PreviewLaunch` | With `-NoGui`: prints what Play would start | 7532 | – | **Done** |
| `-SaveIdentity <name>` | Picks a save profile, and keeps it | 7511 | – | **Done** |
| `-PortableSave Export\|Restore` | With `-NoGui`: moves a save out or in | 7533 | – | **Done** |
| `-IrradianceLimit` | Lighting experiment of `Jaxe-Irradiance-Limit.cmd`, needs `-NoGui` | 23, 7530 | – | **Done**, except for the separate archive with an engine of its own |
| `-Rx6700Test`, `-MeshGuardTest`, `-MeshLaneTest` | Engine tests on AMD cards | 7505, 1942, 5001 | – | **Done** |
| `-Classic` | Comes with the switch: opens the PowerShell window although this launcher is there, see [Moving over](#moving-over) | – | – | Stays with the script |
| `JAXE_LAUNCHER_READY` | Event set for the updater once the window is up | 19 | – | **Done** in `updates/ready.rs` |
| `JAXE_REPORT_URL` | Another address for reports | 270 | – | **Done** |
| `-DefaultTheme` | Turns off the theme of your own that is on, and keeps its file. For a theme that hides the window | – | – | New, in `themes/` |
| `-Mcp Read\|Settings\|Play` | Serves coding assistants over standard input and output, see [MCP.md](MCP.md) | – | – | New, in `mcp/` |

This launcher is a program with a window, so a command prompt does not wait for it. A script that needs the end or the
exit code starts it with `start /wait` or `Start-Process -Wait -PassThru`.

## Open pull requests to pick up

Of the pull requests listed on 24 December, #628 and #659 remain to pick up here. After merging a catalogue, settings
or language change run `pnpm sync`. The tests check the generated files.

| PR | Changes | What the port needs |
|---|---|---|
| [#628](https://github.com/JaxeMaster/Jaxe/pull/628) | Two causes in `Get-LaunchDiagnosis`: a file that is not 64-bit, a full drive (`msg.notPe64`, `msg.diskFull`) | Both cases in `reports/diagnosis.rs`. The texts come with `pnpm sync` |
| [#659](https://github.com/JaxeMaster/Jaxe/pull/659) | The relay's side of the tester login. `jaxe.ps1` is not changed | Nothing: the launcher's side is in `reports/login.rs`, see below |

Merged since `ea616ed`, and where each is here:

| PR | Changes | Here |
|---|---|---|
| [#591](https://github.com/JaxeMaster/Jaxe/pull/591) | The engine holds the car rev throttle; *Keybinds* button on Controls | `src/pages` |
| [#623](https://github.com/JaxeMaster/Jaxe/pull/623) | The picked sidebar entry's text runs from the accent gradient to the text colour | `src/shell/sidebar.ts` |
| [#629](https://github.com/JaxeMaster/Jaxe/pull/629) | A crash report that cannot be printed no longer ends the process | Nothing to port: the engine only, its log lines read the same |
| [#664](https://github.com/JaxeMaster/Jaxe/pull/664) | Deletes community mods and single mod files | `addons` |
| [#672](https://github.com/JaxeMaster/Jaxe/pull/672) | Automatic profile and `JAXE_POLARIS_AUTO` for RX 400 and 500 | `hardware/detect.rs`, `launch`, `play/profiles.rs`; the guide's row in `schema/settings.json` |
| [#673](https://github.com/JaxeMaster/Jaxe/pull/673) | A processor sample that is missing no longer counts as 0 in the benchmark | `tune/score.rs` |
| [#676](https://github.com/JaxeMaster/Jaxe/pull/676) | `JAXE_GPU_PROFILE_SHOWN` for the F1 panel | `launch/plan.rs` |

From `484367d` through `e4e5b0d` on main, checked on Windows with temporary installs and made-up zips.

| On main | Changes | Here |
|---|---|---|
| #707 | Retire Spotify Radio | Play and benchmarks remove only the five known programs that still match cached copies by SHA-256. A failure warns and cancels launch. The cache, backups, settings and manual replacements stay. Updates skip retired radio files from older packages. Only Prone Firing has a bundled zip pin. |
| `e1d7705` | PandaMart v8 and Vice Hustling | `addons/catalog.rs` checks the package before replacement and the layout again after an update. The phone plugin, ini and catalogue go in `bin/plugins` with Mod menu and VISE 0.9.8 or newer. Older packages use `mods`. Vice Hustling needs 0.5.0 and Luau. `addons/vise_files.rs` reads the bundle deployed this start. Quicksave follows the actual menu |
| #712 | Keep Windows download markers | Both startup paths leave existing streams alone. Add-on and AMD-NR installs keep them. Update rollback and local mod imports preserve them even on byte copies. Marked archives pass their marker to extracted files. Staging stops if the marker exceeds 64 KiB. |
| #712 | Shader compiler cancellation | Windows cancellation at process creation shows an informational message and ends the job without a retry. Other start errors still report the failure. |
| #695 (`20d2019`) | Windows blocked a download | `addons/catalog.rs` pauses automatic downloads for that mod across starts. A successful manual replacement clears the mark |
| `1b004e5` | Multiplayer and logs | `addons` checks the patch against the bundle and stops multiplayer on a locked loader. `start/notes.rs` logs numeric versions of PandaMart and Vice Hustling only after deployment |
| `325e8ba` | Manual upscaler, TAA and F10 | `src/state/values.ts`, `start/sync.rs` and `start/game_settings.rs` keep the latest choice. The AMD-NR help follows the script |
| `c815e98` | CMD starter | `updates` requires the CMD and skips the retired EXE. `transfer/shortcut.rs` repairs only the stock shortcut of this install |
| `478570c`, `cac9c8a` | WPF dispatcher and window test | Tune runs on a worker via `job.rs`. In `tune/game.rs` a wait now ends when the step's game exits. The WPF window test belongs to the script |
| #684 (`aec77d1`, `170a076`) | Drone controls and logging | The engine switches layouts at run time. The lists read for `schema/controls.json` are unchanged |
| `fa445cc`, #698 (`282a1c0`, `14b055a`) | Polaris and RDNA3 LOD guards | The engine handles these. No launcher setting or default changed |
| `65b7304` | Scan reports in patch notes | Release tooling only |

### Tester login

Testers log in with Fluxer; a key is never typed or shown. The launcher's side is here already. It needs the **relay's**
side, `tools/report-relay` in #659, merged and deployed, with these set in Cloudflare: the Fluxer application and its
secret, the server and the roles that count as testers. Until then the relay answers `login_off` or not at all, and the
launcher says that logging in is not switched on. A key saved earlier keeps working for reports.

From "The login's calls, for a launcher" in `tools/report-relay/README.md` on the branch of #659:

- The launcher never shows the key and never asks for one. Rust holds it; the window gets the name and whether someone
  is logged in.
- Every call to the relay comes from Rust, with the User-Agent `jaxe-launcher/<version>` and no `Origin` header.
- The redirect goes to `http://127.0.0.1:<port>/callback` on the first free port of 28461, 38461 and 47861. These are
  registered with Fluxer: keep them.

1. `GET /v1/login` gives `authorize` and `client_id`, or `login_off`.
2. Listen on 127.0.0.1 and open `authorize` in the browser with `response_type=code`, `scope=identify`, the redirect, a
   random `state` and a PKCE `S256` challenge. Ignore requests without that `state`. Give up after five minutes.
3. `POST /v1/login` with `code`, `verifier` and `redirect_uri` gives `key` and `name`, or `not_tester`, `bad_login`,
   `too_many_logins`, `fluxer_failed`, `login_off`. Allow it 40 seconds.
4. Save `TesterKey` and `TesterName` to `jaxe.ini`, which both launchers read. Send the key as `X-Jaxe-Tester` with
   reports. `bad_tester_key` means that the login has ended: a login (`jxt_fx_...`) is then removed, a key typed into
   `jaxe.ps1` stays. Logging out also calls `POST /v1/logout`.

`jaxe.ps1` keeps its *Tester Key* dialog and does not know `TesterName`: the dialog shows a login's key in its field, and
the name is gone once `jaxe.ps1` saves. The login then still works, and the window shows it without a name.

## What is left

1. The open [checks on Windows](#checks-on-windows).
2. **Packaging**: build the launcher in the release workflow, put `jaxe-launcher.exe` into the release zip beside
   `jaxe.ps1` and `jaxe Launcher.cmd`, sign or list its hash like the other programs.
3. **The switch**: `jaxe.ps1` should open `jaxe-launcher.exe` when it is there, see [Moving over](#moving-over). That is
   a change to `jaxe.ps1` with a pull request of its own, not part of this folder. Until it is merged and a release has
   the program beside `jaxe.ps1`, everybody gets the PowerShell window as before.
4. The PowerShell window goes once testers have used this one for a while.

## Moving over

A player should not have to do anything: *Update* in the launcher they have, and the next window is this one. The first
point is in place. The others describe the switch, which is not part of this folder.

- **Nothing is converted.** Settings, saved setups, keys, controller, saves, mods, add-ons, caches and the window's place
  stay in the files `jaxe.ps1` uses, and both launchers read them alike. For `jaxe.ini` this was compared with files made
  from the defaults and choices of the 200 versions of `jaxe.ps1` up to 25 December 2026, those that are gone included;
  `tests/parity.rs` keeps the ones that are gone.
- **The packaged starter is `jaxe Launcher.cmd`.** It opens `jaxe.ps1`. The desktop shortcut targets the CMD, or
  PowerShell with the script in a source checkout. Both launchers can repair their own old EXE shortcut. Only
  *Create Desktop Shortcut* replaces a customized one. PowerShell restarts through the CMD after an update. This
  launcher restarts itself and waits for the new window. Starts with parameters such as `-NoGui` still work in the script.
- **Without WebView2**, or when the program is blocked, damaged, hangs or never shows its page, the script ends it and
  opens its own window as before.
- **Back**: `Jaxe-Classic-Launcher.cmd` or `jaxe.ps1 -Classic` opens the PowerShell window, and *Switch Version* goes to
  a release before the switch.

## Checks on Windows

Ticked: done on 25 December 2026 on one Windows 11 PC with one screen at 100 %, with made-up installs and small programs
in place of the engine. The rest needs the real game, a mouse, or another PC. Use a **copy** of an install and of
`%LOCALAPPDATA%\jaxe`. Tick what works, and note what does not in an issue.

**First of all**

- [x] `pnpm test` and `cargo test` in `src-tauri`, once with Windows PowerShell 5.1 and once with PowerShell 7. This
      also runs the tests only Windows has: junctions, files held open, replacing a running program.
- [x] `pnpm tauri build --no-bundle`, then start the program in the copy of the install. Close, minimise, maximise and
      restore the window. All pages in English and German, down to 680x440 and with *UI scale* at 150 %.
- [ ] Move, snap and resize the window with the mouse, also at 150 % and 200 % scaling and with a Windows contrast theme.
- [x] Close and reopen: same place and size, also after closing it maximised. A place outside the screen is corrected.
- [ ] The same on a second screen with another scaling, and after that screen is gone. Then open the same install in
      `jaxe.ps1`.

**This PC**

- [x] Compare graphics card, VRAM, RAM, threads, processor and every line of ReBAR *Details* with `jaxe.ps1`, with
      Automatic profiles on Classic and on Updated. `cargo test --test this_pc` does it for the PC it runs on; set
      `JAXE_TEST_ENGINE` to a `jaxe.exe` for the *Details*.
- [ ] The same on other PCs: NVIDIA, Intel, two graphics cards.
- [x] Without `jaxe.ini`: the first start makes the file `jaxe.ps1` would make, byte for byte.
- [ ] Resolution on Monitor on a scaled screen, and HDR on Auto with Windows HDR on and off: same summary, same
      `JAXE_HDR` in *Copy Launch Info* of both launchers. Paste that text into an editor.
- [ ] On a Radeon RX 400 or 500: Play shows its own profile with a badge; picking *RX 6000* and then it again gives
      `Profile=Auto`. With `JAXE_POLARIS_AUTO=0` it is Series X. F1 shows *Legacy*.
- [ ] Set the page file: refuse the administrator prompt once, accept it once, compare with Windows' own dialog.
- [ ] Close the launcher during "Checking...": no `jaxe.exe` stays.
- [ ] On an NVIDIA card: *Fixes* shows *NVIDIA shader heap* with the state `jaxe.exe nv-profile` prints in `bin`, and
      the hardware card has its chip, except for *Unknown*. *Set to 2048 MiB*: say No to the launcher once, No to
      Windows once, then Yes to both: `nv-profile` prints 2048 MiB, NVIDIA Profile Inspector shows the profile "Jaxe
      (shader heap)", and the launcher never showed the game as running. *Remove* brings "in no profile" back. With
      `jaxe.exe` added to a profile of your own in the NVIDIA app, the card offers nothing. After a "device removed"
      crash the same question comes once for that crash, and not when the heap is 1024 MiB or more. On a PC with a
      Radeon or Intel card none of it shows.
- [ ] Discord: "In the launcher", then the game, then "Crashed" after a crash. Close and reopen Discord.
- [ ] A gamepad moves through the pages while the window is in front, and does nothing beside a game.

**Starting the game**

- [x] With a program in place of the engine: its switches, arguments and folder, the exit code in
      `logs\launcher\play-history.csv`, F10 changes taken over, a restart from F10, and a launcher closed and opened
      during the game. For 39 settings files `-PreviewLaunch` prints what `jaxe.ps1` prints.
- [ ] Play: the window hides and comes back at the end; `logs\launcher\play-history.csv` has the exit code. Compare
      `logs\settings-*.txt` with one of `jaxe.ps1` for the same settings.
- [ ] Type `JAXE_LOG=C:\x` into Advanced switches: one question from Windows at Enter, none while typing. *Cancel* takes
      it back.
- [ ] Pick FSR or XeSS after native TAA, then change TAA in F10. Check the next start and reverse the order of edits.
- [ ] Change settings in F10 and end the game: the launcher takes them over. Restart from F10: the window follows the new
      game, without a crash question.
- [ ] Set the engine to *RX 6000 build* and play. A DualSense: the notes list `JAXE_SDL_PATH`.
- [x] `-NoGui -PreviewLaunch` in a command prompt, Windows PowerShell and PowerShell 7: output, waiting and exit codes.
      `-NoGui -Benchmark` and `-NoGui -PortableSave Export` once each.
- [ ] `start "" /wait jaxe-launcher.exe -NoGui` with the game, `-Tune 60`, and a start from a shortcut.
- [ ] During Auto Tune, bring the window forward and cancel a step. Check that the job stops.
- [ ] Tune at 60 fps from Play: the game closes after each step; check the report, the saved settings and *Undo*. Close
      the launcher during a step. Run the benchmark, and cancel one.
- [ ] During a step of Tune and during the benchmark the launcher is in the task bar and the game keeps the focus.
      Bring the launcher to the front and press *Cancel*: the game ends. End the launcher in the Task Manager during
      a step: the game ends too. End the game in the Task Manager during a step: Tune stops, says so and saves nothing.
      After a Tune, *Restore Save Backup* still lists two backups from before it.
- [ ] Fixes, on a Radeon card: *Try next game*, play, keep it, play, undo it. `jaxe.ps1` shows the same states.

**Files**

- [ ] Saves: import a folder, a zip and another install; restore a backup; make a save profile in one launcher and use it
      in the other. A junction inside an imported folder is refused.
- [ ] Saves: after playing, *Restore Save Backup* shows for each story slot what the game's load menu shows: title,
      completion, time (in local time) and which one is the autosave. Add an empty folder `SARC0009~x` to the account's
      folder: Play still makes a backup, which is listed, and the game starts.
- [ ] In Mods, try PandaMart with a mods-only release and VISE 0.9.7, then v8 with 0.9.8. Check the phone shop,
      saved settings and the warning for an old phone DLL. Try Vice Hustling with and without Luau. Compare the deployed
      versions in Save Logs. Lock a VISE loader and check multiplayer stops, then release it and retry.
- [ ] After a Windows download block, restart and check there is no automatic retry until a manual replacement succeeds.
- [ ] Mods: update each add-on; the game must be closed for it. Switch between both launchers with VISE, Kerosene,
      multiplayer and mods on: neither downloads or replaces anything again. *Update DirectX* changes the version of
      `bin\D3D12\D3D12Core.dll`.
- [x] Delete a mod's file that another program holds open: Windows says so, and the file is still listed.
- [ ] *Delete* on a mod's files: they are in the Recycle Bin and can be restored. Delete a whole mod while a file in
      `bin\plugins` is held: "Could not remove all files", and it works once the file is free. On a drive without a
      Recycle Bin, Windows asks. With `addons\<mod>\files` as a junction, only the junction goes.
- [ ] *Add Mod* with a real mod, a single file and a zip: version and product are the ones Explorer shows, the game
      loads it at the next start and *Mod Order* turns it off. *Delete Mod* then removes its `.ini` and its folder too.
- [ ] *Installed mods*: turn a mod off, start, and the game's log does not load it; on again, and it does. The rest of
      `mods\order.ini` is as before. Delete one: the question names what goes, and the row goes.
- [ ] Drag a mod from Explorer over the window and drop it, by hand: a sign says what the drop does, and the same dialog
      opens. A `.txt`, two files and a drop during a job do nothing and say why. The sign goes when the file leaves.
- [ ] Neural Rendering: get each package, start with each renderer, import a real model file. Hold `bin\OptiScaler.dll`
      open and press Play: the question names the program. Start once in `jaxe.ps1` with it off: all placed files are
      gone, and the other way round. An older package is updated in the background (BITS) and installed at a later start.
- [ ] Shaders: compile, cancel, close the launcher during it; update, install local, roll back, repair; *Cache Storage*
      recycles into the Recycle Bin; move the cache to another drive and back, and cancel once.
- [ ] *Create Desktop Shortcut*; deleted by hand, it stays away. The first start leaves one alone that opens another
      install.

**Looks**

- [ ] Redline in the real window: the headings are in Bahnschrift, Play and the page marks have clean cut corners at 100 %,
      150 % and 200 %, nothing moves with *Animation effects* off in Windows, and a contrast theme shows whole borders.
- [ ] Pick *Legacy*, save something in `jaxe.ps1`, start again: it is still Legacy.

**Themes of your own**

- [ ] Import each file of `themes/`, export one, choose a picture in the editor, delete a theme and restore it from the
      Recycle Bin. Edit the file in another editor: the window follows.
- [x] Turn on a theme with `"css": "* { display: none !important }"` and wait 15 seconds: the look before is back. The
      three examples of `themes/` look as they should, also after a restart.
- [x] Ctrl+Shift+F8 during such a question, and a start with `-DefaultTheme`: the theme is off, its file is still there.
- [ ] Sidebar on the right and Play bar on top at 150 % UI scale. With a Windows contrast theme, picture and `css` are
      gone. With *Animation effects* off in Windows nothing moves.
- [ ] In the editor: Ctrl+Z inside a text box, the colour picker, closing the window with unsaved changes.
- [ ] Start the game with it: F1 and F10 have its accent and background.

**Keys and controller**

- [ ] Change, add, share, remove and reset keys on *Controls*, also with a German or French keyboard: the page shows what
      is printed on the key. Start the game: F10 > Controls has the same keys, and they act.
- [ ] Press the buttons at the side of a mouse and turn its wheel in the question for a key. Alt, F10 and Tab stay in the
      question; Esc closes it.
- [ ] Swap two buttons of a controller, change the vibration and the dead zone, and see all three in the game.
- [ ] Change a key in F10, close the game: the page shows it without a restart of the launcher.

**Coding assistants**

- [x] Add to Claude Code and to Codex, change the level, remove, in empty configurations. Claude Code connects, Codex
      lists it and starts it, and everything else in their files is as before. Also with an install in a folder with an
      umlaut, `&` and `%`.
- [ ] The same in a configuration that is used, while the assistant runs. Move the folder: the card offers *Update*.
- [ ] Ask the assistant for a setting, let it change one, and see it in the open window. With `Play`: let it start the
      game, then close the assistant; the game goes on.
- [x] `start /wait jaxe-launcher.exe -Mcp x` ends with exit code 2 and says why.

**Updates**, with a test release

- [x] End the launcher at each step of an update and start it again: the old version or the new one, never a mix.
- [ ] Update a packaged install with an old stock shortcut. Check it opens the CMD, a custom shortcut stays unchanged
      and the new launcher restarts.
- [ ] Switch to an older version and back. The launcher starts again each time, and `.jaxe-update` is gone after a moment.
- [ ] Hold `bin\jaxe.exe` open and update: the previous version comes back.

**Reports**, against a relay of your own (`JAXE_REPORT_URL`)

- [ ] *Save Logs* with an ordinary and a OneDrive desktop, and while the game runs.
- [ ] End the game in Task Manager, and let it crash: one question each, and `logs\launcher\crash-prompt.log` says why.
- [ ] With the relay of #659: log in, cancel it, refuse it in the browser, log out offline, log in with port 28461 taken.
      Before that the launcher says that logging in is not switched on.

## Decisions to keep

- `jaxe.ini` is shared. Same keys, defaults, spellings and aliases; lines this launcher does not know stay as they are.
- `Load-Settings` also tidies old values in memory and `Save-Settings` writes all of them back. This launcher reads old
  values the same way but writes only what changed, so opening it changes nothing in an existing file. Without a file it
  makes a complete one, as the PowerShell launcher does.
- With both launchers open, this one picks up the other's saves. The other way round does not work: `jaxe.ps1` reads
  `jaxe.ini` only when it starts, and its next save writes all of its own values. That cannot change without changing
  `jaxe.ps1`.
- A `jaxe.ini` without a byte-order mark is read as UTF-8 when it is valid UTF-8, else in the system's code page. Windows
  PowerShell 5.1 always takes the code page and garbles such a file's accents. The next save here adds the mark, after
  which both read the same.
- A key that is missing from the file is only added when it is changed. `Save-Settings` adds all of them.
- When `jaxe.ini` cannot be read, nothing is started or saved from defaults. The window says so and goes on by itself
  once the file is free. Until then it shows what it last read, or the defaults if it never could.
- When a change could not be saved to `jaxe.ini`, Play and everything else that works with the settings or changes
  them does not run, and neither does any job: the window would show other settings than the game gets. It says why,
  and *Try again* is above the page. Only what `WITHOUT_SETTINGS` in `src/shell/actions.ts` lists goes on: looking
  something up, opening a folder or a page that no setting decides, changing the mods' order or a setup's name, which
  have files of their own, and turning a theme of the player's off.
- XeSS and ANR files that a pick needs are downloaded at Play without a question, as `jaxe.ps1` does. The AMD-NR
  packages ask first.
- Only the switches the launcher sets reach the engine. `JAXE_*` variables of the launcher's own environment are
  removed, as `Start-Game` does; the summary and the preview ignore them too.

### Different on purpose

What the player can notice, or what matters when both launchers work on one install:

- **Jobs.** Long work shows in the dock with a progress line and *Cancel*, not in windows of its own. Messages that need
  no answer are short notices.
- **Play page.** The game folder is picked, not typed. The page file button is in the hardware card.
- **Everyday settings.** The Play page also has the rows for resolution, upscaler, upscale quality, frame rate cap, frame
  generation, the F1 overlay and the startup screens. They are the rows of *Graphics*, *Frame generation* and *System*,
  not copies: one value, one set of rules, and a change in one place shows in the other. `jaxe.ps1` has them only on their
  pages. *Upscale quality* says why it is off while the upscaler is Off or Game, there and on *Graphics*; `jaxe.ps1` only greys
  it out. A theme
  hides the group with `layout.everyday`.
- **What *Profile* stands for** is the value in the *Now* and *Default* boxes of the help, with "Profile" small below it: PS5
  Pro, *Textures*, "★ full". Lists have it too, "Profile (1440p)". It comes from the plan of a start with these settings on
  *Profile* (`launch/facts.rs`), and changes nothing. Where the launcher leaves the detail to the game, it is what the
  engine reads in the game for that console, measured with game version 1.0.2.1 (`GAME`). One not measured yet says "the
  game's own value". *Draw distance* scales the detail distance on top of it, and is not in the number.
  `jaxe.ps1` only has the profile in the help and on Play. A slider that leaves *Profile* starts at the profile's value,
  not at its first step.
- **Reset.** *Reset tab* and *Back to default* also turn an ultrawide size off.
- **Files of the player** that `jaxe.ps1` would overwrite or delete are kept: changed VISE scripts in
  `bin\yours\scripts`, a foreign `ViceHook.dll` in `mods\yours`. A DLL of the player in the place Neural Rendering
  needs, such as a ReShade `dxgi.dll`, stays, and the game starts without Neural Rendering and says so.
- **Everything or nothing.** Replacing saves, moving the shader cache, installing packages and updating either finish or
  put back what was there, also at the next start after a crash. `<install>\cache-move.json` and `.jaxe-update` record
  such work. `jaxe.ps1` does not know them, so it should not be started in between.
- **A slot that never finished a save** is no slot. The engine writes a version as `v<n>.new` and names it `v<n>` at
  the end, so a crash or a full disk during a slot's first save leaves a folder without a version, in which the game
  finds no save either. `Get-SaveSlots` takes it for a broken save: no backup before any start from then on, backups
  that hold one are not offered, and an export is refused. Here the other slots are backed up, offered and exported,
  and saves of another launcher with one are listed and imported. A folder with versions of which none is complete
  still stops them, in both. A slot that lost all its versions some other way looks the same, so the backups that
  still hold it are replaced by newer ones over time, as long as another slot is good.
- **What a save is.** *Restore Save Backup* and *Import Saves from Other Launchers* show for each story slot the title
  of the game's load menu, the completion, when it was saved and whether it is the autosave, read from the first 0x170
  bytes of the save. `jaxe.ps1` shows the names of the slots, and so does this launcher for a save that does not say.
- **Stricter with what comes from outside.** Zips with links, names twice, names outside the folder or too much in them
  are refused, and so are multiplayer files without a checksum. Links inside imported saves are refused.
- **Advanced switches** that name a file, a folder or an address need confirmation in a Windows dialog. Press Enter
  or F5, or leave the box to finish editing. A partial name, an empty assignment or a single letter that could start
  a drive path waits too. Cancelling stops Play and keeps the last saved value. Other settings save first.
- **During a start** the settings are locked, as in `jaxe.ps1`. What the other launcher saves meanwhile counts for the
  next start.
- **Benchmark** is part of the launcher, not of a hidden script, so *Cancel* ends it. `-NoGui -Benchmark` returns when
  the lap has ended, not when it has started. It does not take over F10 changes.
- **Benchmark report**: beside `result.txt`, which stays as `bench-watch.ps1` writes it, a run leaves `report.json`
  and `report.txt` with figures from the time of every frame, as `.agents/skills/jaxe-performance` defines them, and
  without folders or the names of the PC and its player. The window shows the report in place of the lines of
  `result.txt`; `-NoGui` shows those lines as before. A lap that still compiled shaders is marked and does not decide
  about CPU balancing, which `jaxe.ps1` lets it do. The same goes for a run with Debug Mode, *Crash data* or one
  of the switches that measure or trace, whatever its value, as `compare.py` has them: `result.txt` then says so in the
  place of the decision, a line that `bench-watch.ps1` does not write. Of a switch with a folder, a list or another
  value that is not plain, the report has the name alone.
- **Benchmark history**: *Benchmark history* on the Tools page, and in a report, lists the runs under `logs\bench-*`,
  newest first, with the chart of a run's frame times. Two clean runs of the same route can stand side by side, with
  what differs between them, and which switches could not be compared as the reports have only their names. Every start
  has some of those, such as `JAXE_CACHE_DIR`. It only reads: a folder from before the report shows the lines of its
  `result.txt`. The run that this launcher is at is not listed until it is scored; one of another launcher is, as never
  scored.
- **Tune** saves only its own settings, and *Undo* takes them back. When the report opens, the progress bar shows
  the outcome, including when a step ended early.
- **During Tune and the benchmark** the window goes into the task bar and is not hidden, as `Invoke-Tune` hides it:
  *Cancel* is in the window only. It takes the focus from nothing; the player who wants to give up brings it to the
  front. The dock names the step, how many there are at most, and what it is doing. An ordinary Play hides the window
  as before.
- **One backup of the saves for a Tune**, before its first step, or before the next one when that failed. `Start-Game`
  makes one at every step, and with three kept, a Tune of three steps leaves none from before it.
- **A step of Tune whose game ended by itself, or that was not in the world for 100 seconds within 7 minutes, cannot
  win.** Tune stops there, saves nothing and says which of the two it was. `Invoke-Tune` scores whatever the log has by
  then, so it can keep the settings of a game that crashed.
- **The games of Tune and the benchmark end with the launcher**, also when that is ended in the Task Manager, and with
  them what they start from the moment the launcher has them, such as a game that starts again in its own place. A
  game the player plays outlives the launcher as before.
- **Reports** also hide `TesterName`, and no value next to another escapes being hidden. *Capture extra GPU data* is a
  question of its own. *Cancel* also ends an upload. A crash whose question was not answered is asked about again, and so
  is one whose sending or saving was cut off: by closing the launcher, or by *Cancel* at the question about GPU data.
  `jaxe.ps1` counts it as handled before it sends or saves. *Cancel* once either has begun is final here too.
- **Native Mochi** is not offered. Since 22 December 2026 GitHub blocks the repository with its runtime (HTTP 451, a DMCA
  notice), so nobody can download it any more. A saved `AmdNrQuickNr=Native Mochi` stays in `jaxe.ini`, in setups and in
  exported files, as `jaxe.ps1` has it. It counts as Off here, also when its files are still there; the row and Play say
  so. `tools/sync.mjs` leaves the choice and its texts out. *Mochi* through AMD-NR comes from another repository and
  stays.
- **Updates** restart this launcher. An interrupted one is taken back or finished at its next start.
- **Redline**: the window has a new look, in all seven colours. The one of `jaxe.ps1` stays as *Legacy* under *Theme* on
  *System*. The choice is not in `jaxe.ini`, which `jaxe.ps1` would drop it from; it counts for every install on the PC.
  `Theme` and the game's own menus are as before.
- **Themes of your own**: JSON files in `%LOCALAPPDATA%\jaxe\themes` ([THEMES.md](THEMES.md)). `jaxe.ini` keeps the built-in
  theme they start from, which is what `jaxe.ps1` shows. A theme can only show pictures it holds itself. New `css` or
  layout, or text nobody can read, goes back after 15 seconds unless the player keeps it. The gamepad does not reach
  that question or the editor.
- **Add Mod** on the *Mods* page, or a `.dll`, `.asi` or `.zip` dropped on the window, adds a mod of the player's own to
  `<install>\mods`. While a file is dragged over the window a sign says what dropping it does. Windows blocks a drag
  from Explorer onto a launcher that was started as administrator; the button still works there. The launcher takes only
  copies: the drop target of `wry` leaves the answer to a drop open, which a program could read as a move and delete its
  file, so `src/window/files.rs` takes its place. `jaxe.ps1` has no such thing: there the file is copied by hand. The
  file is copied to `<install>\addons\jaxe-mod-add-*` first and shown with its size, version, product and SHA-256, and
  with what it would replace; it is added after a tick and a click, whole or not at all, and never while the game runs. Files of VISE, Kerosene, multiplayer and the catalogue's mods,
  `quicksave.dll` and `order.ini` are refused, and so are mods the order cannot name (with `=` or `,`, or with `#`, `;`
  or a space at the start), names with letters that cannot be seen, and zips more than 32 folders deep. `mods\order.ini`
  stays the only switch, as in `jaxe.ps1`: nothing is moved to a folder for mods that are off.
- **Installed mods** on the *Mods* page lists the files of the three folders the engine loads from, with a switch and
  a delete button for the player's own, and a search once there are six. The switch is the mod's rule in
  `mods\order.ini` and leaves the other lines and the remarks. The first switch of a mod without a rule writes one for
  each mod that has none, so that they load in the same order as before. The list says why a mod does not load: one it
  needs is off or missing, a file of the same name comes first, or the engine cannot read the order. Mods that Jaxe
  puts there itself have no switch here: theirs are above. Neither has one that `ViceHook.dll` loads or that a file of
  the same name hides, which can only be deleted. The list looks again when the page opens and when the window comes
  to the front. *Mod Order* and *Delete Mod* stay on *Tools*, as in `jaxe.ps1`.
- **Find mods** on the same page is a list to search of mods that Jaxe does not install (`schema/discover.json`). It opens
  a mod's page on GitHub in the browser and downloads nothing.
- **Delete Mod** also removes what came with a mod that was added here (`Foo.ini`, `Foo\`), after the question named it.
  `<install>\addons\added-mods.json` has the record. A file that several added mods came with, such as a library, stays
  until the last of them goes. A new version with the same `.dll` and `.asi` files takes the old one's place. One that
  brings others too counts as another mod, and is refused while the old one still has a file of its own (`Foo.ini`) that
  it would replace: delete the old one first. `jaxe.ps1` does not read the record: its *Delete Mod* removes the one file
  and leaves the rest. An entry whose mods are gone keeps no other mod from being added, and goes when the record is next
  written. A record that is damaged is kept as `added-mods-damaged-*.json` then.
- **Keys and buttons** are changed on the *Controls* page. `jaxe.ps1` only opens `bindings.ini`. The names of the keys, the
  standard keys, the places of the file and its older versions are the engine's (`gameinput/mnk.rs`, `padcfg.rs`), and
  the tests read them from its source. A change touches the line of its action and nothing else. The page offers only
  what the engine acts on: no mouse button for a stick, no wheel for a key that is held. The game reads the files once
  at its start and writes them from F10, so nothing is changed here while it runs. A file the engine refuses is repaired
  on request, with a copy beside it.
  In an old file without a Camera line, Controls keeps the engine's key order when it moves Ctrl to crouch and R
  to reload. It keeps the player's comments and the positions of keys left in place, even on an edited action.
  Pressing French comma or M records its position in F10's `jaxe-scan` comment (Refs #682). Replacing a key drops
  that key's old position. Picking a plain M from the list leaves it without a position. Older engines ignore the
  comment, so either key can still act there.
- **Search** puts the best hit first and no longer keeps the order of the pages: a word in the name before one in the
  help, a whole word before a part of one. `RT` or `AF` is no longer found inside other words. A setting is also found by
  its key in `jaxe.ini`, the labels of its choices, the switches it sets and names players have for it
  (`src/state/entries.ts`), and so are the cards of the Play page and the rows of the switches guide, which opens there.
- **NVIDIA shader heap.** On a PC whose graphics card is NVIDIA's, the Fixes page and, when it is known, the hardware
  card show what the driver has for the game's shader heap: not set (the driver's 512 MiB), set to so many MiB, or
  unknown. A button sets it to 2048 MiB and another takes that back, each after a question that says what changes, that
  Windows asks for administrator rights and how to undo it. The same question comes after a crash in which the driver
  stopped the game, once the player has answered the question about the crash, while the heap is below 1024 MiB, and
  never with `-NoGui`. Nothing is set without the player's click, and nothing happens at Play.
  `jaxe.ps1` has no such thing; the engine only warns in its log (`advisor.rs`). All work on the driver is the engine's,
  `jaxe.exe nv-profile` (`apps/jaxe/src/nvprofile.rs`): the launcher reads its lines and takes whatever it does not know
  for unknown, for which it offers nothing. 2048 is the size the engine's own advice names (`advisor.nv_heap_fix` in
  `locales/en.json`). Whether it helps with crashes is not verified, and the launcher says so. A `jaxe.exe` in a driver
  profile that is not the launcher's is left alone, because `--remove` would not take a change to it back. An engine
  without `nv-profile` shows nothing. In `fixes/shader_heap.rs`; the helper is kept out of the list of running games in
  `process.rs`. While Windows' administrator question is open, the launcher does not notice a game that something else
  starts.
- **Coding assistants** can use this launcher: `-Mcp` makes it an MCP server without a window ([MCP.md](MCP.md)). It
  changes settings by the rules of the window, reads logs only through the redaction of reports, and saves no switch that
  names a file, a folder or an address, as there is nobody to ask.
- **Not ported**: the built-in translated notes of the 2026.12.09 releases, the archive with an engine of its own for
  `-IrradianceLimit`, and `Get-OtterRR` (its row is switched off).
- **Kept although it is odd**, so that both launchers can read each other's files: the recipe of a start has
  `System.Object[]` where its add-ons should be, so changed add-ons do not stop *Resume Previous Launch*.

### Known limits

- An OptiScaler DLL that `jaxe.ps1` left without its mark (closed at the wrong moment), of a version no package has any
  more, counts as the player's. The message names the file to remove.
- Both launchers find a running game by the name `jaxe.exe`. With two installs, one can follow the other's game and ask
  about a crash of it.
- An install in a folder with a path of about 260 characters cannot start the game in either launcher.
- While Windows' own question about a file that is in use is open, *Cancel* does not end *Delete Mod*: answer Windows
  first. Its *Cancel* leaves the file as it is.
- `jaxe.ps1` takes no lock for add-ons. If it replaces VISE at the same moment as this launcher, they can collide.
