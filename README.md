<picture>
  <source media="(max-width: 600px)" srcset="docs/jaxe-narrow.svg">
  <img src="docs/jaxe-coast.svg" width="100%" alt="Jaxe — Xbox Series compatibility layer. The exit for Affordable Housing is closed.">
</picture>

<p align="center">
  <strong><a href="https://github.com/JaxeMaster/Jaxe/releases/latest">↓ Download for Windows x64</a></strong> &nbsp;·&nbsp;
  <a href="https://github.com/JaxeMaster/Jaxe/tree/linux/linux#readme">Linux / Vulkan</a> &nbsp;·&nbsp;
  <a href="https://github.com/JaxeMaster/Jaxe/releases">Release notes</a> &nbsp;·&nbsp;
  <a href="https://github.com/JaxeMaster/Jaxe/issues">Issues</a>
</p>

## Quick start

1. Extract `jaxe-v*.zip` into a new folder. Run `jaxe Launcher.cmd`.
2. Choose your game folder. Look for `MicrosoftGame.Config` and the game’s `.exe`.
3. Use the **Detected** profile and press **Play**.

---

<p align="center">
  <a href="#controls">Controls</a> &nbsp;·&nbsp;
  <a href="#launcher-settings">Graphics</a> &nbsp;·&nbsp;
  <a href="#saves-and-backups">Saves</a> &nbsp;·&nbsp;
  <a href="#troubleshooting">Troubleshooting</a> &nbsp;·&nbsp;
  <a href="#building-from-source">Build from source</a> &nbsp;·&nbsp;
  <a href="#credits-and-licensing">Credits &amp; license</a>
</p>

<details>
<summary><strong>Full guide</strong></summary>

**Jaxe runs compatible Xbox Series games on PC.** The Windows launcher detects your hardware and suggests a starting profile, with tuning for Radeon RX 6000, 7000 and 9000 cards. You supply the game.

On Windows, [Intel GPU compatibility](docs/intel-gpu.md) follows the graphics device Jaxe selects. The guide covers automatic settings, B-series diagnostics and rollback.

This guide follows `main`. Some options may appear here before they ship. See the [release notes](https://github.com/JaxeMaster/Jaxe/releases) for your version of Jaxe.

Under **Assets**, choose the [Windows package](https://github.com/JaxeMaster/Jaxe/releases/latest) named `jaxe-v*.zip`. It includes the launcher and the optional RADV driver. Skip `radv-sources.zip` and the **Source code** archives. Extract the entire ZIP into a writable folder and keep `bin\` beside `jaxe.ps1`.

Use **Choose game folder** to select your game. If Jaxe can’t identify your GPU, choose a profile manually. Check **Launch with** at the bottom before you press **Play**.

Allow extra time on first launch and after driver updates. [Compiling shaders in advance](#shaders) is optional.

**On Linux?** Follow the [native Vulkan guide](https://github.com/JaxeMaster/Jaxe/tree/linux/linux#readme). Choose the newest **(Linux)** entry in [Linux releases](https://github.com/JaxeMaster/Jaxe/releases?q=linux&expanded=true) and download `jaxe-linux-*.tar.xz`. You can run it without Wine or Proton.

<details>
<summary>Verify the Windows download or troubleshoot a blocked shortcut</summary>

In PowerShell, run `Get-FileHash .\jaxe-v*.zip` in your download folder. Compare the SHA-256
for your ZIP with the matching entry in `SHA256SUMS.txt` from the same release.
The **Virus scan** section of the release notes links to VirusTotal. The dated image captures the results at the time of the scan.

If an older update or desktop shortcut still opens `jaxe Launcher.exe`, start `jaxe Launcher.cmd` from a fresh release folder. Keep blocked files quarantined. For a [launcher report](https://github.com/JaxeMaster/Jaxe/issues/536), include the version, exact detection name and affected filename without personal paths. If Windows blocked an optional mod, include its name and version too.

</details>

## A lap around Jaxe

| [![Play showing the game folder picker and detected hardware](docs/launcher.png)](docs/launcher.png) | [![Graphics showing console profiles, camera FOV and HDR](docs/graphics.png)](docs/graphics.png) | [![Tools showing save profiles, imports and backups](docs/tools.png)](docs/tools.png) |
| :--- | :--- | :--- |
| **01　Play** · Look for the green **Detected** card. Save up to five setups to compare later. | **02　Graphics** · Pick a console preset, widen the camera or dial in HDR. | **03　Tools** · Copy your progress into a new profile before a big decision. |

*Windows launcher · [v2026.12.27.2](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.27.2) · RX 9070 XT · Select a render to see it full size.*

**Take the scenic route.** Press <kbd>F10</kbd> and set up **Picture**. Save two looks under **Controls → Graphics profiles**. Name them *Drive* and *Photo*. Press **LB + RB + View** to open Quick and load a look, then press <kbd>Print Screen</kbd> to save a full-resolution PNG.

**Find the corner that costs you frames.** Press <kbd>Ctrl</kbd> + <kbd>F1</kbd> when you feel a hitch. Then [bookmark that intersection](#benchmark-a-favorite-spot) for your next benchmark.

**Make the next run yours.** Add a [custom radio station](#mods-and-multiplayer), set your mod order or join a FasterMP server. Moving PCs? [Export your setup and story progress separately](#move-to-another-pc).

## Guide

| Play | Tune | Maintain |
| --- | --- | --- |
| [Controls & shortcuts](#controls) | [Launcher settings](#launcher-settings) | [Saves & backups](#saves-and-backups) |
| [Mods & multiplayer](#mods-and-multiplayer) | [Neural rendering](#neural-rendering) | [Updates](#updates) |
| [Benchmarks](#benchmark-a-favorite-spot) | [Shaders](#shaders) | [Troubleshooting](#troubleshooting) |
| [Gameplay fixes](docs/script-fixes.md) | [RADV on Windows](tools/radv-windows/README.md#choose-a-driver) | [Thank you](THANKS.md) |
| [Report a bug](#report-a-bug) | [Performance overlay & stutters](#performance-and-stutters) | [Build from source](#building-from-source) |

## Controls

### In-game settings

Press **F10** on the keyboard or press **View + Menu** on a controller. Use **Tab** or the bumpers to change pages, the arrows or D-pad to move, **Enter** or **A** to confirm and **Esc** or **B** to go back.

**LB + RB + View** opens **Quick** directly. Load a saved picture preset, [bookmark a scene](#benchmark-a-favorite-spot) or check your session and lifetime playtime. Quick also shows the achievement IDs the game has reported locally. These records stay on this PC.

<details>
<summary>Save labels, camera controls, picture presets and HUD layout</summary>

- **Label a save slot.** When native labels are available, highlight a manual save in **Load** and press **F2**. This works by default. Check the slot ID and title, then type up to 16 letters, numbers, spaces or underscores. **Enter** saves the label, **Esc** cancels, and saving an empty label clears it. Reopen Load to see the name alongside the mission title. Labels follow the slot across overwrites. Jaxe keeps them in `slot-labels.ini` beside `settings.ini`. To turn off native labels, set `JAXE_NATIVE_SAVE_LABELS=0` and restart. You can still use **F10 → Controls → Save slot labels**, press **Enter**, select a slot with the arrows and press **F2**.
- **Adjust the field of view.** In **Picture → Camera field of view**, drag the bar or press **Enter** and use the arrows. **Enter** saves and **Esc** cancels. The range is 0.80× to 2.00× in 0.05× steps. For live preview where supported, start the game with an explicit scale such as 1.00×. **Delete** outside edit mode restores the ultrawide default.
- **Quit from the pause menu.** Choose **Quit to Desktop** in place of Store. Release the selection button, then press **Enter** or **A** to quit, or **Esc** or **B** to stay. Set `JAXE_STORE_QUIT=0` to keep Store.
- **Save a look.** Set up the **Picture** page, then open **Controls → Graphics profiles** and save to one of three slots. Highlight a saved slot, press **F2** to name it and **Enter** to confirm. Try a preset for driving and another for screenshots. Saving over a slot keeps its name.
- **Arrange the overlay.** Under **HUD**, select a readout. Use **Ctrl+arrows** to move it in 5% steps, **Ctrl+plus/minus** to resize it from 50% to 200% and **Ctrl+Home** to dock it. The full and compact panels remember the layout in `hud.ini`. The strip and FPS-only modes have fixed layouts.
- **Find a setting.** Press **Ctrl+F**, type a word or setting key and press **F3** for the next match. **Enter** ends the search on that row. **Ctrl+Backspace** asks to reset the current page. **Esc** cancels. Searches and preset names accept up to 16 Latin letters, digits, spaces or underscores.
- **Undo one change.** On **Picture** and **Untested**, press **Delete** to return the highlighted setting to its default. The card beside the list explains the setting, when it applies and its default.
- **Prefer solid panels?** The menu and the F1 panels are frosted glass over the game. Set `JAXE_OVERLAY_GLASS=0` to draw them solid.

</details>

### Keyboard shortcuts

In the launcher, <kbd>Ctrl</kbd> + <kbd>F</kbd> searches all settings and <kbd>F5</kbd> starts the game.

In **System → Diagnostics → Advanced switches**, open the switch list and type part of a name or description to filter it. **Copy Extra** copies your full set of manual overrides even when the list is filtered. Paste it back into the field to restore it. Keep this text private if it contains local paths or other sensitive values. Automatic settings and the internal input script are excluded.

| Default key | In the game |
| --- | --- |
| <kbd>F10</kbd> | Open the in-game settings, including Quick, Picture, HUD and Controls. |
| <kbd>F1</kbd> | Cycle through full stats, compact stats, the one-line strip, transparent FPS and hidden. |
| <kbd>Ctrl</kbd> + <kbd>F1</kbd> | Mark a problem in the run log, even with the performance panel hidden. |
| <kbd>Shift</kbd> + <kbd>2</kbd> | Copy the current frame to the clipboard, including visible panels. |
| <kbd>Print Screen</kbd> | Save a full-resolution PNG to `screenshots` in the launcher directory. Enabled by default while the game has focus. Set `JAXE_SCREENSHOTS` to choose another folder. Photos saved in Photo Mode go there too. |
| <kbd>V</kbd> | Cycle camera distances. Tap once in first person to return to third person. |
| <kbd>F8</kbd> | With native mouse controls, cycle driving camera auto-centering through Auto, Off and On. The new mode appears for two seconds. |
| <kbd>F11</kbd> | Toggle mouse capture. |
| <kbd>Alt</kbd> + <kbd>Enter</kbd> | Switch between windowed and fullscreen. |
| <kbd>Insert</kbd> | Open VISE in single-player. [Custom bindings](#mods-and-multiplayer) take priority. |
| <kbd>F5</kbd> | Request a story autosave with [Quicksave](#mods-and-multiplayer). |
| <kbd>F6</kbd> | Reload the active story slot. Unsaved progress is lost. |
| <kbd>F7</kbd> | Open the FasterMP server browser in free roam. |
| <kbd>F12</kbd> | Open the managed Kerosene menu with its default binding. |
| <kbd>Home</kbd> | Open the AMD-NR or OptiScaler menu when active. |

**F10 → Picture → First-person view** shows the current camera. Open the row to edit the saved choice. Confirm **Off** or **Default (Off)** to leave first person, even if that choice was already saved. If a mod keeps forcing first person, turn it off in the mod too.

**F10 → Picture → Camera** lets you set separate fields of view on foot, in vehicles and in first person. First person takes precedence in a vehicle. Leave a slider on Auto to inherit the global field of view. If the menu shows a restart is needed, save your choice and restart once to enable live preview. Drag or use the arrow keys, press Enter to save or Esc to cancel.

**Vehicle camera height** adjusts the third-person view from −0.30 to +0.50 m. Return to zero if the view clips through a roof. Built-in ultrawide output keeps the vertical field of view stable. If you previously halved `fov_scale` in `uw-options.ini` for 32:9, remove that workaround to check the new framing.

**F10 → Controls → Vehicle auto-center** sets how the driving camera follows turns. Auto ignores small idle mouse movements and resumes native follow after 1.5 seconds by default. Change **Vehicle follow delay** under **Picture → Camera** from 0 to 3 seconds. On leaves follow to the game. Off keeps manual control.

### Controllers and key bindings

**DualSense** adaptive triggers are enabled automatically with the native PlayStation
controller path. Connect the controller before starting the game so the launcher
can select that path. Set `JAXE_DS_TRIGGER_STRENGTH` to `strong`, `medium`, `weak`
or `off` to adjust the resistance. Use USB for the controller's audio haptics.

Under **Controls**, choose **Auto** to mix mouse, keyboard and controller, or select **Steam Controller Support**. Leave **Button icons** on **Auto** or choose **Keyboard**, **PlayStation** or **Xbox**. Adjust layout, vibration and dead zones in **F10 → Pad**.

Leave **F10 → Controls → Menu & map mouse** on to hover and click in menus and to drag and zoom the map. The Windows pointer hides while the map reticle follows your mouse and returns when you go back to the pause menu.

For Steam Link, run Steam and select **Steam Controller Support**. Look for **Game Controls** in the touch layout editor. If you only see **Spacewar Ship Controls**, check the same run’s `.log.err` for `requested GameControls`, missing actions or `trying SDL/XInput`. The request shows what Jaxe asked Steam to activate. The phone may still show a different layout.

If a mission uses driving controls when you need to shoot on foot, open **F10 → Controls** and bind **On-foot controls (hold)** to an unused key. Hold it to aim and fire with your on-foot bindings. Release it to drive again. This only changes keyboard and mouse controls in a driver seat. It starts unbound. Before switching to an older build, clear it with Delete while rebinding so the older build can read `bindings.ini`.

For the mechanic's rev gauge, hold **W** to start the engine. Once the gauge appears, use **W** (throttle) to raise the revs and **S** (brake) to lower them. Tap for a small step or hold for a gradual change. Release both keys to keep the current level. The prompt shows your bound keys.

Under **F10 → Controls → Light RT start**, choose the throttle for each new press of **O** while driving (5% to 100%, default 50%). For example, choose **25%** to start at quarter throttle. At the rev gauge, hold **O** to override the W/S level and release it to resume that level.

While holding **O**, tap **9** to lower the throttle or **0** to raise it by two percentage points. Hold either number for a gradual change. Release the number to keep the current pressure. In ordinary driving, **W** alone gives full throttle. On foot, **O** still starts at 50% RT. Reset the driving value to 50% before going back to an older Jaxe that rejects unknown bindings. You can rebind these keys under **F10 → Controls → Light RT**.

In the door snap gun, in the garage door, safe and truck trunk break-ins and when starting a car without its key, the mouse steers the puzzle's stick by itself, with no key held. The prompt shows a mouse in place of the keys. WASD still works in the snap gun, and holding the **Mouse -> Right stick** key (Alt by default) still works in the others. When hacking a car takes both sticks, WASD moves the left one and the mouse the right one. This follows the game's own controls and is not a setting.

Jaxe keeps up to eight short keyboard presses for 100 ms so a tap between input polls can still reach the game. A held key keeps its usual behavior. Switching focus clears the pending taps. System shortcuts, modifiers and function keys use their regular input path.

In **F10 → Controls**, highlight an action to see which other actions share its keys. The hints skip intentional default overlaps and separate driving and aircraft contexts. Press **Home** before entering rebind mode to restore just the highlighted action.

Use **Tools → Export Bindings** to create a portable `.ini` file. With the game closed, **Import Bindings** checks the file and backs up the active controls beside the original before replacing them. The same operations are available from the launcher folder with `.\bin\jaxe.exe bindings controls.ini` and `.\bin\jaxe.exe bindings --import controls.ini`. The active file follows `JAXE_MNK_BINDINGS`, then an existing `bindings.ini` beside the engine, then `%LOCALAPPDATA%\jaxe\bindings.ini`.

## Launcher settings

| Page | What you can change |
| --- | --- |
| **Play** | Check the detected GPU profile, compare runs and save up to five setups. |
| **Graphics** | Select a graphics driver and a Series X, Series S or PS5 Pro profile. Set resolution, camera FOV, ultrawide output, HDR, V-Sync, frame caps, upscaling, native TAA and memory options. |
| **Detail** | Adjust traffic, crowds, draw distance, textures, ray-traced shadows, weather and [lens effects](docs/lighting/lens-effects.md). [Fast simulation](docs/fast-simulation.md) defaults to **Work batches** in single-player. Saved choices still apply. |
| **Frame generation** | **Off** by default. Choose FSR 2×, [NoExcuse-FG](#noexcuse-fg-experimental), XeSS 2×–4×, XeSS 5×–6× via AMD-NR, native ANR 2×–6× or ANR 2×–4× via OptiScaler, depending on hardware and installed components. Adjust pacing, target FPS and AMD Anti-Lag 2. |
| **Neural Rendering** | Choose [Native Mochi or AMD-NR](#neural-rendering) and manage optional components. |
| **Frame warp** | Update camera turns just before display while keeping the HUD still. Enable **With frame generation** to combine the two. |
| **Controls** | Mix keyboard, mouse and controller input, switch button icons or enable Steam Controller Support. |
| **Mods** | Configure VISE, Kerosene, the mods folder and [FasterMP](#mods-and-multiplayer). |
| **System** | Change language, theme, UI scale, window mode, startup screens, F1 startup and position, shader workers, [automatic hardware support](docs/hardware-support.md) and diagnostics. |
| **Tools** | [Move your setup](#move-to-another-pc), manage saves and shaders, collect logs or switch versions. |
| **Fixes** | Try [Radeon flicker protection](#testing-radeon-lighting-and-shadow-flicker) for one game before saving a change. |
| **Changelog** | Read about launcher changes. |

**Play → Quick setup** can detect a profile, tune settings toward a target frame rate or run a [benchmark](#benchmark-a-favorite-spot). **Detect now** asks before resetting overrides. Save your current setup first if you want to compare.

**Play → Saved setups** stores up to five launcher configurations. Use them to switch several options together before launch. The three **F10** presets cover the **Picture** page and can be loaded while playing.

To name a saved setup, double-click its label under **Play → Saved setups** or tab to the label and press **F2**. Press **Enter** to save or **Esc** to cancel. Saving new settings to that slot keeps the name. Clear the name to bring back the numbered label.

### Display and lighting

**Graphics → Picture → Graphics driver** defaults to **DX12**. On AMD GPUs, you can select [**RADV (Experimental)**](tools/radv-windows/README.md#choose-a-driver) and press **Play**. RADV uses the newest engine and prepares its own pipelines on first launch. Check **GPU Driver** in **F1**. To use your previous engine choice again, select **DX12 (Default)** and relaunch.

- **Match the desktop.** Choose **System → Theme → Windows** to follow your Windows light or dark setting. In-game overlays stay dark.
- **Leave room for variable refresh.** On supported displays Jaxe targets 3 FPS below the refresh rate, so a 144 Hz display gets a 141 FPS ceiling. V-Sync, frame generation and drive benchmarks bypass it. To disable it, set `JAXE_VRR_HZ=0` in **System → Diagnostics → Advanced switches** and restart.
- **Adjust contact lighting.** With ray tracing off, contact lighting defaults to **Medium**. Set `JAXE_NO_RT_LIGHTING` to `low` or `high` to change the quality, or `0` to disable it. Restart the game.
- **Tune bright lights.** Under [**Detail → Lighting & effects → Lens effects**](docs/lighting/lens-effects.md), **Focused** is the default. It softens starbursts, suppresses colored lens ghosts and limits bloom. For a different look, try **Soft** or **Custom**. Restart after changing presets. To restore the original effects, choose **Native** and set **F10 → Picture → Lens flare intensity** to **100%**.

Under **System → Window**, **Fullscreen** and **Borderless** both cover the monitor without changing its display mode. Choose **Windowed** for a framed window. Press **Alt+Enter** to switch back and forth.

**Graphics → Resolution** sets the game's output size. The game can still supply a 4K interface layer. Jaxe normally limits the combined picture to the monitor size and scales it to the window. A 4K buffer in a log alone doesn't tell you the resolution of the 3D scene.

Under **Graphics → Frame rate**, set separate caps for gameplay, pause menus, loading screens and background play. Pause and loading each default to **60 FPS**. Choose **Off** to follow the gameplay cap. Loading covers preload and the wait for the local player where supported. A stricter background limit still applies.

Where supported, open **Detail → Lighting and shadows**. Set **Shadow distance** to **Low** to shorten distant shadows, or limit **Sun cascades** to **1**, **2** or **3**. Each setting defaults to **Auto**, which keeps the game’s value. Restart to apply changes.

### Launch profiles and recovery

**Graphics → Automatic profiles** starts on **Classic**. Existing setups keep their saved choice. Choose **Updated** to try hardware-based resolution, detail and frame cap rules. You can switch back at any time. Both modes keep manual settings.

**Play → [Review settings](docs/hardware-advice.md)** flags selected settings that could strain memory or conflict with each other. Expand the panel to see the reason and proposed change. Apply one suggestion, apply all, dismiss the advice or launch as usual. **Last session** can also show recorded VRAM use alongside the budget at that moment.

**Profile** lets Jaxe choose a value for each setting. Point at a setting in **Graphics** or **Detail** to see its value under **Now** in the sidebar, or in the tooltip if you hide the sidebar. For example, Shadows can show **Medium** while Texture streaming shows **Low**. **Game default** means the game chooses that value.

Saved setups and exported settings remember this choice. Older saved setups and complete exports load with **Classic**. Under **Play**, a green **Detected** card shows the GPU profile. Jaxe disables unrelated cards and hides **Other** when it recognizes your GPU. Old **Other** selections return to Auto without resetting individual settings. If detection fails, manual cards remain available and picking one resets settings that offer **Profile**.

For troubleshooting, **System → Diagnostics → Generic GPU profile (advanced)** temporarily bypasses the detected profile. Hardware safety checks still apply. The switch stays on this PC across restarts and is excluded from saved slots and exports. Switch it off to resume detection. Keep a copy under **Play → Saved setups** or use **Tools → Export Settings** and **Import Settings**. Export Settings omits local paths. To move between installations on this PC, choose **Local Settings Backup**. Keep the file private because it includes your game folder path. **Import Settings** shows that path and asks before using it. Choose No to keep your current folder.

- **Tools → Preview Launch** shows the resolved command, game hash, save profile, settings and engine switches. Review which advanced values were applied or overridden. Setup, including package checks, happens before this preview. Cancel to leave the game settings file unchanged and skip launch. For an estimate before device and package checks, run `.\jaxe.ps1 -NoGui -PreviewLaunch`.
- **Tools → Resume Previous Launch** previews the last regular Play choices for one run with a separate in-game settings file. It keeps your current choices and checks the game, engine, GPU, cache, save profile and advanced overrides. If those changed, use Play again. This restores settings only. Your progress comes from the active save.
- **[Recover after a failed launch or GPU hang](#launch-recovery).** Keep the launcher open during **Play**. After a startup failure, Jaxe can offer your last working graphics settings. After a GPU hang, it can offer a single run at 30 FPS. Both leave your saved settings intact.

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

**Profile** and **FSR** use stock FSR even when an Exact pack is installed. For offline play, choose [INT8 Exact, FP8 Exact or NoExcuse-SR](docs/native-fsr-exact.md) under **Graphics → Upscaling → Upscaler** and restart. Each requires a separate compatible installation. Choose **FSR** and restart to switch back.

At 1080p on a 1080p desktop, an 8 GB RX 7600 and a 12 GB RX 7700 XT both use FSR Quality. A wider desktop can lower the scale on the lighter tier. Choose a specific **Resolution** or **Upscale quality** under **Graphics** to override it. New automatic selections follow the hardware on restart. Manual settings and changes made in F10 stay in place. If an earlier launcher saved a fixed resolution, set **Resolution → Profile** to let the launcher choose that value again.

On Ryzen PCs with 8–16 logical processors, the current engine starts with CPU balancing enabled. To compare it with the original settings, leave **Shader build threads** on **Auto**, clear **Advanced switches** and run the standard benchmark twice under the same conditions. The launcher [compares both laps](docs/cpu.md) and remembers the result.

</details>

<details>
<summary><strong>Try native Apex Neural Rendering (experimental)</strong></summary>

For offline play, install the [Apex ANR 0.2.1 Windows x64 SDK](https://github.com/apex-compute/ANR/releases/tag/v0.2.1) separately. The default profile is unchanged.

1. With the game closed, extract `anr-sdk-windows-x64-0.2.1.zip`. Its SHA-256 is `3c12d3dc4f47dc25e51aa6de28649857a0b6fe6660cbeb13b7a19b521128e5c5`.
2. Copy the **contents** of the SDK's `bin` folder into a new `bin/anr` folder under Jaxe. You should have `bin/anr/anr.dll` next to the SDK's tables and subfolders. Jaxe checks all files before loading the SDK. The SDK may create `bridge/anr-vkloader.dll` on first use. Jaxe accepts this copy only if it matches the Windows Vulkan loader.
3. Open **Graphics → Upscaling → Upscaler**. Pick **ANR SR (Experimental)** for Super Resolution or **ANR RR (Experimental)** for Ray Reconstruction. Choose **Native** under **Upscale quality** for native-resolution anti-aliasing. Start with frame generation off.
4. For optional frame generation, open **Frame generation** and pick **ANR 2x (Native)** through **ANR 6x (Native)**. The existing **ANR (OptiScaler)** choices use a separate add-on. Avoid combining a native choice with a proxy. Disable any manual OptiScaler installation first.
5. Check **Upscaler** and **Frame gen** separately in the performance overlay. RR uses the scene's material surfaces, with camera data and reflection distances when available. It falls back to SR when it cannot match the surfaces. FSR handles frames ANR cannot upscale. With standalone ANR frame generation, the selected upscaler stays active. Missing native FG leaves the real frames. Image quality and performance still need gameplay testing.

With **Sharpening** set to **Profile**, native ANR SR and RR use 20%. Switching back restores the usual profile strength. Frame generation alone leaves sharpening unchanged. Choose a manual value in the launcher or **F10 → Picture → Upscaler sharpening** to override the profile across upscalers.

To revert, select **FSR** and **Off** for frame generation. You can then remove the separate `bin/anr` folder with the game closed.

</details>

<details>
<summary><strong>Try DittoSR (experimental)</strong></summary>

For offline play, Jaxe can request [Vancete’s DittoSR 0.7.1](https://github.com/Vancete/DittoSR/releases/tag/v0.7.1) through the bundled OptiScaler. **Profile** still uses FSR.

1. Close the game. From `DittoSR.zip`, copy only `DittoSR\build\amd_fidelityfx_dx12.dll` into `bin\OptiScaler\custom\DittoSR\ffx\` under Jaxe. Create the folders if needed. Leave the AMD files in `bin\fsr` alone.
2. Select **Graphics → Upscaling → Upscaler → DittoSR (Experimental)** and choose **Upscale quality**. Start with frame generation off. Press **Play**, then **Home** to check the selected provider. You can enable the DittoSR indicator in its **F7** menu.
3. To switch back, choose **FSR** and restart the game. Jaxe remembers your FSR version and leaves the separately installed DLL in place.

Jaxe checks the DLL against the 0.7.1 release. A missing, different or extra DLL in that folder falls back to regular FSR 3.1. Manual OptiScaler installations, OptiScaler frame generation, AMD-NR and Native Mochi take priority. The launcher skips DittoSR in multiplayer and benchmarks.

</details>

<details>
<summary><strong>VRAM, Radeon profiles and lighting</strong></summary>

- The current engine starts GPU buffer heaps at **8 MiB** on all profiles. Larger requests can use 16 or 32 MiB. If you see more stutter or higher VRAM use, enter `JAXE_CARD_HEAP_MB=0` in **Advanced switches** and restart the game to restore the previous sizing. Remove the entry and restart to return to automatic sizing. The separate legacy RX 6000 executable keeps its own allocator.
- Leave **Graphics → Memory and stability → Memory management** on **Auto** to manage texture streaming against the Windows GPU budget on discrete GPUs. Auto uses the reported VRAM capacity to choose a starting pool and adjusts detail under pressure. The expanded policy is experimental. Below 8 GB, **Play → Series S without frame generation** offers a lower-memory option. Profile keeps Series X until you choose otherwise.
- **Graphics → Memory and stability → Direct geometry uploads** defaults to **On**. On supported hardware this lets Jaxe write streamed geometry directly into video memory. If VRAM use increases, try **Off** and restart.
- The [driving and rendering changes](docs/driving-trials.md) are on by default where supported. During fast drives, Jaxe can request finer textures when there’s enough free video memory. To disable these engine changes together, set `JAXE_DRIVING_TRIALS=0` in **System → Diagnostics → Advanced switches** and restart.
- Choosing **FSR**, **FSR Lite**, **DittoSR**, **ANR SR/RR** or **XeSS** switches incompatible **Native TAA** or **TAA Off** back to **Default**. With frame generation off, choosing either native mode last turns upscaling off.
- With **Series S** and **Upscaler → Game**, choose **1080p** to use the game's built-in FSR4. At other explicit resolutions the newest engine keeps the selected output size and uses the game's temporal upscaler. The separate RX 6000 engine can crash at 936p and 1440p with Jaxe upscaling off and Ultrawide off. Play stops and suggests 1080p or the newest engine for this combination. Jaxe's own FSR and XeSS options remain available.
- For **PS5 Pro**, choose **Graphics → Console profile → PS5 Pro** and restart, or use `--console ps5-pro` with `jaxe run`. Jaxe loads the game's built-in Pro graphics preset, including ray-traced sun, local and distant light shadows, while keeping the Series X hardware model. The older RX 6000 executable falls back to Series X and keeps your choice for the newest engine.
- When you select **PS5 Pro** in the launcher, compatible desktops also get [enhanced reflections, textures and volumetrics](docs/graphics-trials.md#ps5-pro-detail-defaults) automatically. Leave the console on **Profile** to keep automatic console selection. To keep PS5 Pro with standard detail, set `JAXE_PRO_DETAIL=0` in **System → Diagnostics → Advanced switches** and restart.
- Leave **Detail** choices on **Profile** to use the Pro settings. Explicit overrides still apply. The lighter tier keeps its texture and hair memory limits. Resolution, upscaling and frame generation stay independent. Start at 1080p or 1440p because native 4K can run out of graphics memory. To switch back, choose **Profile** and restart.
- On **NVIDIA**, Play enables **Fixes → Low memory during shader setup (NVIDIA)** automatically on the current Windows engine. Below 512 MiB of remaining Windows commit, Jaxe delays optional mesh pipeline builds until first use. If you see stutter or pop-in, choose **Turn off** and restart the game. **Reset** restores automatic behavior. Requested draws, offline precompilation and strict benchmarks keep their usual behavior. If you see mesh pipeline errors (`0x8007000E`), close memory-heavy apps before restarting.
- On **GTX 10 series and Vega 56/64**, [Play → Older graphics cards](docs/legacy-gpu.md) defaults to **Auto** for experimental mesh emulation on compatible hardware. **Experimental** also tries GTX 16 lighting, Polaris interpolation and memory or transfer tuning on eligible cards. **Off** restores the earlier behavior. Restart after switching.
- On **RX 5000**, Auto selects the experimental [RDNA 1 profile](docs/amd/rdna1.md) with Series S, FSR Performance and a streaming budget based on video memory. The current engine checks the selected adapter before enabling mesh emulation.
- The **RX 6000** profile, including Auto, requests extra tuning on a matching discrete RX 6000 under native Windows. It adjusts compute shader translation with the normal pixel guards active and skips unchanged ends of eligible staged buffer uploads. With automatic memory management, 4–8 GB cards use smaller texture blocks, 4–12 GB cards can compact static ray-tracing structures, and 16 GB cards can reserve whole ray-tracing buffers when the starting budget has enough room. The first launch can rebuild shaders. To compare the previous behavior, set `JAXE_RX6000_TUNING=0` in **Advanced switches** and restart. Remove it and restart to restore Auto. The separate older engine is unchanged.
- On **RX 6000**, leave **Engine**, **Streaming memory** and **AMD crash fix** on **Auto** for the current engine, crash guards, texture edge protection and matching replacement shaders when available. **Play → Quick setup → Detect now** restores Auto and clears the listed shader overrides on confirmation. **RX 6000 build** selects the older engine.
- Where supported, go to **Detail → Lighting and shadows**. Set **Reflections** to **Ultra** for full-resolution car paint. Enable **Full-size glass reflections** and **Full-size water reflections** independently if desired. Both default to off. Restart after changing these settings. The launcher and F10 show **High** global illumination while Ultra controls it. To change it, leave Ultra and restart. Your saved GI choice returns automatically. Full size follows the internal render resolution. Glass can still lose reflected shadows. Full-size reflections may lower FPS.
- Where supported, **Detail → Effects → Dynamic Weather Fix** checks the season during loading. If a mission or cutscene controls the sky, Jaxe waits at least 15 seconds after it ends. For a late season correction, Jaxe asks the game to blend toward its forecast over 45 seconds. Turn the fix off and restart to use the original weather cycle.
- **Detail → Effects → Rain Fix** handles free-roam rain separately. It adjusts rainfall to the current weather blend and clears conflicting sunny skies on wet weather types. Use **F10 → Picture → Rain Fix override** to change it while playing. **Default** follows the launcher.
- Under **F10 → Untested → Volumetric raymarch quality**, choose **Low**, **Medium**, **High** or **Ultra** to adjust sampling for fog, haze and clouds. Choose **title** (for example, **title (medium)**) to restore the game's default. Lighting quality and full resolution stay independent.
- Use **Detail → Camera and picture → Sharpening** or **F10 → Picture → Upscaler sharpening**. F10 changes carry over to the next launch unless you change the launcher slider. F10's default turns sharpening off. This control applies to FSR, DLSS and native ANR SR/RR. **Profile** uses 20% for native ANR SR/RR. XeSS and the game's own upscaler ignore it.
- [**F10 → Picture → Detail → Fog resolution**](docs/lighting/lens-effects.md#fog-comparisons) defaults to **75%** of the render width and height. Choose **100%** for full render resolution before upscaling. Restart to apply the change.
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

Keep the game in focus. A drive benchmark stays unscored if Jaxe loses focus or cannot verify it.

For a useful comparison, keep the same route, driver, worker count and cache conditions. Check [frame times and lows](#performance-and-stutters) alongside average FPS. The [scene guide](docs/scene-diagnostics.md) explains what Jaxe records.

For gameplay comparisons from a source checkout, follow the [VIrage guide](docs/virage.md). Use the short downtown track for routine runs and the full reference track for releases or comparisons across projects. Keep VIrage scores separate from the built-in benchmark results.

If the benchmark cannot prepare SARC0015, extract the complete ZIP including `bench\save` to a writable folder and check your game folder. The benchmark stops before starting the game. Each run uses a fresh folder under `bench-data`. You can remove those copies with Jaxe closed.

## NoExcuse-FG (experimental)

For offline play on RX 6000, 7000 or 9000 with the current engine, choose **Frame generation → NoExcuse-FG (OptiScaler)**. This selection takes priority over AMD-NR for that launch. The separate **NoExcuse-SR** upscaler uses a different OptiScaler configuration.

1. Review the version and download size. If you accept, Jaxe downloads the latest stable OptiScaler plugin directly from [versodv](https://github.com/versodv/NoExcuse-FG/releases/latest). The plugin runs third-party code under [the author's terms](https://github.com/versodv/NoExcuse-FG/blob/main/LICENSE). Jaxe checks the archive size and GitHub's SHA-256 digest. These checks identify the download and cannot establish safety or game compatibility.
2. RX 9000 uses a local copy of the stock FSR 4.0.2 frame generation core. RX 6000 and 7000 also need shader packs. If prompted, extract the downloaded ZIP from the Jaxe folder into a separate directory and follow the author's shader setup instructions. Restart Jaxe. Jaxe never runs the ZIP's setup tools.
3. Use **Home → Plugins → NoExcuse-FG** for Auto or a fixed multiplier. **NOEXCUSE-FG LOADED** in F1 confirms module loading only. Check actual output in the plugin. Adaptive generation and frame pacing still need gameplay verification.

**Get latest NoExcuse-FG** checks again. The first regular Play with a saved selection also checks once per launcher session. If GitHub is unreachable, Play can reuse a matching installation. Jaxe leaves manual configurations in control and keeps its generator off if setup fails. Select **Off** and restart to disable managed generation.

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

## Self Radio

Open **Self Radio** in the Windows launcher, drop local audio files or album folders onto the page, or click **Add files**. The launcher copies tracks into Music in the background, keeps the originals, skips existing paths and refreshes the playlist. To play a local folder **without copying its tracks**, drop a Windows folder shortcut onto the page or put the shortcut directly inside Music and rescan. The player reads the stored folder path only. It skips nested shortcuts, broken links, network folders, drive roots and junctions. Remove the shortcut to unlink the folder. Albums and subfolders all play on one station. Use **Open Music folder** and **Rescan** for manual changes. Press **Ctrl + F** to search by artist, title, filename, folder or format. Filenames appear first. A background pass reads MP3 and MP2 artist and title tags, including Japanese, Korean and Chinese Unicode ID3v2 text. Missing or unreadable tags fall back to the filename. Filtering only changes the list you see.

Turn on **Enable Self Radio**, disable other radio add-ons and start single-player. In a vehicle, choose the white **SELF RADIO** lettering with a yellow lightning bolt on the radio wheel. Self Radio supplies the wheel’s separate artist and song lines. For Japanese, Korean, Chinese and Cyrillic text, it draws the affected lines using Windows fonts. Install the corresponding Windows language fonts if glyphs are missing. When you get out, the sound follows that car, softens and pans as you move around it, and fades with distance. Beyond 25 metres playback pauses until you return. Switching to a stock station mutes Self Radio. Restart the game after adding or removing tracks. Turn the switch off and restart to restore the stock wheel.

The launcher lists local files by extension. The player skips unreadable files and unsupported codecs. Use mono or stereo audio at 8–192 kHz.

- MP3, MP2, FLAC, Ogg Vorbis (`.ogg` or `.oga`), PCM WAV and AIFF
- AAC-LC (ADTS) and unprotected M4A with AAC-LC or Apple Lossless

| While tuned to Self Radio | Shortcut |
| --- | --- |
| Previous or next track | Alt + Page Up or Page Down |
| Pause or resume | Alt + Home |
| Toggle shuffle | Alt + End |
| Adjust volume | Alt + Up or Down |

Playback uses the default Windows multimedia output, independently of the game's mixer, spatial effects and music slider. The starting volume is 35%. Advanced switches accept JAXE_RADIO_VOLUME from 0 to 100 and JAXE_LOCAL_RADIO=1. The Music folder sits beside bin. Track names can appear in recordings. Self Radio works offline without VISE. **Get Custom Radio** in Tools installs a separate community plug-in.

## Mods and multiplayer

[Gameplay script fixes](docs/script-fixes.md) run automatically in single-player. Multiplayer and co-op disable them. To turn them off yourself, enter `JAXE_SCRIPT_FIXES=0` in **System → Diagnostics → Advanced switches** and restart. Turning them off won’t undo saved progress. Use a [copy of your save](#saves-and-backups) if you want to compare.

- **[VISE](https://github.com/letilav0/VISE)** is off by default. Turn it on in **Mods → Mod menu**; it then downloads on demand, for single-player. New profiles and the exact old launcher default move to <kbd>Insert</kbd>. Jaxe keeps customized profiles. Check **Mods → Mod menu** for your key.
- DX12 and **RADV (Experimental)** share the VISE installation in `bin\`, including scripts and the menu key. Leave `bin\radv\` free of extra VISE files.
- If another mod uses `bin\xinput1_4.dll` or `bin\vise_core.dll`, Jaxe keeps the unrecognized file and skips VISE. Turn **Mod menu** off to keep using the other loader. To switch to VISE, close the game, move the conflicting file outside `bin` and press **Play** again. Only one loader can use a given filename.
- **[Story Quicksave](tools/quicksave/README.md)** requires a package with the mod, a compatible game, **Mods** on and **Multiplayer** off. Free up both <kbd>F5</kbd> and <kbd>F6</kbd> in VISE to use it. Set `JAXE_QUICKSAVE=0` in Advanced to disable it.
- **F5 uses the game's autosave slot.** A later autosave can replace it. F6 loads the active slot and can discard progress. Wait for the save confirmation and allow 10 seconds between actions. An early press shows the time left in gameplay.
- Presses during loading, pauses, cutscenes and transitions are discarded. After returning to gameplay or switching back to the game, release both keys for one second and press again.
- **Tools → Open VISE Scripts Folder** opens `bin\scripts\` for Luau scripts.
- **Tools → Mods and add-ons → Get Custom Radio** installs or updates [Custom Radio v2.0.4 by kunaiss](https://github.com/kunaiss/GTA-6-Custom-Radio-Station/releases/tag/v2.0.4). Enable **Mods → Mod menu (VISE)** for single-player. Add local tracks to the folder that opens or choose Spotify or YouTube under **Pause → Custom Radio Settings → Sources**. Tune to **Custom** on the vehicle radio wheel. The plugin downloads and updates its own YouTube tools separately from Jaxe.
- **Mods → Lucia Replacement** in the classic launcher previews a model locally. Drop one self-contained `.glb` or a ZIP containing one GLB on the row or use **Open preview → Import GLB**. Include the clothing and hair in the scene. The preview reads triangle meshes and embedded PNG or JPEG base colors. Export without mesh compression, sparse accessors or external files. The limits are 384 MiB per GLB, 512 MiB per ZIP, 500,000 vertices and one million triangles.
  - Rotate the view and scroll over the model to zoom. Choose a clip to play or scrub its transform tracks (STEP or LINEAR interpolation). Return to **Manual pose** to turn a weighted joint. **Both forearms** appears when both names are recognized. The 15 name matches describe a generic humanoid rig. Morph targets are counted only.
  - **Save preview** keeps a local copy in `character-previews\lucia.jaxepreview`. **Restore default** clears the preview and disables the experimental overlay for the next launch. The source GLB stays untouched.
  - The optional [Direct3D character renderer](tools/lucia/README.md) adds antialiased hair, normal and roughness maps, and a single-player **Use in game (experimental)** button. Enable **Mod menu (VISE)** and press **Play**. **Ctrl+F8** toggles the replacement. The matching renderer uses scene depth before the interface draws. It needs SDR, a supported upscaler and frame generation off. Transparent surfaces, facial animation and native wardrobe changes have limitations.
- **Mods → Mods (mods folder)** loads `.dll` and `.asi` files from `mods\` at startup. Only install mods you trust.
- **Tools → Mod Order** lists DLLs and ASIs loaded directly by Jaxe. Check the ones to enable, move them with the arrows and enter prerequisite filenames separated by commas. The launcher writes `mods/order.ini`. For example, `map.asi=on,base.dll` requires `base.dll` to load first. Missing, disabled, failed and circular dependencies block their dependents. ViceHook still manages its own plugins. For an ASI beside ViceHook.dll, check the run log for the plugin filename. Jaxe reports whether the host in that folder loaded, failed with a Windows error or was skipped. A loaded host cannot confirm that its plugin started.
- **Prone Firing** (<kbd>F3</kbd>) is off by default. Turn it on under **Mods** to use it. Existing settings are preserved. It works without VISE. **Install** uses the bundled archive offline. If it’s missing, restore `preinstalled\AddProne.zip` from the complete [Windows release ZIP](https://github.com/JaxeMaster/Jaxe/releases/latest).
- **Other community mods** start off. Choose **Install** or turn one on to download it from the author’s GitHub release. Jaxe checks the file against the release checksum. Use **Update** for individual mods. **Update community mods by themselves** is off by default. When enabled, Play checks eligible mods at most once every six hours. Multiplayer and benchmarks leave all catalog mods out.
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
| **Upscaler** | Look for the provider on the full panel. `DITTOSR 0.7.1 LOADED` means Jaxe found its DLL in the process. `FSR 4 EXACT` identifies the native Exact pack with a 4.x context. Lite **REQUESTED** and AMD-NR **SET** identify configured models. Use Home to check changes made inside OptiScaler. |
| **Frame gen** | Read the generator and multiplier separately from the upscaler. XeSS lists its reported multiplier and adds **OPTISCALER** or **AMD-NR** for a loaded managed proxy. **WAITING** means no generated frame count yet. A manual OptiScaler setup can report **UNKNOWN**. |
| **Graph and lows** | Spikes in frame time and falling 1% or 0.1% lows can reveal pauses even when average FPS is high. |
| **CPU and GPU** | Check the busiest CPU threads, clock speeds and GPU load. CPU clock is an estimate. GPU busy time per game frame comes from queue activity and excludes generated frames. |
| **Likely CPU or GPU limit** | This estimate uses GPU queue activity and the busiest Jaxe thread. The panel omits it near the base frame cap, with VSync on, or when readings are missing or inconclusive. A busy worker alone cannot prove what limits FPS. |
| **RAM** | Full F1 shows physical RAM in use, total capacity and available space. The bar splits usage into **Jaxe** (private RAM) and **OS + other** (Windows, drivers, shared pages and other apps). The unfilled part is available. Compact F1 keeps Jaxe and available RAM on one line. |
| **Commit** | The full RAM display also shows system commit, its current limit and how much is left. Windows can run low on commit even with physical RAM available. If Windows cannot report Jaxe’s private working set, F1 omits the split. Toggle these readings under **F10 → HUD → RAM**. |
| **VRAM** | Compare usage with the budget. The full panel breaks down VRAM by pool. |

**Missing CPU temperature?** Check **F10 → HUD → CPU temperature**. Both F1 views show °C on the **CPU** row when one of these sources provides a reading, in order of preference.

1. **HWiNFO** with shared memory enabled.
2. **MSI Afterburner** with CPU temperature monitoring enabled.
3. **[AMD Software: Adrenalin Edition](https://www.amd.com/en/resources/support-articles/faqs/DH3-038.html)** with CPU Temperature tracked under **Performance → Metrics**. Select **Start Logging** (default **Ctrl+Shift+L**). Keep the default log folder (`%LOCALAPPDATA%\AMD\CN`). Jaxe checks for new rows in the latest `Hardware.*.CSV` file. Allow a few samples for the reading to appear. Use the same hotkey to stop logging.

Jaxe never starts or installs a monitor. If none reports a valid CPU temperature, Jaxe leaves it out. A zero in Adrenalin counts as unavailable. A stopped log's last reading expires within 15 seconds of the last observed update.

<details>
<summary>Streaming, shader preparation and advanced performance settings</summary>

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

</details>

### Launch recovery

Keep the launcher open during normal single-player **Play**. Both recovery options apply to one launch and leave your saved settings intact.

- **Failed startup.** If the log shows startup but no qualifying graphics snapshot, Jaxe can offer the last working graphics settings on the next **Play**. The engine, game, save profile, GPU and advanced switches must match. Recovery uses `settings-recovery.ini` for F10 and the same saves.
- [**GPU hang**](docs/driving-trials.md#after-a-gpu-hang). If the game exits with an error and Jaxe records a GPU hang, the next matching launch within 24 hours can offer **30 FPS** with frame generation and driving trials off. Explicit frame rate or generation switches prevent the offer. Declining dismisses it for that hang. Set `JAXE_GPU_RECOVERY=0` in **System → Diagnostics → Advanced switches** to disable the prompt.

Jaxe checks the beginning and end of the run log. Three distinct samples with at least 1,500 draws per frame qualify a local graphics snapshot, even if the game crashes later. Tune, benchmarks and multiplayer are excluded.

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

**Importing a readable PS5 story save?** Close the game and run `.\bin\jaxe.exe import-ps5-save --list-slots` from the launcher folder in PowerShell. Then run the import again with the ASAV file path in place of `--list-slots`. Use `--profile` for the destination and `--slot` for a free manual slot. Jaxe protects occupied slots.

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
| **Rendering packages** | Play checks XeSS, the OptiScaler ANR frame generation plugin, AMD-NR Suite, Mochi and AMD-NR Launcher as needed. Windows BITS downloads approved updates while you play. A later launch verifies hashes and applies the updates before the game starts. The native Apex ANR SDK requires a separate installation. |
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

<details>
<summary>Radeon troubleshooting for flicker, hangs and missing sights</summary>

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
| `JAXE_AMD_LOD_FIX=wide` | If it still hangs with `all`, also skip the same fade in 69 more shaders. More objects can change detail abruptly. |
| `JAXE_AMD_LOD_FIX=1` | The original Windows AMD experiment skips fading in three shaders, including cables. |

The RDNA 3 modes use the detected adapter (including RDNA 3.5), keep the cable fade and turn off conservative rasterization for one cable draw type. The indirect mesh guard stays at your chosen setting. Custom shaders take precedence.

**Waxman Island test for RX 7000.** Jaxe automatically runs the reported mesh as compute on detected Windows RDNA 3 and 3.5 adapters with native mesh support. Leave LOD on Auto. For a comparison, choose one override in **System → Diagnostics → Advanced switches** and restart. Wait for shader preparation after each change.

| Setting | Effect |
|---|---|
| Unset or `JAXE_RDNA3_WAXMAN=auto` | Select the reported mesh program for compute with any pixel partner. Other meshes stay native. Up to 256 MiB of scratch space may be needed. `JAXE_MESH_COMPUTE=0` blocks Auto. |
| `JAXE_RDNA3_WAXMAN=depth` | Keep native mesh and test depth rejection for the dock rope and carpet pair. Only eligible single-sample, reversed-depth pipelines use it. Quad-masked draws retain their original cutout. Watch for filled holes, sky specks and missing surfaces. |
| `JAXE_RDNA3_WAXMAN=compute` | Restrict the same compute renderer to that exact mesh and pixel pair. Check geometry, shadows, frame pacing and memory use. |
| `JAXE_RDNA3_WAXMAN=0` | Disable both trials, including the original reported-mesh switch. |

Depth and pair-only compute require the RDNA 3 LOD fix and skip custom replacements. The explicit Waxman setting takes priority over `reported`. Auto and `reported` are independent of the LOD fix. Remove any exclusion for the reported mesh before testing.

Look for `RDNA3 Waxman trial pipeline created` for the pair trials or `JAXE_MESH_COMPUTE` for compute pipeline creation. `RDNA3 mesh compute draw recorded` confirms recording the first compute draw. Set `JAXE_RDNA3_WAXMAN=0` and restart to restore native rendering. Removing both switches restores Auto. Compare the same camera pan by the first guard and the return behind the containers with the same scale, guard and logging settings. Report attempts, hangs and any visible differences in [#158](https://github.com/JaxeMaster/Jaxe/issues/158). Test wide LOD separately.

Look for `LOD dither disabled` in the log (`6590393ed93ff071` for the dive). Check for abrupt detail changes, overlapping objects and thinner cables while moving. If it hangs again, enable **Crash data** before repeating the same route, then use **Tools → Save Logs**. Note where it happened and which setting you used. Set `JAXE_AMD_LOD_FIX=0` and restart to restore the original fades and cable rendering. Remove the switch to return to automatic selection. No shader cache reset is needed.

The launcher defaults **Indirect mesh dispatch guard** to **Profile**. On RX 7900 XT and XTX the current engine checks three shader pairs reported in [Log Jam and Waxman Island hangs](https://github.com/JaxeMaster/Jaxe/issues/158). Other GPUs keep the guard off under Profile. Saved choices take precedence, so select Profile if you previously saved Off. Restart after changing it. The guard may discard invalid draws or cost FPS. A hang was also reported with full checks enabled. Look for `indirect mesh guard recorded` and `Reported` in the log. For a direct launch set `JAXE_GUARD_MESH_INDIRECT=reported`. An explicit override wins over the launcher choice. Use 0 to disable or 1 for full checks.

### Testing a missing red dot on AMD

The current engine automatically tries the known red-dot sights on Windows when the active GPU is an AMD RX 6000, 7000 or 9000 running Wave64. Leave wave width and AMD crash protection on **Auto**. The older **RX 6000 build** does not include this change.

If the dot is missing, choose **Newest**, reset both reticle overrides in **Fixes**, remove any custom `JAXE_AMD_LEAVE_OUT` list and restart. The legacy native fix disables automatic sights. In the log, check `RET-B: reticle relay selection` for `mode=Extended`. While aiming, look for `RET-B: bounded alternative reticle draw` with `recorded=true` for both Color and Mask on the same mesh.

To compare the same weapon and sight with the relay off, set `JAXE_ASTRA_RETICLE_RELAY=0` in **System → Diagnostics → Advanced switches** and restart. Use `standard` for the original RX 9000 pair only. Removing the switch or setting it to `auto`, `1` or `extended` restores automatic selection after a restart.

</details>

### Report a bug

1. [Check existing issues](https://github.com/JaxeMaster/Jaxe/issues) or [choose a bug report or feature request](https://github.com/JaxeMaster/Jaxe/issues/new/choose). For a bug, include your Jaxe version, CPU, RAM, GPU, VRAM, driver and steps to reproduce.
2. Use **Tools → Copy Launch Info** for the profile, resolution, upscaler and switches. Mention active mods and frame generation. For stutters, attach a **Shift + 2** capture of the full F1 panel.
3. **Tools → Save Logs** saves a full ZIP to your desktop. For large logs, attach the smaller `jaxe-share-*.zip` if available. Review it for private information first. Enable **System → Crash data** or **Debug mode** only when collecting additional diagnostics.

If you send a crash report after updating, the report uses the release and profile recorded when you started that run. It includes the engine hash, launch mode and UTC start time when available. Older runs can show an unknown release. The launcher version that sent the report can differ from the version you played.

If your bug has the `needs-logs` label, you can attach the reviewed ZIP to the original report or a follow-up comment on GitHub. The label clears automatically when the workflow recognizes your upload.

<details>
<summary>Read GPU stall reports and diagnose late textures</summary>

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

</details>

## Building from source

<details>
<summary>Windows build, packaging and verification steps</summary>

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

For the standard Windows release, [stage the bundled AMD RADV runtime](tools/radv-windows/README.md#stage-a-standard-windows-release)
with `python -B tools/stage_radv.py INPUTS STAGE`. Keep `radv-sources.zip` beside the playable ZIP for validation
and publish both with their checksums. Players only need the playable ZIP. DX12 remains the default.

Check the final ZIP against its tag, for example
`python -B tools/check_release_zip.py jaxe-v2026.12.24.2.zip --tag v2026.12.24.2`.
When checking an older package, use its original filename and tag.
The check compares the tag, ZIP name and extracted `version.txt`, then verifies the
launcher, engine, D3D12 runtime and shader layout. Run it on Linux too to catch
packaging differences between platforms.

Before publishing each patch, [scan the final download](docs/release-scans.md).
Review every detection and disclose the results. A documented false positive does not block publication. Keep the release in draft for credible threats or incomplete checks.
Include the VirusTotal report link, dated results, SHA-256 and a PNG summary when available.
Leave the repository README and engineering guides out of the playable ZIP. Keep third-party notices, licenses and the required Quicksave source and build instructions.

[CPU and storage](docs/cpu.md) · [RDNA 4 rendering](docs/rdna4-rendering.md) · [Findings from Linux](docs/linux-findings.md) · [Replacement shaders](shaders/replace/README.md) · [GPU captures](tools/gpu-capture.md) · [Launcher executable](tools/launcher-exe/README.md)

</details>

## Release naming

Jaxe ships the same build across GPU vendors. **Never add AMD, NVIDIA or any other GPU vendor to release titles, tags, build labels, package filenames or announcement headlines.** This includes suffixes such as `(AMD)` and `[NVIDIA]`, even for prereleases and hotfixes.

For stable Windows releases, use the tag `vYYYY.MM.DD.N`, the GitHub title `jaxe {tag}` and the archive `jaxe-{tag}.zip`. Keep the leading `v` in the tag. Platform labels such as `(Linux)` are fine. Mention affected hardware in the release notes when describing a fix or compatibility limit.

## Reviewing pull requests

Open the source checkout in Codex and say `process prs`. The [PR review skill](.agents/skills/jaxe-process-prs/SKILL.md) ranks open performance PRs, including drafts, by potential out of 10. It checks the measurements and gives each change a separate merge verdict. Try `process prs, read-only, no tests` for a report using existing evidence, or `process launcher PRs` to change the scope. GitHub writes require separate authorization.

## Credits and licensing

[**Thank you**](THANKS.md) to the people and projects behind Jaxe. See whose work we adapted and what it made possible.

The [gameplay script fixes](docs/script-fixes.md) adapt script corrections and timing rules from [EngineHook](https://git.gtahub.st/system/EngineHook-archive) (GPL-3.0-or-later).

[SavageCore's Quicksave](https://github.com/SavageCore/larp-quicksave/tree/060db202b3c075bfaa29736169e29849717a7f9a) and the Jaxe adaptation use GPL-3.0-or-later. Packages with the mod include its license, source and build instructions under `licenses/quicksave`.

Jaxe is a modified version of GPL-3.0 code distributed under the [GNU GPL v3.0 or later](LICENSE). Third-party components retain their own licences, including Intel XeSS, AMD FidelityFX, OptiScaler and the mod menus.

- **NVIDIA mesh shader warmup** draws on [VODKA](https://git.vodka.build/skuza/vodka/releases/tag/v0.9.0). `skuza-oss` added [memory checks before preloading](https://git.vodka.build/skuza/vodka/commit/7240810e0fadaf8247d2bd959f243448bcc8fce9) and `skuzadev` [delayed optional work while keeping requested jobs eligible](https://git.vodka.build/skuza/vodka/commit/0585b4086b34ce767e0e2e16274ddab240ceba9a). Jaxe uses its own [512 MiB per compile estimate](crates/jaxe-gpu/src/pipeline/compile.rs) to decide when to wait for the first draw.
- **Local radio** uses [Symphonia](https://crates.io/crates/symphonia/0.6.1) under [MPL 2.0](https://www.mozilla.org/MPL/2.0/). The [GTA6-FM](https://github.com/mastersword64/GTA6-FM) and [Custom Radio](https://github.com/kunaiss/GTA-6-Custom-Radio-Station) projects documented the wheel layout. Jaxe uses its own implementation.
- **Texture streaming** uses Sergey Aksenov’s [fast-bcpack](https://github.com/SergeAx/fast-bcpack), based on Ahmet Dedeler’s [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs). See the [decoder notices](release/fast-bcpack-notices.md).
- **Ultrawide support** integrates [VI-Ultrawide by PicaroDL](crates/jaxe-ultrawide/README.md) under the MIT licence.
- **PS5 Pro graphics** use the preset selector identified by Hufflez and documented in [PengVIn](https://git.gtahub.st/Panzanella/PengVIn/src/commit/709744f53c56551fbba6647fec31e7b763bd25b0/crates/pengvin-game/src/console_preset.rs) and [VIne-xmem](https://git.gtahub.st/Wellearned/VIne-xmem/src/commit/75244757e6ed9692b555bcf55261f839f03e1c36/crates/victory-loader/src/console_preset.rs).

### Community mods

Prone Firing v1.0.1 ships with its license and attribution in `preinstalled\AddProne.zip`. Its original source link is offline. The links below document the earlier projects. Jaxe installs the other eight mods from their authors’ releases.

**Leonida Exchange** changed licenses after v1.3.3. If you already have the current release, choose **Update** once to restore missing notices. While the mod is active, look in `bin\LeonidaExchange\licenses`.

| Mod | Author | License |
| --- | --- | --- |
| Prone Firing v1.0.1 | StuartVoid, from the prone work by [Zyder](https://github.com/65tiankehan/worldsmith-prone-firing/tree/68bdaecee1666aa8b6d91435519730c8a2c15c7f) and worldsmith by [worldsmithh](https://git.gtahub.st/WorldSmith/WorldSmithTrainerVI/commit/ef4f3ca9a1dccbc6b03efbc39118f0f6408de1dc) | GPL-3.0-or-later |
| [VI Emotes](https://github.com/skicarver522/VI-Emotes) | skicarver522 | MIT |
| [The Contractor by ZazaTsar](https://github.com/ZazaTsar/the-contractor) | ZazaTsar | GPL-3.0 with additional terms |
| [Protagonist Swap](https://github.com/Sweet-Victory/protagonist-swap-mod) | Sweet-Victory | GPL-3.0-or-later (code) |
| [Leonida Exchange](https://github.com/Geovannisz/leonida-exchange) | Geovannisz | [Community License 1.0](https://github.com/Geovannisz/leonida-exchange/blob/v1.4.1/LICENSE) from v1.3.4 · MIT through v1.3.3 |
| [PandaMart](https://github.com/Leering/PandaMart) | Leering and contributors | See its [notices](https://github.com/Leering/PandaMart/blob/HEAD/PandaMartDLL/NOTICE.txt) |
| [ViceNet](https://github.com/trevaun23/ViceNET) | trevaun23 | MIT |
| [Vice Hustling](https://github.com/Sylvester404/VICEHUSTLING) | sylvester | CC BY-NC 4.0 |
| [ViceGarage suite](https://github.com/vicegarage/vicegarage) | vicegarage | MIT |

### AMD-NR

[AMDNR (Adaptive Motion & Depth Neural Renderer)](https://github.com/3zwr1/AMD-NR---OptiScaler) is an independent GPL-3.0 community project. All credit goes to its author, **3z**. Jaxe’s developers did not write or bundle AMDNR. When requested, the launcher downloads it unchanged from the author’s GitHub releases.

Neither project is responsible for the other or for what players run with either. Please direct AMDNR questions, bugs and support requests to [its own project page](https://github.com/3zwr1/AMD-NR---OptiScaler).

Neither project is affiliated with or endorsed by AMD, NVIDIA or Intel. AMD, Radeon, FSR and other names are trademarks of their respective owners and identify the hardware and features discussed here.

[Back to quick start](#quick-start)

</details>
