@echo off
rem Starts the game natively on Windows: run.ps1 play, whatever the PC's
rem script policy. Double-click it, or: play.cmd [NAME=value...]
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run.ps1" play %*
set code=%errorlevel%
rem A window opened by a double-click stays open to show what went wrong.
if not "%code%"=="0" pause
exit /b %code%
