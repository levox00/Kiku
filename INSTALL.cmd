@echo off
setlocal
cd /d "%~dp0"
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup\install.ps1"
set "RC=%ERRORLEVEL%"
if not "%RC%"=="0" echo Installation failed. See the error above. Rerun INSTALL.cmd after fixing it.
pause
exit /b %RC%
