# jaxe Launcher.exe

A small starter (about 58 KB, jaxe's icon) that starts `jaxe.ps1` from its own folder in Windows PowerShell, with the
console hidden, and closes once the launcher window is open. The launcher stays in `jaxe.ps1`: updates that replace
it need no new exe. If `jaxe.ps1` is missing or fails before its window opens, it shows a short message.

Build (Windows only, nothing to install):

    powershell -ExecutionPolicy Bypass -File tools\launcher-exe\build.ps1

This writes `release\jaxe Launcher.exe`. Ship it in the release zip next to `jaxe.ps1`; `jaxe Launcher.cmd` can stay.
