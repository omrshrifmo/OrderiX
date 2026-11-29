#!/usr/bin/env node
/**
 * OrderiX Zero-Slop Pre-Commit & CI Hygiene Gate
 * Blocks forbidden files, secrets, upstream lineage strings, TS escape hatches, and stub markers.
 */
const fs = require('fs');
const path = require('path');
const { execSync } = require('child_process');

const ROOT = path.resolve(__dirname, '../..');
const SELF_REL = 'scripts/ci/hygiene-check.cjs';
const mode = process.argv.includes('--staged') ? 'staged' : 'all';
const skipTsMarkers = process.argv.includes('--paths-and-strings-only');

function listFiles() {
  if (mode === 'staged') {
    const out = execSync('git diff --cached --name-only --diff-filter=ACMR', {
      cwd: ROOT,
      encoding: 'utf8',
    });
    return out.split('\n').map((s) => s.trim()).filter(Boolean);
  }
  const files = [];
  const skipDirs = new Set(['.git', 'node_modules', 'dist', 'release', 'target', '.next', 'out', '.cache', '.secrets']);
  function walk(dir) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (skipDirs.has(entry.name)) continue;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else {
        files.push(path.relative(ROOT, full).replace(/\\/g, '/'));
      }
    }
  }
  walk(ROOT);
  return files;
}

const FORBIDDEN_PATH_PATTERNS = [
  { name: 'IDE/agent churn (.cursor)', re: /(^|\/)\.cursor(\/|$)/ },
  { name: 'IDE/agent churn (.kiro)', re: /(^|\/)\.kiro(\/|$)/ },
  { name: 'Learning churn (*.learning*)', re: /\.learning/i },
  { name: 'Database file (*.db)', re: /\.db$/i },
  { name: 'Database WAL/SHM/backup', re: /\.db-(wal|shm)$|\.db\.backup/i },
  { name: 'Keystore (*.jks/*.keystore)', re: /\.(jks|keystore)$/i },
  { name: 'Dotenv secret (.env)', re: /(^|\/)\.env(\.(?!example$).*)?$/i },
];

// Built dynamically so this scanner does not trigger on its own source.
const FORBIDDEN_STRINGS = [
  { name: 'Hardcoded legacy keystore pass', re: new RegExp(['flo', 'cafe123'].join(''), 'i') },
  { name: 'Upstream org', re: new RegExp(['CodifyApps', 'PrivateLimited'].join(''), 'i') },
  { name: 'Upstream repo', re: new RegExp(['FreeOpen', 'SourcePOS'].join(''), 'i') },
  { name: 'Upstream domain', re: new RegExp(['flo', 'pos\\.com'].join(''), 'i') },
  { name: 'Upstream telemetry', re: new RegExp(['Post', 'Hog'].join(''), 'i') },
  { name: 'Legacy bundle ID', re: new RegExp(['com\\.flo', '\\.desktop'].join(''), 'i') },
];

const PROD_CODE_RE = /^(main\/routes|main\/services|main\/sentinel|main\/print|frontend\/src|shared|src-tauri\/src|crates|owner-system)\//;
const TS_ESCAPE_RE = /\bas\s+any\b|@ts-ignore|@ts-nocheck/;
const STUB_MARKER_RE = /\/\/\s*(TODO|FIXME|STUB)\b|\/\*\s*(TODO|FIXME|STUB)\b|\b(TODO|FIXME):|\bSTUB_ONLY\b|["']Offline Verified["']/;

const violations = [];
const files = listFiles();

for (const rel of files) {
  for (const rule of FORBIDDEN_PATH_PATTERNS) {
    if (rule.re.test(rel)) {
      violations.push(`${rel}: forbidden path (${rule.name})`);
    }
  }
  if (rel === SELF_REL || rel.startsWith('scripts/hooks/')) continue;

  const full = path.join(ROOT, rel);
  if (!fs.existsSync(full) || fs.statSync(full).isDirectory()) continue;
  const buf = fs.readFileSync(full);
  if (buf.includes(0)) continue; // skip binary assets
  const text = buf.toString('utf8');
  const lines = text.split('\n');

  lines.forEach((line, idx) => {
    for (const s of FORBIDDEN_STRINGS) {
      if (s.re.test(line)) {
        violations.push(`${rel}:${idx + 1}: forbidden string (${s.name})`);
      }
    }
    if (!skipTsMarkers && PROD_CODE_RE.test(rel) && /\.(ts|tsx|js|jsx|rs)$/.test(rel)) {
      if (TS_ESCAPE_RE.test(line)) {
        violations.push(`${rel}:${idx + 1}: TypeScript escape hatch (${line.trim().slice(0, 80)})`);
      }
      if (STUB_MARKER_RE.test(line)) {
        violations.push(`${rel}:${idx + 1}: stub/TODO marker (${line.trim().slice(0, 80)})`);
      }
    }
  });
}

if (violations.length > 0) {
  console.error(`\n[Hygiene Gate FAILED] Found ${violations.length} violation(s):`);
  for (const v of violations.slice(0, 50)) {
    console.error(`  - ${v}`);
  }
  if (violations.length > 50) {
    console.error(`  ... and ${violations.length - 50} more`);
  }
  process.exit(1);
}

console.log(`[Hygiene Gate PASSED] Checked ${files.length} files (${mode} mode) — 0 violations.`);
