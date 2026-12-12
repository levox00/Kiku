@echo off
setlocal
cd /d "%~dp0"
set "APP=%~dp0control\target\debug\haru-control.exe"
if not exist "%APP%" (
  echo Build the desktop app from the Kiku folder first.
  echo cargo build --locked --manifest-path control/Cargo.toml
  pause
  exit /b 1
)
start "" "%APP%"
