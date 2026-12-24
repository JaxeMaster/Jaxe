# Porting the PowerShell launcher

What `release/jaxe.ps1` does, where it does it, and whether the new launcher does it yet. Line numbers are those of
`jaxe.ps1` at `ea616ed` unless another file is named; the function names outlive them. The **vicity** column names the
module of [vicity's launcher](https://github.com/saka-at/vicity) (`launcher/src-tauri/src`, or `launcher/src` for `.ts`)
that ported the same thing. The projects have diverged: take its structure and generic code, and port settings, launch
and game code from `jaxe.ps1` itself.

**Done**: works, except for the gaps named. **Part**: some of it works. **Shown**: visible and read-only, labelled as
not ported. **Open**: not started.

## Pages

| Page | In `jaxe.ps1` | vicity | Status |
|---|---|---|---|
| Play | 9986–10788: folder `Update-Folder`, hardware card, profiles `Update-ProfCardTexts`, quick setup `New-ActionCard`, saved setups `Get-ProfileSlots`, last session `Get-LastSession` | `game`, `hardware`, `tools` (slots), `start` | **Open**, the page says so |
| Graphics | 10789 | – | **Done**, 25 settings |
| Detail | 10820 | `detail.ts`, `depth.ts` | **Shown**, 36 settings. Needs the slider's "Profile" position (`New-SliderControl` in `settings-rows.ps1`) |
| Frame generation | 10868 | `launch` | **Shown**, 7 settings. Needs `Get-LinkedFrameGen` 878 |
| Neural | 10879–11190, visibility `Test-NeuralRow` 12332, `Update-NeuralView` 12341 | – | **Shown**, 26 settings. Needs the status card, the setup dialog `Show-AmdNrSetup` 10987 and `Resolve-AmdNrQuick` 848 |
| Frame warp | 11192 | – | **Shown**, 9 settings |
| Controls | 11205 | `inputs.ts` | **Shown**, 3 settings. The key bindings guide works |
| Mods | 11225, `Get-Vise` 2730, `Get-Sixm` 3011 and `launcher/mod-catalog.ps1` | `addons`, `mods`, `modstatus.ts` | **Shown**, 17 settings |
| System | 11247, `Reset-Tab` 11284 | – | **Done**, 17 settings. Shader optimizer: the lock for Engine *Auto* on RX 6000 needs the hardware |
| Tools | 11317–11970 | see below | **Shown**, names and texts |
| Changelog | 11972, `Get-ReleaseNotes` 7897 | `update` | **Open**, the page says so |
| Fixes | 12040–12310: `Test-Fix` 12193, `Set-FixSetting` 12173, `Update-FlickerCard` 12061 | – | **Shown**, 16 fixes. Not applied and not marked as applied |

A page becomes editable when it is added to `schema/ported.json`. Check first that every row's rules are in
`src/state/values.ts` (`Get-Val`, `Set-Val`, `Read-Form`, `Get-BaseVal`, 9803–9978) and what `Invoke-RowChanged` 9910
does for it.

## The window

| Part | In `jaxe.ps1` | vicity | Status |
|---|---|---|---|
| Window, title bar, sidebar | 9481–9645, `launcher/styles.ps1`, `launcher/navigation.ps1` | `winfit` | **Done**. Open: remembers its size and place (`winpos.json`, 13478–13535) |
| Themes, UI scale | `Set-UiTheme` 8685, `Get-UiScaleWanted` 12680 | – | **Done**, all seven |
| Languages | 7495–7672, `launcher/lang-*.ps1` | `i18n`, `i18n.ts` | **Done**, all eleven, generated. New texts are English only, see `src/strings.ts` |
| Rows, help hints | 9767–9992, `launcher/settings-rows.ps1` | – | **Done** for toggle, segments, slider, list, swatches, text |
| Search | 12312–12555 | `search.ts` | **Done** |
| Help panel | 12557–12676 | – | **Done** |
| Launch dock | 12696–12970: `Update-PlayState`, `Set-DockSummary`, `Show-Tier` | `launch` | **Part**: the count of changes and "Check for updates". Open: the summary (needs `Get-Launch`), Play |
| While the game runs | `Set-GameRunningLook` 12726, `Update-GameRunning` 12774 (every 2 s; hides the window) | `game` | **Open** |
| Version and update buttons | `Show-ReleaseSelector` 5883, `Check-Update` 6186 | `update` | **Shown**, they say why they do nothing |
| Keyboard | 13045 | – | **Done**: F5, Ctrl+F, Ctrl+K (new), Ctrl+Tab, 1–8, Esc |
| Gamepad | 13087–13141 | – | **Open** |
| Dialogs, toast | 8824–8930, 9742 | – | **Done** |
| Key bindings guide | `Show-ControlsGuide` 9134 | – | **Done** |
| Switches guide | `Show-SwitchesGuide` 9214 | – | **Part**: the list and inserting. Open: the *Stock* and *Active* columns (need `Get-Launch`) |
| ReBAR details | 8947–9133, `Get-RebarDetails` 1090 | `pcsetup` | **Open** |
| Discord presence | `Initialize-DiscordPresence` 13143, `launcher/discord.ps1` | – | **Open**. The setting is saved for the other launcher |
| Crash questions after a run | 13215–13480 | `reports` | **Open** |

## Behind the window

| Part | In `jaxe.ps1` | vicity | Status |
|---|---|---|---|
| `jaxe.ini` | `$Defaults` 433, `Get-UserSwitches` 508, `Load-Settings` 513, `Save-Settings` 558 | `settings`, `persistence.ts` | **Done** for the settings that can be edited, tested against the real functions |
| First start | 7490–7502: detects settings while there is no `jaxe.ini` | `hardware` | **Open**. The new launcher never creates the file, so the old one still does this |
| Hardware | `Get-Hardware` 383, `Get-GpuGeneration` 347, `Get-CpuLayout` 277 | `hardware` | **Open** |
| Automatic settings, profiles | `Reset-AutoSettings` 655, `Get-Profile` 802 | `hardware`, `launch` | **Open** |
| Switches for the engine | `Get-Launch` 1499–2195 and the `Set-*Policy` functions before it | `launch`, `arguments.ts`; `tools/parity.ps1` | **Open** |
| Settings changed in the game | `Sync-FromGame` 2219, `Set-GameSettings` 2327 | `game`, `launch` | **Open** |
| Start | `Start-Game` 4967–5292, `Use-Engine` 58, `Select-PlayEngine` 81, `Update-PlayPackages` 4017 | `start`, `addons`, `fetch`, `verify` | **Open** |
| After a failed start | `Get-PlayRecovery` 4700, `Get-LaunchDiagnosis` 7101 | `start`, `reports` | **Open** |
| Add-ons of a start | 2475–4510: VISE, FasterMP, Kerosene, Agility SDK, OptiScaler, XeSS, AMD-NR, ANR, radio | `addons`, `remove_addon`, `transaction` | **Open** |
| Saves | 5338–5833 | `saves`, `savesafe`, `safefs`, `savecat` | **Open** |
| Updates | 5834–6236 | `update`, `update/readiness` | **Open** |
| Reports | 6299–7100 | `reports` | **Open** |

## Tools

In the order of the page. All are **Shown**, none runs yet.

| Group | Tool | In `jaxe.ps1` | vicity |
|---|---|---|---|
| Saves | Save Profiles | `Show-IdentityPicker` 11330, 5392–5482 | – |
| Saves | Import Saves from Other Launchers | `Show-SavePicker` 5785 | `savesafe` |
| Saves | Restore Save Backup | `Show-SavePicker -Restore` 5785 | `saves`, `savesafe` |
| Saves | Import Save Folder | in its `Add-Tool` call, `Import-SaveFrom` 5703 | `savesafe` |
| Saves | Import Save | `Import-Save` 5356 | `savesafe` |
| Saves | Load Save Preset | `Load-SavePreset` 5347 | `savecat` |
| Saves | Reset Game Settings | `Reset-GameSettings` 6260 | `tools` |
| Settings | Preview Launch | `Start-ReviewedPlay` 11377, `Get-LaunchPreview` 4903 | – |
| Settings | Resume Previous Launch | `Start-ReviewedPlay -Replay`, `Restore-PlayRecipe` 4877 | – |
| Settings | Export Bindings | `Invoke-BindingTransfer` 11390 | – |
| Settings | Import Bindings | `Invoke-BindingTransfer -Import` | – |
| Settings | Portable Profile | `Invoke-PortableTransfer` 11632 | – |
| Settings | Export Settings | `Write-LauncherSettings` 6268 | `tools` |
| Settings | Import Settings | `Import-LauncherSettings` 6275 | `tools` |
| Settings | Reset All Settings | in its `Add-Tool` call | `tools` |
| Settings | Start Benchmark Preset | `Start-Benchmark` 4571 | `bench` |
| Settings | Create Desktop Shortcut | `New-DesktopShortcut` 6237 | – |
| Settings | Copy Launch Info | in its `Add-Tool` call; needs `Get-Launch` and `Protect-ReportSecrets` 6299 | `tools` |
| Shaders | Compile Shaders | `Start-Compile` 7203 | `shaders` |
| Shaders | Shader Archive | `Invoke-PortableTransfer -Shaders`, `Initialize-ShaderTransfer` 11429 | – |
| Shaders | Update Shaders | `Invoke-ShaderUpdate` 6047 | – |
| Shaders | Install Local Shaders | `Invoke-ShaderUpdate -Folder` | – |
| Shaders | Roll Back Shaders | `Invoke-ShaderUpdate -Rollback` | – |
| Shaders | Cache Storage | `Show-CacheInventory` 11729 | – |
| Shaders | Repair Pipelines | `Repair-Pipelines` 5293 | `shaders` |
| Shaders | Fix Shaders | `Reset-Shaders` 5327 | `shaders` |
| Shaders | Shader Cache Folder | in its `Add-Tool` call, `Merge-Tree` 465 | `tools` |
| Mods and add-ons | Mod Order | `Show-ModOrder` 11776, `Get-ModRules` 11755 | `mods` |
| Mods and add-ons | Open Mods Folder | in its `Add-Tool` call | `mods` |
| Mods and add-ons | Open VISE Scripts Folder | in its `Add-Tool` call | `mods` |
| Mods and add-ons | Get XeSS | `Get-Xess` 4441 | `addons` |
| Mods and add-ons | Get AMD-NR Suite | `Invoke-AmdNrPackageDownload` 10939, `Get-AmdNr` 4032 | – |
| Mods and add-ons | Get AMD-NR Mochi | the same, `Get-AmdNrMochi` 4036 | – |
| Mods and add-ons | Get AMD-NR Launcher | the same, `Get-AmdNrLauncher` 4040 | – |
| Mods and add-ons | Open AMD-NR Folder | in its `Add-Tool` call | – |
| Mods and add-ons | Get ANR FG | `Get-Anr` 4451 | `addons` |
| Mods and add-ons | Get Custom Radio | `Get-Radio` 4460, `Install-Radio` 4466 | – |
| Mods and add-ons | Update Multiplayer | `Update-Sixm` 3099 | `addons` |
| Mods and add-ons | Update VISE | `Update-ViseNow` 2746 | `addons` |
| Mods and add-ons | Update Kerosene | `Update-Kerosene` 3227 | – |
| Mods and add-ons | Update DirectX | `Update-Agility` 3277 | – |
| Mods and add-ons | AMD Fluid Motion Frames | in its `Add-Tool` call | – |
| Diagnostics and support | Save Logs | `Save-Logs` 6801 | `reports` |
| Diagnostics and support | Open Logs | in its `Add-Tool` call | `reports` |
| Diagnostics and support | Send Feedback | `Show-FeedbackDialog` 9426 | `reports` |
| Diagnostics and support | Tester Key | `Show-TesterKeyDialog` 9453; becomes *Tester Login*, see below | – |
| Diagnostics and support | Switch Version | `Show-ReleaseSelector` 5883 | `update` |
| Diagnostics and support | Check Updates | `Check-Update` 6186 | `update` |

*Tune* and *Detect best settings* are on Play: `Invoke-Tune` 705 (`tune`, `tune.ts`) and `Reset-AutoSettings` 655. So is
the page file, `Set-Pagefile32` 10435 (`pcsetup`).

## Command line and environment

The new launcher takes no parameters yet. Shortcuts and `.cmd` files use the old ones, so they have to keep working when
the PowerShell window goes.

| Parameter | What it does | In `jaxe.ps1` | vicity | Status |
|---|---|---|---|---|
| `-NoGui` | Starts the game with the saved settings, without a window | 7511 | `start` | **Open** |
| `-Tune <fps>` | Runs Tune for that frame rate | 7505 | `tune` | **Open** |
| `-Benchmark` | With `-NoGui`: runs the benchmark preset | 7517 | `bench` | **Open** |
| `-PreviewLaunch` | With `-NoGui`: prints what Play would start | 7512 | – | **Open** |
| `-SaveIdentity <name>` | Picks a save profile, and keeps it | 7491 | – | **Open** |
| `-PortableSave Export\|Restore` | With `-NoGui`: moves a save out or in | 7513 | – | **Open** |
| `-IrradianceLimit` | Lighting experiment of `Jaxe-Irradiance-Limit.cmd`, needs `-NoGui` | 23, 7510 | – | **Open** |
| `-Rx6700Test`, `-MeshGuardTest`, `-MeshLaneTest` | Engine tests on AMD cards | 7485, 1923, 4981 | – | **Open** |
| `JAXE_LAUNCHER_READY` | Event set for `jaxe Launcher.exe` once the window is up | 19 | – | **Open**, with packaging |
| `JAXE_REPORT_URL` | Another address for reports | 270 | – | **Open** |

## Open pull requests to pick up

State on 2026-12-24: all four open, none merged. `pnpm test` fails after a merge that changes generated files; run
`pnpm sync` then.

| PR | Changes | What the port needs |
|---|---|---|
| [#623](https://github.com/JaxeMaster/Jaxe/pull/623) | The picked sidebar entry's text runs from the accent gradient to the text colour within 750 ms | The same in `src/shell/sidebar.ts` and `shell.css`, off with reduced motion. Not picked up before it is merged |
| [#628](https://github.com/JaxeMaster/Jaxe/pull/628) | Two causes in `Get-LaunchDiagnosis`: a file that is not 64-bit, a full drive (`msg.notPe64`, `msg.diskFull`) | Both cases when Start-Game is ported. The texts come with `pnpm sync` |
| [#632](https://github.com/JaxeMaster/Jaxe/pull/632) | Spotify Radio 1.9.4 in `launcher/mod-catalog.ps1` | Read the pin from the catalogue when mods are ported, do not copy it |
| [#659](https://github.com/JaxeMaster/Jaxe/pull/659) | Testers log in with Fluxer instead of typing a key; new setting `TesterName` | See below. After `pnpm sync`, check that `schema.rs` still keeps `TesterKey` from the window |

### Tester login

From "The login's calls, for another launcher" in `tools/report-relay/README.md` on the branch of #659. Rules for the
port:

- The tester only logs in. The launcher never shows the key and never asks for one. Rust holds it; the window gets the
  name and whether someone is logged in.
- Every call to the relay comes from Rust, with the User-Agent `jaxe-launcher/<version>` and no `Origin` header.
- The redirect goes to `http://127.0.0.1:<port>/callback` on the first free port of 28461, 38461 and 47861. These are
  registered with Fluxer: keep them.

1. `GET /v1/login` gives `authorize` and `client_id`, or `login_off`.
2. Listen on 127.0.0.1 and open `authorize` in the browser with `response_type=code`, `scope=identify`, the redirect, a
   random `state` and a PKCE `S256` challenge. Ignore requests without that `state`. Give up after five minutes.
3. `POST /v1/login` with `code`, `verifier` and `redirect_uri` gives `key` and `name`, or `not_tester`, `bad_login`,
   `too_many_logins`, `fluxer_failed`, `login_off`. Allow it 40 seconds.
4. Save `TesterKey` and `TesterName` to `jaxe.ini`, which both launchers read. Send the key as `X-Jaxe-Tester` with
   reports. `bad_tester_key` means that the login has ended. Logging out also calls `POST /v1/logout`.

vicity has no counterpart.

## Order of the work

1. **Hardware and `Get-Launch`**, with a test that runs both launchers' code over the same settings and machines and
   compares every switch (vicity's `tools/parity.ps1` is the model). It gives the dock its summary, the Switches guide
   its columns, Play its hardware card, and *Preview Launch* and *Copy Launch Info*.
2. The remaining settings pages, with their rules and visibility.
3. `Start-Game` with the add-ons, `Sync-FromGame`, the running look and the diagnosis; `-NoGui`.
4. Saves, then mods, then the other tools.
5. Tune and Benchmark.
6. Reports, crash questions and the tester login.
7. Updates and packaging: the release zip, `jaxe Launcher.exe`, shortcuts, the parameters above.
8. The PowerShell window goes when nothing here is open.

## Decisions to keep

- `jaxe.ini` is shared. Same keys, defaults, spellings and aliases; lines this launcher does not know stay as they are.
- `Load-Settings` also tidies old values in memory and `Save-Settings` writes all of them back. This launcher reads old
  values the same way but writes only what the player changed, so opening it changes nothing in the file.
- With both launchers open, this one picks up the other's saves. The other way round does not work: `jaxe.ps1` reads
  `jaxe.ini` only when it starts, and its next save writes all of its own values. That cannot change without changing
  `jaxe.ps1`.
- A `jaxe.ini` without a byte-order mark is read as UTF-8 when it is valid UTF-8, else in the system's code page. Windows
  PowerShell 5.1 always takes the code page and garbles such a file's accents. The next save here adds the mark, after
  which both read the same.
- A key that is missing from the file is only added when it is changed. `Save-Settings` adds all of them.
- The window hides nothing it cannot do. Read-only lists and disabled buttons say which launcher to use.
