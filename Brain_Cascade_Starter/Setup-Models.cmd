@echo off
cd /d "%~dp0"
py -3 scripts\download_models.py %*
if errorlevel 1 exit /b 1
