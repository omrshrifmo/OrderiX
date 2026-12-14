/**
 * Batch daily-invoice PDF export (F-3.3): bills table stores the total in
 * `total`, so the export must not reference the nonexistent `total_amount`
 * column. Verifies a 200 PDF response with a seeded bill for today.
 *
 * Usage: node tests/run-electron-node-test.cjs tests/bills-batch-pdf.test.ts
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-batch-pdf-'));
process.env.ORDERIX_DATA_DIR = testDir;

const {
  initTestDb, createApp, startServer, seedOwnerUser,
  assertOrThrow, assertEqualOrThrow, getResults, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const hwLicense = require('../main/services/hardware-license');

async function main() {
  console.log('Batch Daily Invoice PDF Suite');
  console.log('='.repeat(60));
  resetCounters();

  const db = initTestDb();
  // initTestDb seeds a throwaway ed25519 license whose key the middleware's
  // module instance may not share; force the sanctioned test status instead.
  hwLicense.setTestForceStatus({ valid: true, tier: 'forever', hwid: 'test-hwid' });
  const { authHeader } = seedOwnerUser(db);
  const orderInfo = db.prepare(
    `INSERT INTO orders (order_number, type, status, subtotal, total) VALUES (?, 'dine_in', 'completed', 100, 115)`,
  ).run('ORD-BATCH-PDF-1');
  const orderId = orderInfo.lastInsertRowid;
  db.prepare(
    `INSERT INTO bills (bill_number, order_id, subtotal, tax_amount, discount_amount, total, payment_status, payment_method)
     VALUES (?, ?, 100, 15, 0, 115, 'paid', 'cash')`,
  ).run('BILL-BATCH-PDF-1', orderId);

  const app = createApp({});
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  try {
    const res = await fetch(`${baseUrl}/api/bills/batch-daily-pdf`, { headers: authHeader });
    assertEqualOrThrow(res.status, 200, 'Batch daily PDF returns 200');
    assertOrThrow(
      (res.headers.get('content-type') || '').includes('application/pdf'),
      'Batch daily PDF content-type is application/pdf',
    );
    const bytes = Buffer.from(await res.arrayBuffer());
    assertOrThrow(bytes.subarray(0, 5).toString('latin1') === '%PDF-', 'Batch daily PDF starts with %PDF- magic');
    assertOrThrow(bytes.includes(Buffer.from('BILL-BATCH-PDF-1')), 'Batch daily PDF contains seeded bill number');
    assertOrThrow(bytes.includes(Buffer.from('115.00')), 'Batch daily PDF renders bill total from `total` column');

    const { passed, failed, total } = getResults();
    console.log(`\n${passed}/${total} passed, ${failed} failed`);
    process.exit(failed === 0 ? 0 : 1);
  } finally {
    server.close();
    closeDatabase();
    fs.rmSync(testDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
