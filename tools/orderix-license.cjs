#!/usr/bin/env node
/**
 * OrderiX operator CLI — issue and transfer customer licenses safely.
 * Customer files MUST use the .orxkey extension: the app's activation
 * picker filters for it, while the signed JSON envelope format inside
 * is named "orxlic".
 *
 * Wraps owner-system/license-generator.cjs signLicense() with the EXISTING
 * production key (`.secrets/licenses/orderix-private.orxkey`). This tool can
 * never rotate the keypair: rotation stays behind license-generator.cjs's
 * explicit `--rotate-keys --confirm-overwrite` gate.
 *
 * Commands:
 *   issue     --hwid <32-hex> [--tier forever|24h|3d|1w|1m|3m|6m|1y]
 *             [--edition standard|pro|enterprise] [--store "Name"]
 *             [--days N | --expires <ISO>] --out <customer.orxkey> [--force]
 *   verify    --file <customer.orxkey>  (offline signature + payload check)
 *   transfer  --hwid <new-32-hex> ...  (prints the exact activation calls for
 *             the new machine; signing happens only with --issue)
 *
 * Safety: refuses to overwrite an existing output file without --force;
 * refuses malformed HWIDs; never prints key material.
 */
'use strict';
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const REPO = path.resolve(__dirname, '..');
const GEN = path.join(REPO, 'owner-system', 'license-generator.cjs');
const PRIV_PATH = path.join(REPO, '.secrets', 'licenses', 'orderix-private.orxkey');
const PUB_PATH = path.join(REPO, '.secrets', 'licenses', 'orderix-public.pem');
// Public key compiled into the server binary (license.rs ORDERIX_DEFAULT_PUBLIC_KEY_PEM).
const COMPILED_PUB_PEM =
  '-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAhcMctamk5b5QuwYlov5bvbbls0vTdyBsUBWM87VcF8w=\n-----END PUBLIC KEY-----';
const HWID_RE = /^[0-9a-f]{32}$/;

function fail(msg) {
  console.error(`error: ${msg}`);
  process.exit(2);
}

function parseArgs(argv) {
  const cmd = argv[0];
  const opts = {};
  for (let i = 1; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) fail(`unexpected argument: ${a}`);
    const eq = a.indexOf('=');
    if (eq > -1) opts[a.slice(2, eq)] = a.slice(eq + 1);
    else if (i + 1 < argv.length && !argv[i + 1].startsWith('--')) opts[a.slice(2)] = argv[++i];
    else opts[a.slice(2)] = true;
  }
  return { cmd, opts };
}

function loadGenerator() {
  if (!fs.existsSync(GEN)) fail(`generator not found: ${GEN}`);
  if (!fs.existsSync(PRIV_PATH)) fail(`production private key not found: ${PRIV_PATH}`);
  return require(GEN);
}

function checkHwid(hwid, label = '--hwid') {
  if (!hwid || !HWID_RE.test(String(hwid).toLowerCase())) {
    fail(`${label} must be the machine fingerprint: 32 lowercase hex chars (from GET /api/health "hwid" on the customer machine)`);
  }
  return String(hwid).toLowerCase();
}

function resolveExpiry(opts) {
  if (opts.expires) {
    const t = Date.parse(opts.expires);
    if (Number.isNaN(t)) fail(`--expires is not a valid date: ${opts.expires}`);
    return t;
  }
  if (opts.days !== undefined) {
    const d = Number(opts.days);
    if (!Number.isFinite(d) || d <= 0) fail('--days must be a positive number');
    return Date.now() + d * 86_400_000;
  }
  return null; // tier default / forever
}

function issue(opts, { dryRun = false } = {}) {
  const g = loadGenerator();
  const hwid = checkHwid(opts.hwid);
  const tier = opts.tier || 'forever';
  const edition = opts.edition || 'enterprise';
  if (!g.TIERS.includes(tier)) fail(`--tier must be one of: ${g.TIERS.join(', ')}`);
  if (!g.EDITIONS[edition]) fail(`--edition must be one of: ${Object.keys(g.EDITIONS).join(', ')}`);
  const out = opts.out;
  if (!out) fail('--out <customer.orxkey> is required');
  if (!dryRun && fs.existsSync(out) && !opts.force) {
    fail(`refusing to overwrite existing file: ${out} (pass --force to replace)`);
  }
  const expiresAt = resolveExpiry(opts);
  const priv = fs.readFileSync(PRIV_PATH, 'utf8');
  const env = g.signLicense(priv, {
    tier,
    edition,
    hwid,
    storeName: opts.store || 'OrderiX Cafe',
    expiresAt,
  });
  // Self-check with the compiled-in production public key before writing.
  const ok = verifyEnvelope(env, COMPILED_PUB_PEM);
  if (!ok) fail('self-check failed: freshly signed envelope does not verify against the compiled public key; nothing written');
  if (dryRun) {
    console.log(JSON.stringify({ dryRun: true, wouldWrite: out, tier, edition, hwid, expiresAt }, null, 2));
    return env;
  }
  fs.mkdirSync(path.dirname(path.resolve(out)), { recursive: true, mode: 0o700 });
  fs.writeFileSync(out, JSON.stringify(env, null, 2), { mode: 0o600 });
  console.log(`issued: ${out}`);
  console.log(JSON.stringify({ tier, edition, hwid, store: env.payload ? JSON.parse(env.payload).store_name : undefined, expiresAt }, null, 2));
  return env;
}

function verifyEnvelope(env, pubPem) {
  try {
    const sig = Buffer.from(env.signature, 'base64');
    return crypto.verify(null, Buffer.from(env.payload, 'utf8'), pubPem, sig);
  } catch {
    return false;
  }
}

function verify(opts) {
  const file = opts.file;
  if (!file || !fs.existsSync(file)) fail('--file <customer.orxkey> is required and must exist');
  let env;
  try {
    env = JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch {
    fail(`not valid JSON: ${file}`);
  }
  const payload = JSON.parse(env.payload || '{}');
  const sigOk = verifyEnvelope(env, COMPILED_PUB_PEM);
  let keyMatchesCompiled = null;
  if (fs.existsSync(PUB_PATH)) {
    keyMatchesCompiled = fs.readFileSync(PUB_PATH, 'utf8').trim() === COMPILED_PUB_PEM.trim();
  }
  const summary = {
    file,
    signature_valid_against_compiled_key: sigOk,
    key_file_matches_compiled_key: keyMatchesCompiled,
    format: env.format,
    tier: env.tier,
    edition: env.edition,
    hwid: env.hwid ?? payload.hwid ?? null,
    store_name: payload.store_name ?? null,
    issued_at: payload.issued_at ? new Date(payload.issued_at).toISOString() : null,
    expires_at: payload.expires_at ? new Date(payload.expires_at).toISOString() : null,
  };
  console.log(JSON.stringify(summary, null, 2));
  if (!sigOk) process.exit(1);
  return summary;
}

function transfer(opts) {
  const newHwid = checkHwid(opts.hwid || opts['new-hwid'], '--hwid (new machine)');
  console.log('Hardware transfer — run on the NEW machine after issuing its replacement key:');
  console.log('');
  console.log('  1. Issue a replacement key bound to the new machine:');
  console.log(`     node tools/orderix-license.cjs issue --hwid ${newHwid} --tier ${opts.tier || 'forever'} --edition ${opts.edition || 'enterprise'} --out <customer>.orxkey`);
  console.log('');
  console.log('  2. Log in as owner on the new machine, then activate with force:');
  console.log('     POST /api/license/activate?force=true   (Authorization: Bearer <owner token>, body = license file contents)');
  console.log('');
  console.log('  Notes: a key bound to the OLD machine will be rejected here (hardware_mismatch).');
  console.log('  Bare re-activation without ?force=true stays blocked (409) while a valid license is active.');
  if (opts.issue) {
    console.log('');
    console.log('(--issue given: signing the replacement key now)');
    issue({ ...opts, hwid: newHwid });
  }
}

function main() {
  const { cmd, opts } = parseArgs(process.argv.slice(2));
  switch (cmd) {
    case 'issue':
      issue(opts, { dryRun: !!opts['dry-run'] });
      break;
    case 'verify':
      verify(opts);
      break;
    case 'transfer':
      transfer(opts);
      break;
    case undefined:
    case '--help':
    case 'help':
      console.log('usage: node tools/orderix-license.cjs <issue|verify|transfer> [options]  (see header of this file)');
      break;
    default:
      fail(`unknown command: ${cmd} (expected issue | verify | transfer)`);
  }
}

if (require.main === module) main();

module.exports = { issue, verify, transfer, verifyEnvelope, COMPILED_PUB_PEM };
