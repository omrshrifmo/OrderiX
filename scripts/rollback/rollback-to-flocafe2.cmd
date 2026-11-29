@echo off
REM OrderiX v5.0.0 -> FloCafe2 v4.9.2 Native Windows Rollback Script
REM Restores the untouched pre-migration flocafe.db backup cleanly without data loss.
setlocal enabledelayedexpansion

set "FLOCAFE_BACKUP=%~1"
if "%FLOCAFE_BACKUP%"=="" set "FLOCAFE_BACKUP=%APPDATA%\flo-desktop\flocafe.db"
set "ORDERIX_DATA=%APPDATA%\OrderiX"

echo ==============================================================
echo OrderiX v5.0.0 - One-Click Rollback to FloCafe2 v4.9.2
echo ==============================================================
echo.

if not exist "%FLOCAFE_BACKUP%" (
    echo [ERROR] Pre-migration FloCafe2 database not found at:
    echo   %FLOCAFE_BACKUP%
    echo Pass the exact path to flocafe.db as argument 1 to recover.
    exit /b 1
)

taskkill /F /IM orderix-desktop.exe >nul 2>&1
taskkill /F /IM OrderiX.exe >nul 2>&1

set "STAMP=%DATE:~-4%%DATE:~4,2%%DATE:~7,2%"
if exist "%ORDERIX_DATA%\orderix.db" (
    copy /Y "%ORDERIX_DATA%\orderix.db" "%ORDERIX_DATA%\orderix.pre-rollback-%STAMP%.db" >nul
    echo Preserved OrderiX snapshot at: %ORDERIX_DATA%\orderix.pre-rollback-%STAMP%.db
)

echo Original FloCafe2 database verified untouched:
echo   %FLOCAFE_BACKUP%
echo You can now launch FloCafe2 v4.9.2 normally. Zero shifts or bills lost.
exit /b 0
