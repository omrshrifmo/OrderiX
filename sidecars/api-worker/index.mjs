#!/usr/bin/env node
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import Module from 'node:module';
import sea from 'node:sea';

// Extract embedded better_sqlite3.node when running as a Node SEA
if (sea.isSea()) {
  const nativeDir = path.join(os.tmpdir(), 'orderix-api-worker-native', process.versions.node);
  fs.mkdirSync(nativeDir, { recursive: true });
  const nativePath = path.join(nativeDir, 'better_sqlite3.node');
  const asset = Buffer.from(sea.getRawAsset('better_sqlite3.node'));
  if (!fs.existsSync(nativePath) || fs.statSync(nativePath).size !== asset.length) {
    fs.writeFileSync(nativePath, asset);
  }
  const nativeMod = { exports: {} };
  process.dlopen(nativeMod, nativePath);
  globalThis.__orderixNativeSqlite = nativeMod.exports;
  process.env.ORDERIX_NATIVE_SQLITE_PATH = nativePath;

  const origLoad = Module._load;
  Module._load = function (request, parent, isMain) {
    if (typeof request === 'string' && request.endsWith('better_sqlite3.node')) {
      return origLoad.call(this, nativePath, parent, isMain);
    }
    return origLoad.call(this, request, parent, isMain);
  };
}

const internalPort = Number(process.env.ORDERIX_INTERNAL_API_PORT || '3011');
if ([3001, 3002, 3003, 3009].includes(internalPort)) {
  console.error(`[orderix-api-worker] Refusing to bind reserved Rust core port ${internalPort}`);
  process.exit(1);
}

process.env.PORT = String(internalPort);
process.env.ORDERIX_INTERNAL_API_HOST = '127.0.0.1';
process.env.NODE_ENV = process.env.NODE_ENV || 'production';

async function main() {
  const { initDatabase } = await import('../../main/db.ts');
  const { startServer } = await import('../../main/server.ts');

  initDatabase();

  await startServer();
  console.log(`[orderix-api-worker] Express API listening on http://127.0.0.1:${internalPort}`);
}

main().catch((err) => {
  console.error('[orderix-api-worker] Fatal startup error:', err);
  process.exit(1);
});
