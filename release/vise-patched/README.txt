vise-menu.asi rebuilt from VISE v0.3.2 (MIT, github.com/letilav0/VISE) with vise-menu.patch:
opens on F5 only (no Insert), no controller open combo; the pad still navigates the open menu.
Build: cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DVISE_BUILD_PLUGINS=ON; cmake --build build --config Release --target vise_menu_asi

vise_core.dll rebuilt from VISE v0.4.0 (MIT) with vise-core.patch: when another overlay hooks the same DirectX 12
calls (Present, ResizeBuffers, ExecuteCommandLists), a call that comes back into VISE's hook on the same thread goes
straight to the system's own function (read from the module on disk) instead of recursing until the stack runs out.
The launcher uses it only with the v0.4.0 bundle.
Build: cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DVISE_BUILD_HOSTS=ON -DVISE_BUILD_PLUGINS=ON -DVISE_BUILD_ADAPTERS=ON -DVISE_BUILD_LUAU_PLUGIN=ON -DVISE_BUILD_MENU_PLUGIN=ON -DVISE_BUILD_VFS_PLUGIN=ON; cmake --build build --config Release --target vise_core_dll
