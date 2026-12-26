# jaxe Launcher.exe

A small starter (about 58 KB, jaxe's icon) that starts `jaxe.ps1` from its own folder in Windows PowerShell, with the
console hidden, and closes once the launcher window is open. The launcher stays in `jaxe.ps1`: updates that replace
it need no new exe. If `jaxe.ps1` is missing or fails before its window opens, it shows a short message.

For local build comparisons only (Windows):

    powershell -NoProfile -File tools\launcher-exe\build.ps1 -Out .\comparison

Keep this starter out of Windows packages while [#536](https://github.com/JaxeMaster/Jaxe/issues/536) is under investigation. Ship `jaxe Launcher.cmd` beside the exported `jaxe.ps1`.
