@echo off
setlocal
cd /d "%~dp0"
if exist "%~dp0setup\tools.json" (
  powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup\start.ps1"
) else (
  echo Run INSTALL.cmd first.
  pause
  exit /b 1
)
set "RC=%ERRORLEVEL%"
if not "%RC%"=="0" echo Start failed. See the error above.
pause
exit /b %RC%
