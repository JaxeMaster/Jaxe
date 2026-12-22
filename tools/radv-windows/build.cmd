@echo off
rem Builds RADV and the two small DLLs beside it. Usage: build.cmd <mesa source> <output folder>
rem Needs on PATH: clang and lld-link, python with meson, ninja, mako and pyyaml, glslangValidator, win_flex and win_bison.
rem Run from an x64 Native Tools prompt of Visual Studio 2022.
setlocal
if "%~2"=="" (echo usage: build.cmd MESA_SOURCE OUTPUT & exit /b 1)
set HERE=%~dp0
set OUT=%~f2
set CC=clang
set CXX=clang++
set CC_LD=lld-link
set CXX_LD=lld-link
cd /d "%~1" || exit /b 1
if not exist build-win\build.ninja python -m mesonbuild.mesonmain setup build-win --buildtype=release -Dplatforms=windows -Dvulkan-drivers=amd -Dgallium-drivers= -Dopengl=false -Dgles1=disabled -Dgles2=disabled -Degl=disabled -Dglx=disabled -Dllvm=disabled -Dbuild-tests=false -Dzstd=disabled -Dzlib=enabled -Dexpat=disabled -Dvideo-codecs= || exit /b 2
python -m ninja -C build-win || exit /b 3
if not exist "%OUT%" mkdir "%OUT%"
copy /y build-win\src\amd\vulkan\vulkan_radeon.dll "%OUT%" || exit /b 4
for /r build-win\subprojects %%f in (z-1.dll) do if exist "%%f" copy /y "%%f" "%OUT%"
clang -O2 -shared "%HERE%vulkan-1.c" -o "%OUT%\vulkan-1.dll" || exit /b 5
clang -O2 -shared "%HERE%amdxc64.c" -o "%OUT%\amdxc64.dll" || exit /b 6
