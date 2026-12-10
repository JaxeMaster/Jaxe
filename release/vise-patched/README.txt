vise-menu.asi rebuilt from VISE v0.3.2 (MIT, github.com/letilav0/VISE) with vise-menu.patch:
opens on F5 only (no Insert), no controller open combo; the pad still navigates the open menu.
Build: cmake -S . -B build -G "Visual Studio 17 2022" -A x64 -DVISE_BUILD_PLUGINS=ON; cmake --build build --config Release --target vise_menu_asi
