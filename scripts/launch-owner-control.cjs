#!/usr/bin/env node
'use strict';

const path = require('path');
const { exec, execSync } = require('child_process');
const fs = require('fs');

const htmlFile = path.resolve(__dirname, '..', 'owner-system', 'orderix-owner-control.html');
if (!fs.existsSync(htmlFile)) {
  console.error('Missing owner-system/orderix-owner-control.html at:', htmlFile);
  process.exit(1);
}

const fileUrl = 'file:///' + htmlFile.replace(/\\/g, '/');
console.log('OrderiX Owner Control System v6.1.1');
console.log('Opening:', fileUrl);

const platform = process.platform;
let cmd;
if (platform === 'win32') {
  cmd = `start "" "${htmlFile}"`;
} else if (platform === 'darwin') {
  cmd = `open "${htmlFile}"`;
} else {
  for (const b of ['xdg-open', 'sensible-browser', 'chromium', 'google-chrome', 'firefox']) {
    try {
      execSync(`which ${b}`, { stdio: 'ignore' });
      cmd = `${b} "${htmlFile}" &`;
      break;
    } catch {}
  }
  if (!cmd) {
    console.log('Open this URL manually:', fileUrl);
    process.exit(0);
  }
}

exec(cmd, (err) => {
  if (err) console.log('Open this URL manually:', fileUrl);
});
