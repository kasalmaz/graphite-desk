@echo off
cd /d "%~dp0"
if exist "%~dp0GraphiteDesk.exe" "%~dp0GraphiteDesk.exe" --restore-icons
taskkill /F /IM GraphiteDesk.exe >nul 2>&1
if exist "%~dp0GraphiteDesk.exe" "%~dp0GraphiteDesk.exe" --restore-icons
