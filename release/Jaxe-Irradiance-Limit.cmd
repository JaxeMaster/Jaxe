@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0jaxe-irradiance-limit.ps1" -NoGui -IrradianceLimit
if errorlevel 1 pause
