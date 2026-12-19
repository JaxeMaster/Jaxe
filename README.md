# jaxe

An Xbox Series compatibility layer for Windows, tuned for AMD Radeon cards (RX 6000 and newer).

**Download:** [latest release](https://git.gtahub.st/MrEikka/jaxe/releases/latest). Unpack into a new folder, run
`jaxe Launcher.cmd`, pick your own copy's folder, choose your graphics card's profile (yours is marked) and press Play. The first start compiles
shaders once (a progress bar shows it).

**Switch versions** by clicking the version number in the sidebar or opening
**Tools → Switch Version**. Pick a stable [GitHub release](https://github.com/JaxeMaster/Jaxe/releases)
and confirm the install. Close the game first. The launcher checks the ZIP size and SHA-256,
installs the selected build in place and restarts. Settings, saves and bindings stay in place.
If an older launcher has no version picker, use **Check Updates** to return to the latest build.

Tick **Check for updates** beside **Play** (off by default) to check for a newer published release before each launch. You can install it, play the installed version, or cancel. If the check fails, the launcher asks before continuing offline.

No game files are included. Licensed under the GNU General Public License v3.0 or later (see LICENSE); a modified
version of GPL-3.0 code. Bundled third-party parts keep their own licences (Intel XeSS, AMD FidelityFX, OptiScaler, the mod menu, VI-Ultrawide by PicaroDL in `crates/jaxe-ultrawide`, MIT).

Texture streaming uses Sergey Aksenov's [fast-bcpack](https://github.com/SergeAx/fast-bcpack),
based on Ahmet Dedeler's [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs).
See the [decoder notices](release/fast-bcpack-notices.md) and [CPU settings](docs/cpu.md).

## Saves and backups

Updated Jaxe installations share saves, storage and in-game settings in
`%LOCALAPPDATA%\jaxe\data`. Launcher preferences stay in each installation's
`jaxe.ini`. On first use, Jaxe copies existing local progress from that installation
and leaves the original files in place. If the shared folder already has saves,
you can choose another installation manually.

Close the game in both launchers before switching saves. In **Tools > Saves** choose
**Import Saves from Other Launchers** to review compatible saves by source, date
and slot. Jaxe searches Local, LocalLow and Roaming AppData, the game folder and
neighboring installations. Use **Browse** for a custom location. Importing replaces all current
slots with a copy. Later changes stay separate from the source launcher.

**Restore Save Backup** lists snapshots made before imports and restores, plus
the three most recent launch backups. New backups live in
`%LOCALAPPDATA%\jaxe\backups`. Clearing the shader cache leaves them intact.

## Neural rendering

Open **Neural Rendering** and choose a renderer. **Off** is the default. Frame generation has its own setting.

- **Native Mochi (experimental)** runs directly in Jaxe on RX 7000 and RX 9000 with the newest engine and FSR or XeSS. **Balanced** processes the render image before upscaling. **Quality** processes the full output after upscaling. **Low latency** processes every frame at 75% of render resolution. To reuse the result for one more frame, choose **Custom** and turn on **Model Interleave**. Reuse can increase memory use and leave trails in motion.
- **AMD-NR** keeps the existing OptiScaler integration, presets and advanced controls. For **lmxxf** or **Daniel NeuralHub**, use the AMD-NR Launcher. Existing AMD-NR profiles still work. To update an older installation, use **Reinstall AMD-NR Suite** and **Reinstall Mochi Runtime** on this page.

Press **Play** to finish setup. Native Mochi downloads its runtime (119 MB) on request and reuses a compatible local Mochi model. If needed, choose your own `nvngx_dlssnr.dll` (310.9.16 or 310.8.0) so Jaxe can prepare the model locally. Jaxe supplies no model. Skipping setup keeps ordinary upscaling. A manual OptiScaler configuration takes priority.

The detailed **F9** panel shows the native renderer's status, average network GPU time and allocated memory. The time excludes Jaxe's input copy. Neural rendering costs GPU time and can reduce FPS. Select **Off** to disable it on the next launch. If an older profile already says **Off** and still uses the advanced **Neural runtime**, set that to **Off** too.

Native Mochi uses the [vodka-rdna D3D12 wrapper](https://github.com/VGLALALA/vodka-rdna/tree/v1.4.2/native/nr) by VGLALALA and [DLSSNR-AMD](https://gitlab.com/mochizuki0323/DLSSNR-AMD) by mochizuki0323. This community implementation of neural rendering on Radeon works alongside the selected upscaler.

## AMDNR: disclaimer and credits

AMDNR (Adaptive Motion & Depth Neural Renderer) is a separate, independent community project by **3z** ([3zwr1/AMD-NR---OptiScaler](https://github.com/3zwr1/AMD-NR---OptiScaler), GPL-3.0). It is not part of jaxe, and jaxe's developers did not write it.

- jaxe does not include or redistribute AMDNR. When a player turns it on, the launcher downloads it from its author's own GitHub release, unchanged.
- AMDNR has no part in this compatibility layer, and this compatibility layer has no part in AMDNR. Neither project is responsible for the other, or for what players run with either.
- AMDNR is not affiliated with, endorsed by or connected to AMD, NVIDIA or Intel, and neither is jaxe. "AMD", "Radeon", "FSR" and other names are trademarks of their owners, used only to describe hardware and features.
- Questions, bugs and support for AMDNR go to its own project page, not to jaxe.

Credit and thanks to 3z for AMDNR.

## Texture streaming

Texture streaming uses Sergey Aksenov's [fast-bcpack](https://github.com/SergeAx/fast-bcpack),
based on Ahmet Dedeler's [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs).
See the [decoder notices](release/fast-bcpack-notices.md) and [CPU settings](docs/cpu.md).
