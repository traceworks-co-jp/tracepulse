@echo off
setlocal
set "TRACEPULSE_DATA_DIR=%~dp0data"
"%~dp0tracepulse.exe" --web
if errorlevel 1 pause
