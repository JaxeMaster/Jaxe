# jaxe-ultrawide

Ultrawide and any-resolution output for the title, built into jaxe.

This is **VI-Ultrawide** by **PicaroDL** (<https://github.com/outcome/VI-Ultrawide>, MIT licence, see
`LICENSE-VI-Ultrawide`), taken at commit `a72b841e4b489321950a23c190616233a3e58016` (v0.1.11): its patches of the title (output size, field of
view, HUD and menu scale, safe zone, loading art, lighting past 4096 px) are kept as they are, so its fixes can be
taken again as they come. All credit for them goes to its author.

What jaxe changes around them:

- They are applied by jaxe itself, at the title's own mapped image, before any of its code runs
  (`apps/jaxe/src/run.rs`, `native_ultrawide`): no `dxgi.dll` proxy, no search of the process memory, no wait.
- The size is jaxe's: `JAXE_ULTRAWIDE` (`off`, `auto` or `WxH`), else the settings file's `ultrawide` line
  (F10 lists it now, without the launcher).
- On ultrawide monitors, `auto` keeps the monitor aspect ratio and caps output height at the selected resolution.
  For example, 1920x1080 on a 3440x1440 monitor gives 2580x1080. Select 3440x1440 explicitly for native output.
- Its other options stay in its own `uw-options.ini` (`JAXE_ULTRAWIDE_OPTIONS`, else beside jaxe.exe).
- Left out: the dll proxy, its borderless window (jaxe's own display mode does that), the checks for other hosts
  (VIctory's `victory.toml`, LarpCity, larp) and the test pad. Its zlib calls use `zlib-rs`, which jaxe already has.
- The community dll still works when given (`JAXE_ULTRAWIDE_DLL`): jaxe then leaves the patching to it.
