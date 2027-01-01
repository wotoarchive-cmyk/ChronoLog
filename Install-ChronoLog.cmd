@echo off
rem Double-click to install or update ChronoLog. Options are passed on, for example: -Uninstall
title ChronoLog
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
set "result=%errorlevel%"
echo.
echo Press any key to close / Premi un tasto per chiudere
pause >nul
exit /b %result%
