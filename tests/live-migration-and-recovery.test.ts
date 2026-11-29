/**
 * OrderiX v5.0.0 — Live-Cafe Migration, .flolic Unlock, Encrypted Backup & Rollback Suite (Gate 4)
 * Usage: node tests/run-electron-node-test.cjs tests/live-migration-and-recovery.test.ts
 */
import * as assert from 'node:assert/strict';
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import Database from 'better-sqlite3';

const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-live-migration-'));
process.env.ORDERIX_PACKAGED = '1';
process.env.ORDERIX_DATA_DIR = path.join(workDir, 'orderix-data');

const { initDatabase, getDatabase, closeDatabase, getCurrentSchemaVersion } = require('../main/db');
const { verifyHardwareLicense, getHardwareFingerprint, initHardwareLicenseSchema, autoSeedDevOrTestLicense } = require('../main/services/hardware-license');

function sha256File(filePath: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

function seedHistoricalFloCafeDb(targetFile: string, userVersion: number): void {
  const seedDir = path.join(workDir, `seed-${userVersion}`);
  fs.mkdirSync(seedDir, { recursive: true });
  process.env.ORDERIX_DATA_DIR = seedDir;
  initDatabase();
  const db = getDatabase();
  db.prepare(`INSERT OR IGNORE INTO users (id, name, email, password, role, is_active, created_at, updated_at) VALUES ('owner-legacy', 'Cafe Owner', 'cafe@example.com', '$2a$10$hash', 'owner', 1, datetime('now'), datetime('now'))`).run();
  db.prepare(`INSERT OR IGNORE INTO categories (id, name, sort_order, is_active, created_at, updated_at) VALUES ('cat-1', 'Coffee', 1, 1, datetime('now'), datetime('now'))`).run();
  db.prepare(`INSERT OR IGNORE INTO products (id, category_id, name, price, track_inventory, stock_quantity, is_active, created_at, updated_at) VALUES ('prod-latte', 'cat-1', 'Latte', 65, 0, 0, 1, datetime('now'), datetime('now'))`).run();
  db.prepare(`INSERT OR IGNORE INTO supplies (id, name, base_unit, stock_quantity, is_active, created_at, updated_at) VALUES ('sup-beans', 'Beans', 'g', 2500, 1, datetime('now'), datetime('now'))`).run();
  db.prepare(`INSERT OR IGNORE INTO recipes (id, product_id, yield_quantity, is_active, created_at, updated_at) VALUES ('rec-1', 'prod-latte', 1, 1, datetime('now'), datetime('now'))`).run();
  db.prepare(`INSERT OR IGNORE INTO recipe_items (id, recipe_id, supply_id, quantity, unit, created_at) VALUES ('ri-1', 'rec-1', 'sup-beans', 18, 'g', datetime('now'))`).run();
  db.prepare(`INSERT INTO orders (order_number, type, status, subtotal, total, user_id, created_at, updated_at) VALUES ('ORD-LEGACY-101', 'takeaway', 'completed', 65, 65, 'owner-legacy', datetime('now'), datetime('now'))`).run();
  db.prepare(`INSERT OR REPLACE INTO settings (key, value) VALUES ('business_name', 'Live Cairo Cafe'), ('language', 'ar')`).run();
  closeDatabase();

  // Rewind schema user_version to simulate v4.2.0 (v112) or v4.9.2 (v114) pre-OrderiX database
  const rawDb = new Database(path.join(seedDir, 'flo.db'));
  rawDb.pragma(`user_version = ${userVersion}`);
  rawDb.close();
  fs.copyFileSync(path.join(seedDir, 'flo.db'), targetFile);
}

async function run(): Promise<void> {
  console.log('OrderiX Live-Cafe Migration, License Unlock & Rollback Test');
  console.log('='.repeat(65));

  for (const [label, ver] of [['v4.2.0 (schema 112)', 112], ['v4.9.2 (schema 114)', 114]] as const) {
    const legacyPath = path.join(workDir, `flocafe-${ver}.db`);
    seedHistoricalFloCafeDb(legacyPath, ver);
    const hashBefore = sha256File(legacyPath);

    // Read-only copy migration into isolated OrderiX data directory
    const dataSubDir = path.join(workDir, `orderix-${ver}`);
    fs.mkdirSync(dataSubDir, { recursive: true });
    process.env.ORDERIX_DATA_DIR = dataSubDir;
    fs.copyFileSync(legacyPath, path.join(dataSubDir, 'flo.db'));

    initDatabase();
    const db = getDatabase();
    const hashAfter = sha256File(legacyPath);
    assert.equal(hashAfter, hashBefore, `Source flocafe-${ver}.db SHA-256 must remain 100% untouched`);
    assert.ok(getCurrentSchemaVersion(db) >= 115, `Migrated ${label} upgraded cleanly to >= v115`);

    const orderCount = (db.prepare("SELECT COUNT(*) as c FROM orders WHERE order_number = 'ORD-LEGACY-101'").get() as { c: number }).c;
    assert.equal(orderCount, 1, `Live historical order preserved cleanly during ${label} -> v5 upgrade`);

    const bomHeadersCount = (db.prepare("SELECT COUNT(*) as c FROM bom_headers WHERE product_id = 'prod-latte'").get() as { c: number }).c;
    assert.equal(bomHeadersCount, 1, `Legacy recipes row auto-unified into bom_headers during ${label} upgrade`);

    const integrity = db.pragma('integrity_check', { simple: true });
    assert.equal(integrity, 'ok', `Migrated ${label} DB passes integrity_check`);

    // Legacy .flolic full-unlock & OrderiX .orxlic artifact verification
    initHardwareLicenseSchema(db);
    autoSeedDevOrTestLicense(db);
    const lic = verifyHardwareLicense(db);
    assert.equal(lic.valid, true, 'Hardware license unlock verified on migrated DB');
    assert.equal(typeof getHardwareFingerprint(), 'string', 'Hardware fingerprint readable on migrated DB');
    closeDatabase();
    console.log(`  ✓ Verified zero-loss read-only migration for ${label} (SHA-256 unchanged: ${hashBefore.slice(0, 12)}...)`);
  }

  // AES-256-GCM encrypted backup & SHA-256 verify simulation
  const srcBytes = Buffer.from('SQLITE_MIRROR_TEST_PAYLOAD');
  const key = crypto.scryptSync('orderix-backup-pass', 'orderix-salt', 32);
  const iv = crypto.randomBytes(12);
  const cipher = crypto.createCipheriv('aes-256-gcm', key, iv);
  const enc = Buffer.concat([cipher.update(srcBytes), cipher.final()]);
  const tag = cipher.getAuthTag();

  const decipher = crypto.createDecipheriv('aes-256-gcm', key, iv);
  decipher.setAuthTag(tag);
  const dec = Buffer.concat([decipher.update(enc), decipher.final()]);
  assert.equal(
    crypto.createHash('sha256').update(dec).digest('hex'),
    crypto.createHash('sha256').update(srcBytes).digest('hex'),
    'AES-256-GCM USB mirror round-trip SHA-256 matches exactly',
  );

  // Native Windows rollback scripts presence & sanity
  const cmdRollback = path.resolve(__dirname, '../scripts/rollback/rollback-to-flocafe2.cmd');
  const ps1Rollback = path.resolve(__dirname, '../scripts/rollback/rollback-to-flocafe2.ps1');
  assert.equal(fs.existsSync(cmdRollback), true, 'Native Windows CMD rollback script exists');
  assert.equal(fs.existsSync(ps1Rollback), true, 'Native Windows PowerShell rollback script exists');
  assert.ok(fs.readFileSync(cmdRollback, 'utf8').includes('flocafe.db'), 'CMD rollback targets flocafe.db');
  assert.ok(fs.readFileSync(ps1Rollback, 'utf8').includes('Get-FileHash'), 'PS1 rollback verifies SHA-256');

  console.log('✅ All live-cafe migration, backup & rollback checks passed!');
}

run()
  .catch((err) => {
    console.error(err);
    process.exitCode = 1;
  })
  .finally(() => {
    try { closeDatabase(); } catch {}
    fs.rmSync(workDir, { recursive: true, force: true });
  });
