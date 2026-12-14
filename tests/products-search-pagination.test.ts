/**
 * Products catalog pagination + Arabic-folded search (F-4.6/F-3.5):
 * - limit/offset page the list and report total/has_more; legacy callers
 *   omitting both params keep the full unpaginated shape.
 * - search folds أ/إ/آ→ا, ة→ه, ى→ي so typo variants ("احمد", "قهوه",
 *   "شاى", padded "  قهوة  ") hit the stored spellings.
 *
 * Usage: node tests/run-electron-node-test.cjs tests/products-search-pagination.test.ts
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-products-pages-'));
process.env.ORDERIX_DATA_DIR = testDir;

const {
  initTestDb, createApp, startServer, seedOwnerUser,
  assertOrThrow, assertEqualOrThrow, getResults, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const hwLicense = require('../main/services/hardware-license');

async function main() {
  console.log('Products Pagination + Arabic Search Suite');
  console.log('='.repeat(60));
  resetCounters();

  const db = initTestDb();
  hwLicense.setTestForceStatus({ valid: true, tier: 'forever', hwid: 'test-hwid' });
  const { authHeader } = seedOwnerUser(db);

  const seed = db.prepare(
    `INSERT INTO products (id, name, sku, barcode, price, is_active, sort_order) VALUES (?, ?, ?, ?, ?, 1, ?)`,
  );
  seed.run('p-ar-qahwa', 'قهوة عربية', 'SKU-AR-1', '622000000001', 25, 1);
  seed.run('p-ar-ahmed', 'برجر أحمد الشريف', 'SKU-AR-2', '622000000002', 60, 2);
  seed.run('p-ar-shay', 'شاي نعناع', 'SKU-AR-3', '622000000003', 15, 3);
  seed.run('p-en-coffee', 'Espresso', 'SKU-EN-1', '622000000004', 30, 4);
  seed.run('p-en-latte', 'Iced Latte', 'SKU-EN-2', '622000000005', 40, 5);
  seed.run('p-en-mocha', 'Mocha', 'SKU-EN-3', '622000000006', 45, 6);

  const app = createApp({});
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  const getProducts = async (qs: string) => {
    const res = await fetch(`${baseUrl}/api/products?${qs}`, { headers: authHeader });
    assertEqualOrThrow(res.status, 200, `GET /products?${qs} returns 200`);
    return res.json() as Promise<Record<string, any>>;
  };
  const names = (body: Record<string, any>) => (body.products as Array<{ name: string }>).map((p) => p.name);

  try {
    // Legacy shape: no pagination params → full list, no paging fields.
    const legacy = await getProducts('active=1');
    assertOrThrow(Array.isArray(legacy.products) && legacy.products.length >= 6, 'Legacy unpaginated list returns all seeded products');
    assertOrThrow(!('total' in legacy), 'Legacy response carries no pagination fields (backward compatible)');

    // Paginated shape: page slices + total/has_more.
    const page1 = await getProducts('active=1&limit=2&offset=0');
    assertEqualOrThrow(page1.products.length, 2, 'Page 1 returns exactly limit=2 rows');
    assertOrThrow(Number(page1.total) >= 6, 'Page 1 reports total >= seeded count');
    assertEqualOrThrow(page1.has_more, true, 'Page 1 has_more=true when more rows remain');

    const page2 = await getProducts('active=1&limit=2&offset=2');
    assertOrThrow(page2.products[0].id !== page1.products[0].id, 'Page 2 starts after page 1 (no overlap)');

    const clamped = await getProducts('active=1&limit=9999&offset=0');
    assertEqualOrThrow(clamped.limit, 500, 'limit is clamped to 500');

    // Arabic-folded search: typo variants hit stored spellings.
    const ahmed = await getProducts(`active=1&search=${encodeURIComponent('احمد')}`);
    assertOrThrow(names(ahmed).includes('برجر أحمد الشريف'), 'search=احمد matches stored أحمد');

    const qahwa = await getProducts(`active=1&search=${encodeURIComponent('قهوه')}`);
    assertOrThrow(names(qahwa).includes('قهوة عربية'), 'search=قهوه matches stored قهوة');

    const shay = await getProducts(`active=1&search=${encodeURIComponent('شاى')}`);
    assertOrThrow(names(shay).includes('شاي نعناع'), 'search=شاى matches stored شاي');

    const padded = await getProducts(`active=1&search=${encodeURIComponent('  قهوة  ')}`);
    assertOrThrow(names(padded).includes('قهوة عربية'), 'padded search "  قهوة  " matches after trim');

    const latin = await getProducts('active=1&search=espresso');
    assertOrThrow(names(latin).includes('Espresso'), 'Latin search stays case-insensitive');

    const none = await getProducts(`active=1&search=${encodeURIComponent('غيرموجود')}`);
    assertEqualOrThrow(none.products.length, 0, 'Unknown term returns empty list (UI empty state)');

    const { passed, failed, total } = getResults();
    console.log(`\n${passed}/${total} passed, ${failed} failed`);
    process.exit(failed === 0 ? 0 : 1);
  } finally {
    hwLicense.setTestForceStatus(null);
    server.close();
    closeDatabase();
    fs.rmSync(testDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
