#!/usr/bin/env node
'use strict';

// Generates a CycloneDX 1.5 JSON SBOM from Cargo.lock and package-lock.json files.

const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');

const repoRoot = path.resolve(__dirname, '..', '..');
const outArg = process.argv.find((a) => a.startsWith('--out='));
const outPath = outArg
  ? path.resolve(repoRoot, outArg.slice('--out='.length))
  : path.join(repoRoot, 'dist', 'sbom.cdx.json');

function parseCargoLock(lockPath) {
  if (!fs.existsSync(lockPath)) return [];
  const text = fs.readFileSync(lockPath, 'utf8');
  const blocks = text.split(/\n\[\[package\]\]\n/).slice(1);
  const components = [];
  for (const block of blocks) {
    const nameMatch = block.match(/^name\s*=\s*"([^"]+)"/m);
    const verMatch = block.match(/^version\s*=\s*"([^"]+)"/m);
    if (!nameMatch || !verMatch) continue;
    const name = nameMatch[1];
    const version = verMatch[1];
    const checksumMatch = block.match(/^checksum\s*=\s*"([0-9a-f]{64})"/m);
    const comp = {
      type: 'library',
      name,
      version,
      purl: `pkg:cargo/${encodeURIComponent(name)}@${encodeURIComponent(version)}`,
    };
    if (checksumMatch) {
      comp.hashes = [{ alg: 'SHA-256', content: checksumMatch[1] }];
    }
    components.push(comp);
  }
  return components;
}

function parseNpmLock(lockPath) {
  if (!fs.existsSync(lockPath)) return [];
  const lock = JSON.parse(fs.readFileSync(lockPath, 'utf8'));
  const packages = lock.packages || {};
  const seen = new Set();
  const components = [];
  for (const [pkgPath, meta] of Object.entries(packages)) {
    if (!pkgPath || !meta || !meta.version) continue;
    const idx = pkgPath.lastIndexOf('node_modules/');
    const name = idx >= 0 ? pkgPath.slice(idx + 'node_modules/'.length) : pkgPath;
    const key = `${name}@${meta.version}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const comp = {
      type: 'library',
      name,
      version: meta.version,
      purl: `pkg:npm/${name.startsWith('@') ? name.replace('@', '%40') : name}@${encodeURIComponent(meta.version)}`,
    };
    if (meta.license && typeof meta.license === 'string') {
      comp.licenses = [{ license: { id: meta.license } }];
    }
    components.push(comp);
  }
  return components;
}

const pkg = JSON.parse(fs.readFileSync(path.join(repoRoot, 'package.json'), 'utf8'));
const cargoComponents = parseCargoLock(path.join(repoRoot, 'Cargo.lock'));
const npmComponents = [
  ...parseNpmLock(path.join(repoRoot, 'package-lock.json')),
  ...parseNpmLock(path.join(repoRoot, 'frontend', 'package-lock.json')),
];

const dedup = new Map();
for (const c of [...cargoComponents, ...npmComponents]) {
  if (!dedup.has(c.purl)) dedup.set(c.purl, c);
}
const components = Array.from(dedup.values()).sort((a, b) => a.purl.localeCompare(b.purl));

const sbom = {
  bomFormat: 'CycloneDX',
  specVersion: '1.5',
  serialNumber: `urn:uuid:${crypto.randomUUID()}`,
  version: 1,
  metadata: {
    timestamp: new Date().toISOString(),
    component: {
      type: 'application',
      name: pkg.name || 'orderix',
      version: pkg.version || '6.3.3',
    },
    tools: [{ vendor: 'OrderiX', name: 'generate-sbom.cjs', version: '1.0.0' }],
  },
  components,
};

fs.mkdirSync(path.dirname(outPath), { recursive: true });
fs.writeFileSync(outPath, JSON.stringify(sbom, null, 2) + '\n', 'utf8');
console.log(
  JSON.stringify({
    ok: true,
    output: outPath,
    cargo_components: cargoComponents.length,
    npm_components: npmComponents.length,
    total_unique_components: components.length,
  }),
);
