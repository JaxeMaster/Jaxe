@echo off
setlocal
set "launcher=%~dp0jaxe.ps1"
if exist "%~dp0jaxe-irradiance-limit.ps1" set "launcher=%~dp0jaxe-irradiance-limit.ps1"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%launcher%" -NoGui -IrradianceLimit
if errorlevel 1 pause
