#!/usr/bin/env node
/**
 * OrderiX v5.0.0 Ed25519 License Keypair & License File Generator (.orxkey / .orxlic)
 * Supports standard / pro / enterprise editions + features[] + duration tiers.
 * Legacy FloCafe2 .flokey / .flolic keys remain 100% unlocked in OrderiX v5.0.0.
 */
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const TIERS = ['forever', '24h', '3d', '1w', '1m', '3m', '6m', '1y'];
const EDITIONS = {
  standard: ['pos', 'kds', 'floorplan', 'bom'],
  pro: ['pos', 'kds', 'floorplan', 'bom', 'erp', 'safe_vault', 'anti_theft', 'loyalty', 'local_order_hub', 'haccp'],
  enterprise: [
    'pos', 'kds', 'floorplan', 'bom', 'erp', 'safe_vault', 'anti_theft',
    'loyalty', 'local_order_hub', 'core_admin', 'warm_standby', 'iroh_sync', 'haccp', 'eta_ereceipt',
  ],
};

function generateKeypair() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
  return {
    publicKeyPem: publicKey.export({ type: 'spki', format: 'pem' }).toString(),
    privateKeyPem: privateKey.export({ type: 'pkcs8', format: 'pem' }).toString(),
  };
}

function signLicense(privateKeyPem, { tier = 'forever', edition = 'enterprise', hwid = null, storeName = 'OrderiX Cafe', expiresAt = null }) {
  if (!TIERS.includes(tier)) throw new Error(`Invalid tier: ${tier}`);
  if (!EDITIONS[edition]) throw new Error(`Invalid edition: ${edition}`);
  const payloadObj = {
    product: 'OrderiX',
    version: '5.0.0',
    edition,
    tier,
    features: EDITIONS[edition],
    store_name: storeName,
    hwid,
    issued_at: Date.now(),
    expires_at: expiresAt,
  };
  const payload = JSON.stringify(payloadObj);
  const sig = crypto.sign(null, Buffer.from(payload, 'utf8'), privateKeyPem);
  return {
    format: 'orxlic',
    tier,
    edition,
    features: EDITIONS[edition],
    hwid,
    payload,
    signature: sig.toString('base64'),
  };
}

if (require.main === module) {
  const outDir = process.argv[2] || path.join(process.cwd(), '.secrets', 'licenses');
  fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });
  const kp = generateKeypair();
  fs.writeFileSync(path.join(outDir, 'orderix-public.pem'), kp.publicKeyPem, { mode: 0o644 });
  fs.writeFileSync(path.join(outDir, 'orderix-private.orxkey'), kp.privateKeyPem, { mode: 0o600 });
  const sample = signLicense(kp.privateKeyPem, { tier: 'forever', edition: 'enterprise' });
  fs.writeFileSync(path.join(outDir, 'enterprise-forever.orxlic'), JSON.stringify(sample, null, 2), { mode: 0o600 });
  console.log(`Generated OrderiX Ed25519 keypair + sample .orxlic in ${outDir}`);
}

module.exports = { generateKeypair, signLicense, EDITIONS, TIERS };
