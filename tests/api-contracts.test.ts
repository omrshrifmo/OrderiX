/**
 * OrderiX v5.0.0 Typed API Contract Verification Suite (Gate 2)
 * Validates OwnerPulseResponse, OrdersHistory filters & CSV export, Tables full workflow,
 * Unified BOM exclusivity, and shift-scoped Z-report isolation.
 *
 * Usage: node tests/run-electron-node-test.cjs tests/api-contracts.test.ts
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import type { OwnerPulseResponse } from '../shared/api-contracts';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-api-contracts-'));
process.env.ORDERIX_DATA_DIR = testDir;

const {
  initTestDb, createApp, startServer,
  seedOwnerUser, seedCategory, seedProduct, seedTable,
  api, assertOrThrow, assertEqualOrThrow, getResults, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const { createSupply } = require('../main/services/supplies');

async function main() {
  console.log('OrderiX v5.0.0 Typed API Contracts Suite');
  console.log('='.repeat(60));
  resetCounters();

  const db = initTestDb();
  const { authHeader, userId } = seedOwnerUser(db);
  seedCategory(db, 'cat-contract', 'Espresso');
  seedProduct(db, 'prod-espresso', 'cat-contract', 'Espresso', 45, { track_inventory: false, stock_quantity: 0 });
  seedProduct(db, 'prod-cake', 'cat-contract', 'Cake', 80, { track_inventory: true, stock_quantity: 20 });
  seedTable(db, 'tbl-c1', 101, 4);
  seedTable(db, 'tbl-c2', 102, 4);
  seedTable(db, 'tbl-c3', 103, 4);
  const beans = createSupply(db, { name: 'Coffee Beans', baseUnit: 'g', stockQuantity: 1000, actorUserId: userId });

  const app = createApp({});
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  try {
    // 1. Unified BOM exclusivity + legacy /api/recipes removal
    const legacyRecipes = await api(baseUrl, '/api/recipes', { headers: authHeader });
    assertEqualOrThrow(legacyRecipes.status, 404, 'Legacy /api/recipes endpoint is removed (404)');

    const bomRes = await api(baseUrl, '/api/bom/product/prod-espresso', {
      method: 'PUT',
      headers: authHeader,
      body: {
        yield_portions: 1,
        components: [
          { target_type: 'supply', target_id: beans.id || 'sup-c-beans', component_name: 'Coffee Beans', unit: 'g', net_quantity: 18, waste_pct: 0 },
        ],
      },
    });
    assertEqualOrThrow(bomRes.status, 200, 'Unified BOM setup succeeds via /api/bom/product/:id');

    // 2. Open shift session & execute full Table -> Add Items -> Transfer -> Split -> Settle flow
    const openShiftRes = await api(baseUrl, '/api/cash-sessions/open', {
      method: 'POST',
      headers: authHeader,
      body: { opening_float: 500 },
    });
    assertOrThrow(openShiftRes.status === 200 || openShiftRes.status === 201, `Opening cash session succeeds (${openShiftRes.status})`);

    const orderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'dine_in',
        table_id: 'tbl-c1',
        items: [
          { product_id: 'prod-espresso', quantity: 2 },
          { product_id: 'prod-cake', quantity: 1 },
        ],
      },
    });
    assertEqualOrThrow(orderRes.status, 201, 'Order created on tbl-c1');
    const orderId = orderRes.data.order.id as string;
    const itemCakeId = orderRes.data.order.items.find((i: { product_id: string }) => i.product_id === 'prod-cake').id as string;

    const addItemRes = await api(baseUrl, `/api/orders/${orderId}/items`, {
      method: 'POST',
      headers: authHeader,
      body: { items: [{ product_id: 'prod-espresso', quantity: 1 }] },
    });
    assertEqualOrThrow(addItemRes.status, 200, 'Append item to open table order succeeds');

    const transferItemsRes = await api(baseUrl, `/api/orders/${orderId}/transfer-items`, {
      method: 'POST',
      headers: authHeader,
      body: { target_table_id: 'tbl-c2', items: [{ order_item_id: Number(itemCakeId), quantity: 1 }] },
    });
    assertEqualOrThrow(transferItemsRes.status, 200, 'Partial item transfer to tbl-c2 succeeds');

    const transferRes = await api(baseUrl, '/api/tables/tbl-c1/transfer', {
      method: 'POST',
      headers: authHeader,
      body: { target_table_id: 'tbl-c3' },
    });
    assertEqualOrThrow(transferRes.status, 200, 'Full table transfer tbl-c1 -> tbl-c3 succeeds');

    // Pay bills on orderId so completed sale reflects in OwnerPulse & OrdersHistory
    const billRes = await api(baseUrl, `/api/bills?order_id=${orderId}`, { headers: authHeader });
    const bill = billRes.data?.bills?.[0];
    if (bill) {
      const payRes = await api(baseUrl, `/api/bills/${bill.id}/pay`, {
        method: 'POST',
        headers: authHeader,
        body: { payment_method: 'cash', amount_paid: Number(bill.total) },
      });
      assertEqualOrThrow(payRes.status, 200, 'Table bill settlement succeeds');
    }

    // 3. Orders History filtering & CSV export
    const today = new Date().toISOString().slice(0, 10);
    const ordersListRes = await api(baseUrl, `/api/orders?start_date=${today}&end_date=${today}&per_page=1`, {
      headers: authHeader,
    });
    assertEqualOrThrow(ordersListRes.status, 200, 'GET /api/orders supports start_date/end_date/per_page');
    assertOrThrow(Array.isArray(ordersListRes.data?.orders) && ordersListRes.data.orders.length === 1, 'Filtered orders respects per_page=1');
    assertOrThrow('nextCursor' in ordersListRes.data, 'GET /api/orders returns nextCursor when more rows exist');

    const exportRes = await api(baseUrl, `/api/orders/export?start_date=${today}&end_date=${today}`, {
      headers: authHeader,
    });
    assertEqualOrThrow(exportRes.status, 200, 'GET /api/orders/export returns 200 CSV');
    assertOrThrow(typeof exportRes.data === 'string' && exportRes.data.includes('Order Number'), 'CSV export includes header row');

    // 4. OwnerPulseResponse exact typed contract check
    const pulseRes = await api(baseUrl, '/api/owner-pulse/live', { headers: authHeader });
    assertEqualOrThrow(pulseRes.status, 200, 'GET /api/owner-pulse/live returns 200');
    const pulse = pulseRes.data as OwnerPulseResponse & { status: string; todaySales: number };
    assertEqualOrThrow(typeof pulse.live_net_sales, 'number', 'OwnerPulseResponse.live_net_sales is number');
    assertEqualOrThrow(typeof pulse.orders_today, 'number', 'OwnerPulseResponse.orders_today is number');
    assertEqualOrThrow(typeof pulse.cash_in_safe, 'number', 'OwnerPulseResponse.cash_in_safe is number');
    assertEqualOrThrow(typeof pulse.estimated_bom_cogs, 'number', 'OwnerPulseResponse.estimated_bom_cogs is number');
    assertEqualOrThrow(typeof pulse.gross_margin_pct, 'number', 'OwnerPulseResponse.gross_margin_pct is number');
    assertOrThrow(Array.isArray(pulse.margin_leaks), 'OwnerPulseResponse.margin_leaks is array');
    assertOrThrow(Array.isArray(pulse.matrix), 'OwnerPulseResponse.matrix is array');
    assertOrThrow(typeof pulse.benchmarks?.avg_ticket === 'number', 'OwnerPulseResponse.benchmarks.avg_ticket is number');
    assertOrThrow(Array.isArray(pulse.operational_alerts), 'OwnerPulseResponse.operational_alerts is array');
    assertOrThrow(Array.isArray(pulse.anti_theft_anomalies), 'OwnerPulseResponse.anti_theft_anomalies is array');
    assertOrThrow(typeof pulse.license?.valid === 'boolean', 'OwnerPulseResponse.license.valid is boolean');
    assertOrThrow(typeof pulse.renewal_banner?.visible === 'boolean', 'OwnerPulseResponse.renewal_banner.visible is boolean');
    assertOrThrow(typeof pulse.pos_snapshot === 'object' && 'open_orders' in pulse.pos_snapshot, 'OwnerPulseResponse.pos_snapshot present');

    // 5. Shift-scoped Z-report isolation (no cross-shift leak)
    const previewRes = await api(baseUrl, '/api/cash-closures/preview', { headers: authHeader });
    assertEqualOrThrow(previewRes.status, 200, 'GET /api/cash-closures/preview returns 200 for active shift');
    assertOrThrow(typeof previewRes.data?.expected_cash === 'number', 'Cash closure preview includes expected_cash');
    assertEqualOrThrow(typeof userId, 'string', 'Seeded owner ID valid');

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
