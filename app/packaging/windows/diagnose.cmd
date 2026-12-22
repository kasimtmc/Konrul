@echo off
cd /d "%~dp0"
set "AIRLINK_DIAG_LOG=Konrul-diagnostic.log"
set "KOMPOZ_GPU=gles"
echo Konrul diagnostic launch. Log: "%~dp0Konrul-diagnostic.log"
echo Existing processes:
tasklist /FI "IMAGENAME eq konrul.exe"
start "" /wait "%~dp0konrul.exe"
echo Exit code: %ERRORLEVEL%
if exist "%AIRLINK_DIAG_LOG%" type "%AIRLINK_DIAG_LOG%"
echo.
pause
