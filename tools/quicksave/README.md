# Story quicksave for Jaxe

This patch adapts [SavageCore's Quicksave v0.2.2](https://github.com/SavageCore/larp-quicksave/tree/060db202b3c075bfaa29736169e29849717a7f9a) under GPL-3.0-or-later. The Jaxe changes through 28 December 2026 cover launch eligibility, title startup, foreground input, gameplay checks, repeated presses and cooldown messages. Jaxe keeps the original call target check. If another plugin already changed the same call, Quicksave stays inactive. The patched README credits the profile sources and explains how to rebuild with CMake.

## Build and package

From the repository root in an x64 Visual Studio 2022 developer PowerShell with Git, MSVC and the Windows SDK, run the following with a new output directory. Close other Quicksave sessions first because the smoke test uses the same single-instance lock.

    .\tools\quicksave\build.ps1 -OutputDirectory .\target\story-mod

The script fetches the pinned commit, applies the patch, runs the hotkey tests and checks both inactive and enabled DLL startup. For an offline build, pass -Repository with a local upstream clone containing that commit.

Copy **both** output directories into the staging root beside jaxe.ps1. Keep mods/quicksave.dll together with licenses/quicksave, including the complete corresponding source, LICENSE, patch and build instructions. No game files are needed. Do not overwrite another quicksave mod or a running installation.

## Play

Use the matching launcher with Mods on and Multiplayer off. The DLL stays inactive unless the launcher sets JAXE_QUICKSAVE=1. The default F5 requests an autosave and F6 loads the active slot. Both require game version 1.0.2.1. Test with disposable progress. Loading discards unsaved changes and another autosave can replace your quicksave.

To disable just this mod, set JAXE_QUICKSAVE=0 in Advanced or remove the DLL with the game closed.
