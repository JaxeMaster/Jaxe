# jaxe

An Xbox Series compatibility layer for Windows, tuned for AMD Radeon cards (RX 6000 and newer).

**Download:** [latest release](https://git.gtahub.st/MrEikka/jaxe/releases/latest). Unpack into a new folder, run
`jaxe Launcher.cmd`, pick your own copy's folder, choose your graphics card's profile (yours is marked) and press Play. The first start compiles
shaders once (a progress bar shows it).

**Check the installation** if the game or Compile Shaders exits immediately. Keep
`jaxe Launcher.cmd` and `jaxe.ps1` beside the `bin` directory. Extract the full ZIP to
a new folder so `bin/jaxe.exe`, `bin/D3D12` and `bin/shader-replace` come from the same
release. A source build produces `target/release/jaxe.exe`. A script looking for
`victory.exe` targets a different executable. If you have set `JAXE_SHADER_REPLACE`,
check that it points to the matching replacement shader directory.

**Report shader compilation errors** using **Tools > Save Logs** after a failed
compile. The manual ZIP includes the latest completed attempt's output and exit
code. Review it before sharing. Automatic game reports exclude these compiler logs.

**Multiplayer** is on the **Mods** page. Enable **Mods (mods folder)** and
**Multiplayer (FasterMP, F7)**, then use **F7** in free roam to open the server browser.

**DualSense** adaptive triggers are enabled automatically with the native PlayStation
controller path. Connect the controller before starting the game so the launcher
can select that path. Set `JAXE_DS_TRIGGER_STRENGTH` to `strong`, `medium`, `weak`
or `off` to adjust the resistance. Use USB for the controller's audio haptics.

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
