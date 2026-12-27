<h1 align="center">Jaxe</h1>

<p align="center">
  Xbox Series compatibility layer for <strong>Windows x64</strong><br>
  Tuned for AMD Radeon RX 6000, RX 7000 and RX 9000 graphics cards
</p>

<p align="center">
  <strong><a href="https://github.com/JaxeMaster/Jaxe/releases/latest">Download for Windows</a></strong> ·
  <a href="https://github.com/JaxeMaster/Jaxe/tree/linux/linux#readme">Jaxe for Linux</a> ·
  <a href="https://github.com/JaxeMaster/Jaxe/releases">Release notes</a> ·
  <a href="https://github.com/JaxeMaster/Jaxe/issues">Issue tracker</a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#controls">Controls</a> ·
  <a href="#launcher-settings">Settings</a> ·
  <a href="#neural-rendering">Neural</a> ·
  <a href="#benchmark-a-favorite-spot">Benchmarks</a> ·
  <a href="#shaders">Shaders</a> ·
  <a href="#mods-and-multiplayer">Mods</a> ·
  <a href="#performance-and-stutters">Performance</a> ·
  <a href="#saves-and-backups">Saves</a> ·
  <a href="#updates">Updates</a> ·
  <a href="#troubleshooting">Help</a>
</p>

> [!NOTE]
> **On Linux?** Jaxe has a native Linux build that draws with Vulkan and needs no Wine or Proton. Its guide and source are on the [`linux` branch](https://github.com/JaxeMaster/Jaxe/tree/linux/linux). In [Releases](https://github.com/JaxeMaster/Jaxe/releases?q=linux&expanded=true), open the newest entry marked **(Linux)** and download `jaxe-linux-*.tar.xz` under **Assets**. The ZIP under **Latest** is for Windows.

Jaxe detects your hardware and recommends a starting profile. Tune the picture from the couch, take a second playthrough in a different direction, or turn the busiest street in your game into a repeatable benchmark.

## What you can do with Jaxe

| Try this | Where to start |
| --- | --- |
| **Tune the game for your PC** | Start with a Series X, Series S or PS5 Pro graphics preset. Adjust [field of view, ultrawide output, HDR and ray-traced shadows](#launcher-settings). |
| **Choose how frames are rendered** | Use FSR or XeSS upscaling, combine frame generation with frame warp or try [neural rendering](#neural-rendering) on supported hardware. |
| **Switch from driving to screenshots** | Name up to three [picture presets](#in-game-settings), load one with your controller and press **Ctrl+Shift+2** for a full-resolution PNG. |
| **Benchmark a road you know** | [Bookmark a scene](#benchmark-a-favorite-spot) and send the next automated run through that area. Keep a local history of routes, results, playtime and unlocks. |
| **Start another playthrough** | [Create an empty save profile or copy your progress](#saves-and-backups) before a big decision. Each profile has its own backups. |
| **Bring your setup to another PC** | [Transfer your presets, HUD layout, controls and mod order](#move-to-another-pc). Export story progress separately. |
| **Play with mods or friends** | Set [mod load order and dependencies](#mods-and-multiplayer), add a custom radio station or join a FasterMP server. |
| **Track down a hitch** | Arrange the [performance overlay](#performance-and-stutters), watch VRAM and streaming history, and mark the moment a hitch happens for the log. |

## Quick start

Jaxe includes the launcher and engine. **You’ll need your own copy of a compatible game.**

1. Open the [latest release](https://github.com/JaxeMaster/Jaxe/releases/latest). Under **Assets**, download the `jaxe-v*.zip` package. Skip the **Source code** archives.
2. Extract the entire ZIP into a new, writable folder. Keep `bin\` beside `jaxe.ps1` and run **`jaxe Launcher.cmd`**.
3. Use **Choose game folder** to select the folder with `MicrosoftGame.Config` and the game’s `.exe`.
4. Start with the profile marked **Your card**. Check **Launch with** at the bottom, then press **Play**.

To check your download, open **Virus scan** in the release notes and compare the SHA-256
in the VirusTotal report with `Get-FileHash .\jaxe-v*.zip` in PowerShell. Use the row for
the ZIP you downloaded. The dated image summarizes that scan. The live results can change.

If an older update or desktop shortcut still opens `jaxe Launcher.exe`, start `jaxe Launcher.cmd` from a fresh release folder. Keep blocked files quarantined. For a [launcher report](https://github.com/JaxeMaster/Jaxe/issues/536), include the version, exact detection name and affected filename without personal paths. If Windows blocked an optional mod, include its name and version too.

Allow extra time on first launch and after driver updates. [Compiling shaders in advance](#shaders) is optional.

![Jaxe Play page showing the game folder picker, detected GPU, recommended profile, quick setup and saved setups](docs/launcher.png)

*First launch on sample hardware. **This PC → ReBAR → Details** shows the GPU Jaxe selected and whether it supports direct uploads.*

> [!NOTE]
> This guide follows the [development version](https://github.com/JaxeMaster/Jaxe). Check the version in the sidebar and the [release notes](https://github.com/JaxeMaster/Jaxe/releases) if a feature is missing.

## Controls

### In-game settings

Press **F10** on the keyboard or press **View + Menu** on a controller. Use **Tab** or the bumpers to change pages, the arrows or D-pad to move, **Enter** or **A** to confirm and **Esc** or **B** to go back.

**LB + RB + View** opens **Quick** directly. Load a saved picture preset, [bookmark a scene](#benchmark-a-favorite-spot) or check your session and lifetime playtime. Quick also shows the achievement IDs the game has reported locally. These records stay on this PC.

- **Label a save slot.** On the supported game build, highlight a manual save in **Load** and press **F2**. This works by default. Check the slot ID and title, then type up to 16 letters, numbers, spaces or underscores. **Enter** saves the label, **Esc** cancels, and saving an empty label clears it. Reopen Load to see the name alongside the mission title. Labels follow the slot across overwrites. Jaxe keeps them in `slot-labels.ini` beside `settings.ini`. To turn off native labels, set `JAXE_NATIVE_SAVE_LABELS=0` and restart. You can still use **F10 → Controls → Save slot labels**, press **Enter**, select a slot with the arrows and press **F2**.
- **Adjust the field of view.** In **Picture → Camera field of view**, drag the bar or press **Enter** and use the arrows. **Enter** saves and **Esc** cancels. The range is 0.80× to 2.00× in 0.05× steps. For live preview on supported builds, start the game with an explicit scale such as 1.00×. **Delete** outside edit mode restores the ultrawide default.
- **Quit from the pause menu.** Choose **Quit to Desktop** in place of Store. Release the selection button, then press **Enter** or **A** to quit, or **Esc** or **B** to stay. Set `JAXE_STORE_QUIT=0` to keep Store.
- **Save a look.** Set up the **Picture** page, then open **Controls → Graphics profiles** and save to one of three slots. Highlight a saved slot, press **F2** to name it and **Enter** to confirm. Try a preset for driving and another for screenshots. Saving over a slot keeps its name.
- **Arrange the overlay.** Under **HUD**, select a readout. Use **Ctrl+arrows** to move it in 5% steps, **Ctrl+plus/minus** to resize it from 50% to 200% and **Ctrl+Home** to dock it. The full and compact panels remember the layout in `hud.ini`. The strip and FPS-only modes have fixed layouts.
- **Find a setting.** Press **Ctrl+F**, type a word or setting key and press **F3** for the next match. **Enter** ends the search on that row. **Ctrl+Backspace** asks to reset the current page. **Esc** cancels. Searches and preset names accept up to 16 Latin letters, digits, spaces or underscores.
- **Undo one change.** On **Picture** and **Untested**, press **Delete** to return the highlighted setting to its default. The card beside the list explains the setting, when it applies and its default.
- **Prefer solid panels?** The menu and the F1 panels are frosted glass over the game. Set `JAXE_OVERLAY_GLASS=0` to draw them solid.

### Keyboard shortcuts

In the launcher, <kbd>Ctrl</kbd> + <kbd>F</kbd> searches all settings and <kbd>F5</kbd> starts the game.

| Default key | In the game |
| --- | --- |
| <kbd>F10</kbd> | Open the in-game settings, including Quick, Picture, HUD and Controls. |
| <kbd>F1</kbd> | Cycle through full stats, compact stats, the one-line strip, transparent FPS and hidden. |
| <kbd>Ctrl</kbd> + <kbd>F1</kbd> | Mark a problem in the run log, even with the performance panel hidden. |
| <kbd>Shift</kbd> + <kbd>2</kbd> | Copy the current frame to the clipboard, including visible panels. |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>2</kbd> | Save a full output-resolution PNG to `screenshots` in the launcher directory. Set `JAXE_SCREENSHOTS` to choose another folder. |
| <kbd>V</kbd> | Cycle camera distances. Tap once in first person to return to third person. |
| <kbd>F8</kbd> | With native mouse controls, cycle driving camera auto-centering through Auto (1.5 s), Off and On. The new mode appears for two seconds. |
| <kbd>F11</kbd> | Toggle mouse capture. |
| <kbd>Alt</kbd> + <kbd>Enter</kbd> | Switch between windowed and fullscreen. |
| <kbd>Insert</kbd> | Open VISE in single-player. [Custom bindings](#mods-and-multiplayer) take priority. |
| <kbd>F5</kbd> | Request a story autosave with [Quicksave](#mods-and-multiplayer). |
| <kbd>F6</kbd> | Reload the active story slot. Unsaved progress is lost. |
| <kbd>F7</kbd> | Open the FasterMP server browser in free roam. |
| <kbd>F12</kbd> | Open the managed Kerosene menu with its default binding. |
| <kbd>Home</kbd> | Open the AMD-NR or OptiScaler menu when active. |

**F10 → Picture → First-person view** shows the current camera. Open the row to edit the saved choice. Confirm **Off** or **Default (Off)** to leave first person, even if that choice was already saved. If a mod keeps forcing first person, turn it off in the mod too.

### Controllers and key bindings

**DualSense** adaptive triggers are enabled automatically with the native PlayStation
controller path. Connect the controller before starting the game so the launcher
can select that path. Set `JAXE_DS_TRIGGER_STRENGTH` to `strong`, `medium`, `weak`
or `off` to adjust the resistance. Use USB for the controller's audio haptics.

Under **Controls**, choose **Auto** to mix mouse, keyboard and controller, or select **Steam Controller Support**. Set **Button icons** to Keyboard, PlayStation or Xbox. Adjust layout, vibration and dead zones in **F10 → Pad**.

For Steam Link, run Steam and select **Steam Controller Support**. Look for **Game Controls** in the touch layout editor. If you only see **Spacewar Ship Controls**, check the same run’s `.log.err` for `requested GameControls`, missing actions or `trying SDL/XInput`. The request shows what Jaxe asked Steam to activate. The phone may still show a different layout.

If a mission uses driving controls when you need to shoot on foot, open **F10 → Controls** and bind **On-foot controls (hold)** to an unused key. Hold it to aim and fire with your on-foot bindings. Release it to drive again. This only changes keyboard and mouse controls in a driver seat. It starts unbound. Before switching to an older build, clear it with Delete while rebinding so the older build can read `bindings.ini`.

For the mechanic's rev gauge, hold **W** to start the engine. Once the gauge appears, use **W** (throttle) to raise the revs and **S** (brake) to lower them. Tap for a small step or hold for a gradual change. Release both keys to keep the current level. The prompt shows your bound keys.

For ordinary driving, hold the letter **O** for half throttle. While holding **O**, tap **9** to lower the throttle or **0** to raise it by two percentage points. Hold either number for a gradual change. Release the number to keep the current pressure. Pressing **O** again starts at 50%. **W** alone gives full throttle. You can rebind these keys under **F10 → Controls → Light RT**.

In the door snap gun and in the garage door, safe and truck trunk break-ins, the mouse steers the puzzle's stick by itself, with no key held. The prompt shows a mouse in place of the keys. WASD still works in the snap gun, and holding the **Mouse -> Right stick** key (Alt by default) still works in the others. This follows the game's own controls and is not a setting.

Jaxe keeps up to eight short keyboard presses for 100 ms so a tap between input polls can still reach the game. A held key keeps its usual behavior. Switching focus clears the pending taps. System shortcuts, modifiers and function keys use their regular input path.

In **F10 → Controls**, highlight an action to see which other actions share its keys. The hints skip intentional default overlaps and separate driving and aircraft contexts. Press **Home** before entering rebind mode to restore just the highlighted action.

Use **Tools → Export Bindings** to create a portable `.ini` file. With the game closed, **Import Bindings** checks the file and backs up the active controls beside the original before replacing them. The same operations are available from the launcher folder with `.\bin\jaxe.exe bindings controls.ini` and `.\bin\jaxe.exe bindings --import controls.ini`. The active file follows `JAXE_MNK_BINDINGS`, then an existing `bindings.ini` beside the engine, then `%LOCALAPPDATA%\jaxe\bindings.ini`.

## Launcher settings

| Page | What you can change |
| --- | --- |
| **Play** | Select a hardware profile, compare runs and save up to five setups. |
| **Graphics** | Choose a Series X, Series S or PS5 Pro profile. Set resolution, camera FOV, ultrawide output, HDR, V-Sync, frame caps, upscaling, native TAA and memory options. |
| **Detail** | Adjust traffic, crowds, draw distance, textures, ray-traced shadows, weather and [lens effects](docs/lighting/lens-effects.md). |
| **Frame generation** | FSR 2×, XeSS 2×–4×, ANR via OptiScaler and AMD-NR up to 6×, depending on hardware. Adjust pacing, target FPS and AMD Anti-Lag 2. |
| **Neural Rendering** | Choose [Native Mochi or AMD-NR](#neural-rendering) and manage optional components. |
| **Frame warp** | Update camera turns just before display while keeping the HUD still. Enable **With frame generation** to combine the two. |
| **Controls** | Mix keyboard, mouse and controller input, switch button icons or enable Steam Controller Support. |
| **Mods** | Configure VISE, Kerosene, the mods folder and [FasterMP](#mods-and-multiplayer). |
| **System** | Change language, theme, UI scale, window mode, startup screens, F1 startup and position, shader workers and diagnostics. |
| **Tools** | [Move your setup](#move-to-another-pc), manage saves and shaders, collect logs or switch versions. |
| **Fixes** | Try [Radeon flicker protection](#testing-radeon-lighting-and-shadow-flicker) for one game before saving a change. |
| **Changelog** | Read about launcher changes. |

**Play → Quick setup** can detect a profile, tune settings toward a target frame rate or run a [benchmark](#benchmark-a-favorite-spot). **Detect now** asks before resetting overrides. Save your current setup first if you want to compare.

**Play → Saved setups** stores up to five launcher configurations. Use them to switch several options together before launch. The three **F10** presets cover the **Picture** page and can be loaded while playing.

To name a saved setup, double-click its label under **Play → Saved setups** or tab to the label and press **F2**. Press **Enter** to save or **Esc** to cancel. Saving new settings to that slot keeps the name. Clear the name to bring back the numbered label.

### Display and lighting

Under **System → Window**, **Fullscreen** and **Borderless** both cover the monitor without changing its display mode. Choose **Windowed** for a framed window. Press **Alt+Enter** to switch back and forth.

**Graphics → Resolution** sets the game's output size. The game can still supply a 4K interface layer. Jaxe normally limits the combined picture to the monitor size and scales it to the window. A 4K buffer in a log alone doesn't tell you the resolution of the 3D scene.

Under **Graphics → Frame rate**, set separate caps for gameplay, pause menus, loading screens and background play. Pause and loading each default to **60 FPS**. Choose **Off** to follow the gameplay cap. Loading covers preload and the wait for the local player on supported builds. A stricter background limit still applies.

On game build **1.0.2.1**, open **Detail → Lighting and shadows**. Set **Shadow distance** to **Low** to shorten distant shadows, or limit **Sun cascades** to **1**, **2** or **3**. Each setting defaults to **Auto**, which keeps the game’s value. Restart to apply changes.

### Launch profiles and recovery

**Graphics → Automatic profiles** starts on **Classic**. Existing setups keep their saved choice. Choose **Updated** to try hardware-based resolution, detail and frame cap rules. You can switch back at any time. Both modes keep manual settings.

Saved setups and exported settings remember this choice. Older saved setups and complete exports load with **Classic**. Picking a card under **Play** resets settings that offer **Profile**. Hardware fixes still follow the detected GPU. Keep a copy under **Play → Saved setups** or use **Tools → Export Settings** and **Import Settings**.

- **Tools → Preview Launch** shows the resolved command, game hash, save profile, settings and engine switches. Review which advanced values were applied or overridden. Setup, including package checks, happens before this preview. Cancel to leave the game settings file unchanged and skip launch. For an estimate before device and package checks, run `.\jaxe.ps1 -NoGui -PreviewLaunch`.
- **Tools → Resume Previous Launch** previews the last regular Play choices for one run with a separate in-game settings file. It keeps your current choices and checks the game, engine, GPU, cache, save profile and advanced overrides. If those changed, use Play again. This restores settings only. Your progress comes from the active save.
- **Recover after a failed launch.** Leave the launcher open during Play. If a new setup fails before reaching gameplay, Jaxe can offer the last working graphics settings for one launch. Your normal choices stay saved. [How recovery works](#launch-recovery)

**System → Startup screens** keeps your existing **Intro videos** choice. Choose **Skip** to bypass the movies and, on a fresh profile, the setup menu, photosensitivity warning, privacy notices and terms. You still select your account. Choose **Play** for the game's normal startup.

With the current engine, **Skip** reads missing `Player` and `SettingsProfileSettings` data from `bench\save` in the full release. These read-only defaults work without story progress. Your own profile files take precedence, and the game writes changes to your save folder. If the defaults are missing, the game handles first-time setup normally.

<details>
<summary><strong>Detect, tune or benchmark?</strong></summary>

| Under Play → Quick setup | What happens |
| --- | --- |
| **Detect now** | Asks for confirmation before applying **Updated** and resetting graphics and detail overrides, including the frame cap, TAA, upscaling and frame generation. Cancel to leave your setup alone. |
| **Run tune** | Loads your save at 1080p with FSR and frame generation off. Tune starts at your selected render scale and compares median gameplay FPS with the target. It skips duplicate settings and keeps the first result that reaches the target, or the fastest one if none do. Your frame generation choice is restored. Leave the controls alone until the result appears. If a step has too few gameplay readings, Tune stops and keeps your launcher settings. Load your save once in normal Play before retrying. The result names the report in `logs/tune-*.txt` and the game log for each step. |
| **Run benchmark** | Runs one lap along the standard route or through a [bookmarked scene](#benchmark-a-favorite-spot) with fixed settings, closes the game and writes `logs\bench-<timestamp>\result.txt`. Your normal settings stay in place. |

**How does Updated choose?** It uses lighter detail below 10 GB of video memory or 15 GB of system RAM, on selected mobile GPUs, and when memory is unknown. Output is normally 1080p. It drops to 936p or 720p on smaller screens and goes up to 1440p with at least 16 GB of VRAM on the higher detail tier. The frame cap is 40 FPS below 12 logical processors and 60 otherwise.

At 1080p on a 1080p desktop, an 8 GB RX 7600 and a 12 GB RX 7700 XT both use FSR Quality. A wider desktop can lower the scale on the lighter tier. Choose a specific **Resolution** or **Upscale quality** under **Graphics** to override it. New automatic selections follow the hardware on restart. Manual settings and changes made in F10 stay in place. If an earlier launcher saved a fixed resolution, set **Resolution → Profile** to let the launcher choose that value again.

On Ryzen PCs with 8–16 logical processors, the current engine starts with CPU balancing enabled. To compare it with the original settings, leave **Shader build threads** on **Auto**, clear **Advanced switches** and run the standard benchmark twice under the same conditions. The launcher [compares both laps](docs/cpu.md) and remembers the result.

</details>

<details>
<summary><strong>VRAM, Radeon profiles and lighting</strong></summary>

- The current engine starts GPU buffer heaps at **8 MiB** on all profiles. Larger requests can use 16 or 32 MiB. If you see more stutter or higher VRAM use, enter `JAXE_CARD_HEAP_MB=0` in **Advanced switches** and restart the game to restore the previous sizing. Remove the entry and restart to return to automatic sizing. The separate legacy RX 6000 executable keeps its own allocator.
- Leave **Graphics → Memory and stability → Memory management** on **Auto** to manage texture streaming against the Windows GPU budget on discrete GPUs. Auto uses the reported VRAM capacity to choose a starting pool and adjusts detail under pressure. The expanded policy is experimental. Below 8 GB, **Play → Series S without frame generation** offers a lower-memory option. Profile keeps Series X until you choose otherwise.
- Choosing **FSR** or **XeSS** switches incompatible **Native TAA** or **TAA Off** back to **Default**. With frame generation off, choosing either native mode last turns upscaling off.
- With **Series S** and **Upscaler → Game**, choose **1080p** to use the game's built-in FSR4. At other explicit resolutions Jaxe keeps the selected output size and uses the game's temporal upscaler. Jaxe's own FSR and XeSS options remain available.
- For **PS5 Pro**, choose **Graphics → Console profile → PS5 Pro** and restart, or use `--console ps5-pro` with `jaxe run`. Jaxe loads the game's built-in Pro graphics preset, including ray-traced sun, local and distant light shadows, while keeping the Series X hardware model. The change is in memory only. The older RX 6000 executable falls back to Series X and keeps your choice for the newest engine.
- Leave **Detail** choices on **Profile** to use the Pro settings. Explicit overrides still apply. The lighter tier keeps its texture and hair memory limits. Resolution, upscaling and frame generation stay independent. Start at 1080p or 1440p because native 4K can run out of graphics memory. To switch back, choose **Profile** and restart.
- On **NVIDIA** with **Auto** or **Other graphics card**, Play enables **Fixes → Low memory during shader setup (NVIDIA)** automatically on the current Windows engine. Below 512 MiB of remaining Windows commit, Jaxe delays optional mesh pipeline builds until first use. If you see stutter or pop-in, choose **Turn off** and restart the game. **Reset** restores automatic behavior. Requested draws, offline precompilation and strict benchmarks keep their usual behavior. If you see mesh pipeline errors (`0x8007000E`), close memory-heavy apps before restarting.
- On **RX 5000**, Auto selects the experimental [RDNA 1 profile](docs/amd/rdna1.md) with Series S, FSR Performance and a streaming budget based on video memory. The current engine checks the selected adapter before enabling mesh emulation.
- On **RX 6000**, leave **Engine**, **Streaming memory** and **AMD crash fix** on **Auto** for the current engine, crash guards and texture edge protection and matching replacement shaders when available. **Detect best settings for this PC → Detect now** restores Auto and clears the listed shader overrides on confirmation. **RX 6000 build** selects the older engine.
- On game build **1.0.2.1**, go to **Detail → Lighting and shadows**. Set **Reflections** to **Ultra** for full-resolution car paint. Enable **Full-size glass reflections** and **Full-size water reflections** independently if desired. Both default to off. Restart after changing these settings. The launcher and F10 show **High** global illumination while Ultra controls it. To change it, leave Ultra and restart. Your saved GI choice returns automatically. Full size follows the internal render resolution. Glass can still lose reflected shadows. Full-size reflections may lower FPS.
- On build **1.0.2.1**, **Detail → Effects → Dynamic Weather Fix** checks the season during loading. If a mission or cutscene controls the sky, Jaxe waits at least 15 seconds after it ends. For a late season correction, Jaxe asks the game to blend toward its forecast over 45 seconds. Turn the fix off and restart to use the original weather cycle.
- **Detail → Effects → Rain Fix** handles free-roam rain separately. It adjusts rainfall to the current weather blend and clears conflicting sunny skies on wet weather types. Use **F10 → Picture → Rain Fix override** to change it while playing. **Default** follows the launcher.
- Under **F10 → Untested → Volumetric raymarch quality**, choose **Low**, **Medium**, **High** or **Ultra** to adjust sampling for fog, haze and clouds. Choose **title** (for example, **title (medium)**) to restore the game's default. Lighting quality and full resolution stay independent.
- Use **Detail → Camera and picture → Sharpening** or **F10 → Picture → Upscaler sharpening**. F10 changes carry over to the next launch unless you change the launcher slider. F10's default turns sharpening off. **Profile** restores your launcher's profile value. This control applies to FSR and DLSS. XeSS and the game's own upscaler ignore it.
- Under **Detail → Lighting & effects → Lens effects**, choose **Native**, **Soft** or **Custom** and restart the game. Adjust **F10 → Picture → Lens flare intensity** while playing. **Native** and **100%** restore the original look.
- Fog now uses less light from previous frames to reduce trails behind moving lights. On AMD, Jaxe also keeps fog tile coordinates as integers to reduce gaps in low fog. Both changes are on by default where supported. To disable them, set `JAXE_FOG_FIX=0` in **System → Diagnostics → Advanced switches** and restart. Remove the entry and restart to restore the default. See [fog comparisons](docs/lighting/lens-effects.md#fog-comparisons) to try each change separately.

**Experimental FSR HUD test**

To test HUD trails with **FSR 2x** and **AMD driver** pacing, set `JAXE_FSR_FG_PROXY_HUDLESS=1` in Advanced switches and restart. This experiment supplies a copy of the scene before the HUD is drawn. Use SDR, turn frame warp off and match the picture and window sizes. It skips resized or letterboxed output, separate interface planes and exposure adjustments.

The log says **pre-UI copies ready** when allocation succeeds. The four copies use about 32 MiB at 1080p or 127 MiB at 4K for 32-bit color, plus alignment. Waiting for the presenter can affect frame times. Remove the switch and restart to restore normal pacing behavior.

See the [ReBAR guide](docs/rebar.md) for GPU memory access settings.

</details>

## Benchmark a favorite spot

If the game slows down at the same intersection every time, send the benchmark there.

1. Open **F10 → Quick** or press **LB + RB + View**. Choose **Bookmark this scene**. Jaxe saves your position and marks the run log.
2. Select the location under **Replay on next bench**. You can keep up to 16 bookmarks. Selecting another location replaces the choice for the next run.
3. Exit the game and choose **Play → Quick setup → Run benchmark**. Once the world loads, Jaxe uses the selection for one short loop through the area. Select the bookmark again to repeat it.
4. Check `logs\bench-<timestamp>\result.txt` or reopen **Quick** in the game. A star marks a custom route. History keeps the last 32 runs that finished without a death.

With no location selected, the benchmark runs the standard lap. Both routes use the newest engine, the launcher’s benchmark preset (Series X, 1080p, frame generation off) and a fresh copy of the bundled **SARC0015** save. Your Play settings and story saves stay separate. A bookmark stores coordinates. Traffic, missions and lighting can differ between runs.

For a useful comparison, keep the same route, driver, worker count and cache conditions. Check [frame times and lows](#performance-and-stutters) alongside average FPS. The [scene guide](docs/scene-diagnostics.md) explains what Jaxe records.

If the benchmark cannot prepare SARC0015, extract the complete ZIP including `bench\save` to a writable folder and check your game folder. The benchmark stops before starting the game. Each run uses a fresh folder under `bench-data`. You can remove those copies with Jaxe closed.

## Neural rendering

Open **Neural Rendering → Quick setup** and choose a renderer and preset. **Off** is the default. Frame generation has its own setting.

- **Native Mochi (experimental)** runs directly in Jaxe on RX 7000 and RX 9000 with the newest engine and FSR or XeSS. **Balanced** processes the render image before upscaling. **Quality** processes the full output after upscaling. **Low latency** processes every frame at 75% of render resolution. To reuse the result for one more frame, choose **Custom** and turn on **Model Interleave**. Reuse can increase memory use and leave trails in motion.
- **AMD-NR** keeps the existing OptiScaler integration, presets and advanced controls. For **lmxxf** or **Daniel NeuralHub**, use the AMD-NR Launcher. Existing AMD-NR profiles still work. To update an older installation, use **Reinstall AMD-NR Suite** and **Reinstall Mochi Runtime** on this page.

Press **Play** to finish setup. Native Mochi downloads its runtime (119 MB) on request and reuses a compatible local Mochi model. If needed, choose your own `nvngx_dlssnr.dll` (310.9.16 or 310.8.0) so Jaxe can prepare the model locally. Jaxe supplies no model. Skipping setup keeps ordinary upscaling. A manual OptiScaler configuration takes priority.

Use **Tools → Mods and add-ons** for manual downloads. [Approved updates](#updates) download in the background.

The detailed **F1** panel shows the native renderer's status, average network GPU time and allocated memory. The time excludes Jaxe's input copy. Neural rendering costs GPU time and can reduce FPS. Select **Off** to disable it on the next launch. If an older profile already says **Off** and still uses the advanced **Neural runtime**, set that to **Off** too.

Native Mochi uses the [vodka-rdna D3D12 wrapper](https://github.com/VGLALALA/vodka-rdna/tree/v1.4.2/native/nr) by VGLALALA and [DLSSNR-AMD](https://gitlab.com/mochizuki0323/DLSSNR-AMD) by mochizuki0323. This community implementation of neural rendering on Radeon works alongside the selected upscaler.

## Shaders

**Compile Shaders and Play share one cache.**

- **Tools → Compile Shaders** prepares known shaders and pipelines before you play. You can skip this step. You can keep changing settings while it runs. They apply to the next launch.
- **Play** shows progress while loading cached pipelines. The menu accepts input once the startup queue settles, after 60 seconds without progress, or after two minutes of preparation. If work remains, it continues in the background. New scenes can still require compilation.
- **System → Shader compiles in play** defaults to **Smooth**. Some objects can appear late while a pipeline builds. One-time effects can still pause the game. **Complete** waits for each missing pipeline, which can cause a hitch.

Both use **System → [Shader build threads](docs/shader-workers.md)**. Leave it on **Auto**, or try **Few** if builds crash.

**You can keep the cache when updating.** Jaxe rebuilds affected shaders as needed. On **Play → This PC**, the cache total includes more than shaders. Hover over the size to see shaders, pipelines, decoded game data (`dstorage`) and other files.

To free up space on the current drive, close the game and use **Tools → Shader Cache Folder** to move the whole cache to another drive without recompiling. **Fix Shaders** keeps a backup of the entire cache, so rebuilding can use more space.

### Manage or repair the cache

Close the game and the shader compiler first.

| Under Tools | When to use it |
| --- | --- |
| **Shader Archive** | Export translated shaders to a `.jaxeshaders` file. Import your own backup for the same game, engine binary, GPU and driver. Jaxe fills in missing entries and leaves existing files and driver pipelines alone. |
| **Repair Pipelines** | Check driver cache files and set aside damaged entries for rebuilding. Translated shaders and pipeline lists stay in place. |
| **Cache Storage** | Check the size of each group and move one group to the Recycle Bin. Pipeline lists stay in place. Unknown files or links can disable cleanup. |

Under **System → Shaders → Shader optimizer**, **Auto** applies two experimental passes to the screen probe shader on the current engine. Choose **Original** to skip both on the next launch. See [shader optimizer choices](docs/probe-optimizer.md) for details.

<details>
<summary><strong>Check driver files from the command line</strong></summary>

Close the game and compiler. **Tools → Repair Pipelines** checks the lengths and checksums of cached driver blobs. Damaged entries move to adjacent `.damaged` files for rebuilding on demand. Existing backups and unreadable entries are skipped. To preview, run `.\bin\jaxe.exe repair-pipelines` from the launcher folder with the same `JAXE_CACHE_DIR` as Play. Add `--apply` to perform the repair. A driver can still reject an intact blob on load.

</details>

## Local radio

**Jaxe Radio** is an experimental local player for single-player on Windows. Create a `Music` folder next to the launcher's `bin` folder. Put your own MP3, FLAC, Ogg Vorbis or PCM WAV files directly in it for **Jaxe Radio**, or use folders such as `Music\Rock` and `Music\Jazz` for named stations. Use mono or stereo files. Jaxe reads the top level and one folder below it in filename order, up to six stations with 4,096 tracks each. Restart after changing files.

In **System → Diagnostics → Advanced switches**, enter `JAXE_LOCAL_RADIO=1`. Disable other radio add-ons first. Start single-player, get into a vehicle and use the normal radio wheel. Look for the colored **JAXE 01** through **JAXE 06** tiles. The number follows the station's position in the local list. Jaxe adds the artwork in memory and leaves the game's files alone. A brief overlay shows the artist and title when available, with the filename as a fallback. Track names may be visible in recordings.

| While tuned to a local station | Shortcut |
| --- | --- |
| Previous or next track | Alt + Page Up or Page Down |
| Pause or resume | Alt + Home |
| Toggle shuffle | Alt + End |
| Adjust volume | Alt + Up or Down |

Playback uses the default Windows multimedia output, independently of the game's mixer, spatial effects and music slider. Set the starting level with `JAXE_RADIO_VOLUME=35` (0–100). The player stops output on vehicle exit, pause or a switch to a regular station. Remove `JAXE_LOCAL_RADIO=1` and restart to disable it. The community **Get Custom Radio** download is separate. Jaxe Radio runs without VISE.

## Mods and multiplayer

- **[VISE](https://github.com/letilav0/VISE)** is off by default. Turn it on in **Mods → Mod menu**; it then downloads on demand, for single-player. New profiles and the exact old launcher default move to <kbd>Insert</kbd>. Jaxe keeps customized profiles. Check **Mods → Mod menu** for your key.
- If another mod uses `bin\xinput1_4.dll` or `bin\vise_core.dll`, Jaxe keeps the unrecognized file and skips VISE. Turn **Mod menu** off to keep using the other loader. To switch to VISE, close the game, move the conflicting file outside `bin` and press **Play** again. Only one loader can use a given filename.
- **[Story Quicksave](tools/quicksave/README.md)** requires a package with the mod, game version 1.0.2.1, **Mods** on and **Multiplayer** off. Free up both <kbd>F5</kbd> and <kbd>F6</kbd> in VISE to use it. Set `JAXE_QUICKSAVE=0` in Advanced to disable it.
- **F5 uses the game's autosave slot.** A later autosave can replace it. F6 loads the active slot and can discard progress. Wait for the save confirmation and allow 10 seconds between actions. An early press shows the time left in gameplay.
- Presses during loading, pauses, cutscenes and transitions are discarded. After returning to gameplay or switching back to the game, release both keys for one second and press again.
- **Tools → Open VISE Scripts Folder** opens `bin\scripts\` for Luau scripts. **Get Custom Radio** adds a station for your own music and requires VISE.
- **Mods → Mods (mods folder)** loads `.dll` and `.asi` files from `mods\` at startup. Only install mods you trust.
- **Tools → Mod Order** lists DLLs and ASIs loaded directly by Jaxe. Check the ones to enable, move them with the arrows and enter prerequisite filenames separated by commas. The launcher writes `mods/order.ini`. For example, `map.asi=on,base.dll` requires `base.dll` to load first. Missing, disabled, failed and circular dependencies block their dependents. ViceHook still manages its own plugins.
- **Community mods** on the **Mods** page are off by default, except [Prone Firing](https://github.com/StuartVoid/prone-firing) (<kbd>F3</kbd>). It comes preinstalled and works without VISE. The others have an **Install** button. Turn one on and Jaxe downloads it from its author's GitHub release and checks the file. Each has its own **Update** button. **Update community mods by themselves** checks at Play. All of them stay out while **Multiplayer** is on.
- If Windows reports a security block while fetching a community mod, Jaxe pauses automatic downloads for that mod. Check the affected file in your antivirus history and leave protection on. Once the alert has been resolved, a successful manual **Install** or **Update** clears the pause.
  - Need **Mod menu** (VISE) on: [VI Emotes](https://github.com/skicarver522/VI-Emotes), [The Contractor](https://github.com/ZazaTsar/the-contractor), [Leonida Exchange](https://github.com/Geovannisz/leonida-exchange), [ViceNet](https://github.com/trevaun23/ViceNET), [Vice Hustling](https://github.com/Sylvester404/VICEHUSTLING), [ViceGarage](https://github.com/vicegarage/vicegarage). **If the game saves without ViceGarage, cars and boats kept in its lots are gone for good.** Jaxe asks before it starts without it.
  - [Protagonist Swap](https://github.com/Sweet-Victory/protagonist-swap-mod) and older [PandaMart](https://github.com/Leering/PandaMart) releases load from the mods folder. **PandaMart v8** uses **Mod menu** with VISE 0.9.8 or newer. Back up saves before upgrading. Move any manually installed phonemod DLL or ASI out of the mods folders first. The launcher copies existing INI settings to the plugin folder only when missing. Leave the saves in place.
  - **Vice Hustling** needs VISE 0.5.0 or newer and its Luau plugin. If a RydeMe trip crashes, keep a backup and compare a stock destination and driving to the same building. Include the mod version, destination and **Save Logs** in [#652](https://github.com/JaxeMaster/Jaxe/issues/652).
- [VISF](https://github.com/fxceless/VISF) lists VODKA and LARP as supported hosts. Compatibility with Jaxe is unverified. VISF and VISE both install `xinput1_4.dll`. Keep them in separate installations to avoid replacing either loader.
- **Kerosene** and **FasterMP** require **Mods (mods folder)**. Multiplayer requires the matching VISE 0.4.0 bundle and patched core to run the mod menu. Kerosene retains its separate compatibility check.
- **Mods → Kerosene menu** is off by default. Choose a channel under **Kerosene updates**.
  - **Jaxe managed** (default) pins [Kerosene v0.15.0-alpha](https://github.com/ACDevkit/Kerosene/releases/tag/v0.15.0-alpha). The full package uses F12 by default and supports controller navigation once open. Launcher-only installs without a matching patch use the original menu and its shortcuts.
  - **Latest upstream** lets Play automatically download and run third-party releases. Shortcuts and compatibility can change. When the menu is enabled and eligible, Play checks at most once every six hours after installation. It verifies the matching archive against the SHA-256 published by GitHub. If a check fails, Play can reuse a complete cached copy from the selected channel.
  - With the game closed, **Tools → Update Kerosene** shows the installed, managed and latest available versions. Confirm to download again, even if the version is unchanged. **Tools → Restore managed Kerosene** returns to the Jaxe pin, stops upstream updates and keeps your settings. Restoring offline requires a cached copy of the managed version.

To join a server, enable both **Mods → Mods (mods folder)** and **Mods → Multiplayer**, enter free roam and press <kbd>F7</kbd>. Press <kbd>R</kbd> to refresh and <kbd>Enter</kbd> to join.

## Performance and stutters

**During play**, press **F1** for the full panel. Enable **F10 → HUD → VRAM and streaming history** to see a minute of memory use and pending storage work. Press **Ctrl+F1** at the moment you notice a hitch, even with the panel hidden. After playing, open **Tools → Save Logs** and find the mark in the timeline.

After a normal run, **Play → Last session** shows frame rate and the number of frame intervals **≥100 ms / ≥500 ms**. Both totals cover the whole session, including menus and loading. A 600 ms interval adds one to each total. Older engines show the previous estimate of freezes from five-second windows.

### Read the performance overlay

To change the panel key, enter `JAXE_PERF_KEY=F9` (or another key name) under **System → Diagnostics → Advanced switches** and restart the game. Hold Ctrl with the selected key to mark a problem. The labels show the default key.

Starting with the overlay hidden, press **F1** once for the full panel, twice for the compact panel, three times for a single line and four times for just FPS on a transparent background. A fifth press hides the overlay.

The strip shows readings such as `60 FPS  16.7 ms  CPU  32%  GPU  97%`. **CPU** is the game's share of all logical processors. Choose **F10 → HUD → F1 panel → strip** to go straight to it. Toggle **Frame rate**, **CPU** and **GPU load** independently. With frame generation active, **GAME** is the rendered rate and **OUT** includes generated frames. Milliseconds always refer to game frames.

![F1 strip with CPU hidden, 60 game FPS, 16.7 ms, 120 output FPS and 97% GPU load](docs/f9-strip.png)

| What to check | How to read it |
| --- | --- |
| **FPS and frame time** | `45 (90) FPS` means the game renders 45 frames per second and displays 90 with frame generation. Compare the first number when tuning the game. |
| **Profile and GPU profile** | The full panel shows the console and the launcher’s GPU profile on separate rows. Auto labels RX 400/500 cards **Legacy**. **Other** also covers launches without a profile. GPU fixes still depend on the actual device. |
| **Graph and lows** | Spikes in frame time and falling 1% or 0.1% lows can reveal pauses even when average FPS is high. |
| **CPU and GPU** | Check the busiest CPU threads, clock speeds and GPU load. CPU clock is an estimate. GPU busy time per game frame comes from queue activity and excludes generated frames. |
| **Likely CPU or GPU limit** | This estimate uses GPU queue activity and the busiest Jaxe thread. The panel omits it near the base frame cap, with VSync on, or when readings are missing or inconclusive. A busy worker alone cannot prove what limits FPS. |
| **Memory** | Compare VRAM usage with its budget and check free RAM. The full panel breaks down VRAM by pool. |

**Missing CPU temperature?** Check **F10 → HUD → CPU temperature**. Both F1 views show °C on the **CPU** row when one of these sources provides a reading, in order of preference.

1. **HWiNFO** with shared memory enabled.
2. **MSI Afterburner** with CPU temperature monitoring enabled.
3. **[AMD Software: Adrenalin Edition](https://www.amd.com/en/resources/support-articles/faqs/DH3-038.html)** with CPU Temperature tracked under **Performance → Metrics**. Select **Start Logging** (default **Ctrl+Shift+L**). Keep the default log folder (`%LOCALAPPDATA%\AMD\CN`). Jaxe checks for new rows in the latest `Hardware.*.CSV` file. Allow a few samples for the reading to appear. Use the same hotkey to stop logging.

Jaxe never starts or installs a monitor. If none reports a valid CPU temperature, Jaxe leaves it out. A zero in Adrenalin counts as unavailable. A stopped log's last reading expires within 15 seconds of the last observed update.

### Texture streaming and shader preparation

Jaxe can read textures from different addresses in parallel and prioritize small uploads within a frame while keeping older requests ahead. It can reuse up to 64 MiB of prepared BC7 texture data. Compatible CPUs can decode BC6 and BC7 data with AVX-512, and the GPU can help unpack eligible BC1 textures.

When a shader pipeline makes a frame wait, Jaxe can give it priority on the next launch. It also prepares pipelines in idle moments. Capped Radeon play can adapt to alternating short and long frames. These paths depend on the workload and hardware. See [Radeon streaming and pacing](docs/radeon-streaming.md) and [automatic GPU and CPU settings](docs/scene-diagnostics.md#automatic-paths) for conditions and overrides.

<details>
<summary><strong>Read frame traces and hitch reports</strong></summary>

Press **Ctrl + F1** when you see or hear a problem. After playing, choose **Tools → Save Logs** and open `timeline-<date>-<time>.txt` in the ZIP. Tell the developer what happened at each mark, for example “mark #2, the road disappeared.” Normal info logging is enough.

For recurring problems, choose **F10 → HUD → Ctrl+F1 category** and confirm General, Visual, Audio, Stutter, Input or Streaming. The choice lasts until you change it or restart. You can still press **Ctrl + F1** with the HUD hidden. Automatic checks run even if you never press it.

The timeline lists boot milestones, marks, frame spikes, stalls and recognized failures in log order, plus the latest available hitch totals. Compare frame numbers because the spike report can arrive after your mark. A mark records the category, frame number when you pressed the keys, pending pipelines, draws and dispatches dropped since the frame meter last reset, and running totals for shader cache misses, logged errors and warnings.

The launcher checks the two newest run logs in the ZIP. For each run with matching events it keeps the latest 24 of each type and the largest logged spike if it fell outside that list. Smaller ZIPs and uploads cover only their included excerpts. If the mark is missing, check the full desktop ZIP.

For more context, use **Tools → Open Logs** and search the matching `run-*.log.err` for `perf log: mark` or `frame spike`. With info logging on, Jaxe starts checking after 12 intervals. It logs the worst interval of at least 50 ms and over twice the recent median, at most once every five seconds.

Compare the longest on-demand pipeline wait with GPU waits. The waits can overlap, so adding them can overstate the delay. Thread load, clocks, temperatures, memory and system-wide disk reads are nearby samples. Disk activity alone cannot identify the cause.

After the first successful base-frame Present and a frame with at least 500 draws, Jaxe checks for frame starts continuing without a successful Present. It logs one warning per stall after 20 seconds by default. Change the threshold with `JAXE_STALL_S` in seconds. Zero disables the stall watcher. An unchanged picture that keeps presenting successfully can escape this check.

For startup problems, search the run log for `boot stage=`. Times are milliseconds since engine startup. `first_scene` marks the first frame with at least 500 draws. The game may still be loading at that point. **Tools → Open Logs** opens the folder containing `launcher/play-history.csv`. The launcher keeps the latest 20 Play attempts locally, with selected settings, exit code, last observed boot stage, latest FPS sample and hitch counts when available. It excludes this file from Save Logs. Closing the launcher early can leave an entry marked `started`.

With info logging, Jaxe keeps the last eight frame intervals in memory. A **Ctrl + F1** mark, a gap of at least 100 ms, a relative frame spike or a nonzero base Present result saves that context, the triggering interval and the next three to the run log. Search for `frame trace`. Automatic captures are limited to one every five seconds. Manual marks bypass this limit. Nearby captures share rows. Every hitch still counts.

Search the run log for `hitch attribution` or look for `signal=` in the Save Logs timeline. Relative spikes can trigger below 100 ms when a new worst interval is at least 50 ms and exceeds twice the recent median. The strongest measured signal must cover at least half the interval and win outright. Ties and weak signals appear as `unexplained`. CPU preparation, GPU fence waits, pipeline waits, texture residency and Present can overlap. Background storage activity alone cannot establish what blocked the frame.

To disable per-frame collection, set `JAXE_FRAME_TRACE=0` in **System → Diagnostics → Advanced switches** and restart. For a short recording of every frame, set `JAXE_FRAME_TRACE=1`. Continuous logging can produce large files and affect performance. Remove the switch and restart to restore automatic capture. A bounded queue skips records under load and reports the count in `skipped`. The final queued records can be lost at exit.

- Match `frame` and `mark` to the timeline. Compare `interval_us` with CPU preparation (`prepare_us`), GPU fence waits (`gpu_wait_us`) and time in base Present calls (`present_us`). `non_ok` counts base calls that did not return success code zero.
- `gpu_busy_est_us` estimates activity from the existing card clock when available. A missing value means no estimate. It is not a GPU timestamp measurement.
- `pipeline_max_us`, `compiled`, `pending` and `shader_misses` show compilation pressure. `storage_us` and `storage_bytes` describe completed storage work. `residency_us` records texture residency waits. Worker time can overlap and span several frames. Compare these signals together without adding them.

</details>

<details>
<summary><strong>Check scheduling, texture and pipeline activity</strong></summary>

Jaxe tracks live texture allocations by shape and format, and reports skipped draws and dispatches by reason. Look for `texture allocations`, `dropped work totals` and `optimization work` in the engine log. These counters include startup. To check a benchmark folder for actual work, run `python -B .agents/skills/jaxe-performance/scripts/compare.py --activity <folder>`. Add `--require strip_bytes` to fail when multi-row detiling did no work. A zero can be normal, for example when all shaders were cached.

Adaptive background texture decoding, idle pipeline preparation and validated warm ordering are enabled automatically. Set `JAXE_ADAPTIVE_DECODE=0`, `JAXE_IDLE_PREWARM=0` or `JAXE_WARM_MANIFEST=0` to isolate a problem. The warm list contains ordering hints. Jaxe still checks the driver cache separately.

**Scheduling experiments**

All three run automatically. To disable one, add its switch below in **System → Diagnostics → Advanced switches** and restart. Remove the switch or set it to `1` to turn it back on. Gameplay performance is unverified.

| Disable with | Default behavior |
|---|---|
| `JAXE_PREWARM_WAITS=0` | Keep up to 128 peak graphics pipeline waits of at least 1 ms in `pipelines/graphics-waits-v1.txt`. On the next start, prioritize matching listed pipelines. The order of unranked entries stays stable. Remove the file while the game is closed to reset history. |
| `JAXE_PIPELINE_INHERIT=0` | Apply the configured `JAXE_WAIT_BOOST` priority while a draw or dispatch waits, including waits that start during compilation. |
| `JAXE_DSTORAGE_BYPASS=0` | When staging space is full, allow the head of another queue in the same priority class to proceed if it uses no staging. Compare `staging_blocks`, `staging_bypasses` and late status counts in `storage waits`. |

</details>

### Launch recovery

Keep the launcher open during Play. Three distinct log samples with at least 1,500 draws per frame qualify a local graphics snapshot, even if the game crashes later. This is a rendering heuristic. A failed launch with boot records and no qualifying sample can offer those choices once on the next Play. The launcher checks the engine, title, save profile, GPU and Advanced switches. Tune, benchmarks and multiplayer are excluded. Only the startup and trailing log samples are checked. Recovery uses `settings-recovery.ini` for F10 and the same saves. The next normal Play uses your own settings.

## Saves and backups

Use **Tools → Save Profiles** with the game closed. **New** starts empty. **Copy active** copies the current title's saves into a separate profile. **Rename** changes a custom profile's display name. **Select** changes the active profile. Each profile has its own game data and backups. The default profile keeps the original folders.

Save first, then use **F10 → Controls → Save profile** to switch by restarting the game. The choice persists across launches. A named profile uses `%LOCALAPPDATA%\jaxe\save-identities` and requires the launcher to manage `JAXE_DATA_DIR`. If a selected folder goes missing, run `.\jaxe.ps1 -SaveIdentity default` with the game closed to return to the original saves.

### Move to another PC

Select the same game on both PCs. Keep a copy of the originals until you’ve checked the new installation.

| What to move | How to move it |
| --- | --- |
| **Settings and controls** | Close the game and compiler. In **Tools → Portable Profile**, choose **Export**, then **Import** the `.jaxeprofile` on the other PC. It carries supported launcher choices, saved setups, F10 settings, picture presets, HUD layout, bindings from the default files and mod order. Jaxe backs up files it replaces. |
| **Story progress** | Save first. Use **F10 → Controls → Portable save → Export ZIP** and pick a new filename. On the other PC, select the intended save profile before using **Restore ZIP**. Jaxe closes the game for the file picker and restarts it even if you cancel. Restore asks for confirmation, validates the save and backs up the active profile before replacing it. |
| **Mods and custom files** | Install your [mods](#mods-and-multiplayer) separately. Copy any custom binding files selected with overrides. Game paths, Advanced switches and local history stay on the original PC. |

### Import and restore saves

Jaxe installations under the same Windows account share saves and in-game settings. On first use, Jaxe copies local progress and keeps the originals. If shared saves already exist, choose the source manually.

> [!WARNING]
> Close the game in both installations before switching saves. **Import Saves from Other Launchers replaces all current slots.** Jaxe copies the source saves. Later changes stay separate.

- **Tools → Saves → Import Saves from Other Launchers** searches AppData, the game folder and nearby installations. Check the source, date and slots or use **Browse**.
- For a ZIP or unpacked save, choose **Import Save** or **Import Save Folder** respectively.
- If a newer copy of a slot has an incomplete manifest or missing files, Jaxe can use the newest complete version of that slot. The import dialog identifies the recovered slot and version. Keep the original folder and check your progress in **Load Game** before saving again. Older builds sharing the same saves may discard earlier versions.
- **Restore Save Backup** lists snapshots made before imports and restores, plus the three most recent launch backups.

Windows save updates retry access and sharing errors up to four times per operation, with 25, 50, 100 and 200 ms delays. Disk-full errors still return immediately.

### Files and folders

| Location | Contents |
| --- | --- |
| `%LOCALAPPDATA%\jaxe\data\<title ID>\` | Shared saves, storage and in-game settings |
| `%LOCALAPPDATA%\jaxe\backups\` | Save snapshots, independent of the shader cache |
| `%LOCALAPPDATA%\jaxe\cache\` | Default shared cache for shaders, pipelines, decoded game data and other files |
| `jaxe.ini` and `profiles.json` | Launcher preferences and saved setups in each installation |
| `logs\` | Session logs and benchmark results in each installation |

If you edit `Extra=` in `jaxe.ini` while the launcher is open, the next save or **Play** picks up the change and updates **Advanced switches**. If you also changed that field in the launcher since the last save, the launcher value wins. Use an empty `Extra=` line to clear the switches. Close the launcher before editing other settings in the file.

## Updates

| Component | How it updates |
| --- | --- |
| **Jaxe** | Use **Tools → Check Updates** or enable **Check for updates** beside **Play** (off by default). You can install, skip or cancel. If the check fails, Jaxe asks before continuing offline. |
| **Rendering packages** | Play checks XeSS, ANR FG, AMD-NR Suite, Mochi and AMD-NR Launcher as needed. Your Jaxe build sets the approved versions. Windows BITS downloads updates while you play. A later launch verifies hashes and applies the updates before the game starts. |
| **Mods** | VISE checks for updates at most once every six hours during normal launches. **Tools** has separate update actions for VISE, Kerosene and FasterMP. |

**Switch versions or roll back** by closing the game and selecting the sidebar version number or **Tools → Switch Version**. Confirm a stable [release](https://github.com/JaxeMaster/Jaxe/releases). Jaxe checks the ZIP size and SHA-256, installs in place and restarts, preserving settings, saves and bindings. Older launchers can use **Check Updates** to get the version picker.

## Troubleshooting

**Check the installation** if the game or Compile Shaders exits immediately. Keep
`jaxe Launcher.cmd` and `jaxe.ps1` beside the `bin` directory. Extract the full ZIP to
a new folder so `bin/jaxe.exe`, `bin/D3D12` and `bin/shader-replace` come from the same
release. A source build produces `target/release/jaxe.exe`. A script looking for
`victory.exe` targets a different executable. If you have set `JAXE_SHADER_REPLACE`,
check that it points to the matching replacement shader directory.

**Report shader compilation errors** using **Tools → Save Logs** after a failed
compile. The manual ZIP includes the latest completed attempt's output and exit
code. Review it before sharing. Automatic game reports exclude these compiler logs.

| Symptom | First thing to try |
| --- | --- |
| **Game folder rejected** | Select the directory containing `MicrosoftGame.Config` and the executable it names. Check whether there is another folder inside the one you picked. |
| **Missing DirectX runtime** | Use **Tools → Update DirectX** to check and repair the DirectX 12 Agility SDK in `bin\D3D12\`. |
| **Lost signal in fullscreen** | Set **System → Window → Borderless (No Signal fix)**. |
| **Graphics broke after an update** | Close the game. Try **Tools → Repair Pipelines** first. **Tools → Fix Shaders** moves the whole cache aside so Jaxe can rebuild it. Expect a longer first launch after a full reset. |
| **Crashes with add-ons** | Disable the mod menus, multiplayer and **Mods (mods folder)**. Re-enable one at a time to isolate the problem. |
| **Low FPS or intermittent pauses** | Turn frame generation off and repeat the same route. Compare [F1 readings](#performance-and-stutters) and check **Last session** after exiting. |

The **Fixes** page offers targeted changes. The Radeon lighting fix is opt-in and uses extra VRAM. Apply one at a time and use **Reset** to undo it.

### Testing Radeon lighting and shadow flicker

On RDNA 2, 3, 3.5 and 4, **Fixes → Flicker protection** defaults to **Auto**. You can try the suggested test immediately. **Play** also shows a hint after repeated severe brightness dips during gameplay. The monitor can miss visible flicker or count changes you cannot see.

The launcher picks the first matching test.

| Current settings | One-game change |
| --- | --- |
| Low global illumination on Series S, Series X or PS5 Pro | Raise global illumination to Medium. Shadow settings stay the same. FPS may drop. |
| Manual RT sun shadows on Series X or PS5 Pro | Return RT sun shadows to Profile. |
| PS5 Pro with RT sun shadows on Profile | Set RT sun shadows to Low. On RDNA 2, 3 and 3.5, also set regular sun shadows to Medium if on Profile. |
| Series X with RT sun and moving shadows on Profile | Turn off RT moving shadows. Moving objects may lose shadows. |

Ultra reflections already force High global illumination. Series S only offers the global illumination test.

Choose **Try next game** and keep the launcher open. After restarting the game, compare the picture and frame rate at the same spot under the same lighting. If it helps, choose **Keep for this setup** after exiting. Auto then reuses that change for the same GPU, engine, shader package and console profile. Otherwise the next normal launch restores your original settings. **Undo** forgets a saved result.

**Off** suspends tests and saved changes. **Aggressive** tries the suggested change on every eligible launch, including Medium global illumination when you selected Low. Resetting manual RT sun shadows still requires an explicit test. Use the current engine with bundled shaders. The separate Radeon lighting workaround stays opt-in and disables these tests when active.

### Testing RX 7900 XT hangs during the dive or while driving

On Windows, select the **Newest** engine. In **System → Diagnostics → Advanced switches**, remove any manual `JAXE_LEAVE_OUT` entry for `9bfc2a16c35cb95b` so the dive mesh draws. The targeted workaround is **on by default for detected RDNA 3 and 3.5 adapters**. Restart after changing a setting and replay the same section.

| Setting | What changes |
|---|---|
| `JAXE_AMD_LOD_FIX=0` | Turn off the workaround for comparison. |
| Unset, `JAXE_AMD_LOD_FIX=auto` or `JAXE_AMD_LOD_FIX=rdna3` | On RDNA 3, four pixel shaders skip the fade between detail levels for trees, water, world materials and ropes or carpet. The rope and carpet shader keeps its cutout test. |
| `JAXE_AMD_LOD_FIX=all` | If the same hang persists, extend the RDNA 3 workaround to nine more fade shaders. |
| `JAXE_AMD_LOD_FIX=1` | The original Windows AMD experiment skips fading in three shaders, including cables. |

Both RDNA 3 modes use the detected adapter (including RDNA 3.5), keep the cable fade and turn off conservative rasterization for one cable draw type. The indirect mesh guard stays at your chosen setting. Custom shaders take precedence.

Look for `LOD dither disabled` in the log (`6590393ed93ff071` for the dive). Check for abrupt detail changes, overlapping objects and thinner cables while moving. If it hangs again, enable **Crash data** before repeating the same route, then use **Tools → Save Logs**. Note where it happened and which setting you used. Set `JAXE_AMD_LOD_FIX=0` and restart to restore the original fades and cable rendering. Remove the switch to return to automatic selection. No shader cache reset is needed.

The launcher defaults **Indirect mesh dispatch guard** to **Profile**. On RX 7900 XT and XTX the current engine checks three shader pairs reported in [Log Jam and Waxman Island hangs](https://github.com/JaxeMaster/Jaxe/issues/158). Other GPUs keep the guard off under Profile. Saved choices take precedence, so select Profile if you previously saved Off. Restart after changing it. The guard may discard invalid draws or cost FPS. A hang was also reported with full checks enabled. Look for `indirect mesh guard recorded` and `Reported` in the log. For a direct launch set `JAXE_GUARD_MESH_INDIRECT=reported`. An explicit override wins over the launcher choice. Use 0 to disable or 1 for full checks.

### Testing a missing red dot on AMD

The current engine automatically tries the known red-dot sights on Windows when the active GPU is an AMD RX 6000, 7000 or 9000 running Wave64. Leave wave width and AMD crash protection on **Auto**. The older **RX 6000 build** does not include this change.

If the dot is missing, choose **Newest**, reset both reticle overrides in **Fixes**, remove any custom `JAXE_AMD_LEAVE_OUT` list and restart. The legacy native fix disables automatic sights. In the log, check `RET-B: reticle relay selection` for `mode=Extended`. While aiming, look for `RET-B: bounded alternative reticle draw` with `recorded=true` for both Color and Mask on the same mesh.

To compare the same weapon and sight with the relay off, set `JAXE_ASTRA_RETICLE_RELAY=0` in **System → Diagnostics → Advanced switches** and restart. Use `standard` for the original RX 9000 pair only. Removing the switch or setting it to `auto`, `1` or `extended` restores automatic selection after a restart.

### Report a bug

1. [Check existing issues](https://github.com/JaxeMaster/Jaxe/issues) or [choose a bug report or feature request](https://github.com/JaxeMaster/Jaxe/issues/new/choose). For a bug, include your Jaxe version, CPU, RAM, GPU, VRAM, driver and steps to reproduce.
2. Use **Tools → Copy Launch Info** for the profile, resolution, upscaler and switches. Mention active mods and frame generation. For stutters, attach a **Shift + 2** capture of the full F1 panel.
3. **Tools → Save Logs** saves a full ZIP to your desktop. For large logs, attach the smaller `jaxe-share-*.zip` if available. Review it for private information first. Enable **System → Crash data** or **Debug mode** only when collecting additional diagnostics.

If you send a crash report after updating, the report uses the release and profile recorded when you started that run. It includes the engine hash, launch mode and UTC start time when available. Older runs can show an unknown release. The launcher version that sent the report can differ from the version you played.

If your bug has the `needs-logs` label, you can attach the reviewed ZIP to the original report or a follow-up comment on GitHub. The label clears automatically when the workflow recognizes your upload.

#### Reading a GPU stall report

If the game freezes and then exits, find the first `stall: no frame begun` line in the matching run's error log. A `RelayDeviceCheck` entry shows how long the relay has been inside `GetDeviceRemovedReason` when sampled. Zero queued flights can still mean the relay is working on a batch. Compare its landing targets with the fence values recorded just before landing.

`UINT64_MAX` is a device removal signal. If the driver returns an error, the relay logs its code before collecting the longer GPU report. A fence wait ending by itself does not establish that frames resumed. Include the action immediately before the freeze when reporting it.

#### Reading a stutter or late texture report

The full **F1** panel can plot VRAM use against its budget and the fraction of storage batches still pending on their first check. **F10 → HUD** toggles this history. It holds 120 samples taken at half-second intervals while the panel updates.

On Windows, **F10 → HUD → Drive load** controls the active-time bars in full **F1**. **Game disk** and **Cache disk** show the physical drives holding the game and decoded cache. **Shared disk** means both use the same device. The percentage includes reads and writes by all programs. A dash means the reading is unavailable.

Press **Ctrl+F1** when something loads late, then use **Tools → Save Logs**. Around the mark, check `game_disk_busy_pct` and `cache_disk_busy_pct` in **hardware sample** and **drive sample** lines. Jaxe samples about once per second while frames arrive, even with F1 hidden. `disk_interval_ms` shows how long the sample covers, including gaps between frames. On a shared drive the two fields describe the same activity.

Look for sustained high activity together with rising `disk_ms_per_read` and `disk_read_queue` for the affected drive. Compare those times with file reads or cache work in **slow storage request**. If reads stay quick while queue or decode time grows, investigate those stages first. A busy drive alone cannot identify the cause, and a quiet sample can miss a short stall.

The **storage demand** line gives peak submit lock wait and hold times in microseconds. The arrays show low, normal and high queue priorities in that order. Each status counts once, even if the game polls it repeatedly. `bcpack_batches` counts checked batches containing compressed texture work. `bcpack_pending` counts those still pending at the first check. `bcpack_pending_age_max_us` measures the longest time from enqueuing a status to that first pending check. A mixed batch can also wait on reads or other work. Compare **storage slow** and **storage waits** around the same hitch before blaming texture decoding. A pending check alone cannot show when a texture became visible.

The game log records the processor, memory speeds reported by firmware, and the drives holding the game and decoded cache. On Windows, `storage device` includes the model, bus, a media hint based on seek penalty, and the current NVMe PCIe link and startup temperature when available. A shared drive is identified once. Some controllers and virtual or spanned drives hide those details.

On Windows, look for `host GPU` in **Tools → Save Logs**. For example, `pcie_current=Gen3x8 pcie_max=Gen5x16` means the rendering adapter reported PCIe 3.0 with eight lanes at startup and a maximum of PCIe 5.0 with sixteen lanes. Power saving can change the active link speed. An unavailable speed or lane count leaves that reading `unknown`.

- **hardware sample** appears about every five seconds during play and near reported frame spikes. Compare Jaxe's CPU share and private memory with system load, available RAM, commit use and limit, and page reads. Private memory uses the private working set where available and falls back to private bytes. Look for changes in CPU performance limits, clocks, temperatures, foreground state and disk read latency or queue length. Each disk includes traffic from all programs on it.
- **slow storage request** shows one slow worker request of at least 100 ms per reporting interval when available. Compare queue, source read, decode, cache and remaining worker time. Check the source first. A memory copy can also have a read time. File reads include OS and scheduling delays.
- **storage waits** still measures the interval from submission to status completion. A status may wait for several requests. Its maximum can differ from the sampled request. To compare runs, repeat the same route in focus with settings and caches unchanged.

Missing readings are unknown. Look for `cpu_c=` in **hardware sample** lines even when F1 is hidden. `hwinfo_thermal_limit` summarizes recognized thermal flags across sensors, which can include other adapters. These samples alone cannot confirm undervolting, cooling problems, or a particular app's memory use.

The additional diagnostics omit app lists, drive serial numbers and paths. The compact sharing ZIP keeps up to five recognized hardware lines from the start of a long log. Review the rest of the logs before sharing. To disable the additional lines, set `JAXE_HARDWARE_LOG=0` in the launcher's Advanced switches and restart. Remove it to restore logging.

## Building from source

On Windows x64, install Rust through rustup, the MSVC C++ build tools and the Windows SDK with the DirectX Shader Compiler (`dxc`). [rust-toolchain.toml](rust-toolchain.toml) pins the Rust toolchain. Run these commands from the repository root.

```powershell
cargo build --locked --release -p jaxe
cargo test --locked -p jaxe-core -p jaxe-gpu --lib
```

The build produces the engine and CLI at `target\release\jaxe.exe`. For the complete playable package with the [PowerShell launcher](release/jaxe.ps1), use the [release ZIP](https://github.com/JaxeMaster/Jaxe/releases/latest).

Run the launcher from source with `powershell -NoProfile -STA -File release\jaxe.ps1`. Keep
[`release\launcher\`](release/launcher) beside it for the WPF layout, navigation, settings rows,
optional Discord integration and translations.

For a release, generate the single, readable script from the repository root with
`powershell -NoProfile -File tools\Export-Launcher.ps1 -OutputPath .\jaxe.ps1`.
Place that generated script beside `bin\` in the package. Run the exporter again after editing the sources.

For story hotkeys, [build the Quicksave mod](tools/quicksave/README.md) separately and include both the DLL and its corresponding source in the package.

For every Windows package, include `jaxe Launcher.cmd` beside the exported `jaxe.ps1`.
Omit `jaxe Launcher.exe` while [#536](https://github.com/JaxeMaster/Jaxe/issues/536) is under investigation.
Follow the [managed Kerosene build instructions](release/kerosene-patched/README.md) to stage its matching menu, patch and notices.

Check the final ZIP against its tag, for example
`python -B tools/check_release_zip.py jaxe-v2026.12.24.2.zip --tag v2026.12.24.2`.
Use the same check for NVIDIA 4 GB prereleases with `--tag nvidia-v<version>`.
The check compares the tag, ZIP name and extracted `version.txt`, then verifies the
launcher, engine, D3D12 runtime and shader layout. Run it on Linux too to catch
packaging differences between platforms.

Before publishing each patch, [scan the final download](docs/release-scans.md).
Review every detection and disclose the results. A documented false positive does not block publication. Keep the release in draft for credible threats or incomplete checks.
Include the VirusTotal report link, dated results, SHA-256 and a PNG summary when available.
Leave the repository README and engineering guides out of the playable ZIP. Keep third-party notices, licenses and the required Quicksave source and build instructions.

[CPU and storage](docs/cpu.md) · [RDNA 4 rendering](docs/rdna4-rendering.md) · [Findings from Linux](docs/linux-findings.md) · [Replacement shaders](shaders/replace/README.md) · [GPU captures](tools/gpu-capture.md) · [Launcher executable](tools/launcher-exe/README.md)

## Reviewing pull requests

Open the source checkout in Codex and say `process prs`. The [PR review skill](.agents/skills/jaxe-process-prs/SKILL.md) ranks open performance PRs, including drafts, by potential out of 10. It checks the measurements and gives each change a separate merge verdict. Try `process prs, read-only, no tests` for a report using existing evidence, or `process launcher PRs` to change the scope. GitHub writes require separate authorization.

## Credits and licensing

[SavageCore's Quicksave](https://github.com/SavageCore/larp-quicksave/tree/206a8778272f4009e3b634ab2e6b232111833f04) and the Jaxe adaptation use GPL-3.0-or-later. Packages with the mod include its license, source and build instructions under `licenses/quicksave`.

Jaxe is a modified version of GPL-3.0 code distributed under the [GNU GPL v3.0 or later](LICENSE). Third-party components retain their own licences, including Intel XeSS, AMD FidelityFX, OptiScaler and the mod menus.

- **NVIDIA mesh shader warmup** draws on [VODKA](https://git.vodka.build/skuza/vodka/releases/tag/v0.9.0). `skuza-oss` added [memory checks before preloading](https://git.vodka.build/skuza/vodka/commit/7240810e0fadaf8247d2bd959f243448bcc8fce9) and `skuzadev` [delayed optional work while keeping requested jobs eligible](https://git.vodka.build/skuza/vodka/commit/0585b4086b34ce767e0e2e16274ddab240ceba9a). Jaxe uses its own [512 MiB per compile estimate](crates/jaxe-gpu/src/pipeline/compile.rs) to decide when to wait for the first draw.
- **Local radio** uses [Symphonia](https://crates.io/crates/symphonia/0.6.1) under [MPL 2.0](https://www.mozilla.org/MPL/2.0/). The [GTA6-FM](https://github.com/mastersword64/GTA6-FM) and [Custom Radio](https://github.com/kunaiss/GTA-6-Custom-Radio-Station) projects documented the wheel layout. Jaxe uses its own implementation.
- **Texture streaming** uses Sergey Aksenov’s [fast-bcpack](https://github.com/SergeAx/fast-bcpack), based on Ahmet Dedeler’s [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs). See the [decoder notices](release/fast-bcpack-notices.md).
- **Ultrawide support** integrates [VI-Ultrawide by PicaroDL](crates/jaxe-ultrawide/README.md) under the MIT licence.
- **PS5 Pro graphics** use the preset selector identified by Hufflez and documented in [PengVIn](https://git.gtahub.st/Panzanella/PengVIn/src/commit/709744f53c56551fbba6647fec31e7b763bd25b0/crates/pengvin-game/src/console_preset.rs) and [VIne-xmem](https://git.gtahub.st/Wellearned/VIne-xmem/src/commit/75244757e6ed9692b555bcf55261f839f03e1c36/crates/victory-loader/src/console_preset.rs).

### Community mods

These mods belong to their authors, and Jaxe does not change them. Prone Firing comes with Jaxe, with its license and source link in `preinstalled`. The launcher downloads the others from their authors' own GitHub releases when you install them. Please report a problem in a mod to its author.

| Mod | Author | License |
| --- | --- | --- |
| [Prone Firing](https://github.com/StuartVoid/prone-firing) | StuartVoid, from the prone work by [Zyder](https://github.com/Zyder99/worldsmith-prone-firing) and worldsmith by [worldsmithh](https://github.com/worldsmithh/WorldSmithTrainerVI) | GPL-3.0-or-later |
| [VI Emotes](https://github.com/skicarver522/VI-Emotes) | skicarver522 | MIT |
| [The Contractor by ZazaTsar](https://github.com/ZazaTsar/the-contractor) | ZazaTsar | GPL-3.0 with additional terms |
| [Protagonist Swap](https://github.com/Sweet-Victory/protagonist-swap-mod) | Sweet-Victory | GPL-3.0 |
| [Leonida Exchange](https://github.com/Geovannisz/leonida-exchange) | Geovannisz | MIT |
| [PandaMart](https://github.com/Leering/PandaMart) | Leering and contributors | See its [notices](https://github.com/Leering/PandaMart/blob/HEAD/PandaMartDLL/NOTICE.txt) |
| [ViceNet](https://github.com/trevaun23/ViceNET) | trevaun23 | MIT |
| [Vice Hustling](https://github.com/Sylvester404/VICEHUSTLING) | sylvester | CC BY-NC 4.0 |
| [ViceGarage suite](https://github.com/vicegarage/vicegarage) | vicegarage | MIT |

### AMD-NR

[AMDNR (Adaptive Motion & Depth Neural Renderer)](https://github.com/3zwr1/AMD-NR---OptiScaler) is an independent GPL-3.0 community project. All credit goes to its author, **3z**. Jaxe’s developers did not write or bundle AMDNR. When requested, the launcher downloads it unchanged from the author’s GitHub releases.

Neither project is responsible for the other or for what players run with either. Please direct AMDNR questions, bugs and support requests to [its own project page](https://github.com/3zwr1/AMD-NR---OptiScaler).

Neither project is affiliated with or endorsed by AMD, NVIDIA or Intel. AMD, Radeon, FSR and other names are trademarks of their respective owners and identify the hardware and features discussed here.

[Back to quick start](#quick-start)
