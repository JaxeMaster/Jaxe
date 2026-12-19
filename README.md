<h1 align="center">Jaxe</h1>

<p align="center">
  Xbox Series compatibility layer for <strong>Windows x64</strong><br>
  Tuned for AMD Radeon RX 6000, RX 7000 and RX 9000 graphics cards
</p>

<p align="center">
  <strong><a href="https://github.com/JaxeMaster/Jaxe/releases/latest">Download for Windows</a></strong> ·
  <a href="https://github.com/JaxeMaster/Jaxe/releases">Release notes</a> ·
  <a href="https://github.com/JaxeMaster/Jaxe/issues">Issue tracker</a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#controls">Controls</a> ·
  <a href="#launcher-settings">Settings</a> ·
  <a href="#neural-rendering">Neural</a> ·
  <a href="#shaders">Shaders</a> ·
  <a href="#mods-and-multiplayer">Mods</a> ·
  <a href="#performance-and-stutters">Performance</a> ·
  <a href="#saves-and-backups">Saves</a> ·
  <a href="#updates">Updates</a> ·
  <a href="#troubleshooting">Help</a>
</p>

## Quick start

Jaxe includes the launcher and engine. **You’ll need your own copy of a compatible game.**

1. Open the [latest release](https://github.com/JaxeMaster/Jaxe/releases/latest). Under **Assets**, download the `jaxe-v*.zip` package. Skip the **Source code** archives.
2. Extract the entire ZIP into a new folder. Keep `bin\` beside `jaxe.ps1` and run **`jaxe Launcher.cmd`**.
3. Use **Choose game folder** to select the folder with `MicrosoftGame.Config` and the game’s `.exe`.
4. Start with the profile marked **Your card**. Check **Launch with** at the bottom, then press **Play**.

Allow extra time on first launch and after driver updates. [Compiling shaders in advance](#shaders) is optional.

![Jaxe Play page showing the game folder picker, detected GPU, recommended profile, quick setup and saved setups](docs/launcher.png)

*First launch on sample hardware. **This PC → ReBAR → Details** shows the GPU Jaxe selected and whether it supports direct uploads.*

> [!NOTE]
> This guide follows the [development version](https://github.com/JaxeMaster/Jaxe). Check the version in the sidebar and the [release notes](https://github.com/JaxeMaster/Jaxe/releases) if a feature is missing.

## Controls

**DualSense** adaptive triggers are enabled automatically with the native PlayStation
controller path. Connect the controller before starting the game so the launcher
can select that path. Set `JAXE_DS_TRIGGER_STRENGTH` to `strong`, `medium`, `weak`
or `off` to adjust the resistance. Use USB for the controller's audio haptics.

In the launcher, <kbd>Ctrl</kbd> + <kbd>F</kbd> searches all settings and <kbd>F5</kbd> starts the game.

| Default key | In the game |
| --- | --- |
| <kbd>F9</kbd> | Cycle through compact stats, full stats, FPS only and hidden. |
| <kbd>F10</kbd> | Change picture settings, rebind controls, customize the HUD or adjust the gamepad. |
| <kbd>Shift</kbd> + <kbd>2</kbd> | Copy the current frame to the clipboard, including visible panels. |
| <kbd>V</kbd> | Cycle through near, far and first-person cameras. |
| <kbd>F11</kbd> | Toggle mouse capture. |
| <kbd>Alt</kbd> + <kbd>Enter</kbd> | Switch between windowed and fullscreen. |
| <kbd>F5</kbd> | Open VISE in single-player. [Existing bindings](#mods-and-multiplayer) take priority. |
| <kbd>F7</kbd> | Open the FasterMP server browser in free roam. |
| <kbd>F12</kbd> | Open Kerosene when enabled. |
| <kbd>Home</kbd> | Open the AMD-NR or OptiScaler menu when active. |

Under **Controls**, choose **Auto** to mix mouse, keyboard and controller, or select **Steam Controller Support**. Set **Button icons** to Keyboard, PlayStation or Xbox. Adjust layout, vibration and dead zones in **F10 → Pad**.

## Launcher settings

| Page | What you can change |
| --- | --- |
| **Play** | Select a hardware profile, compare runs and save up to five setups. |
| **Graphics** | Choose Series X or S, resolution, ultrawide, HDR, V-Sync, frame caps, FSR, XeSS, native TAA and memory settings. |
| **Detail** | Adjust traffic, crowds, draw distance, textures, ray-traced shadows, weather and [lens effects](docs/lighting/lens-effects.md). |
| **Frame generation** | FSR 2×, XeSS 2×–4×, ANR via OptiScaler and AMD-NR up to 6×, depending on hardware. Adjust pacing, target FPS and AMD Anti-Lag 2. |
| **Neural Rendering** | Set up [AMD-NR](#neural-rendering), choose a preset and manage its optional components. |
| **Frame warp** | Update camera turns just before display while keeping the HUD still. Enable **With frame generation** to combine the two. |
| **System** | Change language, theme, UI scale, window mode, F9 startup and position, shader workers and diagnostics. |

Switching profiles can reset overrides. Keep a copy under **Play → Saved setups** or use **Tools → Export Settings** and **Import Settings**. Values marked **Profile** follow the selected preset.

<details>
<summary><strong>Detect, tune or benchmark?</strong></summary>

| Under Play → Quick setup | What happens |
| --- | --- |
| **Detect now** | Picks a profile, resolution, upscaler and frame cap from your hardware without starting the game. |
| **Run tune** | Repeatedly starts the game, loads your save and tests detail settings against a target FPS at 1080p. Leave the controls alone until the result appears. |
| **Run benchmark** | Runs one automated lap with fixed settings and an isolated copy of the bundled SARC0015 save, closes the game and writes `logs\bench-<timestamp>\result.txt`. Your normal settings stay in place. |

If the benchmark cannot prepare SARC0015, extract the complete ZIP including `bench\save` to a writable folder and check your game folder. The benchmark stops before starting the game. Each run uses a fresh folder under `bench-data`. You can remove those copies with Jaxe closed.

After a normal run, **Play → Last session** shows frame rate and freezes.

On Ryzen PCs with 8–16 logical processors, the current engine starts with CPU balancing enabled. To compare it with the original settings, leave **Shader build threads** on **Auto**, clear **Advanced switches** and run the benchmark twice under the same conditions. The launcher [compares both laps](docs/cpu.md) and remembers the result.

</details>

<details>
<summary><strong>VRAM, Radeon profiles and lighting</strong></summary>

- Leave **Graphics → Memory and stability → Memory management** on **Auto** to manage texture streaming against the Windows GPU budget on 8, 10 and 12 GB cards. Support for 6 GB is experimental. Try **Series S** with frame generation off if memory runs short.
- On **RX 6000**, leave **Engine** and **Streaming memory** on **Auto** to use the current engine with the matching replacement shaders when available. **RX 6000 build** selects the older engine.
- Under **Detail → Lighting & effects → Lens effects**, choose **Native**, **Soft** or **Custom** and restart the game. Adjust **F10 → Picture → Lens flare intensity** while playing. **Native** and **100%** restore the original look.

Read the [memory guide](release/MemoryManagement.md), [RX 6000 notes](release/RX6000.md), [ReBAR guide](docs/rebar.md) or [lighting guide](release/AMD-lighting.md).

</details>

### Neural rendering

Turn on **Neural Rendering → Quick setup → Neural rendering**. Start with **Balanced**, or choose **Quality**, **Low latency** or **Custom**. Follow the download prompts for your preset.

- **Mochi** needs a runtime and model. Play can build the model from your own `nvngx_dlssnr.dll`. For **lmxxf** or **Daniel NeuralHub**, use the AMD-NR Launcher.
- Use **Tools → Mods and add-ons** for manual downloads. [Approved updates](#updates) download in the background.
- To disable neural rendering, set both **Neural rendering** and **Neural runtime** to **Off**. Frame generation has its own switch.

## Shaders

**Compile Shaders and Play share one cache.**

- **Tools → Compile Shaders** prepares known shaders and pipelines before you play. You can skip this step.
- **Play** shows progress while loading cached pipelines. New scenes can still require compilation.
- **System → Shader compiles in play** defaults to **Smooth**. Some objects can appear late while a pipeline builds. One-time effects can still pause the game. **Complete** waits for each missing pipeline, which can cause a hitch.

Both use **System → [Shader build threads](docs/shader-workers.md)**. Leave it on **Auto**, or try **Few** if builds crash. **Tools → Shader Cache Folder** moves the cache without recompiling.

## Mods and multiplayer

- **[VISE](https://github.com/letilav0/VISE)** is on by default for single-player and downloads on demand. Jaxe defaults to <kbd>F5</kbd> and preserves saved keys, including <kbd>Insert</kbd>. Check **Mods → Mod menu** for your key.
- **Tools → Open VISE Scripts Folder** opens `bin\scripts\` for Luau scripts. **Get Custom Radio** adds a station for your own music and requires VISE.
- **Mods → Mods (mods folder)** loads `.dll` and `.asi` files from `mods\` at startup. Only install mods you trust.
- **Kerosene** and **FasterMP** require **Mods (mods folder)**. Multiplayer disables both VISE and Kerosene unless the patched VISE core is installed.

To join a server, enable both **Mods → Mods (mods folder)** and **Mods → Multiplayer**, enter free roam and press <kbd>F7</kbd>. Press <kbd>R</kbd> to refresh and <kbd>Enter</kbd> to join.

## Performance and stutters

Press **F9** once for compact stats and twice for the full panel. Hide individual readings in **F10 → HUD**.

| What to check | How to read it |
| --- | --- |
| **FPS and frame time** | `45 (90) FPS` means the game renders 45 frames per second and displays 90 with frame generation. Compare the first number when tuning the game. |
| **Graph and lows** | Spikes in frame time and falling 1% or 0.1% lows can reveal pauses even when average FPS is high. |
| **CPU and GPU** | Check the busiest CPU threads, clock speeds and GPU load. CPU clock is an estimate. GPU busy time per game frame comes from queue activity and excludes generated frames. |
| **Memory** | Compare VRAM usage with its budget and check free RAM. The full panel breaks down VRAM by pool. |

**Missing CPU temperature?** Check **F10 → HUD → CPU temperature**. Run HWiNFO with shared memory enabled or MSI Afterburner with CPU temperature monitoring. Jaxe starts neither app and hides stale readings.

<details>
<summary><strong>Find a hitch in the logs, even with F9 hidden</strong></summary>

Use **Tools → Open Logs** and search the latest `run-*.log.err` for `frame spike`. With info logging on, Jaxe starts checking after 12 intervals. It logs the worst interval of at least 50 ms and over twice the recent median, at most once every five seconds.

Compare the longest on-demand pipeline wait with GPU waits. The waits can overlap, so adding them can overstate the delay. Thread load, clocks, temperatures, memory and system-wide disk reads are nearby samples. Disk activity alone cannot identify the cause.

</details>

## Saves and backups

Jaxe installations under the same Windows account share saves and in-game settings. On first use, Jaxe copies local progress and keeps the originals. If shared saves already exist, choose the source manually.

> [!WARNING]
> Close the game in both installations before switching saves. **Import Saves from Other Launchers replaces all current slots.** Jaxe copies the source saves. Later changes stay separate.

- **Tools → Saves → Import Saves from Other Launchers** searches AppData, the game folder and nearby installations. Check the source, date and slots or use **Browse**.
- For a ZIP or unpacked save, choose **Import Save** or **Import Save Folder** respectively.
- **Restore Save Backup** lists snapshots made before imports and restores, plus the three most recent launch backups.

| Location | Contents |
| --- | --- |
| `%LOCALAPPDATA%\jaxe\data\<title ID>\` | Shared saves, storage and in-game settings |
| `%LOCALAPPDATA%\jaxe\backups\` | Save snapshots, independent of the shader cache |
| `%LOCALAPPDATA%\jaxe\cache\` | Default shared shader cache |
| `jaxe.ini` and `profiles.json` | Launcher preferences and saved setups in each installation |
| `logs\` | Session logs and benchmark results in each installation |

## Neural rendering

Open **Neural Rendering** and choose a renderer. **Off** is the default. Frame generation has its own setting.

- **Native Mochi (experimental)** runs directly in Jaxe on RX 7000 and RX 9000 with the newest engine and FSR or XeSS. **Balanced** processes the render image before upscaling. **Quality** processes the full output after upscaling. **Low latency** processes every frame at 75% of render resolution. To reuse the result for one more frame, choose **Custom** and turn on **Model Interleave**. Reuse can increase memory use and leave trails in motion.
- **AMD-NR** keeps the existing OptiScaler integration, presets and advanced controls. For **lmxxf** or **Daniel NeuralHub**, use the AMD-NR Launcher. Existing AMD-NR profiles still work. To update an older installation, use **Reinstall AMD-NR Suite** and **Reinstall Mochi Runtime** on this page.

Press **Play** to finish setup. Native Mochi downloads its runtime (119 MB) on request and reuses a compatible local Mochi model. If needed, choose your own `nvngx_dlssnr.dll` (310.9.16 or 310.8.0) so Jaxe can prepare the model locally. Jaxe supplies no model. Skipping setup keeps ordinary upscaling. A manual OptiScaler configuration takes priority.

The detailed **F9** panel shows the native renderer's status, average network GPU time and allocated memory. The time excludes Jaxe's input copy. Neural rendering costs GPU time and can reduce FPS. Select **Off** to disable it on the next launch. If an older profile already says **Off** and still uses the advanced **Neural runtime**, set that to **Off** too.

Native Mochi uses the [vodka-rdna D3D12 wrapper](https://github.com/VGLALALA/vodka-rdna/tree/v1.4.2/native/nr) by VGLALALA and [DLSSNR-AMD](https://gitlab.com/mochizuki0323/DLSSNR-AMD) by mochizuki0323. This community implementation of neural rendering on Radeon works alongside the selected upscaler.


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
| **Graphics broke after an update** | Close the game. **Tools → Fix Shaders** moves the old cache aside so Jaxe can rebuild it. Expect a longer first launch. |
| **Crashes with add-ons** | Disable the mod menus, multiplayer and **Mods (mods folder)**. Re-enable one at a time to isolate the problem. |
| **Low FPS or intermittent pauses** | Turn frame generation off and repeat the same route. Compare [F9 readings](#performance-and-stutters) and check **Last session** after exiting. |

The **Fixes** page offers targeted changes. The Radeon lighting fix is opt-in and uses extra VRAM. Apply one at a time and use **Reset** to undo it.

### Report a bug

1. [Check existing issues](https://github.com/JaxeMaster/Jaxe/issues) or [open a report](https://github.com/JaxeMaster/Jaxe/issues/new). Include your Jaxe version, CPU, RAM, GPU, VRAM, driver and steps to reproduce.
2. Use **Tools → Copy Launch Info** for the profile, resolution, upscaler and switches. Mention active mods and frame generation. For stutters, attach a **Shift + 2** capture of the full F9 panel.
3. **Tools → Save Logs** saves a full ZIP to your desktop. For large logs, attach the smaller `jaxe-share-*.zip` if available. Review it for private information first. Enable **System → Crash data** or **Debug mode** only when collecting additional diagnostics.

#### Reading a stutter or late texture report

The game log records the processor, memory speeds reported by firmware, and the drives holding the game and decoded cache. On Windows, `storage device` includes the model, bus, a media hint based on seek penalty, and the current NVMe PCIe link and startup temperature when available. A shared drive is identified once. Some controllers and virtual or spanned drives hide those details.

- **hardware sample** appears about every five seconds during play and near reported frame spikes. Compare Jaxe's CPU share and private memory with system load, available RAM, commit use and limit, and page reads. Private memory uses the private working set where available and falls back to private bytes. Look for changes in CPU performance limits, clocks, temperatures, foreground state and disk read latency or queue length. Each disk includes traffic from all programs on it.
- **slow storage request** shows one slow worker request of at least 100 ms per reporting interval when available. Compare queue, source read, decode, cache and remaining worker time. Check the source first. A memory copy can also have a read time. File reads include OS and scheduling delays.
- **storage waits** still measures the interval from submission to status completion. A status may wait for several requests. Its maximum can differ from the sampled request. To compare runs, repeat the same route in focus with settings and caches unchanged.

Missing readings are unknown. CPU temperatures use live HWiNFO or MSI Afterburner shared readings when available. `hwinfo_thermal_limit` summarizes recognized thermal flags across sensors, which can include other adapters. These samples alone cannot confirm undervolting, cooling problems, or a particular app's memory use.

The additional diagnostics omit app lists, drive serial numbers and paths. The compact sharing ZIP keeps up to four recognized hardware lines from the start of a long log. Review the rest of the logs before sharing. To disable the additional lines, set `JAXE_HARDWARE_LOG=0` in the launcher's Advanced variables and restart. Remove it to restore logging.

## Building from source

On Windows x64, install Rust through rustup, the MSVC C++ build tools and the Windows SDK with the DirectX Shader Compiler (`dxc`). [rust-toolchain.toml](rust-toolchain.toml) pins the Rust toolchain. Run these commands from the repository root.

```powershell
cargo build --locked --release -p jaxe
cargo test --locked -p jaxe-core -p jaxe-gpu --lib
```

The build produces the engine and CLI at `target\release\jaxe.exe`. For the complete playable package with the [PowerShell launcher](release/jaxe.ps1), use the [release ZIP](https://github.com/JaxeMaster/Jaxe/releases/latest).

[CPU and storage](docs/cpu.md) · [RDNA 4 rendering](docs/rdna4-rendering.md) · [Replacement shaders](shaders/replace/README.md) · [GPU captures](tools/gpu-capture.md) · [Launcher executable](tools/launcher-exe/README.md)

## Credits and licensing

Jaxe is a modified version of GPL-3.0 code distributed under the [GNU GPL v3.0 or later](LICENSE). Third-party components retain their own licences, including Intel XeSS, AMD FidelityFX, OptiScaler and the mod menus.

- **Texture streaming** uses Sergey Aksenov’s [fast-bcpack](https://github.com/SergeAx/fast-bcpack), based on Ahmet Dedeler’s [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs). See the [decoder notices](release/fast-bcpack-notices.md).
- **Ultrawide support** integrates [VI-Ultrawide by PicaroDL](crates/jaxe-ultrawide/README.md) under the MIT licence.

### AMD-NR

[AMDNR (Adaptive Motion & Depth Neural Renderer)](https://github.com/3zwr1/AMD-NR---OptiScaler) is an independent GPL-3.0 community project. All credit goes to its author, **3z**. Jaxe’s developers did not write or bundle AMDNR. When requested, the launcher downloads it unchanged from the author’s GitHub releases.

Neither project is responsible for the other or for what players run with either. Please direct AMDNR questions, bugs and support requests to [its own project page](https://github.com/3zwr1/AMD-NR---OptiScaler).

Neither project is affiliated with or endorsed by AMD, NVIDIA or Intel. AMD, Radeon, FSR and other names are trademarks of their respective owners and identify the hardware and features discussed here.

[Back to quick start](#quick-start)
