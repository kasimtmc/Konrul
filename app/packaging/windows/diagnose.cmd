@echo off
rem Konrul started with KompozR's diagnostics (KOMPOZ_INFO: the system, the GPU tried and chosen) written to a log
rem beside it. "diagnose.cmd software" draws on the CPU (WARP) instead of the GPU.
cd /d "%~dp0"
set "LOG=%~dp0Konrul-diagnostic.log"
set "KOMPOZ_INFO=1"
set "RUST_BACKTRACE=1"
if not "%~1"=="" set "KOMPOZ_GPU=%~1"
echo Konrul diagnostic launch. Log: "%LOG%"
echo Existing processes:
tasklist /FI "IMAGENAME eq konrul.exe"
"%~dp0konrul.exe" > "%LOG%" 2>&1
echo Exit code: %ERRORLEVEL%
if exist "%LOG%" type "%LOG%"
echo.
pause
