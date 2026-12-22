@echo off
rem Starts the packaged Konrul (package identity) with a log, for call and player audio tests.
cd /d "%~dp0"
set "AIRLINK_DIAG_LOG=%~dp0Konrul-package.log"
set "KOMPOZ_GPU=gles"
echo Log: "%AIRLINK_DIAG_LOG%"
taskkill /IM konrul.exe /F >nul 2>&1
konrul-pkg.exe
echo Konrul acildi. Testten sonra bu pencereye donun.
pause
type "%AIRLINK_DIAG_LOG%"
pause
