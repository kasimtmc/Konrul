@echo off
rem Starts the packaged Konrul (package identity) with KompozR's diagnostics in a log, for call and player audio tests.
cd /d "%~dp0"
set "LOG=%~dp0Konrul-package.log"
set "KOMPOZ_INFO=1"
set "RUST_BACKTRACE=1"
echo Log: "%LOG%"
taskkill /IM konrul.exe /F >nul 2>&1
konrul-pkg.exe > "%LOG%" 2>&1
echo Konrul acildi. Testten sonra bu pencereye donun.
pause
type "%LOG%"
pause
