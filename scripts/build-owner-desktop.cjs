#!/usr/bin/env node
/**
 * OrderiX Owner Control Desktop v6.1.1 — Tauri 2 Builder
 * Compiles the Tauri 2 OrderiX Owner Desktop app (Windows x64 NSIS + Linux AppImage)
 * with zero Electron dependencies.
 */
'use strict';

const { execSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const rootDir = path.resolve(__dirname, '..');
const ownerDir = path.join(rootDir, 'owner-system');
const ownerHtml = path.join(ownerDir, 'orderix-owner-control.html');
const distUiHtml = path.join(ownerDir, 'dist-ui', 'index.html');
const releaseDir = path.join(rootDir, 'release');

if (!fs.existsSync(ownerHtml)) {
  console.error('Missing owner-system/orderix-owner-control.html');
  process.exit(1);
}
fs.mkdirSync(path.dirname(distUiHtml), { recursive: true });
fs.copyFileSync(ownerHtml, distUiHtml);
fs.mkdirSync(releaseDir, { recursive: true });

const target = process.argv.includes('--win') ? 'win' : process.argv.includes('--linux') ? 'linux' : 'host';
console.log(`Building OrderiX Owner Desktop v6.1.1 (Tauri 2, target=${target})...`);

if (target === 'win') {
  if (process.platform === 'win32') {
    execSync('tauri build --bundles nsis', {
      cwd: ownerDir,
      stdio: 'inherit',
    });
  } else {
    execSync('cargo xwin build --release --target x86_64-pc-windows-msvc --manifest-path owner-system/src-tauri/Cargo.toml', {
      cwd: rootDir,
      stdio: 'inherit',
    });
  }
} else {
  execSync('cargo tauri build --bundles appimage', {
    cwd: ownerDir,
    stdio: 'inherit',
  });
}
