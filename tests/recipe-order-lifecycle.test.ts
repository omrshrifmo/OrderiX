/**
 * Unified BOM depletion & exclusivity across the order lifecycle.
 *
 * Usage: node tests/run-electron-node-test.cjs tests/recipe-order-lifecycle.test.ts
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-bom-lifecycle-'));
process.env.ORDERIX_DATA_DIR = testDir;

const {
  initTestDb, createApp, startServer,
  seedOwnerUser, seedManagerUser, seedCategory, seedProduct, seedTable,
  api, assertEqualOrThrow, getResults, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const { createSupply, getSupply } = require('../main/services/supplies');

function stockOf(db: ReturnType<typeof initTestDb>, id: string): number {
  return Number(getSupply(db, id).stock_quantity);
}

function stockLogCount(db: ReturnType<typeof initTestDb>, targetId: string, refType: string): number {
  const row = db.prepare('SELECT COUNT(*) AS c FROM stock_logs WHERE target_id = ? AND reference_type = ?')
    .get(targetId, refType) as { c: number };
  return Number(row?.c || 0);
}

async function main() {
  console.log('Unified BOM order lifecycle test');
  console.log('='.repeat(65));
  resetCounters();

  const db = initTestDb();
  const { authHeader, userId } = seedOwnerUser(db);
  seedManagerUser(db);
  seedCategory(db, 'cat-rec', 'Beverages');

  seedProduct(db, 'prod-latte', 'cat-rec', 'Latte', 250, { track_inventory: false, stock_quantity: 0 });
  seedProduct(db, 'prod-water', 'cat-rec', 'Water', 50, { track_inventory: false, stock_quantity: 0 });
  seedProduct(db, 'prod-tracked-bom', 'cat-rec', 'Bottled Latte', 100, { track_inventory: true, stock_quantity: 10 });
  seedProduct(db, 'prod-retail-only', 'cat-rec', 'Bottled Juice', 60, { track_inventory: true, stock_quantity: 10 });
  seedTable(db, 'tbl-rec-1', 1, 4);

  const beans = createSupply(db, {
    name: 'Beans', baseUnit: 'g', stockQuantity: 1000, lowStockThreshold: 100, actorUserId: userId,
  });
  const milkS = createSupply(db, {
    name: 'Milk', baseUnit: 'ml', stockQuantity: 5000, lowStockThreshold: 500, actorUserId: userId,
  });

  const app = createApp({});
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  try {
    const bomSetup = await api(baseUrl, '/api/bom/product/prod-latte', {
      method: 'PUT',
      headers: authHeader,
      body: {
        yield_portions: 1,
        components: [
          { target_type: 'supply', target_id: beans.id, component_name: 'Beans', unit: 'g', net_quantity: 18, waste_pct: 0 },
          { target_type: 'supply', target_id: milkS.id, component_name: 'Milk', unit: 'ml', net_quantity: 200, waste_pct: 0 },
        ],
      },
    });
    assertEqualOrThrow(bomSetup.status, 200, 'PUT /api/bom/product/:id creates Unified BOM');

    console.log('\n--- 1. Deplete at order creation ---');
    const beansBefore = stockOf(db, beans.id);
    const milkBefore = stockOf(db, milkS.id);

    const order1 = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'dine_in',
        table_id: 'tbl-rec-1',
        items: [
          { product_id: 'prod-latte', quantity: 3 },
          { product_id: 'prod-water', quantity: 1 },
        ],
      },
    });
    assertEqualOrThrow(order1.status, 201, 'order with BOM product created');
    assertEqualOrThrow(stockOf(db, beans.id), beansBefore - 54, 'beans depleted by 3 x 18 g');
    assertEqualOrThrow(stockOf(db, milkS.id), milkBefore - 600, 'milk depleted by 3 x 200 ml');
    assertEqualOrThrow(stockLogCount(db, beans.id, 'order'), 1, 'one stock_log order entry for beans');

    const item1 = db.prepare("SELECT * FROM order_items WHERE order_id = ? AND product_id = 'prod-latte' LIMIT 1")
      .get(order1.data.order.id) as { id: string };

    console.log('\n--- 2. Pending item cancel restores ---');
    const beansMid = stockOf(db, beans.id);
    const milkMid = stockOf(db, milkS.id);
    const cancelRes = await api(baseUrl, `/api/orders/${order1.data.order.id}/items/${item1.id}/cancel`, {
      method: 'PATCH',
      headers: authHeader,
      body: {},
    });
    assertEqualOrThrow(cancelRes.status, 200, 'pending item cancel succeeds');
    assertEqualOrThrow(stockOf(db, beans.id), beansMid + 54, 'beans restored on pending cancel');
    assertEqualOrThrow(stockOf(db, milkS.id), milkMid + 600, 'milk restored on pending cancel');

    console.log('\n--- 3. Item restore re-depletes ---');
    const beansPostCancel = stockOf(db, beans.id);
    const restoreRes = await api(baseUrl, `/api/orders/${order1.data.order.id}/items/${item1.id}/restore`, {
      method: 'PATCH',
      headers: authHeader,
      body: {},
    });
    assertEqualOrThrow(restoreRes.status, 200, 'item restore succeeds');
    assertEqualOrThrow(stockOf(db, beans.id), beansPostCancel - 54, 'beans re-depleted on restore');

    console.log('\n--- 4. Whole-order cancel restores ---');
    const beansBeforeCancel = stockOf(db, beans.id);
    const milkBeforeCancel = stockOf(db, milkS.id);
    const orderCancel = await api(baseUrl, `/api/orders/${order1.data.order.id}/status`, {
      method: 'PATCH',
      headers: authHeader,
      body: { status: 'cancelled', reason: 'Customer left' },
    });
    assertEqualOrThrow(orderCancel.status, 200, 'order cancel succeeds');
    assertEqualOrThrow(stockOf(db, beans.id), beansBeforeCancel + 54, 'beans restored on order cancel');
    assertEqualOrThrow(stockOf(db, milkS.id), milkBeforeCancel + 600, 'milk restored on order cancel');

    console.log('\n--- 5. Append items depletes ---');
    const order2 = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: { type: 'takeaway', items: [{ product_id: 'prod-water', quantity: 1 }] },
    });
    assertEqualOrThrow(order2.status, 201, 'base order created without BOM');
    const beansBeforeAppend = stockOf(db, beans.id);
    const appendRes = await api(baseUrl, `/api/orders/${order2.data.order.id}/items`, {
      method: 'POST',
      headers: authHeader,
      body: { items: [{ product_id: 'prod-latte', quantity: 2 }] },
    });
    assertEqualOrThrow(appendRes.status, 200, 'append succeeds');
    assertEqualOrThrow(stockOf(db, beans.id), beansBeforeAppend - 36, 'append depletes beans (2 x 18 g)');

    console.log('\n--- 6. Void does not restore ---');
    const order3 = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: { type: 'dine_in', table_id: 'tbl-rec-1', items: [{ product_id: 'prod-latte', quantity: 1 }] },
    });
    const item3Id = order3.data.order.items[0].id;
    const beansBeforeVoid = stockOf(db, beans.id);
    await api(baseUrl, `/api/order-items/${item3Id}/status`, {
      method: 'PATCH',
      headers: authHeader,
      body: { status: 'preparing' },
    });
    const voidRes = await api(baseUrl, `/api/orders/${order3.data.order.id}/items/${item3Id}/cancel`, {
      method: 'PATCH',
      headers: authHeader,
      body: { override_pin: '1234' },
    });
    assertEqualOrThrow(voidRes.status, 200, 'void of in-prep item succeeds');
    assertEqualOrThrow(stockOf(db, beans.id), beansBeforeVoid, 'void does NOT restore bean stock');

    console.log('\n--- 7. Yield scaling ---');
    await api(baseUrl, '/api/bom/product/prod-latte', {
      method: 'PUT',
      headers: authHeader,
      body: {
        yield_portions: 4,
        components: [
          { target_type: 'supply', target_id: beans.id, component_name: 'Beans', unit: 'g', net_quantity: 72, waste_pct: 0 },
        ],
      },
    });
    const beansYield = stockOf(db, beans.id);
    const order5 = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: { type: 'takeaway', items: [{ product_id: 'prod-latte', quantity: 2 }] },
    });
    assertEqualOrThrow(order5.status, 201, 'order with scaled yield BOM created');
    assertEqualOrThrow(stockOf(db, beans.id), beansYield - 36, 'yield scales depletion (72 g per 4 -> 36 g for 2)');

    console.log('\n--- 8. BOM vs 1-to-1 Retail Exclusivity (No Double Deduction) ---');
    await api(baseUrl, '/api/bom/product/prod-tracked-bom', {
      method: 'PUT',
      headers: authHeader,
      body: {
        yield_portions: 1,
        components: [
          { target_type: 'supply', target_id: beans.id, component_name: 'Beans', unit: 'g', net_quantity: 10, waste_pct: 0 },
        ],
      },
    });
    const beansExcl = stockOf(db, beans.id);
    const order6 = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'takeaway',
        items: [
          { product_id: 'prod-tracked-bom', quantity: 1 },
          { product_id: 'prod-retail-only', quantity: 2 },
        ],
      },
    });
    assertEqualOrThrow(order6.status, 201, 'exclusivity order created');
    assertEqualOrThrow(stockOf(db, beans.id), beansExcl - 10, 'BOM item deducts BOM ingredients only once');
    assertEqualOrThrow(
      (db.prepare('SELECT stock_quantity FROM products WHERE id = ?').get('prod-tracked-bom') as { stock_quantity: number }).stock_quantity,
      10,
      'product with BOM does NOT also deduct 1-to-1 retail stock',
    );
    assertEqualOrThrow(
      (db.prepare('SELECT stock_quantity FROM products WHERE id = ?').get('prod-retail-only') as { stock_quantity: number }).stock_quantity,
      8,
      'retail product without BOM deducts 1-to-1 retail stock (10 -> 8)',
    );

    console.log('='.repeat(65));
    const { passed, failed, total } = getResults();
    console.log(`${passed}/${total} passed, ${failed} failed`);
    process.exit(failed === 0 ? 0 : 1);
  } finally {
    server.close();
    closeDatabase();
    fs.rmSync(testDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error('Test failed with error:', err);
  process.exit(1);
});
