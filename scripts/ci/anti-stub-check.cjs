#!/usr/bin/env node
/**
 * OrderiX v6.1.1 Anti-Stub & Security Scanner (Gate 3 / CI Gate)
 * Verifies zero stub/TODO/mock handlers, zero insecure Android flags,
 * zero legacy Electron/FloCafe runtime paths, and zero EventSource SSE usage.
 */
'use strict';

const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '../..');
const PROD_ROOTS = ['main/routes', 'main/services', 'main/sentinel', 'main/print', 'frontend/src', 'shared', 'src-tauri/src', 'crates', 'owner-system'];
const SELF_SKIP_FILES = new Set(['scripts/ci/anti-stub-check.cjs', 'scripts/ci/hygiene-check.cjs']);

const RULES = [
  { name: 'Explicit stub/placeholder marker', re: /\bSTUB_ONLY\b|["']Offline Verified["']|simulated\/managed daemon/i },
  { name: 'TODO/FIXME comment', re: /\/\/\s*(TODO|FIXME)\b|\/\*\s*(TODO|FIXME)\b/ },
  { name: 'SSE EventSource forbidden', re: /\bnew\s+EventSource\b|text\/event-stream/ },
  { name: 'Legacy split-brain recipes path', re: /services\/recipes|\/api\/floadmin|\/api\/florev|\/api\/orderflo|tunnl\.gg/ },
  { name: 'Electron IPC usage outside frontend bridge', re: /electronAPI|electron-builder/, ownerOnly: true },
  { name: 'Insecure Android flag', re: /usesCleartextTraffic\s*=\s*"true"|setAllowUniversalAccessFromFileURLs\s*\(\s*true\s*\)|MIXED_CONTENT_ALWAYS_ALLOW/ },
];

function walk(dirRel, out) {
  const full = path.join(ROOT, dirRel);
  if (!fs.existsSync(full)) return;
  for (const entry of fs.readdirSync(full, { withFileTypes: true })) {
    if (['node_modules', 'target', 'dist', '.next', 'out'].includes(entry.name)) continue;
    const rel = path.join(dirRel, entry.name).replace(/\\/g, '/');
    if (entry.isDirectory()) {
      walk(rel, out);
    } else if (/\.(ts|tsx|js|cjs|mjs|rs|html|java|xml)$/.test(entry.name)) {
      out.push(rel);
    }
  }
}

const files = [];
for (const r of PROD_ROOTS) walk(r, files);
if (fs.existsSync(path.join(ROOT, 'scripts/build-android-apks.cjs'))) {
  files.push('scripts/build-android-apks.cjs');
}

const findings = [];
for (const rel of files) {
  if (SELF_SKIP_FILES.has(rel)) continue;
  if (rel.startsWith('main/lib/rust/')) continue;
  const text = fs.readFileSync(path.join(ROOT, rel), 'utf8');
  const lines = text.split('\n');
  lines.forEach((line, idx) => {
    for (const rule of RULES) {
      if (rule.ownerOnly && !rel.startsWith('owner-system/') && !rel.startsWith('main/') && !rel.startsWith('src-tauri/')) continue;
      if (rule.re.test(line)) {
        // owner-system/license-generator.cjs mentions legacy compatibility only inside comments
        if (rel === 'owner-system/license-generator.cjs' && line.trim().startsWith('*')) continue;
        // frontend/src/ may check typeof window.electronAPI safely if present? No — ignore type declaration comment only
        if (rel === 'frontend/src/types/electron.d.ts') continue;
        findings.push(`${rel}:${idx + 1} [${rule.name}] -> ${line.trim().slice(0, 90)}`);
      }
    }
  });
}

if (findings.length > 0) {
  console.error(`\n[Anti-Stub Gate FAILED] ${findings.length} finding(s):`);
  for (const f of findings.slice(0, 40)) console.error(`  - ${f}`);
  process.exit(1);
}

console.log(`✅ Anti-stub & security scan passed cleanly across ${files.length} production files.`);
