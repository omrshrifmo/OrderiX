#!/usr/bin/env node
'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const frontendDir = path.resolve(__dirname, '../frontend');
const swOutPath = path.join(frontendDir, 'out', 'sw.js');
if (!fs.existsSync(swOutPath)) {
  process.exit(0);
}

const buildIdPath = path.join(frontendDir, '.next', 'BUILD_ID');
const rawSeed = fs.existsSync(buildIdPath)
  ? fs.readFileSync(buildIdPath, 'utf8').trim()
  : fs.readFileSync(swOutPath, 'utf8');
const buildHash = crypto
  .createHash('sha256')
  .update(rawSeed)
  .digest('hex')
  .slice(0, 12);

const source = fs.readFileSync(swOutPath, 'utf8');
if (source.includes('__BUILD_HASH__')) {
  fs.writeFileSync(swOutPath, source.replace(/__BUILD_HASH__/g, buildHash), 'utf8');
}
