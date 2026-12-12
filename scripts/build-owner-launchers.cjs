#!/usr/bin/env node
const fs = require('fs');
const path = require('path');

const rootDir = path.resolve(__dirname, '..');
const ownerHtml = path.join(rootDir, 'owner-system', 'orderix-owner-control.html');
const releaseDir = path.join(rootDir, 'release');

if (!fs.existsSync(releaseDir)) {
  fs.mkdirSync(releaseDir, { recursive: true });
}

if (fs.existsSync(ownerHtml)) {
  fs.copyFileSync(ownerHtml, path.join(releaseDir, 'orderix-owner-control.html'));
  fs.copyFileSync(ownerHtml, path.join(releaseDir, 'orderix-owner-control-universal-desktop-and-android.html'));
  console.log('[Launcher Builder] Copied owner control HTML to release/');
}

const batPath = path.join(releaseDir, 'Launch-OrderiX-Owner-Control-Windows.bat');
const batContent = `@echo off
setlocal
title OrderiX Owner Control System v6.2.0

if exist "%~dp0OrderiX.exe" (
    start "" "%~dp0OrderiX.exe" --owner-app
    exit /b 0
)

if exist "%ProgramFiles%\\OrderiX\\OrderiX.exe" (
    start "" "%ProgramFiles%\\OrderiX\\OrderiX.exe" --owner-app
    exit /b 0
)

if exist "%LOCALAPPDATA%\\Programs\\OrderiX\\OrderiX.exe" (
    start "" "%LOCALAPPDATA%\\Programs\\OrderiX\\OrderiX.exe" --owner-app
    exit /b 0
)

if exist "%LOCALAPPDATA%\\Programs\\orderix-desktop\\OrderiX.exe" (
    start "" "%LOCALAPPDATA%\\Programs\\orderix-desktop\\OrderiX.exe" --owner-app
    exit /b 0
)

set "HTML_PATH=%~dp0orderix-owner-control-universal-desktop-and-android.html"
if not exist "%HTML_PATH%" set "HTML_PATH=%~dp0orderix-owner-control.html"

where msedge >nul 2>&1
if %ERRORLEVEL% equ 0 (
    start msedge --app="%HTML_PATH%"
    exit /b 0
)

where chrome >nul 2>&1
if %ERRORLEVEL% equ 0 (
    start chrome --app="%HTML_PATH%"
    exit /b 0
)

start "" "%HTML_PATH%"
exit /b 0
`;

fs.writeFileSync(batPath, batContent, 'utf8');
console.log('[Launcher Builder] Generated release/Launch-OrderiX-Owner-Control-Windows.bat');
