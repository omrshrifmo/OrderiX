#!/usr/bin/env node
/**
 * OrderiX ix-abi v1 Partner SDK CLI
 * Zero-dependency Ed25519 keygen, contract validation, signing, and verification for .orxmod bundles.
 */
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

function parseArgs(argv) {
  const args = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith('--')) {
      const k = a.slice(2);
      const v = argv[i + 1] && !argv[i + 1].startsWith('--') ? argv[++i] : 'true';
      args[k] = v;
    } else {
      args._.push(a);
    }
  }
  return args;
}

function validateManifestContract(manifest) {
  if (!String(manifest.ix_abi || '').startsWith('1.')) {
    throw new Error(`Unsupported ix_abi version '${manifest.ix_abi}'; expected 1.x`);
  }
  const moduleId = String(manifest.module_id || '');
  if (!moduleId) throw new Error('manifest.module_id is required');
  const shortId = moduleId.startsWith('orx-') ? moduleId.slice(4) : moduleId;
  const expectedA = `mod_${moduleId.replace(/-/g, '_')}_`;
  const expectedB = `mod_${shortId.replace(/-/g, '_')}_`;
  if (manifest.table_prefix !== expectedA && manifest.table_prefix !== expectedB) {
    throw new Error(`Invalid table_prefix '${manifest.table_prefix}'; expected '${expectedA}' or '${expectedB}'`);
  }
  if (!manifest.capabilities || manifest.capabilities.db_write_prefix !== manifest.table_prefix) {
    throw new Error(`capabilities.db_write_prefix must equal table_prefix ('${manifest.table_prefix}')`);
  }
}

function canonicalPayload(manifest, wasmBytes) {
  const wasmSha = crypto.createHash('sha256').update(wasmBytes).digest('hex');
  return `${manifest.ix_abi}|${manifest.module_id}|${manifest.version}|${manifest.table_prefix}|${wasmSha}`;
}

const args = parseArgs(process.argv.slice(2));
const cmd = args._[0];

if (cmd === 'keygen') {
  const outDir = path.resolve(args['out-dir'] || '.');
  fs.mkdirSync(outDir, { recursive: true });
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519', {
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
  });
  const privPath = path.join(outDir, 'orxmod-signing.key.pem');
  const pubPath = path.join(outDir, 'orxmod-verify.pub.pem');
  fs.writeFileSync(privPath, privateKey, { mode: 0o600 });
  fs.writeFileSync(pubPath, publicKey);
  console.log(JSON.stringify({ ok: true, private_key: privPath, public_key: pubPath }));
} else if (cmd === 'sign') {
  const manifestPath = path.resolve(args.manifest || 'manifest.json');
  const wasmPath = path.resolve(args.wasm || 'plugin.wat');
  const keyPath = path.resolve(args.key || 'orxmod-signing.key.pem');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const wasmBytes = fs.readFileSync(wasmPath);
  validateManifestContract(manifest);
  const payload = canonicalPayload(manifest, wasmBytes);
  const privPem = fs.readFileSync(keyPath, 'utf8');
  const sig = crypto.sign(null, Buffer.from(payload, 'utf8'), privPem);
  manifest.ed25519_signature = sig.toString('hex');
  fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  if (args.bundle) {
    const bundlePath = path.resolve(args.bundle);
    fs.writeFileSync(
      bundlePath,
      JSON.stringify({
        format: 'orxmod-bundle-v1',
        manifest,
        wasm_base64: wasmBytes.toString('base64'),
      }, null, 2),
    );
  }
  console.log(JSON.stringify({ ok: true, module_id: manifest.module_id, signature_hex: manifest.ed25519_signature }));
} else if (cmd === 'verify') {
  const manifestPath = path.resolve(args.manifest || 'manifest.json');
  const wasmPath = path.resolve(args.wasm || 'plugin.wat');
  const pubPath = path.resolve(args.pubkey || 'orxmod-verify.pub.pem');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const wasmBytes = fs.readFileSync(wasmPath);
  validateManifestContract(manifest);
  const payload = canonicalPayload(manifest, wasmBytes);
  const pubPem = fs.readFileSync(pubPath, 'utf8');
  const sigBuf = Buffer.from(String(manifest.ed25519_signature || ''), 'hex');
  const valid = crypto.verify(null, Buffer.from(payload, 'utf8'), pubPem, sigBuf);
  if (!valid) {
    console.error(JSON.stringify({ ok: false, error: 'Invalid Ed25519 signature' }));
    process.exit(1);
  }
  console.log(JSON.stringify({ ok: true, module_id: manifest.module_id, ix_abi: manifest.ix_abi }));
} else {
  console.error('Usage: node scripts/orxmod-sdk.mjs <keygen|sign|verify> [--manifest ...] [--wasm ...] [--key ...] [--pubkey ...]');
  process.exit(1);
}
