@echo off
rem Opens the earlier launcher window, also when jaxe-launcher.exe is here.
start "" powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0jaxe.ps1" -Classic
