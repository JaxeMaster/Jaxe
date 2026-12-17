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

No game files are included. Licensed under the GNU General Public License v3.0 or later (see LICENSE); a modified
version of GPL-3.0 code. Bundled third-party parts keep their own licences (Intel XeSS, AMD FidelityFX, OptiScaler, the mod menu, VI-Ultrawide by PicaroDL in `crates/jaxe-ultrawide`, MIT).

## AMDNR: disclaimer and credits

AMDNR (Adaptive Motion & Depth Neural Renderer) is a separate, independent community project by **3z** ([3zwr1/AMD-NR---OptiScaler](https://github.com/3zwr1/AMD-NR---OptiScaler), GPL-3.0). It is not part of jaxe, and jaxe's developers did not write it.

- jaxe does not include or redistribute AMDNR. When a player turns it on, the launcher downloads it from its author's own GitHub release, unchanged.
- AMDNR has no part in this compatibility layer, and this compatibility layer has no part in AMDNR. Neither project is responsible for the other, or for what players run with either.
- AMDNR is not affiliated with, endorsed by or connected to AMD, NVIDIA or Intel, and neither is jaxe. "AMD", "Radeon", "FSR" and other names are trademarks of their owners, used only to describe hardware and features.
- Questions, bugs and support for AMDNR go to its own project page, not to jaxe.

Credit and thanks to 3z for AMDNR.
