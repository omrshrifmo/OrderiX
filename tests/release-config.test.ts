import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';

function readJson<T>(relPath: string): T {
  const fullPath = path.join(__dirname, '..', relPath);
  return JSON.parse(fs.readFileSync(fullPath, 'utf8')) as T;
}

interface TauriConf {
  productName: string;
  version: string;
  identifier: string;
  bundle?: {
    active?: boolean;
    targets?: string[];
    windows?: {
      nsis?: {
        displayLanguageSelector?: boolean;
        languages?: string[];
        installMode?: string;
      };
    };
  };
}

interface PackageJson {
  name: string;
  version: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
}

function run(): void {
  const pkg = readJson<PackageJson>('package.json');
  assert.equal(pkg.name, 'orderix', 'package.json name must be orderix');
  assert.equal(pkg.version, '6.2.0', 'package.json version must be 6.2.0');
  assert.equal(pkg.dependencies?.electron, undefined, 'electron must not exist in dependencies');
  assert.equal(pkg.devDependencies?.electron, undefined, 'electron must not exist in devDependencies');
  assert.equal(pkg.devDependencies?.['electron-builder'], undefined, 'electron-builder must not exist in devDependencies');

  const mainTauri = readJson<TauriConf>('src-tauri/tauri.conf.json');
  assert.equal(mainTauri.productName, 'OrderiX');
  assert.equal(mainTauri.version, '6.2.0');
  assert.equal(mainTauri.identifier, 'com.orderix.pos');
  assert.deepEqual(mainTauri.bundle?.targets, ['nsis', 'appimage'], 'Windows target must be NSIS-only alongside Linux AppImage');
  assert.ok(!mainTauri.bundle?.targets?.includes('appx'), 'appx target must never be enabled');
  assert.deepEqual(mainTauri.bundle?.windows?.nsis?.languages, ['English', 'Arabic'], 'NSIS installer must support English and Arabic');

  const ownerTauri = readJson<TauriConf>('owner-system/src-tauri/tauri.conf.json');
  assert.equal(ownerTauri.productName, 'OrderiX Owner');
  assert.equal(ownerTauri.identifier, 'com.orderix.ownerdesktop');
  assert.deepEqual(ownerTauri.bundle?.targets, ['nsis', 'appimage']);

  const waWorkerPkg = readJson<PackageJson>('sidecars/wa-worker/package.json');
  assert.equal(waWorkerPkg.version, pkg.version, 'sidecars/wa-worker/package.json version must match package.json');

  const snapcraftYaml = fs.readFileSync(path.join(__dirname, '../snap/snapcraft.yaml'), 'utf8');
  assert.ok(
    new RegExp(`^version:\\s*['"]?${pkg.version.replace(/\./g, '\\.')}['"]?\\s*$`, 'm').test(snapcraftYaml),
    `snap/snapcraft.yaml version must match package.json (${pkg.version})`,
  );

  const gitignore = fs.readFileSync(path.join(__dirname, '../.gitignore'), 'utf8');
  assert.ok(gitignore.includes('.secrets'), '.gitignore must exclude .secrets');
  assert.ok(gitignore.includes('*.jks'), '.gitignore must exclude *.jks');

  if (!process.env.CI) {
    const preCommit = path.join(__dirname, '../.git/hooks/pre-commit');
    assert.equal(fs.existsSync(preCommit), true, '.git/hooks/pre-commit must be installed');
  }
  const metainfo = fs.readFileSync(path.join(__dirname, '../assets/com.orderix.pos.metainfo.xml'), 'utf8');
  assert.ok(metainfo.includes('com.orderix.pos'), 'Linux metainfo must carry com.orderix.pos ID');

  console.log('✅ OrderiX v6.2.0 release config integrity checks passed');
}

run();
