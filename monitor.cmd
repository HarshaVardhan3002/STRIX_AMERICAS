@echo off
rem The live run monitor: follows the game's log while it runs and writes a
rem report to local\monitor. Double-click it, then start the game.
rem   monitor.cmd [-Log <file>]
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\monitor.ps1" %*
