vise-menu-0.6.0.asi is built from VISE v0.6.0 (MIT, github.com/letilav0/VISE, e3be05e).
For all VISE versions the launcher sets F5 (116) in bin\plugins\vise-menu-settings.json
when the menu key is missing. VISE updates keep this file and any saved keyboard binding.
The 0.6.0 patch also lets the controller navigate the open menu without opening it during gameplay.
Above 1080p the menu keeps the earlier size limits and respects UI and font scale.
At 2560x1440 with default settings the menu is 480 px wide with 40 px rows.

From a clean checkout of v0.6.0, using the full path to this patch:
    git apply --ignore-space-change <path-to-vise-menu.patch>
    cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DVISE_BUILD_PLUGINS=ON -DVISE_BUILD_HOSTS=ON
    cmake --build build --config Release --target vise_menu_offline_smoke
    ctest --test-dir build -C Release -R vise.offline.menu_plugin_smoke --output-on-failure

Package build/plugins/vise-menu/Release/vise-menu.asi here as vise-menu-0.6.0.asi.
For another VISE version, update the patch, filename and launcher version check
together. The launcher falls back to the menu shipped with the active VISE bundle.

vise_core.dll rebuilt from VISE v0.4.0 (MIT) with vise-core.patch: when another overlay hooks the same DirectX 12
calls (Present, ResizeBuffers, ExecuteCommandLists), a call that comes back into VISE's hook on the same thread goes
straight to the system's own function (read from the module on disk) instead of recursing until the stack runs out.
The launcher uses it only with the v0.4.0 bundle.
Build: cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DVISE_BUILD_HOSTS=ON -DVISE_BUILD_PLUGINS=ON -DVISE_BUILD_ADAPTERS=ON -DVISE_BUILD_LUAU_PLUGIN=ON -DVISE_BUILD_MENU_PLUGIN=ON -DVISE_BUILD_VFS_PLUGIN=ON; cmake --build build --config Release --target vise_core_dll
