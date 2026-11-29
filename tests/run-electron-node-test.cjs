#!/usr/bin/env node
/**
 * Runs backend TypeScript/JavaScript test suites natively under Node.js 22+
 * (zero Electron binary dependency in OrderiX v5.0.0).
 */
'use strict';

const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const args = process.argv.slice(2);
if (args.length === 0) {
  console.error('Usage: node tests/run-electron-node-test.cjs <test-file> [...args]');
  process.exit(1);
}

const target = args[0];
const rest = args.slice(1);
const isTs = target.endsWith('.ts') || target.endsWith('.tsx');

const nodeArgs = isTs
  ? ['-r', 'ts-node/register/transpile-only', target, ...rest]
  : [target, ...rest];

const ownsTempDataDir = !process.env.ORDERIX_DATA_DIR && !process.env.FLOCAFE_DATA_DIR;
const fallbackDataDir = ownsTempDataDir
  ? fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-node-test-'))
  : undefined;

const env = {
  ...process.env,
  NODE_ENV: process.env.NODE_ENV || 'test',
  ORDERIX_TEST_MODE: '1',
  FLO_TEST_MODE: '1',
  ORDERIX_PACKAGED: process.env.ORDERIX_PACKAGED || '1',
  ...(fallbackDataDir ? { ORDERIX_DATA_DIR: fallbackDataDir } : {}),
  TS_NODE_PROJECT: path.resolve(__dirname, 'tsconfig.json'),
};

const result = spawnSync(process.execPath, nodeArgs, {
  stdio: 'inherit',
  env,
});

if (fallbackDataDir) {
  fs.rmSync(fallbackDataDir, { recursive: true, force: true });
}

if (result.error) {
  console.error(result.error);
  process.exit(1);
}
process.exit(result.status ?? 1);
