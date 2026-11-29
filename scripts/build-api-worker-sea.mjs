#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, '..');
const entryPath = path.join(rootDir, 'sidecars', 'api-worker', 'index.mjs');
const outDir = path.join(rootDir, 'src-tauri', 'binaries');
const tmpDir = path.join(rootDir, '.tmp-api-sea');

function detectTargetTriple() {
  const args = process.argv.slice(2);
  const idx = args.indexOf('--target');
  if (idx >= 0 && args[idx + 1]) return args[idx + 1];
  if (process.env.TAURI_ENV_TARGET_TRIPLE) return process.env.TAURI_ENV_TARGET_TRIPLE;
  if (process.env.CARGO_BUILD_TARGET) return process.env.CARGO_BUILD_TARGET;

  const key = `${process.platform}-${process.arch}`;
  const map = {
    'linux-x64': 'x86_64-unknown-linux-gnu',
    'linux-arm64': 'aarch64-unknown-linux-gnu',
    'win32-x64': 'x86_64-pc-windows-msvc',
    'darwin-x64': 'x86_64-apple-darwin',
    'darwin-arm64': 'aarch64-apple-darwin',
  };
  if (!map[key]) {
    throw new Error(`Unsupported host platform/arch for SEA target auto-detection: ${key}`);
  }
  return map[key];
}

function run(cmd, args, cwd = rootDir) {
  execFileSync(cmd, args, {
    cwd,
    stdio: 'inherit',
    shell: process.platform === 'win32',
  });
}

const targetTriple = detectTargetTriple();
const isWindows = targetTriple.includes('windows');
const isDarwin = targetTriple.includes('apple-darwin');
const ext = isWindows ? '.exe' : '';
const outBin = path.join(outDir, `orderix-api-worker-${targetTriple}${ext}`);

const releaseNodePath = path.join(
  rootDir,
  'node_modules',
  'better-sqlite3',
  'build',
  'Release',
  'better_sqlite3.node',
);
const prebuildNodePath = path.join(
  rootDir,
  'node_modules',
  'better-sqlite3',
  'prebuilds',
  `${process.platform}-${process.arch}.node`,
);
const sqliteNodePath = fs.existsSync(releaseNodePath) ? releaseNodePath : prebuildNodePath;
if (!fs.existsSync(sqliteNodePath)) {
  throw new Error(`Missing native addon: ${releaseNodePath} (and ${prebuildNodePath}). Run npm ci / npm rebuild better-sqlite3 first.`);
}

fs.rmSync(tmpDir, { recursive: true, force: true });
fs.mkdirSync(tmpDir, { recursive: true });
fs.mkdirSync(outDir, { recursive: true });

const bundlePath = path.join(tmpDir, 'api-worker.cjs');
const blobPath = path.join(tmpDir, 'sea-prep.blob');
const seaConfigPath = path.join(tmpDir, 'sea-config.json');

console.log('[api-worker-sea] Bundling sidecars/api-worker/index.mjs with esbuild...');
run('npx', [
  '--no-install',
  'esbuild',
  entryPath,
  '--bundle',
  '--platform=node',
  '--target=node22',
  '--format=cjs',
  '--external:electron',
  '--external:@whiskeysockets/baileys',
  `--outfile=${bundlePath}`,
]);

// In Node SEA, embedderRequire cannot load .node addons from disk; use process.dlopen'd export.
const bundledCode = fs.readFileSync(bundlePath, 'utf8');
fs.writeFileSync(
  bundlePath,
  bundledCode.replace(
    /function getBinding\([^)]*\)\s*\{/g,
    '$& if (globalThis.__orderixNativeSqlite) return globalThis.__orderixNativeSqlite;',
  ),
);

const assets = {
  'better_sqlite3.node': sqliteNodePath,
};

const nodeMajor = Number(process.versions.node.split('.')[0]);

if (nodeMajor >= 25) {
  fs.writeFileSync(
    seaConfigPath,
    JSON.stringify(
      {
        main: bundlePath,
        executable: process.execPath,
        output: outBin,
        disableExperimentalSEAWarning: true,
        useSnapshot: false,
        useCodeCache: false,
        assets,
      },
      null,
      2,
    ),
  );
  console.log(`[api-worker-sea] Building SEA with node --build-sea (Node v${process.versions.node})...`);
  run(process.execPath, ['--build-sea', seaConfigPath]);
} else {
  fs.writeFileSync(
    seaConfigPath,
    JSON.stringify(
      {
        main: bundlePath,
        output: blobPath,
        disableExperimentalSEAWarning: true,
        useSnapshot: false,
        useCodeCache: false,
        assets,
      },
      null,
      2,
    ),
  );

  console.log('[api-worker-sea] Generating SEA preparation blob...');
  run(process.execPath, ['--experimental-sea-config', seaConfigPath]);

  console.log(`[api-worker-sea] Copying Node runtime to ${path.relative(rootDir, outBin)}...`);
  fs.copyFileSync(process.execPath, outBin);

  if (isDarwin) {
    run('codesign', ['--remove-signature', outBin]);
  }

  const postjectArgs = [
    '--no-install',
    'postject',
    outBin,
    'NODE_SEA_BLOB',
    blobPath,
    '--sentinel-fuse',
    'NODE_SEA_FUSE_fce680ab2cc467b6e072b8b5df1996b2',
  ];
  if (isDarwin) {
    postjectArgs.push('--macho-segment-name', 'NODE_SEA');
  }

  console.log('[api-worker-sea] Injecting SEA blob with postject...');
  run('npx', postjectArgs);
}

if (!isWindows) {
  fs.chmodSync(outBin, 0o755);
}

fs.rmSync(tmpDir, { recursive: true, force: true });

const sizeMb = (fs.statSync(outBin).size / (1024 * 1024)).toFixed(2);
console.log(`[api-worker-sea] Built ${path.relative(rootDir, outBin)} (${sizeMb} MB)`);
