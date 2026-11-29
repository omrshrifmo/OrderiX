'use strict';

const fs = require('node:fs');
const path = require('node:path');

fs.copyFileSync(
  path.join(__dirname, '../main/baileys-loader.cjs'),
  // Compiled main output lives at dist/main/; whatsapp.js requires this sibling file.
  path.join(__dirname, '../dist/main/baileys-loader.cjs'),
);

const servicesDestDir = path.join(__dirname, '../dist/main/services');
if (!fs.existsSync(servicesDestDir)) {
  fs.mkdirSync(servicesDestDir, { recursive: true });
}
if (fs.existsSync(path.join(__dirname, '../main/services/hardware-fingerprint.cjs'))) {
  fs.copyFileSync(
    path.join(__dirname, '../main/services/hardware-fingerprint.cjs'),
    path.join(servicesDestDir, 'hardware-fingerprint.cjs'),
  );
}

// Runtime modules resolve the app version from this sibling package manifest.
fs.copyFileSync(
  path.join(__dirname, '../package.json'),
  path.join(__dirname, '../dist/package.json'),
);

const driveClientId = process.env.GOOGLE_DRIVE_CLIENT_ID?.trim();
const driveClientSecret = process.env.GOOGLE_DRIVE_CLIENT_SECRET?.trim();
if (driveClientId && driveClientSecret) {
  fs.writeFileSync(
    path.join(__dirname, '../dist/google-drive-client.json'),
    JSON.stringify({ clientId: driveClientId, clientSecret: driveClientSecret }, null, 2),
    'utf8',
  );
}

// Copy bundled runtime assets (e.g. Arabic thermal receipt fonts) to dist/main/assets
const assetsSource = path.join(__dirname, '../main/assets');
const assetsDest = path.join(__dirname, '../dist/main/assets');
if (fs.existsSync(assetsSource)) {
  fs.cpSync(assetsSource, assetsDest, { recursive: true });
}
