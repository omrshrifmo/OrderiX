/**
 * Wave B-1 Commit B1: local-generic zero-rate tax fallback.
 *
 * A first-run merchant has no country tax pack installed, so the active pack
 * is the bundled `local-generic` (zero rules). Creating an order for a
 * product categorized `standard` must return 201 with 0.00 tax instead of
 * HTTP 400 "no tax rules apply to category standard". Real country packs
 * keep strict enforcement (covered by test:tax-engine / test:tax-pack-*).
 *
 * Usage: node tests/run-electron-node-test.cjs tests/local-generic-tax-fallback.test.ts
 */
const Module = require('module');
const originalLoad = Module._load;
const fs = require('fs');
const os = require('os');
const path = require('path');
const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'flo-local-generic-tax-'));
Module._load = function (request: string, parent: unknown, isMain: boolean) {
  if (request === 'electron') return { app: { isPackaged: true, getPath: () => testDir, getVersion: () => 'test' } };
  return originalLoad.apply(this, arguments as any);
};

process.env.JWT_SECRET = 'test-secret-local-generic-tax';

const {
  initTestDb, createApp, startServer, api, assertEqualOrThrow, getResults, resetCounters, closeDatabase,
  seedOwnerUser, seedCategory, seedProduct,
} = require('./helpers/test-setup');
const { orderRoutes } = require('../main/routes/orders');
const { registerRoutes } = require('../main/routes/index');

async function main() {
  console.log('local-generic zero-rate tax fallback (Wave B-1 B1)');
  console.log('='.repeat(60));
  resetCounters();

  const db = initTestDb(); // fresh DB: only the bundled local-generic pack, taxes enabled
  const { authHeader } = seedOwnerUser(db);
  seedCategory(db, 'cat-generic', 'Generic');
  seedProduct(db, 'prod-generic-100', 'cat-generic', 'Hundred', 100,
    { tax_category_id: 'standard', tax_behavior: 'exclusive' });

  const app = createApp({ '/api/orders': orderRoutes });
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  try {
    const created = await api(baseUrl, '/api/orders', {
      method: 'POST', headers: authHeader,
      body: { type: 'takeaway', items: [{ product_id: 'prod-generic-100', quantity: 2 }] },
    });
    assertEqualOrThrow(created.status, 201, 'order under local-generic returns 201');
    const row = db.prepare('SELECT * FROM orders WHERE id = ?').get(created.data.order.id) as any;
    assertEqualOrThrow(row.subtotal, 200, 'subtotal 200');
    assertEqualOrThrow(row.tax_amount, 0, 'tax_amount 0.00 under zero-rule pack');
    assertEqualOrThrow(row.total, 200, 'total equals subtotal (balanced, round_off 0)');
    assertEqualOrThrow(row.round_off, 0, 'round_off 0');
  } finally {
    await new Promise<void>((r) => server.close(() => r()));
    closeDatabase();
  }

  const results = getResults();
  console.log(`\n${results.passed}/${results.total} passed`);
  if (results.failed > 0) process.exit(1);
}

main().catch((e) => { console.error(e); process.exit(1); });
