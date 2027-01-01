@echo off
pwsh.exe -NoProfile -File "%~dp0Recording.ps1" -Action Start
if errorlevel 1 echo Recording command failed.
pause
