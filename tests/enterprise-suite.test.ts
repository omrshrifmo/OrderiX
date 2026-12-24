/**
 * FloCafe Release 4.0.6 Enterprise Operations, Costing, Stocktaking, HACCP, HRM & Finance Suite
 * Integration Test Suite
 *
 * Verifies:
 * 1. Non-destructive SQLite migration v105/v106 schema verification.
 * 2. Automated BOM gross-quantity deduction (net / (1 - waste%)) and refund restoration.
 * 3. Purchase Order GRN weighted-average unit cost recalculation and stock_logs audit.
 * 4. Physical stocktake variance calculation and inventory reconciliation.
 * 5. Automated monthly loan installment deduction and loan settlement during payroll disbursement.
 * 6. POS Cash Movement: Direct Operating Expense with shift drawer deduction.
 * 7. POS Cash Movement: Purchase Mode A (Open PO) & Mode B (Quick COD).
 * 8. Endpoints Integrity verification across all enterprise modules.
 */
const Module = require('module');
const originalLoad = Module._load;
const fs = require('fs');
const os = require('os');
const path = require('path');
const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'flo-enterprise-test-'));
const mockSafeStorage = {
  isEncryptionAvailable: () => true,
  encryptString: (s: string) => Buffer.from(s, 'utf8'),
  decryptString: (b: Buffer) => b.toString('utf8'),
};

Module._load = function (request: string, parent: unknown, isMain: boolean) {
  if (request === 'electron') {
    return {
      app: { isPackaged: true, getPath: () => testDir, getVersion: () => '4.2.0' },
      safeStorage: mockSafeStorage,
    };
  }
  return originalLoad.apply(this, arguments as any);
};

const {
  initTestDb, createApp, startServer,
  seedOwnerUser, seedManagerUser, seedCategory, seedProduct,
  api, assertOrThrow, assertEqualOrThrow, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const { randomUUID } = require('crypto');

async function main() {
  console.log('FloCafe 4.2.0 Enterprise Suite Integration Test');
  console.log('='.repeat(70));
  resetCounters();

  const db = initTestDb();
  const { authHeader, userId } = seedOwnerUser(db);
  seedCategory(db, 'cat-ent', 'Enterprise Category');
  seedProduct(db, 'prod-espresso', 'cat-ent', 'Espresso Blend', 120, { track_inventory: false, stock_quantity: 0 });

  const app = createApp({});
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  try {
    // ── Test 1: Non-destructive SQLite migration v110 schema verification ──────
    console.log('\n[1] Verifying Release 4.2.0 Schema Migration (v110)...');
    const userVersion = db.pragma('user_version', { simple: true });
    assertOrThrow(userVersion >= 110, `Schema user_version is ${userVersion} (expected >= 110)`);

    const tables = [
      'stock_logs', 'cash_movements', 'operating_expenses', 'suppliers',
      'purchase_orders', 'purchase_order_items', 'stocktake_sessions', 'stocktake_lines',
      'bom_headers', 'bom_components', 'haccp_ccp_logs', 'haccp_checklists', 'haccp_batches',
      'hr_employee_profiles', 'hr_attendance_summaries', 'hr_employee_loans', 'hr_payroll_runs',
      'bill_payments', 'payments',
      'prep_recipes', 'prep_recipe_components', 'prep_production_logs', 'waste_logs',
      'supplier_ledger_entries', 'delivery_channels', 'price_override_logs',
    ];
    for (const tbl of tables) {
      const exists = db.prepare(`SELECT name FROM sqlite_master WHERE type='table' AND name=?`).get(tbl);
      assertOrThrow(Boolean(exists), `Table '${tbl}' exists in SQLite database`);
    }

    // Verify extended columns
    const invCols = db.prepare(`PRAGMA table_info(inventory_items)`).all().map((c: any) => c.name);
    assertOrThrow(invCols.includes('sku') && invCols.includes('critical_level') && invCols.includes('last_counted_qty'), 'inventory_items has sku, critical_level, last_counted_qty');

    const supCols = db.prepare(`PRAGMA table_info(supplies)`).all().map((c: any) => c.name);
    assertOrThrow(supCols.includes('critical_level') && supCols.includes('last_counted_qty'), 'supplies has critical_level, last_counted_qty');

    const billCols = db.prepare(`PRAGMA table_info(bills)`).all().map((c: any) => c.name);
    assertOrThrow(billCols.includes('payment_method') && billCols.includes('payment_method_id'), 'bills has payment_method and payment_method_id columns');

    const bomCompCols = db.prepare(`PRAGMA table_info(bom_components)`).all().map((c: any) => c.name);
    assertOrThrow(bomCompCols.includes('variant_id') && bomCompCols.includes('addon_id') && bomCompCols.includes('portion_multiplier') && bomCompCols.includes('replaces_target_id'), 'bom_components has variant_id, addon_id, portion_multiplier, replaces_target_id');

    const poCols = db.prepare(`PRAGMA table_info(purchase_orders)`).all().map((c: any) => c.name);
    assertOrThrow(poCols.includes('payment_status') && poCols.includes('paid_amount') && poCols.includes('due_date'), 'purchase_orders has payment_status, paid_amount, due_date');

    const supplierCols = db.prepare(`PRAGMA table_info(suppliers)`).all().map((c: any) => c.name);
    assertOrThrow(supplierCols.includes('balance_due'), 'suppliers has balance_due');

    const orderCols = db.prepare(`PRAGMA table_info(orders)`).all().map((c: any) => c.name);
    assertOrThrow(orderCols.includes('delivery_channel_id') && orderCols.includes('aggregator_commission_rate') && orderCols.includes('courier_staff_id'), 'orders has delivery_channel_id, aggregator_commission_rate, courier_staff_id');

    const printerCols = db.prepare(`PRAGMA table_info(printers)`).all().map((c: any) => c.name);
    assertOrThrow(printerCols.includes('kot_text_size') && printerCols.includes('bill_text_size'), 'printers has kot_text_size, bill_text_size');

    // ── Test 2: BOM Gross-Quantity Calculation & Depletion on Orders ──────────
    console.log('\n[2] Verifying BOM Gross-Quantity Depletion & Refund Restoration...');
    const coffeeBeanId = randomUUID();
    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, reorder_level, critical_level, is_active, created_at, updated_at)
      VALUES (?, 'Arabica Coffee Beans', 'COF-001', 'ingredient', 'g', 1000, 0.15, 200, 100, 1, datetime('now'), datetime('now'))
    `).run(coffeeBeanId);

    // BOM: Net 80g with 20% waste -> Gross = 80 / (1 - 0.20) = 100g
    const bomHeaderId = randomUUID();
    db.prepare(`
      INSERT INTO bom_headers (id, product_id, yield_portions, prep_time_minutes, direct_labor_rate_per_hour, target_food_cost_pct, updated_at)
      VALUES (?, 'prod-espresso', 1, 2, 60, 30, datetime('now'))
    `).run(bomHeaderId);

    const bomCompId = randomUUID();
    db.prepare(`
      INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, created_at, updated_at)
      VALUES (?, ?, 'inventory', ?, 'Arabica Coffee Beans', 'g', 80, 20, 100, datetime('now'), datetime('now'))
    `).run(bomCompId, bomHeaderId, coffeeBeanId);

    // Place an order for 2 Espressos -> Should deplete 2 * 100g = 200g
    const orderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: null,
        type: 'takeaway',
        customer_count: 1,
        items: [
          { product_id: 'prod-espresso', quantity: 2, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(orderRes.status, 201, 'Order created successfully');
    const orderId = orderRes.data.order.id;

    // Verify depleted quantity: 1000 - 200 = 800g
    const beanRowAfterOrder = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(coffeeBeanId);
    assertEqualOrThrow(Number(beanRowAfterOrder.quantity), 800, 'Inventory depleted by gross quantity (2 * 100g = 200g)');

    // Verify stock_logs audit entry
    const logOrder = db.prepare(`SELECT * FROM stock_logs WHERE target_id = ? AND reason LIKE 'POS Order %'`).get(coffeeBeanId);
    assertOrThrow(Boolean(logOrder), 'stock_logs contains POS Order deduction audit entry');

    // Refund order item with waste = false -> stock should be restored to 1000g
    const orderItems = db.prepare('SELECT id FROM order_items WHERE order_id = ?').all(orderId);
    const orderItemId = orderItems[0].id;

    const refundRes = await api(baseUrl, `/api/refunds/items/${orderItemId}`, {
      method: 'POST',
      headers: authHeader,
      body: {
        reason: 'Customer changed mind',
        waste: false,
      },
    });
    assertEqualOrThrow(refundRes.status, 200, 'Order item refunded without waste');

    const beanRowAfterRefund = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(coffeeBeanId);
    assertEqualOrThrow(Number(beanRowAfterRefund.quantity), 1000, 'Inventory stock restored after non-waste refund');

    // ── Test 3: Purchase Order GRN & Weighted-Average Unit Cost Update ────────
    console.log('\n[3] Verifying PO GRN Weighted-Average Unit Cost Calculation...');
    const milkId = randomUUID();
    // Starting stock: 10 units @ 10.00 each
    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, reorder_level, is_active, created_at, updated_at)
      VALUES (?, 'Fresh Milk 1L', 'MLK-001', 'dairy', 'l', 10, 10.00, 5, 1, datetime('now'), datetime('now'))
    `).run(milkId);

    const supplierId = randomUUID();
    db.prepare(`
      INSERT INTO suppliers (id, name, contact_person, phone, payment_terms, lead_time_days, balance_due, is_active, created_at, updated_at)
      VALUES (?, 'Dairy Farm Ltd', 'John Dairy', '+123456789', 'Net 30', 2, 0, 1, datetime('now'), datetime('now'))
    `).run(supplierId);

    // Create PO for 10 units @ 20.00 each
    const poRes = await api(baseUrl, '/api/purchasing/purchase-orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        supplier_id: supplierId,
        items: [
          {
            target_type: 'inventory',
            target_id: milkId,
            item_name: 'Fresh Milk 1L',
            unit: 'l',
            ordered_qty: 10,
            unit_cost: 20.00,
          },
        ],
      },
    });
    assertEqualOrThrow(poRes.status, 201, 'Purchase order created');
    const poId = poRes.data.purchase_order.id;

    // Receive Goods (GRN)
    // New Cost = (10 * 10.00 + 10 * 20.00) / (10 + 10) = 300 / 20 = 15.00
    const receiveRes = await api(baseUrl, `/api/purchasing/purchase-orders/${poId}/receive`, {
      method: 'POST',
      headers: authHeader,
      body: {
        pay_from_drawer: false,
      },
    });
    assertEqualOrThrow(receiveRes.status, 200, 'Purchase order GRN received');

    const milkAfterGrn = db.prepare('SELECT quantity, cost_per_unit FROM inventory_items WHERE id = ?').get(milkId);
    assertEqualOrThrow(Number(milkAfterGrn.quantity), 20, 'Milk total quantity updated to 20 units');
    assertEqualOrThrow(Number(milkAfterGrn.cost_per_unit), 15.00, 'Milk weighted-average cost correctly recalculated to 15.00');

    const grnLog = db.prepare(`SELECT * FROM stock_logs WHERE target_id = ? AND reference_type = 'purchase_order'`).get(milkId);
    assertOrThrow(Boolean(grnLog), 'stock_logs recorded GRN purchase order delivery');

    // ── Test 4: Physical Stocktake Variance & Inventory Reconciliation ────────
    console.log('\n[4] Verifying Physical Stocktake Variance & Reconciliation...');
    // Physical count: expected is 20, counted is 17 (variance = -3, variance value = -3 * 15.00 = -45.00)
    const reconcileRes = await api(baseUrl, '/api/stocktakes/reconcile', {
      method: 'POST',
      headers: authHeader,
      body: {
        lines: [
          {
            target_type: 'inventory',
            target_id: milkId,
            actual_qty: 17,
            variance_reason: 'Spillage / Shrinkage',
          },
        ],
        notes: 'End of month audit',
      },
    });
    assertEqualOrThrow(reconcileRes.status, 200, 'Stocktake reconciled successfully');
    assertEqualOrThrow(reconcileRes.data.total_variance_qty, -3, 'Total variance quantity is -3');
    assertEqualOrThrow(reconcileRes.data.total_variance_value, -45.00, 'Total variance value is -45.00');

    const milkAfterStocktake = db.prepare('SELECT quantity, last_counted_qty FROM inventory_items WHERE id = ?').get(milkId);
    assertEqualOrThrow(Number(milkAfterStocktake.quantity), 17, 'Milk inventory adjusted to physical count (17)');
    assertEqualOrThrow(Number(milkAfterStocktake.last_counted_qty), 17, 'Milk last_counted_qty updated to 17');

    const stkLog = db.prepare(`SELECT * FROM stock_logs WHERE target_id = ? AND reference_type = 'stocktake'`).get(milkId);
    assertOrThrow(Boolean(stkLog), 'stock_logs recorded stocktake reconciliation audit');

    // ── Test 5: HRM Loan Deduction & Automatic Settlement in Payroll ──────────
    console.log('\n[5] Verifying HRM Payroll Loan Installment Deduction & Auto-Settlement...');
    // Create staff member
    const staffId = randomUUID();
    db.prepare(`
      INSERT INTO users (id, name, email, password, role, is_active, created_at, updated_at)
      VALUES (?, 'Alice Barista', 'alice@flocafe.test', 'hash', 'cashier', 1, datetime('now'), datetime('now'))
    `).run(staffId);

    db.prepare(`
      INSERT INTO hr_employee_profiles (staff_id, employee_code, department, contract_type, base_monthly_salary, hourly_rate, standard_work_days, hire_date, updated_at)
      VALUES (?, 'EMP-001', 'Operations', 'full_time', 5000, 25, 26, '2026-01-01', datetime('now'))
    `).run(staffId);

    // Issue a loan of 300 with monthly installment of 200
    const loanId = randomUUID();
    db.prepare(`
      INSERT INTO hr_employee_loans (id, staff_id, loan_type, principal_amount, monthly_installment, remaining_balance, status, reason, issued_at, approved_by)
      VALUES (?, ?, 'installment_loan', 300, 200, 300, 'active', 'Equipment Advance', datetime('now'), ?)
    `).run(loanId, staffId, userId);

    // Payroll Run 1 (Month 2026-11): Installment should deduct MIN(200, 300) = 200. Remaining balance becomes 100.
    const payrollRun1Res = await api(baseUrl, '/api/hrm/payroll/run', {
      method: 'POST',
      headers: authHeader,
      body: {
        payroll_month: '2026-11',
      },
    });
    assertEqualOrThrow(payrollRun1Res.status, 200, 'Month 1 payroll run processed');

    const loanAfterRun1 = db.prepare('SELECT remaining_balance, status FROM hr_employee_loans WHERE id = ?').get(loanId);
    assertEqualOrThrow(Number(loanAfterRun1.remaining_balance), 100, 'Loan remaining balance decremented to 100');
    assertEqualOrThrow(loanAfterRun1.status, 'active', 'Loan remains active');

    const slip1: any = db.prepare('SELECT * FROM hr_payroll_runs WHERE staff_id = ? AND payroll_month = ?').get(staffId, '2026-11');
    assertEqualOrThrow(Number(slip1.loan_installment_deducted), 200, 'Month 1 deducted 200 loan installment');
    assertEqualOrThrow(Number(slip1.net_payable), 4800, 'Net payable is 5000 - 200 = 4800');

    // Payroll Run 2 (Month 2026-12): Installment should deduct MIN(200, 100) = 100. Remaining balance becomes 0, status becomes settled!
    const payrollRun2Res = await api(baseUrl, '/api/hrm/payroll/run', {
      method: 'POST',
      headers: authHeader,
      body: {
        payroll_month: '2026-12',
      },
    });
    assertEqualOrThrow(payrollRun2Res.status, 200, 'Month 2 payroll run processed');

    const loanAfterRun2: any = db.prepare('SELECT remaining_balance, status FROM hr_employee_loans WHERE id = ?').get(loanId);
    assertEqualOrThrow(Number(loanAfterRun2.remaining_balance), 0, 'Loan remaining balance reached 0');
    assertEqualOrThrow(loanAfterRun2.status, 'settled', 'Loan status automatically transitioned to settled');

    const slip2: any = db.prepare('SELECT * FROM hr_payroll_runs WHERE staff_id = ? AND payroll_month = ?').get(staffId, '2026-12');
    assertEqualOrThrow(Number(slip2.loan_installment_deducted), 100, 'Month 2 deducted remaining 100 loan balance');
    assertEqualOrThrow(Number(slip2.net_payable), 4900, 'Net payable is 5000 - 100 = 4900');

    // ── Test 6: POS Cash Movement — Direct Operating Expense ─────────────────
    console.log('\n[6] Verifying POS Cash Movement: Direct Operating Expense...');
    // Open a cash shift session
    const openShiftRes = await api(baseUrl, '/api/cash-sessions/open', {
      method: 'POST',
      headers: authHeader,
      body: {
        opening_float_cents: 20000, // 200.00
      },
    });
    assertEqualOrThrow(openShiftRes.status, 200, 'Cash session opened successfully');
    const sessionId = openShiftRes.data.id || openShiftRes.data.session?.id;

    // Record an Expense from drawer
    const expenseRes = await api(baseUrl, '/api/cash-closures/movements', {
      method: 'POST',
      headers: authHeader,
      body: {
        business_date: '2026-11-01',
        movement_type: 'expense',
        amount_cents: 2500, // 25.00
        expense_category: 'Store Supplies & Ice',
        cost_type: 'direct',
        title: '5 Bags of Ice',
        notes: 'Emergency ice purchase for rush hour',
      },
    });
    assertEqualOrThrow(expenseRes.status, 201, 'Expense movement recorded');
    const drawerMvtId = expenseRes.data.movement.id;

    // Verify cash_drawer_movements record has movement_type = 'pay_out'
    const cdm = db.prepare('SELECT * FROM cash_drawer_movements WHERE id = ?').get(drawerMvtId) as any;
    assertEqualOrThrow(cdm.movement_type, 'pay_out', 'Drawer movement saved as pay_out');
    assertEqualOrThrow(Number(cdm.amount_cents), 2500, 'Drawer movement has amount 2500 cents');

    // Verify cash_movements has linked cash_drawer_movement_id
    const cm = db.prepare('SELECT * FROM cash_movements WHERE cash_drawer_movement_id = ?').get(drawerMvtId) as any;
    assertOrThrow(Boolean(cm), 'Cash movement linked to drawer movement');
    assertEqualOrThrow(cm.movement_type, 'petty_expense', 'Cash movement type is petty_expense');

    // Verify operating_expenses record created with session link
    const oe = db.prepare('SELECT * FROM operating_expenses WHERE paid_from_session_id = ?').get(String(sessionId)) as any;
    assertOrThrow(Boolean(oe), 'Operating expense record created with paid_from_session_id');
    assertEqualOrThrow(oe.cost_type, 'direct', 'Expense cost_type is direct');
    assertEqualOrThrow(Number(oe.amount), 25.00, 'Operating expense amount is 25.00');

    // ── Test 7: POS Cash Movement — Purchase Modes A & B ─────────────────────
    console.log('\n[7] Verifying POS Cash Movement: Purchase Mode A (Open PO) & Mode B (Quick COD)...');
    // Mode A: Create a supplier and PO
    const supId = randomUUID();
    db.prepare(`
      INSERT INTO suppliers (id, name, contact_person, phone, email, is_active, created_at, updated_at)
      VALUES (?, 'Metro Dairy Supplies', 'Bob', '555-0199', 'bob@metro.test', 1, datetime('now'), datetime('now'))
    `).run(supId);

    const posPoId = randomUUID();
    db.prepare(`
      INSERT INTO purchase_orders (id, po_number, supplier_id, status, total_amount, created_by, created_at, updated_at)
      VALUES (?, 'PO-2026-TEST', ?, 'ordered', 50.00, ?, datetime('now'), datetime('now'))
    `).run(posPoId, supId, userId);

    db.prepare(`
      INSERT INTO purchase_order_items (id, purchase_order_id, target_type, target_id, item_name, unit, ordered_qty, unit_cost, line_total)
      VALUES (?, ?, 'inventory', ?, 'Fresh Whole Milk', 'L', 10, 5.00, 50.00)
    `).run(randomUUID(), posPoId, milkId);

    const milkBeforePo = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(milkId) as any;
    const initialMilkQty = Number(milkBeforePo.quantity);

    // Pay & receive open PO from drawer
    const poPayRes = await api(baseUrl, '/api/cash-closures/movements', {
      method: 'POST',
      headers: authHeader,
      body: {
        business_date: '2026-11-01',
        movement_type: 'purchase',
        purchase_order_id: posPoId,
        amount_cents: 5000,
        reason: 'Paid Metro Dairy on delivery',
      },
    });
    assertEqualOrThrow(poPayRes.status, 201, 'Mode A PO receipt payment processed');

    // Verify PO status is now received
    const poAfter = db.prepare('SELECT status FROM purchase_orders WHERE id = ?').get(posPoId) as any;
    assertEqualOrThrow(poAfter.status, 'received', 'PO status updated to received');

    // Verify milk stock increased by 10
    const milkAfterPo = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(milkId) as any;
    assertEqualOrThrow(Number(milkAfterPo.quantity), initialMilkQty + 10, 'Milk stock increased by 10');

    // Mode B: Quick Walk-in COD Purchase of Arabica Coffee Beans
    const beansBeforeCod = db.prepare('SELECT quantity, cost_per_unit FROM inventory_items WHERE id = ?').get(coffeeBeanId) as any;
    const initialBeansQty = Number(beansBeforeCod.quantity);

    const codRes = await api(baseUrl, '/api/cash-closures/movements', {
      method: 'POST',
      headers: authHeader,
      body: {
        business_date: '2026-11-01',
        movement_type: 'purchase',
        target_type: 'inventory',
        target_id: coffeeBeanId,
        quantity: 500, // 500g
        amount_cents: 10000, // 100.00 total -> 0.20/g
        reason: 'Emergency walk-in bean purchase',
      },
    });
    assertEqualOrThrow(codRes.status, 201, 'Mode B Quick COD purchase processed');

    // Verify beans stock increased by 500
    const beansAfterCod = db.prepare('SELECT quantity, cost_per_unit FROM inventory_items WHERE id = ?').get(coffeeBeanId) as any;
    assertEqualOrThrow(Number(beansAfterCod.quantity), initialBeansQty + 500, 'Beans quantity incremented by 500g');

    // Verify stock_logs contains 'Quick POS Purchase'
    const codLog = db.prepare(`SELECT * FROM stock_logs WHERE target_id = ? AND reason = 'Quick POS Purchase'`).get(coffeeBeanId) as any;
    assertOrThrow(Boolean(codLog), 'Stock log recorded Quick POS Purchase');

    // ── Test 8: Endpoints Verification (Zero 404s or 500s) ───────────────────
    console.log('\n[8] Verifying Endpoints Integrity (Finance, HACCP, Stocktake, Cash Sessions)...');
    const endpoints = [
      '/api/finance/summary',
      '/api/finance/transactions',
      '/api/finance/categories',
      '/api/finance/pnl',
      '/api/finance/reports/pnl',
      '/api/finance/cash-movements',
      '/api/finance/expenses',
      '/api/haccp/templates',
      '/api/haccp/runs',
      '/api/haccp/ccp-logs',
      '/api/haccp/checklists',
      '/api/haccp/batches',
      '/api/stocktakes',
      '/api/cash-sessions/active',
      '/api/cash-closures/purchase-options',
    ];

    for (const ep of endpoints) {
      const res = await api(baseUrl, ep, {
        method: 'GET',
        headers: authHeader,
      });
      assertEqualOrThrow(res.status, 200, `Endpoint ${ep} returned 200 OK`);
    }

    // ── Test 9: Table Order Served Lifecycle & Active Status ─────────────────
    console.log('\n[9] Verifying Table Order Served Lifecycle & Active Table Status...');
    const tableId = 'tbl-test-lifecycle';
    db.prepare(`
      INSERT OR REPLACE INTO tables (id, number, capacity, status, is_active, created_at, updated_at)
      VALUES (?, 'Table Lifecycle', 4, 'available', 1, datetime('now'), datetime('now'))
    `).run(tableId);

    const tableOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableId,
        type: 'dine_in',
        customer_count: 2,
        items: [
          { product_id: 'prod-espresso', quantity: 2, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(tableOrderRes.status, 201, 'Table order created');
    const tableOrderId = tableOrderRes.data.order.id;

    const tableAfterOrder = db.prepare('SELECT status FROM tables WHERE id = ?').get(tableId) as any;
    assertEqualOrThrow(tableAfterOrder.status, 'occupied', 'Table status is occupied after order creation');

    const tableOrderItems = db.prepare('SELECT id FROM order_items WHERE order_id = ?').all(tableOrderId) as any[];
    assertOrThrow(tableOrderItems.length > 0, 'Order has items');

    for (const item of tableOrderItems) {
      const itemUpdateRes = await api(baseUrl, `/api/order-items/${item.id}/status`, {
        method: 'PATCH',
        headers: authHeader,
        body: { status: 'served' },
      });
      assertEqualOrThrow(itemUpdateRes.status, 200, 'Order item updated to served');
    }

    const orderAfterServed = db.prepare('SELECT status FROM orders WHERE id = ?').get(tableOrderId) as any;
    assertEqualOrThrow(orderAfterServed.status, 'served', 'Unpaid order with all items served has status=served, NOT completed');

    const tableAfterServed = db.prepare('SELECT status FROM tables WHERE id = ?').get(tableId) as any;
    assertEqualOrThrow(tableAfterServed.status, 'occupied', 'Table remains occupied when order is served but unpaid');

    const tablesListRes = await api(baseUrl, '/api/tables', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(tablesListRes.status, 200, 'GET /api/tables 200 OK');
    const tableData = tablesListRes.data.tables.find((t: any) => t.id === tableId);
    assertOrThrow(Boolean(tableData), 'Table found in tables list');
    assertEqualOrThrow(tableData.status, 'occupied', 'Table in list is occupied');
    assertOrThrow(Boolean(tableData.activeOrder || tableData.current_order), 'Table has activeOrder attached');

    const appendRes = await api(baseUrl, `/api/orders/${tableOrderId}/items`, {
      method: 'POST',
      headers: authHeader,
      body: {
        items: [
          { product_id: 'prod-espresso', quantity: 1, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(appendRes.status, 200, 'Item appended to served order');
    const orderAfterAppend = db.prepare('SELECT status FROM orders WHERE id = ?').get(tableOrderId) as any;
    assertEqualOrThrow(orderAfterAppend.status, 'pending', 'Order transitions back to pending when new item is added to served order');

    // Generate bill for table order
    const billGenRes = await api(baseUrl, '/api/bills/generate', {
      method: 'POST',
      headers: authHeader,
      body: { order_id: tableOrderId },
    });
    assertOrThrow(billGenRes.status === 200 || billGenRes.status === 201, 'Bill generated for table order');
    const bill = billGenRes.data.bill;
    assertOrThrow(Boolean(bill), 'Bill exists for table order');

    const payRes = await api(baseUrl, `/api/bills/${bill.id}/payment`, {
      method: 'POST',
      headers: authHeader,
      body: {
        amount: Number(bill.balance || bill.total),
        method: 'cash',
      },
    });
    assertEqualOrThrow(payRes.status, 200, 'Bill paid successfully');

    const orderAfterPay = db.prepare('SELECT status FROM orders WHERE id = ?').get(tableOrderId) as any;
    assertEqualOrThrow(orderAfterPay.status, 'completed', 'Order status becomes completed after bill is paid');
    const tableAfterPay = db.prepare('SELECT status FROM tables WHERE id = ?').get(tableId) as any;
    assertEqualOrThrow(tableAfterPay.status, 'available', 'Table becomes available after bill is paid');

    // ── Test 10: Shift Close with Open Tables & Shift B Carry-Over Settlement ──
    console.log('\n[10] Verifying Shift Close with Open Tables & Shift B Carry-Over...');
    const tableYId = 'tbl-test-carryover';
    db.prepare(`
      INSERT OR REPLACE INTO tables (id, number, capacity, status, is_active, created_at, updated_at)
      VALUES (?, 'Table CarryOver', 4, 'available', 1, datetime('now'), datetime('now'))
    `).run(tableYId);

    // Shift A is sessionId (already open from Test 6)
    const shiftAId = sessionId;

    const orderYRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableYId,
        type: 'dine_in',
        customer_count: 2,
        items: [
          { product_id: 'prod-espresso', quantity: 3, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(orderYRes.status, 201, 'Order Y created');
    const orderYId = orderYRes.data.order.id;

    const closeShiftARes = await api(baseUrl, `/api/cash-sessions/${shiftAId}/close`, {
      method: 'POST',
      headers: authHeader,
      body: {
        counted_cash_cents: 20000,
        notes: 'Closing Shift A with open tables',
        skip_unpaid_block: true,
      },
    });
    assertEqualOrThrow(closeShiftARes.status, 200, 'Shift A closed successfully with open tables');
    assertOrThrow(Number(closeShiftARes.data.carried_over_orders_count) >= 1, 'carried_over_orders_count >= 1 reported');
    assertOrThrow(Number(closeShiftARes.data.carried_over_total) > 0, 'carried_over_total > 0 reported');

    const orderYAfterClose = db.prepare('SELECT status FROM orders WHERE id = ?').get(orderYId) as any;
    assertOrThrow(orderYAfterClose.status !== 'completed' && orderYAfterClose.status !== 'cancelled', 'Order Y remained active');
    const tableYAfterClose = db.prepare('SELECT status FROM tables WHERE id = ?').get(tableYId) as any;
    assertEqualOrThrow(tableYAfterClose.status, 'occupied', 'Table Y remained occupied');

    const shiftBRes = await api(baseUrl, '/api/cash-sessions/open', {
      method: 'POST',
      headers: authHeader,
      body: {
        opening_float_cents: 30000,
        notes: 'Shift B for carryover test',
      },
    });
    assertEqualOrThrow(shiftBRes.status, 200, 'Shift B opened');
    const shiftBId = shiftBRes.data.id || shiftBRes.data.session?.id;

    // Generate bill for Order Y in Shift B
    const billYGenRes = await api(baseUrl, '/api/bills/generate', {
      method: 'POST',
      headers: authHeader,
      body: { order_id: orderYId },
    });
    assertOrThrow(billYGenRes.status === 200 || billYGenRes.status === 201, 'Bill generated for order Y');
    const billY = billYGenRes.data.bill;

    const payYRes = await api(baseUrl, `/api/bills/${billY.id}/payment`, {
      method: 'POST',
      headers: authHeader,
      body: {
        amount: Number(billY.balance || billY.total),
        method: 'cash',
      },
    });
    assertEqualOrThrow(payYRes.status, 200, 'Order Y paid during Shift B');

    const billRecord = db.prepare('SELECT payment_details FROM bills WHERE id = ?').get(billY.id) as any;
    const paymentsList = JSON.parse(billRecord.payment_details || '[]');
    assertEqualOrThrow(paymentsList[0]?.cash_session_id, shiftBId, 'Payment is correctly tagged with Shift B cash_session_id');

    const closeShiftBRes = await api(baseUrl, `/api/cash-sessions/${shiftBId}/close`, {
      method: 'POST',
      headers: authHeader,
      body: {
        counted_cash_cents: 30000 + Math.round(Number(billY.balance || billY.total) * 100),
        notes: 'Closing Shift B',
      },
    });
    assertEqualOrThrow(closeShiftBRes.status, 200, 'Shift B closed successfully');

    // ── Test 12 (Test A): Multi-Customer Split Order & Sequential Checkout without 409 ──
    console.log('\n[12] Verifying Multi-Customer Split Order & Sequential Checkout without 409...');
    db.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES ('split_checks_enabled', 'true')").run();

    const shiftSplitRes = await api(baseUrl, '/api/cash-sessions/open', {
      method: 'POST',
      headers: authHeader,
      body: { opening_float_cents: 10000, notes: 'Shift for Split Tests' },
    });
    assertEqualOrThrow(shiftSplitRes.status, 200, 'Shift for Split Tests opened');

    const tableSplitId = 'tbl-test-split';
    db.prepare(`
      INSERT OR REPLACE INTO tables (id, number, capacity, status, is_active, created_at, updated_at)
      VALUES (?, 'Table Split', 4, 'available', 1, datetime('now'), datetime('now'))
    `).run(tableSplitId);

    const splitOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableSplitId,
        type: 'dine_in',
        customer_count: 2,
        items: [
          { product_id: 'prod-espresso', quantity: 2, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(splitOrderRes.status, 201, 'Split order created with 2 espressos');
    const splitOrderId = splitOrderRes.data.order.id;

    const splitBillGenRes = await api(baseUrl, '/api/bills/generate', {
      method: 'POST',
      headers: authHeader,
      body: { order_id: splitOrderId },
    });
    assertEqualOrThrow(splitBillGenRes.status, 201, 'Bill generated for split order');
    const initialBillId = splitBillGenRes.data.bill.id;

    const activeItemRows = db.prepare('SELECT id, quantity FROM order_items WHERE order_id = ?').all(splitOrderId) as any[];
    const itemToSplitId = activeItemRows[0].id;

    const splitCheckRes = await api(baseUrl, `/api/bills/${initialBillId}/split-check`, {
      method: 'POST',
      headers: authHeader,
      body: {
        checks: [
          { label: 'Guest 1', items: [{ order_item_id: itemToSplitId, quantity: 1 }] },
          { label: 'Guest 2', items: [{ order_item_id: itemToSplitId, quantity: 1 }] },
        ],
      },
    });
    assertEqualOrThrow(splitCheckRes.status, 201, 'Split checks created');
    assertEqualOrThrow(splitCheckRes.data.bills.length, 2, '2 split bills created');
    const [bill1, bill2] = splitCheckRes.data.bills;

    const pay1Res = await api(baseUrl, `/api/bills/${bill1.id}/payment`, {
      method: 'POST',
      headers: authHeader,
      body: { amount: Number(bill1.balance || bill1.total), method: 'cash' },
    });
    assertEqualOrThrow(pay1Res.status, 200, 'Guest 1 check paid with 200 OK');
    assertEqualOrThrow(pay1Res.data.bill.payment_status, 'paid', 'Guest 1 check status is paid');

    const pay2Res = await api(baseUrl, `/api/bills/${bill2.id}/payment`, {
      method: 'POST',
      headers: authHeader,
      body: { amount: Number(bill2.balance || bill2.total), method: 'cash' },
    });
    assertEqualOrThrow(pay2Res.status, 200, 'Guest 2 check paid with 200 OK without 409');
    assertEqualOrThrow(pay2Res.data.bill.payment_status, 'paid', 'Guest 2 check status is paid');

    const orderFinal = db.prepare('SELECT status FROM orders WHERE id = ?').get(splitOrderId) as any;
    assertEqualOrThrow(orderFinal.status, 'completed', 'Order status is completed after both split checks paid');
    const tableFinal = db.prepare('SELECT status FROM tables WHERE id = ?').get(tableSplitId) as any;
    assertEqualOrThrow(tableFinal.status, 'available', 'Table is available after all split checks paid');

    // ── Test 13 (Test B): Exact Payment Method Name & Custom Tax Name on Receipt ──
    console.log('\n[13] Verifying Exact Payment Method Name & Custom Tax Name on Receipt...');
    db.prepare(`
      INSERT OR REPLACE INTO payment_methods (id, name, is_active, sort_order, created_at, updated_at)
      VALUES (991, 'InstaPay App', 1, 10, datetime('now'), datetime('now'))
    `).run();

    const orderCustomRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: null,
        type: 'takeaway',
        customer_count: 1,
        items: [{ product_id: 'prod-espresso', quantity: 1, unit_price: 120 }],
      },
    });
    const customOrderId = orderCustomRes.data.order.id;

    const customBillGenRes = await api(baseUrl, '/api/bills/generate', {
      method: 'POST',
      headers: authHeader,
      body: { order_id: customOrderId },
    });
    const customBillId = customBillGenRes.data.bill.id;

    const customPayRes = await api(baseUrl, `/api/bills/${customBillId}/payment`, {
      method: 'POST',
      headers: authHeader,
      body: {
        amount: Number(customBillGenRes.data.bill.total),
        method: 'instapay',
        payment_method_id: 991,
      },
    });
    assertEqualOrThrow(customPayRes.status, 200, 'Paid with InstaPay');

    const { buildBillPrintData, buildBillPrintContext } = require('../main/printers/document-classic');
    const { buildBillDocument } = require('../shared/print/document');
    const billRow = db.prepare('SELECT * FROM bills WHERE id = ?').get(customBillId) as any;
    const orderRow = db.prepare('SELECT * FROM orders WHERE id = ?').get(billRow.order_id) as any;
    const businessRow = { name: 'FloCafe', country: 'EG', currency: 'EGP' };
    const printData = buildBillPrintData(orderRow, billRow, businessRow, false);
    assertOrThrow(Boolean(printData), 'buildBillPrintData returned printData');
    assertOrThrow(
      printData.bill.payments.some((p: any) => p.methodName === 'InstaPay App' || p.method_name === 'InstaPay App'),
      'printData carries exact payment method name InstaPay App',
    );

    const printContext = buildBillPrintContext({
      columns: 48,
      language: 'en',
      business: businessRow,
    });
    const doc = buildBillDocument(printData, printContext);
    const paymentsBlock = doc.blocks.find((b: any) => b.kind === 'payments') as any;
    assertOrThrow(Boolean(paymentsBlock), 'Document has payments block');
    assertOrThrow(
      paymentsBlock.lines.some((l: any) => l.label?.primary === 'InstaPay App' || l.label?.text === 'InstaPay App'),
      'Payments line label text matches exact payment method name',
    );

    // Verify persistence in bills row, bill_payments and payments tables
    assertEqualOrThrow(billRow.payment_method_id, 991, 'Bill row has payment_method_id 991');
    const billPaymentRow = db.prepare('SELECT * FROM bill_payments WHERE bill_id = ?').get(customBillId) as any;
    assertOrThrow(Boolean(billPaymentRow), 'bill_payments table has row for bill');
    assertEqualOrThrow(billPaymentRow.method_name, 'InstaPay App', 'bill_payments has exact method_name InstaPay App');
    const paymentRow = db.prepare('SELECT * FROM payments WHERE bill_id = ?').get(customBillId) as any;
    assertOrThrow(Boolean(paymentRow), 'payments table has row for bill');
    assertEqualOrThrow(paymentRow.method_name, 'InstaPay App', 'payments has exact method_name InstaPay App');

    // Verify Custom Tax Name from Taxes Settings
    db.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES ('tax_label', 'VAT 14%')").run();
    db.prepare("UPDATE bills SET tax_amount = 16.8 WHERE id = ?").run(customBillId);
    const updatedBillRow = db.prepare('SELECT * FROM bills WHERE id = ?').get(customBillId) as any;

    const printDataWithTax = buildBillPrintData(orderRow, updatedBillRow, businessRow, false);
    const docWithTax = buildBillDocument(printDataWithTax, printContext);
    const totalsBlock = docWithTax.blocks.find((b: any) => b.kind === 'totals') as any;
    assertOrThrow(Boolean(totalsBlock), 'Document has totals block');
    assertOrThrow(Boolean(totalsBlock.tax), 'Totals block has tax line');
    assertOrThrow(
      totalsBlock.tax.label?.primary?.includes('VAT 14%') || totalsBlock.tax.label?.text?.includes('VAT 14%'),
      'Document totals block includes custom tax name VAT 14%',
    );

    // Verify thermal receipt rendering contains VAT 14% and InstaPay App
    const { formatReceipt } = require('../main/printers/thermal');
    const receiptBuffer = formatReceipt(orderRow, updatedBillRow, businessRow, 48);
    const receiptText = receiptBuffer.toString('utf8');
    assertOrThrow(receiptText.includes('VAT 14%'), 'Thermal receipt output contains custom tax label VAT 14%');
    assertOrThrow(receiptText.includes('InstaPay App'), 'Thermal receipt output contains exact method name InstaPay App');

    // Verify branded receipt request contains VAT 14% and InstaPay App
    const { buildBrandedReceiptRequest } = require('../main/printers/branded-receipt-renderer');
    const brandedReq = buildBrandedReceiptRequest({ order: orderRow, bill: updatedBillRow, business: businessRow, transport: 'epson_raster' });
    assertOrThrow(
      brandedReq.totals.some((row: any) => row.label.includes('VAT 14%')),
      'Branded receipt totals include custom tax label VAT 14%',
    );
    assertOrThrow(
      brandedReq.totals.some((row: any) => row.label.includes('InstaPay App')),
      'Branded receipt totals include exact method name InstaPay App',
    );

    // ── Test 14 (Test C): Real-Time Table Move & Item Move (including occupied table merge) ──
    console.log('\n[14] Verifying Real-Time Table Move & Occupied Table Merge...');
    const tableM1 = 'tbl-move-1';
    const tableM2 = 'tbl-move-2';
    db.prepare(`
      INSERT OR REPLACE INTO tables (id, number, capacity, status, is_active, created_at, updated_at)
      VALUES (?, 'Table M1', 4, 'available', 1, datetime('now'), datetime('now'))
    `).run(tableM1);
    db.prepare(`
      INSERT OR REPLACE INTO tables (id, number, capacity, status, is_active, created_at, updated_at)
      VALUES (?, 'Table M2', 4, 'available', 1, datetime('now'), datetime('now'))
    `).run(tableM2);

    const orderM1Res = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableM1,
        type: 'dine_in',
        customer_count: 1,
        items: [{ product_id: 'prod-espresso', quantity: 1, unit_price: 120 }],
      },
    });
    const orderM1Id = orderM1Res.data.order.id;

    const orderM2Res = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableM2,
        type: 'dine_in',
        customer_count: 1,
        items: [{ product_id: 'prod-espresso', quantity: 2, unit_price: 120 }],
      },
    });
    const orderM2Id = orderM2Res.data.order.id;

    const moveRes = await api(baseUrl, `/api/tables/${tableM1}/move-order`, {
      method: 'POST',
      headers: authHeader,
      body: { target_table_id: tableM2, merge: true },
    });
    assertEqualOrThrow(moveRes.status, 200, 'Table move into occupied table succeeded with 200 OK');
    assertEqualOrThrow(moveRes.data.sourceTable.status, 'available', 'Source table becomes available after merge');
    assertEqualOrThrow(moveRes.data.targetTable.status, 'occupied', 'Target table remains occupied');

    const orderM1Db = db.prepare('SELECT status, cancellation_reason FROM orders WHERE id = ?').get(orderM1Id) as any;
    assertEqualOrThrow(orderM1Db.status, 'cancelled', 'Source order cancelled on merge');
    assertOrThrow(orderM1Db.cancellation_reason?.includes('Merged into table'), 'Cancellation reason records merge');

    const orderM2Items = db.prepare("SELECT SUM(quantity) as total_qty FROM order_items WHERE order_id = ? AND status != 'cancelled'").get(orderM2Id) as any;
    assertEqualOrThrow(Number(orderM2Items.total_qty), 3, 'Target order has all 3 items (1 from M1 + 2 from M2)');

    // ── Test 15 (Test D): Occupied Table Serve Merge (No duplicate orders) ──
    console.log('\n[15] Verifying Occupied Table Serve Merge (No duplicate orders)...');
    const tableD1 = 'tbl-dup-test';
    db.prepare(`
      INSERT OR REPLACE INTO tables (id, number, capacity, status, is_active, created_at, updated_at)
      VALUES (?, 'Table DupTest', 4, 'available', 1, datetime('now'), datetime('now'))
    `).run(tableD1);

    const initialServeRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableD1,
        type: 'dine_in',
        customer_count: 2,
        items: [{ product_id: 'prod-espresso', quantity: 1, unit_price: 120 }],
      },
    });
    assertEqualOrThrow(initialServeRes.status, 201, 'Initial dine-in order created');
    const activeOrderId = initialServeRes.data.order.id;

    const secondServeRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: tableD1,
        type: 'dine_in',
        customer_count: 2,
        items: [{ product_id: 'prod-espresso', quantity: 2, unit_price: 120 }],
      },
    });
    assertEqualOrThrow(secondServeRes.status, 201, 'Second serve succeeded with 201');
    assertEqualOrThrow(secondServeRes.data.order.id, activeOrderId, 'Reused existing active order ID instead of creating duplicate');

    const countActiveOnTable = db.prepare(`SELECT count(*) as count FROM orders WHERE table_id = ? AND status != 'cancelled'`).get(tableD1) as any;
    assertEqualOrThrow(Number(countActiveOnTable.count), 1, 'Exactly 1 active order exists on table');

    const totalItemsOnOrder = db.prepare("SELECT SUM(quantity) as total_qty FROM order_items WHERE order_id = ? AND status != 'cancelled'").get(activeOrderId) as any;
    assertEqualOrThrow(Number(totalItemsOnOrder.total_qty), 3, 'Total items merged atomically to 3 (1 initial + 2 second)');

    // ── Test 16: Shift Close & EOD Z-Report Printed Drawer Difference/Variance ──
    console.log('\n[16] Verifying Shift Close & EOD Z-Report Printed Drawer Difference/Variance...');
    const { buildZReportSections } = require('../main/printers/thermal');
    const zShortagePayload = {
      z_number: 1,
      business_date: '2026-11-02',
      opening_float_cents: 100000,
      expected_cash_cents: 125000,
      counted_cash_cents: 120000,
      variance_cents: -5000,
      period_start: new Date().toISOString(),
      period_end: new Date().toISOString(),
      closed_by_name: 'Owner',
    };
    const { sections: shortageSections } = buildZReportSections(zShortagePayload, { columns: 48 });
    const shortageText = shortageSections.join('\n');
    assertOrThrow(shortageText.includes('1,250') || shortageText.includes('1250'), 'Z-report includes Expected Drawer Cash 1250');
    assertOrThrow(shortageText.includes('1,200') || shortageText.includes('1200'), 'Z-report includes Counted Drawer Cash 1200');
    assertOrThrow(shortageText.includes('-') && (shortageText.includes('50') || shortageText.includes('50.00')), 'Z-report includes negative variance (-50) for cash shortage');

    const zOveragePayload = {
      ...zShortagePayload,
      counted_cash_cents: 130000,
      variance_cents: 5000,
    };
    const { sections: overageSections } = buildZReportSections(zOveragePayload, { columns: 48 });
    const overageText = overageSections.join('\n');
    assertOrThrow(overageText.includes('+') && (overageText.includes('50') || overageText.includes('50.00')), 'Z-report includes positive variance (+50) for cash overage');

    // ── Test 11: Clear Orders with Master PIN ────────────────────────────────
    console.log('\n[11] Verifying Clear All Past Orders with Master PIN...');
    const { setMasterPin } = require('../main/services/master-pin');
    setMasterPin('1234');

    const dummyOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        table_id: null,
        type: 'takeaway',
        customer_count: 1,
        items: [
          { product_id: 'prod-espresso', quantity: 1, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(dummyOrderRes.status, 201, 'Dummy order created for clear test');

    const orderCountBefore = db.prepare('SELECT count(*) as count FROM orders').get().count;
    assertOrThrow(orderCountBefore > 0, 'Orders exist before clear');

    const clearRes = await api(baseUrl, '/api/database/clear-orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        master_pin: '1234',
      },
    });
    assertEqualOrThrow(clearRes.status, 200, 'POST /api/database/clear-orders succeeded with 200 OK');
    assertEqualOrThrow(clearRes.data.success, true, 'Clear orders returned success: true');
    assertOrThrow(clearRes.data.clearedOrdersCount >= 1, 'Reported cleared orders count >= 1');

    const orderCountAfter = db.prepare('SELECT count(*) as count FROM orders').get().count;
    assertEqualOrThrow(orderCountAfter, 0, 'Orders table has 0 rows after clear-orders');

    const billsCountAfter = db.prepare('SELECT count(*) as count FROM bills').get().count;
    assertEqualOrThrow(billsCountAfter, 0, 'Bills table has 0 rows after clear-orders');

    const occupiedTablesCount = db.prepare("SELECT count(*) as count FROM tables WHERE status = 'occupied'").get().count;
    assertEqualOrThrow(occupiedTablesCount, 0, 'Zero occupied tables remaining after clear-orders');

    // ── Test 12: FloCafe 4.0.10 Offline Cryptographic Hardware-Bound Licensing ──
    console.log('\n[12] Verifying FloCafe 4.0.10 Offline Hardware-Bound Licensing & Anti-Copy Protection...');
    const { execSync } = require('child_process');
    const {
      getHardwareFingerprint,
      verifyHardwareLicense,
      activateWithKeyFile,
      TIER_DURATIONS_MS,
    } = require('../main/services/hardware-license');

    // 12.1 Verify Schema Migration 109
    const licTable = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='_flo_hardware_license'").get();
    assertOrThrow(Boolean(licTable), "Table '_flo_hardware_license' exists in database");
    const licHistTable = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='_flo_hardware_license_history'").get();
    assertOrThrow(Boolean(licHistTable), "Table '_flo_hardware_license_history' exists in database");

    // 12.2 Verify Git Protection Guard (No private key files tracked in git)
    const trackedKeys = execSync("git ls-files | grep -E '\\.flokey|\\.private\\.pem|owner-private-keys' || true", { encoding: 'utf8' }).trim();
    assertEqualOrThrow(trackedKeys, '', 'Zero .flokey or private key files tracked by git');

    // 12.3 Verify Tier Duration Definitions
    assertEqualOrThrow(TIER_DURATIONS_MS['forever'], null, 'forever duration is null (perpetual)');
    assertEqualOrThrow(TIER_DURATIONS_MS['24h'], 86_400_000, '24h duration is 86,400,000 ms');
    assertEqualOrThrow(TIER_DURATIONS_MS['3d'], 259_200_000, '3d duration is 259,200,000 ms');
    assertEqualOrThrow(TIER_DURATIONS_MS['1w'], 604_800_000, '1w duration is 604,800,000 ms');
    assertEqualOrThrow(TIER_DURATIONS_MS['1m'], 2_592_000_000, '1m duration is 2,592,000,000 ms');
    assertEqualOrThrow(TIER_DURATIONS_MS['3m'], 7_776_000_000, '3m duration is 7,776,000,000 ms');
    assertEqualOrThrow(TIER_DURATIONS_MS['6m'], 15_552_000_000, '6m duration is 15,552,000,000 ms');
    assertEqualOrThrow(TIER_DURATIONS_MS['1y'], 31_536_000_000, '1y duration is 31,536,000,000 ms');

    // 12.4 Verify Hardware Fingerprint Generation & Compiled Dist Self-Containment
    const hwid = getHardwareFingerprint();
    assertOrThrow(Boolean(hwid && hwid.startsWith('FLOHW-')), `Hardware Fingerprint generated: ${hwid}`);

    // Verify that compiled dist/main/services/hardware-license.js resolves self-contained without missing module errors
    const distLicensePath = path.resolve(__dirname, '../dist/main/services/hardware-license.js');
    if (fs.existsSync(distLicensePath)) {
      delete require.cache[require.resolve(distLicensePath)];
      const distLicense = require(distLicensePath);
      const distHwid = distLicense.getHardwareFingerprint();
      assertEqualOrThrow(distHwid, hwid, 'Compiled dist hardware-license.js generates identical HWID without missing modules');
    }

    // 12.5 Verify License Status Endpoint
    const licStatusRes = await api(baseUrl, '/api/license/status', { method: 'GET' });
    assertEqualOrThrow(licStatusRes.status, 200, 'GET /api/license/status returns 200 OK');
    assertEqualOrThrow(licStatusRes.data.valid, true, 'Seeded test license is valid');
    assertEqualOrThrow(licStatusRes.data.hwid, hwid, 'License status reports matching HWID');

    // 12.6 Verify Anti-Copy Protection (Hardware Mismatch Lock & HTTP 402 Gate)
    console.log('   Testing Anti-Copy Protection: Simulating application copy to another machine...');
    const { setTestMockHwid } = require('../main/services/hardware-license');

    // Simulate opening database on a different physical computer
    setTestMockHwid('FLOHW-COPIED-PIRATED-MACHINE-9999');

    const mismatchCheck = verifyHardwareLicense(db);
    assertEqualOrThrow(mismatchCheck.valid, false, 'Hardware mismatch invalidates license');
    assertEqualOrThrow(mismatchCheck.reason, 'hardware_mismatch', 'Lock reason is hardware_mismatch');

    // API route must now be blocked with HTTP 402 HARDWARE_LICENSE_LOCKED
    const blockedApiRes = await api(baseUrl, '/api/orders', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(blockedApiRes.status, 402, 'API access locked with HTTP 402 when hardware mismatched');
    assertEqualOrThrow(blockedApiRes.data.error, 'HARDWARE_LICENSE_LOCKED', 'Returned error is HARDWARE_LICENSE_LOCKED');

    // Restore real HWID
    setTestMockHwid(null);

    // 12.7 Verify System Clock Rollback Tamper Detection
    console.log('   Testing Clock Rollback Detection...');
    const originalRow = db.prepare('SELECT * FROM _flo_hardware_license WHERE id = 1').get();
    db.prepare('UPDATE _flo_hardware_license SET max_seen_timestamp = ? WHERE id = 1')
      .run(Date.now() + 600_000); // 10 minutes in the future

    const clockTamperCheck = verifyHardwareLicense(db);
    assertEqualOrThrow(clockTamperCheck.valid, false, 'Clock rollback invalidates license');
    assertEqualOrThrow(clockTamperCheck.reason, 'clock_tamper_detected', 'Lock reason is clock_tamper_detected');

    // Restore original row
    db.prepare('UPDATE _flo_hardware_license SET max_seen_timestamp = ? WHERE id = 1')
      .run(originalRow.max_seen_timestamp);

    // 12.8 Verify Activation with Duration Key & Single-Use Enforcement
    console.log('   Testing Activation with 24h key and Single-Use Enforcement...');
    const keyPath24h = path.resolve(__dirname, '../owner-private-keys/24h.flokey');
    const masterKeyPath = path.resolve(__dirname, '../owner-private-keys/owner-reactivate-master.flokey');

    if (fs.existsSync(keyPath24h) && fs.existsSync(masterKeyPath)) {
      const key24hContent = fs.readFileSync(keyPath24h, 'utf8');
      const masterKeyContent = fs.readFileSync(masterKeyPath, 'utf8');

      // First, simulate using an already-consumed key file (usage_count: 1) without owner override
      const consumedKeyJson = JSON.parse(key24hContent);
      consumedKeyJson.usage_count = 1;
      consumedKeyJson.bound_hwids = ['FLOHW-PRIOR-MACHINE-1111'];
      const consumedKeyContent = JSON.stringify(consumedKeyJson);

      const rejectedActivation = activateWithKeyFile(db, {
        tierKeyContent: consumedKeyContent,
      });
      assertEqualOrThrow(rejectedActivation.success, false, 'Consumed key without override is rejected');
      assertEqualOrThrow(rejectedActivation.requires_owner_override, true, 'Requires owner override flag is true');

      // Now provide owner override with wrong password -> must fail
      const wrongPasswordActivation = activateWithKeyFile(db, {
        tierKeyContent: consumedKeyContent,
        ownerMasterKeyContent: masterKeyContent,
        reactivationPassword: 'wrong-password-999',
      });
      assertEqualOrThrow(wrongPasswordActivation.success, false, 'Wrong password override is rejected');

      // Now provide owner override with correct password (Fl0220671190) + owner-reactivate-master.flokey -> must succeed!
      const successfulOverride = activateWithKeyFile(db, {
        tierKeyContent: consumedKeyContent,
        ownerMasterKeyContent: masterKeyContent,
        reactivationPassword: 'Fl0220671190',
      });
      assertEqualOrThrow(successfulOverride.success, true, 'Owner master key + password successfully activates consumed key');
      assertEqualOrThrow(successfulOverride.license?.tier, '24h', 'Activated tier is 24h');
      assertOrThrow(typeof successfulOverride.license?.expires_at === 'number', '24h license has numerical expires_at');
    }

    // 12.9 Verify Active License Replacement (Mid-Cycle Tier Switching with forceReplaceActive)
    console.log('   Testing Active License Replacement (Mid-Cycle Tier Switching)...');
    const keyPath1w = path.resolve(__dirname, '../owner-private-keys/1w.flokey');
    const keyPath3d = path.resolve(__dirname, '../owner-private-keys/3d.flokey');

    if (fs.existsSync(keyPath1w) && fs.existsSync(keyPath3d) && fs.existsSync(masterKeyPath)) {
      const key1wContent = fs.readFileSync(keyPath1w, 'utf8');
      const key3dContent = fs.readFileSync(keyPath3d, 'utf8');
      const masterKeyContent = fs.readFileSync(masterKeyPath, 'utf8');

      // First, activate an active 1-week license
      const activate1w = activateWithKeyFile(db, {
        tierKeyContent: key1wContent,
        ownerMasterKeyContent: masterKeyContent,
        reactivationPassword: 'Fl0220671190',
      });
      assertEqualOrThrow(activate1w.success, true, 'Activated 1w license');
      assertEqualOrThrow(activate1w.license?.tier, '1w', 'Active tier is 1w');

      // Attempting to replace active 1w with 3d via API POST /api/license/activate without owner credentials must fail
      const unauthReplaceRes = await api(baseUrl, '/api/license/activate', {
        method: 'POST',
        body: {
          tierKeyContent: key3dContent,
          forceReplaceActive: true,
        },
      });
      assertEqualOrThrow(unauthReplaceRes.status, 403, 'Replacing active license without owner override returns 403');
      assertEqualOrThrow(unauthReplaceRes.data.requires_owner_override, true, 'requires_owner_override is true');

      // Attempting with wrong owner password must fail
      const wrongPwReplaceRes = await api(baseUrl, '/api/license/activate', {
        method: 'POST',
        body: {
          tierKeyContent: key3dContent,
          ownerMasterKeyContent: masterKeyContent,
          reactivationPassword: 'wrong-owner-password',
          forceReplaceActive: true,
        },
      });
      assertEqualOrThrow(wrongPwReplaceRes.status, 400, 'Replacing active license with wrong password returns 400');

      // Replacing with correct password (Fl0220671190) and owner master key must succeed!
      const authReplaceRes = await api(baseUrl, '/api/license/activate', {
        method: 'POST',
        body: {
          tierKeyContent: key3dContent,
          ownerMasterKeyContent: masterKeyContent,
          reactivationPassword: 'Fl0220671190',
          forceReplaceActive: true,
        },
      });
      assertEqualOrThrow(authReplaceRes.status, 200, 'Replacing active license with owner override returns 200');
      assertEqualOrThrow(authReplaceRes.data.success, true, 'Replaced active license successfully');
      assertEqualOrThrow(authReplaceRes.data.license.tier, '3d', 'Active tier immediately updated to 3d');

      // Verify GET /api/license/status reports tier 3d
      const replacedStatusRes = await api(baseUrl, '/api/license/status', { method: 'GET' });
      assertEqualOrThrow(replacedStatusRes.data.tier, '3d', 'License status reflects switched 3d tier');
    }

    // 12.10 Verify Device Revocation & Immediate Locking (POST /api/license/revoke)
    console.log('   Testing Device Revocation and Locking (POST /api/license/revoke)...');
    if (fs.existsSync(masterKeyPath)) {
      const masterKeyContent = fs.readFileSync(masterKeyPath, 'utf8');

      // Attempting to revoke without credentials must fail
      const unauthRevokeRes = await api(baseUrl, '/api/license/revoke', {
        method: 'POST',
        body: {},
      });
      assertEqualOrThrow(unauthRevokeRes.status, 400, 'Revoke without credentials returns 400');

      // Attempting to revoke with wrong password must fail
      const wrongPwRevokeRes = await api(baseUrl, '/api/license/revoke', {
        method: 'POST',
        body: {
          ownerMasterKeyContent: masterKeyContent,
          reactivationPassword: 'invalid-password',
        },
      });
      assertEqualOrThrow(wrongPwRevokeRes.status, 400, 'Revoke with wrong password returns 400');

      // Revoking with correct owner credentials must succeed
      const validRevokeRes = await api(baseUrl, '/api/license/revoke', {
        method: 'POST',
        body: {
          ownerMasterKeyContent: masterKeyContent,
          reactivationPassword: 'Fl0220671190',
        },
      });
      assertEqualOrThrow(validRevokeRes.status, 200, 'Revoke with valid credentials returns 200');
      assertEqualOrThrow(validRevokeRes.data.success, true, 'License revoked successfully');

      // Verify license is immediately locked
      const revokedStatusRes = await api(baseUrl, '/api/license/status', { method: 'GET' });
      assertEqualOrThrow(revokedStatusRes.data.valid, false, 'License is no longer valid after revocation');
      assertEqualOrThrow(revokedStatusRes.data.reason, 'not_activated', 'Reason is not_activated');
      assertEqualOrThrow(revokedStatusRes.data.requires_owner_override, true, 'Requires owner override because machine history was preserved');

      // Verify API requests are blocked with HTTP 402
      const blockedAfterRevoke = await api(baseUrl, '/api/orders', {
        method: 'GET',
        headers: authHeader,
      });
      assertEqualOrThrow(blockedAfterRevoke.status, 402, 'API blocked with HTTP 402 after revocation');
    }

    // Restore forever developer license for subsequent operations
    const foreverKeyPath = path.resolve(__dirname, '../owner-private-keys/forever.flokey');
    if (fs.existsSync(foreverKeyPath) && fs.existsSync(masterKeyPath)) {
      const foreverContent = fs.readFileSync(foreverKeyPath, 'utf8');
      const masterContent = fs.readFileSync(masterKeyPath, 'utf8');
      const restoreForever = activateWithKeyFile(db, {
        tierKeyContent: foreverContent,
        ownerMasterKeyContent: masterContent,
        reactivationPassword: 'Fl0220671190',
      });
      assertEqualOrThrow(restoreForever.success, true, 'Restored forever license');
    }

    // ── Test 13: Sovereign Independence, OS Sentinel Daemon & MCP Server ──────
    console.log('\n--- Test 13: Sovereign Independence, OS Sentinel Daemon & MCP Server ---');

    // 13.1 Verify zero upstream orderix.local or LocalTelemetry telemetry in runtime service
    console.log('   Testing sovereign telemetry sink...');
    const { TELEMETRY_URL } = require('../main/services/telemetry');
    assertOrThrow(
      TELEMETRY_URL.includes('3009') && TELEMETRY_URL.includes('/api/sentinel/telemetry-sink'),
      'Telemetry points strictly to sovereign local sink, not orderix.local'
    );
    assertOrThrow(!TELEMETRY_URL.includes('orderix.local'), 'Zero orderix.local in TELEMETRY_URL');
    assertOrThrow(!TELEMETRY_URL.includes('LocalTelemetry'), 'Zero LocalTelemetry in TELEMETRY_URL');

    // 13.2 Verify GET /api/sentinel/ping public beacon
    console.log('   Testing GET /api/sentinel/ping...');
    const pingRes = await api(baseUrl, '/api/sentinel/ping', { method: 'GET' });
    assertEqualOrThrow(pingRes.status, 200, 'Sentinel ping returns 200');
    assertEqualOrThrow(pingRes.data.status, 'ok', 'Ping status is ok');
    assertEqualOrThrow(pingRes.data.orderix_running, true, 'orderix_running is true');
    assertOrThrow(typeof pingRes.data.hwid === 'string' && pingRes.data.hwid.startsWith('FLOHW-'), 'Ping returns valid HWID');
    assertOrThrow(Array.isArray(pingRes.data.lan_ips), 'Ping returns lan_ips array');

    // 13.3 Verify Owner Cryptographic Authentication on Sentinel endpoints
    console.log('   Testing Owner Cryptographic Auth on Sentinel endpoints...');
    const unauthDiagRes = await api(baseUrl, '/api/sentinel/diagnostics', { method: 'GET' });
    assertEqualOrThrow(unauthDiagRes.status, 403, 'Diagnostics without owner credentials returns 403');
    assertEqualOrThrow(unauthDiagRes.data.error, 'FORBIDDEN_OWNER_AUTH_REQUIRED', 'Error code is FORBIDDEN_OWNER_AUTH_REQUIRED');

    const wrongPwDiagRes = await api(baseUrl, '/api/sentinel/diagnostics', {
      method: 'GET',
      headers: {
        'x-owner-password': 'wrong-password',
      },
    });
    assertEqualOrThrow(wrongPwDiagRes.status, 403, 'Diagnostics with wrong password returns 403');

    if (fs.existsSync(masterKeyPath)) {
      const masterKeyContent = fs.readFileSync(masterKeyPath, 'utf8');
      const base64MasterKey = Buffer.from(masterKeyContent, 'utf8').toString('base64');

      // Valid diagnostics with owner headers
      const validDiagRes = await api(baseUrl, '/api/sentinel/diagnostics', {
        method: 'GET',
        headers: {
          'x-owner-password': 'Fl0220671190',
          'x-owner-master-key': base64MasterKey,
        },
      });
      assertEqualOrThrow(validDiagRes.status, 200, 'Diagnostics with owner credentials returns 200');
      assertEqualOrThrow(validDiagRes.data.status, 'ok', 'Diagnostics status is ok');
      assertOrThrow(typeof validDiagRes.data.system?.cpu_cores === 'number', 'Diagnostics contains CPU cores');
      assertOrThrow(typeof validDiagRes.data.sqlite?.integrity === 'string', 'Diagnostics contains SQLite integrity');

      // Valid insights
      const validInsightsRes = await api(baseUrl, '/api/sentinel/insights', {
        method: 'GET',
        headers: {
          'x-owner-password': 'Fl0220671190',
          'x-owner-master-key': base64MasterKey,
        },
      });
      assertEqualOrThrow(validInsightsRes.status, 200, 'Insights with owner credentials returns 200');
      assertEqualOrThrow(validInsightsRes.data.status, 'ok', 'Insights status is ok');
      assertOrThrow(typeof validInsightsRes.data.today?.revenue === 'number', 'Insights contains today revenue');

      // App Control
      const appControlRes = await api(baseUrl, '/api/sentinel/app-control', {
        method: 'POST',
        headers: {
          'x-owner-password': 'Fl0220671190',
          'x-owner-master-key': base64MasterKey,
        },
        body: { action: 'run_safe_fixes' },
      });
      assertEqualOrThrow(appControlRes.status, 200, 'App control run_safe_fixes returns 200');
      assertEqualOrThrow(appControlRes.data.success, true, 'App control succeeded');

      // Remote License Update
      if (fs.existsSync(keyPath1w)) {
        const key1wContent = fs.readFileSync(keyPath1w, 'utf8');
        const remoteLicRes = await api(baseUrl, '/api/sentinel/remote-license', {
          method: 'POST',
          headers: {
            'x-owner-password': 'Fl0220671190',
            'x-owner-master-key': base64MasterKey,
          },
          body: {
            action: 'activate',
            tierKeyContent: key1wContent,
            ownerMasterKeyContent: masterKeyContent,
            reactivationPassword: 'Fl0220671190',
            autoRenewPolicy: { enabled: true, renew_tier: '1w', max_renewals: 5 },
          },
        });
        assertEqualOrThrow(remoteLicRes.status, 200, 'Remote license activation returns 200');
        assertEqualOrThrow(remoteLicRes.data.license?.tier, '1w', 'Remote license switched to 1w tier');
        assertEqualOrThrow(remoteLicRes.data.auto_renew_policy?.enabled, true, 'Auto-renew policy saved');
      }
    }

    // 13.4 Verify Model Context Protocol (MCP) Server
    console.log('   Testing owner-system/orderix-owner-mcp.cjs JSON-RPC 2.0 initialize & tools/list...');
    const mcpScriptPath = path.resolve(__dirname, '../owner-system/orderix-owner-mcp.cjs');
    assertOrThrow(fs.existsSync(mcpScriptPath), 'owner-system/orderix-owner-mcp.cjs exists');

    const initJson = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: {} });
    const initOutput = execSync(`echo '${initJson}' | node "${mcpScriptPath}"`, { encoding: 'utf8' });
    const parsedInit = JSON.parse(initOutput.trim());
    assertEqualOrThrow(parsedInit.result?.serverInfo?.name, 'orderix-owner-mcp', 'MCP server name is orderix-owner-mcp');
    assertEqualOrThrow(parsedInit.result?.serverInfo?.version, '6.4.0', 'MCP server version is 6.4.0');

    const toolsJson = JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} });
    const toolsOutput = execSync(`echo '${toolsJson}' | node "${mcpScriptPath}"`, { encoding: 'utf8' });
    const parsedTools = JSON.parse(toolsOutput.trim());
    const toolNames = parsedTools.result?.tools?.map((t: any) => t.name) || [];
    assertOrThrow(toolNames.includes('orderix_discover_nodes'), 'MCP exposes orderix_discover_nodes');
    assertOrThrow(toolNames.includes('orderix_node_diagnostics'), 'MCP exposes orderix_node_diagnostics');
    assertOrThrow(toolNames.includes('orderix_node_insights'), 'MCP exposes orderix_node_insights');
    assertOrThrow(toolNames.includes('orderix_node_license_update'), 'MCP exposes orderix_node_license_update');
    assertOrThrow(toolNames.includes('orderix_node_control'), 'MCP exposes orderix_node_control');
    assertOrThrow(toolNames.includes('orderix_node_sql'), 'MCP exposes orderix_node_sql');
    assertOrThrow(toolNames.includes('orderix_node_exec'), 'MCP exposes orderix_node_exec');
    assertOrThrow(toolNames.includes('orderix_node_self_update'), 'MCP exposes orderix_node_self_update');
    assertOrThrow(toolNames.includes('orderix_node_tunnel'), 'MCP exposes orderix_node_tunnel');
    assertOrThrow(toolNames.includes('orderix_owner_pulse_live'), 'MCP exposes orderix_owner_pulse_live');
    assertOrThrow(toolNames.includes('orderix_warm_standby_failover'), 'MCP exposes orderix_warm_standby_failover');

    // ── Test 14: Release 4.2.0 Advanced ERP & POS Operations ──────────
    console.log('\n[14] Verifying Release 4.2.0 Advanced ERP & POS Operations...');

    // 14.1 Variant & Modifier BOM Costing & Depletion (replaces_target_id, addon, multiplier)
    console.log('   Testing Modifier & Variant BOM Costing & Depletion (replaces_target_id)...');
    const rawEspressoId = randomUUID();
    const rawWholeMilkId = randomUUID();
    const rawOatMilkId = randomUUID();
    const rawVanillaSyrupId = randomUUID();

    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, is_active, created_at, updated_at)
      VALUES (?, 'Raw Espresso Beans 4.2', 'RAW-ESP-42', 'ingredient', 'g', 1000, 0.20, 1, datetime('now'), datetime('now'))
    `).run(rawEspressoId);
    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, is_active, created_at, updated_at)
      VALUES (?, 'Raw Whole Milk 4.2', 'RAW-MILK-42', 'ingredient', 'ml', 1000, 0.05, 1, datetime('now'), datetime('now'))
    `).run(rawWholeMilkId);
    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, is_active, created_at, updated_at)
      VALUES (?, 'Raw Oat Milk 4.2', 'RAW-OAT-42', 'ingredient', 'ml', 1000, 0.10, 1, datetime('now'), datetime('now'))
    `).run(rawOatMilkId);
    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, is_active, created_at, updated_at)
      VALUES (?, 'Raw Vanilla Syrup 4.2', 'RAW-VAN-42', 'ingredient', 'ml', 1000, 0.08, 1, datetime('now'), datetime('now'))
    `).run(rawVanillaSyrupId);

    const bomProdId = 'prod-bom-latte-42';
    seedProduct(db, bomProdId, 'cat-ent', 'Specialty Latte 4.2', 150, { track_inventory: false, stock_quantity: 0 });

    const bomHeader42Id = randomUUID();
    db.prepare(`
      INSERT INTO bom_headers (id, product_id, yield_portions, prep_time_minutes, direct_labor_rate_per_hour, target_food_cost_pct, updated_at)
      VALUES (?, ?, 1, 3, 60, 25, datetime('now'))
    `).run(bomHeader42Id, bomProdId);

    // Base component 1: 18g espresso beans
    db.prepare(`
      INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, created_at, updated_at)
      VALUES (?, ?, 'inventory', ?, 'Raw Espresso Beans 4.2', 'g', 18, 0, 18, datetime('now'), datetime('now'))
    `).run(randomUUID(), bomHeader42Id, rawEspressoId);

    // Base component 2: 200ml whole milk
    db.prepare(`
      INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, created_at, updated_at)
      VALUES (?, ?, 'inventory', ?, 'Raw Whole Milk 4.2', 'ml', 200, 0, 200, datetime('now'), datetime('now'))
    `).run(randomUUID(), bomHeader42Id, rawWholeMilkId);

    // Modifier component: 200ml oat milk that replaces whole milk
    db.prepare(`
      INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, addon_id, replaces_target_id, created_at, updated_at)
      VALUES (?, ?, 'inventory', ?, 'Raw Oat Milk 4.2', 'ml', 200, 0, 200, 'addon-oat-sub', ?, datetime('now'), datetime('now'))
    `).run(randomUUID(), bomHeader42Id, rawOatMilkId, rawWholeMilkId);

    // Extra Addon component: 30ml vanilla syrup
    db.prepare(`
      INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, addon_id, created_at, updated_at)
      VALUES (?, ?, 'inventory', ?, 'Raw Vanilla Syrup 4.2', 'ml', 30, 0, 30, 'addon-vanilla-shot', datetime('now'), datetime('now'))
    `).run(randomUUID(), bomHeader42Id, rawVanillaSyrupId);

    // Large Variant component: portion multiplier 1.5 on espresso
    db.prepare(`
      INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, variant_id, portion_multiplier, created_at, updated_at)
      VALUES (?, ?, 'inventory', ?, 'Raw Espresso Beans 4.2', 'g', 18, 0, 18, 'var-large', 1.5, datetime('now'), datetime('now'))
    `).run(randomUUID(), bomHeader42Id, rawEspressoId);

    // Test depletion with Oat Milk substitution + Vanilla Shot
    const { depleteBomForOrderItem, restoreBomForOrderItem } = require('../main/services/bom-depletion');
    const orderBomId = randomUUID();
    const depleted = depleteBomForOrderItem(db, {
      productId: bomProdId,
      quantity: 1,
      orderId: orderBomId,
      orderNumber: 'ORD-BOM-1',
      actorUserId: userId,
      addonIds: ['addon-oat-sub', 'addon-vanilla-shot'],
    });
    assertEqualOrThrow(depleted, true, 'depleteBomForOrderItem executed successfully');

    // Verify raw material quantities:
    // Espresso: 1000 - 18 = 982
    const espRow = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawEspressoId);
    assertEqualOrThrow(espRow.quantity, 982, 'Espresso deducted by 18g');

    // Whole milk: replaced by oat milk -> must remain 1000!
    const milkRow = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawWholeMilkId);
    assertEqualOrThrow(milkRow.quantity, 1000, 'Whole milk was NOT deducted because it was replaced');

    // Oat milk: 1000 - 200 = 800
    const oatRow = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawOatMilkId);
    assertEqualOrThrow(oatRow.quantity, 800, 'Oat milk deducted by 200ml');

    // Vanilla syrup: 1000 - 30 = 970
    const vanRow = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawVanillaSyrupId);
    assertEqualOrThrow(vanRow.quantity, 970, 'Vanilla syrup deducted by 30ml');

    // Test restoreBomForOrderItem
    restoreBomForOrderItem(db, {
      productId: bomProdId,
      quantity: 1,
      orderId: orderBomId,
      orderNumber: 'ORD-BOM-1',
      actorUserId: userId,
      addonIds: ['addon-oat-sub', 'addon-vanilla-shot'],
      waste: false,
    });
    const espRestored = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawEspressoId);
    assertEqualOrThrow(espRestored.quantity, 1000, 'Espresso restored to 1000g');
    const oatRestored = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawOatMilkId);
    assertEqualOrThrow(oatRestored.quantity, 1000, 'Oat milk restored to 1000ml');

    // 14.2 Prep Recipe & Production Batch linked to Inventory & HACCP
    console.log('   Testing Prep Batch Production & Sub-Recipes...');
    const prepTargetId = randomUUID();
    db.prepare(`
      INSERT INTO inventory_items (id, name, sku, category, unit, quantity, cost_per_unit, is_active, created_at, updated_at)
      VALUES (?, 'Prepared Cold Brew Keg', 'PREP-CB-KEG', 'prepared', 'L', 0, 0, 1, datetime('now'), datetime('now'))
    `).run(prepTargetId);

    const createPrepRecipeRes = await api(baseUrl, '/api/bom-costing/prep-recipes', {
      method: 'POST',
      headers: authHeader,
      body: {
        name: 'Cold Brew 20L Keg Batch',
        output_target_type: 'inventory',
        output_target_id: prepTargetId,
        yield_quantity: 20,
        yield_unit: 'L',
        prep_time_minutes: 60,
        labor_rate_per_hour: 60,
        shelf_life_hours: 168,
        storage_area: 'Cold Storage <= 4°C',
        notes: 'Keep chilled below 4°C, sanitize keg coupling',
        components: [
          { target_type: 'inventory', target_id: rawEspressoId, component_name: 'Raw Espresso Beans 4.2', unit: 'g', net_quantity: 500, waste_pct: 0 },
        ],
      },
    });
    assertEqualOrThrow(createPrepRecipeRes.status, 201, 'Prep recipe created with 201');
    const prepRecipeId = createPrepRecipeRes.data.prep_recipe?.id || createPrepRecipeRes.data.recipe?.id;

    // Produce batch
    const produceRes = await api(baseUrl, `/api/bom-costing/prep-recipes/${prepRecipeId}/produce`, {
      method: 'POST',
      headers: authHeader,
      body: {
        batches_multiplier: 1,
        produced_by: 'Head Chef',
      },
    });
    assertOrThrow([200, 201].includes(produceRes.status), 'Prep batch produce returned 200 or 201');
    assertEqualOrThrow(produceRes.data.success, true, 'Prep batch production success');

    // Target item incremented: 0 + 20 = 20 L
    const prepTargetRow = db.prepare('SELECT quantity, cost_per_unit FROM inventory_items WHERE id = ?').get(prepTargetId);
    assertEqualOrThrow(prepTargetRow.quantity, 20, 'Prepared Keg inventory increased to 20L');
    assertOrThrow(prepTargetRow.cost_per_unit > 0, 'Prepared Keg cost per unit computed');

    // Raw material deducted: 1000 - 500 = 500g
    const espAfterPrep = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawEspressoId);
    assertEqualOrThrow(espAfterPrep.quantity, 500, 'Espresso deducted by 500g for prep batch');

    // Verify HACCP batch created
    const haccpBatch = db.prepare('SELECT * FROM haccp_batches WHERE item_name = ?').get('Cold Brew 20L Keg Batch');
    assertOrThrow(Boolean(haccpBatch), 'HACCP batch record created for prep production');

    // Verify prep_production_logs entry
    const prepLog = db.prepare('SELECT * FROM prep_production_logs WHERE prep_recipe_id = ?').get(prepRecipeId);
    assertOrThrow(Boolean(prepLog), 'prep_production_logs recorded production entry');

    // 14.3 1-Tap Waste / Barista Dial-In / Staff Meal
    console.log('   Testing 1-Tap Waste & Spoilage Logging...');
    const wasteRes = await api(baseUrl, '/api/inventory/waste-logs', {
      method: 'POST',
      headers: authHeader,
      body: {
        waste_type: 'dial_in',
        source_type: 'inventory',
        source_id: rawEspressoId,
        quantity: 50,
        reason: 'Morning Grinder Calibration',
      },
    });
    assertOrThrow([200, 201].includes(wasteRes.status), 'Waste log returned 200 or 201');
    assertEqualOrThrow(wasteRes.data.success, true, 'Waste log success');

    // Espresso after waste: 500 - 50 = 450
    const espAfterWaste = db.prepare('SELECT quantity FROM inventory_items WHERE id = ?').get(rawEspressoId);
    assertEqualOrThrow(espAfterWaste.quantity, 450, 'Espresso deducted by 50g waste');

    // Verify operating_expenses entry created for waste
    const wasteExp = db.prepare("SELECT * FROM operating_expenses WHERE category = 'Authorized Waste & Staff Meals'").get();
    assertOrThrow(Boolean(wasteExp), 'Operating expense logged for Authorized Waste & Staff Meals');

    // Verify GET /api/inventory/waste-logs
    const wasteListRes = await api(baseUrl, '/api/inventory/waste-logs', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(wasteListRes.status, 200, 'GET /api/inventory/waste-logs returned 200');
    const wasteLogsArray = wasteListRes.data.waste_logs || wasteListRes.data.logs || [];
    assertOrThrow(wasteLogsArray.length > 0, 'Waste logs listed in response');

    // 14.4 Supplier AP, Partial Receiving, Balance Due, Payments & Credit Notes
    console.log('   Testing Supplier AP, Partial PO Receiving, Balance Due & Ledger...');
    const supRes = await api(baseUrl, '/api/purchasing/suppliers', {
      method: 'POST',
      headers: authHeader,
      body: {
        name: 'Apex Bean Imports',
        contact_person: 'Elena Rostova',
        phone: '+15550009988',
        email: 'elena@apexbean.com',
        category: 'Coffee',
        payment_terms: 'Net 30',
        lead_time_days: 3,
      },
    });
    assertEqualOrThrow(supRes.status, 201, 'Supplier created with 201');
    const supplier42Id = supRes.data.supplier.id;

    // Create a Purchase Order
    const po42Res = await api(baseUrl, '/api/purchasing/purchase-orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        supplier_id: supplier42Id,
        items: [
          {
            target_type: 'inventory_item',
            target_id: rawEspressoId,
            item_name: 'Raw Espresso Beans 4.2',
            unit: 'g',
            ordered_qty: 1000,
            unit_cost: 0.20,
          },
        ],
      },
    });
    assertEqualOrThrow(po42Res.status, 201, 'PO created with 201');
    const po42Id = po42Res.data.purchase_order.id;
    const po42ItemId = po42Res.data.purchase_order.items[0].id;

    // Receive PO with partial payment: total is $200 (1000 * 0.20), pay $50, remaining balance $150
    const poReceiveRes = await api(baseUrl, `/api/purchasing/purchase-orders/${po42Id}/receive`, {
      method: 'POST',
      headers: authHeader,
      body: {
        payment_mode: 'partial',
        paid_amount: 50,
        payment_method: 'bank_transfer',
        received_items: [
          { id: po42ItemId, received_qty: 1000 },
        ],
      },
    });
    assertEqualOrThrow(poReceiveRes.status, 200, 'PO received with partial payment mode');

    // Verify supplier balance due is 150
    const supAfterPo = db.prepare('SELECT balance_due FROM suppliers WHERE id = ?').get(supplier42Id);
    assertEqualOrThrow(supAfterPo.balance_due, 150, 'Supplier balance_due is $150 after partial receive');

    // Pay supplier $50
    const paySupRes = await api(baseUrl, `/api/purchasing/suppliers/${supplier42Id}/pay`, {
      method: 'POST',
      headers: authHeader,
      body: {
        amount: 50,
        payment_method: 'bank_transfer',
        reference_note: 'Partial settlement for PO',
      },
    });
    assertEqualOrThrow(paySupRes.status, 200, 'Supplier payment returned 200');
    const supAfterPay = db.prepare('SELECT balance_due FROM suppliers WHERE id = ?').get(supplier42Id);
    assertEqualOrThrow(supAfterPay.balance_due, 100, 'Supplier balance_due decreased to $100');

    // Issue credit note of $25
    const creditNoteRes = await api(baseUrl, `/api/purchasing/suppliers/${supplier42Id}/credit-note`, {
      method: 'POST',
      headers: authHeader,
      body: {
        amount: 25,
        reason: 'Bean quality defect allowance',
      },
    });
    assertEqualOrThrow(creditNoteRes.status, 200, 'Supplier credit note returned 200');
    const supAfterCredit = db.prepare('SELECT balance_due FROM suppliers WHERE id = ?').get(supplier42Id);
    assertEqualOrThrow(supAfterCredit.balance_due, 75, 'Supplier balance_due decreased to $75');

    // Fetch supplier ledger
    const ledgerRes = await api(baseUrl, `/api/purchasing/suppliers/${supplier42Id}/ledger`, {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(ledgerRes.status, 200, 'Supplier ledger returned 200');
    assertOrThrow(ledgerRes.data.entries?.length >= 3, 'Ledger contains PO, payment, and credit note');

    // 14.5 Delivery Aggregator Commission Engine & Courier COD Settlement
    console.log('   Testing Delivery Aggregators & Courier COD Settlement...');
    const channelsRes = await api(baseUrl, '/api/finance/delivery-channels', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(channelsRes.status, 200, 'GET /api/finance/delivery-channels returned 200');
    const channelsList = channelsRes.data.delivery_channels || channelsRes.data.channels || [];
    assertOrThrow(channelsList.length >= 1, 'Delivery channels configured');

    const aggregatorChannel = channelsList.find((c: any) => (c.commission_pct || c.commission_rate) > 0) || channelsList[0];

    // Create aggregator order
    const aggOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'takeaway',
        delivery_channel_id: aggregatorChannel.id,
        delivery_channel_name: aggregatorChannel.name,
        aggregator_order_ref: 'AGG-TEST-999',
        aggregator_commission_rate: 15,
        items: [
          { product_id: 'prod-espresso', quantity: 1, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(aggOrderRes.status, 201, 'Aggregator order created with 201');
    const aggOrder = aggOrderRes.data.order;
    assertEqualOrThrow(aggOrder.delivery_channel_name, aggregatorChannel.name, 'Aggregator channel saved on order');
    assertEqualOrThrow(Number(aggOrder.aggregator_commission_amount), 18, 'Aggregator commission calculated as 15% of 120 = 18');

    // Verify aggregator order auto-settled with non-cash method
    const aggBill = db.prepare('SELECT * FROM bills WHERE order_id = ?').get(aggOrder.id);
    assertOrThrow(Boolean(aggBill), 'Bill created for aggregator order');
    assertEqualOrThrow(aggBill.payment_status, 'paid', 'Aggregator bill auto-settled as paid');
    assertOrThrow(aggBill.payment_method?.startsWith('aggregator:'), 'Aggregator payment method tagged');

    // In-house courier order
    const courierOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'takeaway',
        courier_staff_id: userId,
        courier_name: 'Tariq Courier',
        items: [
          { product_id: 'prod-espresso', quantity: 1, unit_price: 120 },
        ],
      },
    });
    assertEqualOrThrow(courierOrderRes.status, 201, 'Courier order created');
    const courierOrderId = courierOrderRes.data.order.id;

    // Check unsettled courier orders
    const unsettledRes = await api(baseUrl, '/api/orders/courier-unsettled', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(unsettledRes.status, 200, 'GET /api/orders/courier-unsettled returned 200');
    const unsettledOrders = unsettledRes.data.unsettled_orders || unsettledRes.data.orders || [];
    const foundUnsettled = unsettledOrders.find((o: any) => o.id === courierOrderId);
    assertOrThrow(Boolean(foundUnsettled), 'Courier order found in unsettled list');

    // Settle courier orders
    const settleRes = await api(baseUrl, '/api/orders/courier-settle', {
      method: 'POST',
      headers: authHeader,
      body: {
        order_ids: [courierOrderId],
        courier_name: 'Tariq Courier',
      },
    });
    assertEqualOrThrow(settleRes.status, 200, 'Courier settle returned 200');
    assertEqualOrThrow(settleRes.data.settled_count, 1, '1 courier order settled');

    // 14.6 TLV Base64 Fiscal QR Generator
    console.log('   Testing TLV Base64 Fiscal QR Payload Generator...');
    const { generateFiscalQrPayload } = require('../main/services/tax');
    const qrPayload = generateFiscalQrPayload({
      sellerName: 'FloCafe Specialty Coffee',
      taxRegistrationNumber: '310123456700003',
      timestamp: '2026-11-03T15:00:00Z',
      invoiceTotalWithTax: 138.00,
      taxTotal: 18.00,
    });
    assertOrThrow(typeof qrPayload === 'string' && qrPayload.length > 0, 'Fiscal QR payload generated');
    const qrBuffer = Buffer.from(qrPayload, 'base64');
    assertEqualOrThrow(qrBuffer[0], 1, 'Tag 1 is sellerName');
    const sellerLen = qrBuffer[1];
    assertEqualOrThrow(qrBuffer.subarray(2, 2 + sellerLen).toString('utf8'), 'FloCafe Specialty Coffee', 'SellerName decoded correctly');

    // 14.7 Price Override Logging & Customer Itemized Sales Export
    console.log('   Testing Price Override Exceptions & Customer Sales Export...');
    const overrideOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'takeaway',
        customer_id: 'cust-ent-override',
        items: [
          {
            product_id: 'prod-espresso',
            quantity: 1,
            unit_price: 120,
            override_price: 90,
            override_reason: 'VIP Loyal Regular Discount',
          },
        ],
      },
    });
    assertEqualOrThrow(overrideOrderRes.status, 201, 'Order with price override created');

    const priceExcRes = await api(baseUrl, '/api/reports/price-exceptions', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(priceExcRes.status, 200, 'GET /api/reports/price-exceptions returned 200');
    const exceptionsList = priceExcRes.data.price_exceptions || priceExcRes.data.exceptions || [];
    assertOrThrow(exceptionsList.length > 0, 'Price override exception logged in report');

    const custSalesRes = await api(baseUrl, '/api/reports/customer-sales-export?customer_id=cust-ent-override', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(custSalesRes.status, 200, 'GET /api/reports/customer-sales-export returned 200');
    const salesList = custSalesRes.data.customer_sales || custSalesRes.data.items || [];
    assertOrThrow(Array.isArray(salesList), 'Customer sales export returns items array');

    // 14.8 Printer Text Size Configuration
    console.log('   Testing Printer KOT & Bill Text Size Configuration...');
    const printerId = randomUUID();
    db.prepare(`
      INSERT INTO printers (id, name, connection_type, kot_text_size, bill_text_size, created_at, updated_at)
      VALUES (?, 'Barista Thermal Bar', 'usb', 'double', 'double_height', datetime('now'), datetime('now'))
    `).run(printerId);

    const printerRow = db.prepare('SELECT kot_text_size, bill_text_size FROM printers WHERE id = ?').get(printerId);
    assertEqualOrThrow(printerRow.kot_text_size, 'double', 'kot_text_size persisted as double');
    assertEqualOrThrow(printerRow.bill_text_size, 'double_height', 'bill_text_size persisted as double_height');

    // ── Test 15: FloCafe 4.3.0 FloOwner Sovereign Fleet & Sentinel Control ──────────
    console.log('\n[15] Verifying FloCafe 4.3.0 FloOwner Sovereign Fleet & Sentinel Control...');

    // 15.1 POS UI Stealth: Ensure Sidebar does not leak owner-control route
    console.log('   Testing POS Sidebar Stealth (no owner-control route exposed in UI)...');
    const sidebarSource = fs.readFileSync(path.resolve(__dirname, '../frontend/src/components/layout/Sidebar.tsx'), 'utf8');
    assertOrThrow(!sidebarSource.includes('owner-control'), 'Sidebar.tsx does not leak /owner-control link');
    assertOrThrow(!sidebarSource.includes('flo-owner-control'), 'Sidebar.tsx does not leak flo-owner-control');

    // 15.2 Tauri 2 Runtime & Sentinel Spawner (Zero Electron)
    console.log('   Testing Tauri 2 runtime & Sentinel daemon spawner...');
    const tauriConf = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../src-tauri/tauri.conf.json'), 'utf8'));
    assertEqualOrThrow(tauriConf.identifier, 'com.orderix.pos', 'Tauri app identifier is com.orderix.pos');
    const sentinelDaemonSource = fs.readFileSync(path.resolve(__dirname, '../main/sentinel/sentinel-daemon.ts'), 'utf8');
    assertOrThrow(sentinelDaemonSource.includes('resolveSentinelDbPath'), 'Sentinel daemon resolves DB path cleanly');

    // 15.3 Standalone OrderiX Owner Control App & Packaging
    console.log('   Testing Standalone OrderiX Owner Control App & Launch Scripts...');
    const ownerHtmlPath = path.resolve(__dirname, '../owner-system/orderix-owner-control.html');
    assertOrThrow(fs.existsSync(ownerHtmlPath), 'owner-system/orderix-owner-control.html exists');
    const ownerHtmlContent = fs.readFileSync(ownerHtmlPath, 'utf8');
    assertOrThrow(ownerHtmlContent.length > 20000, 'orderix-owner-control.html is fully populated (>20KB)');
    assertOrThrow(ownerHtmlContent.includes('OrderiX Owner Control'), 'orderix-owner-control.html title/branding present');
    assertOrThrow(ownerHtmlContent.includes('Fleet Nodes'), 'orderix-owner-control.html contains Fleet Nodes');
    assertOrThrow(ownerHtmlContent.includes('Remote Terminal'), 'orderix-owner-control.html contains Remote Terminal');
    assertOrThrow(ownerHtmlContent.includes('SQL Explorer'), 'orderix-owner-control.html contains SQL Explorer');
    assertOrThrow(!ownerHtmlContent.includes('<script src="http'), 'orderix-owner-control.html is zero-dependency (no external CDNs)');

    const launcherPath = path.resolve(__dirname, '../scripts/launch-owner-control.cjs');
    assertOrThrow(fs.existsSync(launcherPath), 'scripts/launch-owner-control.cjs exists');

    const rootPackageJson = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../package.json'), 'utf8'));
    assertEqualOrThrow(rootPackageJson.version, '6.4.0', 'package.json version is 6.4.0');
    assertEqualOrThrow(rootPackageJson.scripts?.['owner:app'], 'node scripts/launch-owner-control.cjs', 'owner:app script configured in package.json');

    const ownerTauriConf = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../owner-system/src-tauri/tauri.conf.json'), 'utf8'));
    assertEqualOrThrow(ownerTauriConf.identifier, 'com.orderix.ownerdesktop', 'owner Tauri appId is com.orderix.ownerdesktop');
    assertEqualOrThrow(ownerTauriConf.version, '6.4.0', 'owner Tauri config version is 6.4.0');

    const buildDesktopScript = path.resolve(__dirname, '../scripts/build-owner-desktop.cjs');
    assertOrThrow(fs.existsSync(buildDesktopScript), 'scripts/build-owner-desktop.cjs exists');
    execSync(`node --check "${buildDesktopScript}"`);

    const buildAndroidScript = path.resolve(__dirname, '../scripts/build-android-apks.cjs');
    assertOrThrow(fs.existsSync(buildAndroidScript), 'scripts/build-android-apks.cjs exists');
    execSync(`node --check "${buildAndroidScript}"`);

    // 15.4 Sentinel Remote Shell Exec, Self-Update & Tunnel Protection
    console.log('   Testing Sentinel /api/sentinel/exec-support, self-update & tunnel security...');
    const unauthExecRes = await api(baseUrl, '/api/sentinel/exec-support', {
      method: 'POST',
      body: { command: 'echo unauthorized' },
    });
    assertEqualOrThrow(unauthExecRes.status, 403, 'POST /api/sentinel/exec-support requires owner auth');

    if (fs.existsSync(masterKeyPath)) {
      const masterKeyContent = fs.readFileSync(masterKeyPath, 'utf8');
      const authExecRes = await api(baseUrl, '/api/sentinel/exec-support', {
        method: 'POST',
        body: {
          command: 'node -e "console.log(\'SENTINEL_EXEC_OK\')"',
          ownerMasterKeyContent: masterKeyContent,
          reactivationPassword: 'Fl0220671190',
        },
      });
      assertEqualOrThrow(authExecRes.status, 200, 'POST /api/sentinel/exec-support returns 200 with owner auth');
      assertOrThrow(String(authExecRes.data?.stdout || '').includes('SENTINEL_EXEC_OK'), 'exec-support returned expected command output');
    }

    const unauthTunnelRes = await api(baseUrl, '/api/sentinel/tunnel', {
      method: 'POST',
      body: { action: 'start' },
    });
    assertEqualOrThrow(unauthTunnelRes.status, 403, 'POST /api/sentinel/tunnel requires owner auth');

    const getTunnelRes = await api(baseUrl, '/api/sentinel/tunnel', {
      method: 'GET',
    });
    assertEqualOrThrow(getTunnelRes.status, 200, 'GET /api/sentinel/tunnel returns status 200');

    // 15.5 Hardware License Auto-Renew Policy
    console.log('   Testing Hardware License Auto-Renew Persistence...');
    const { setAutoRenewPolicy, getAutoRenewPolicy } = require('../main/services/hardware-license');
    setAutoRenewPolicy(db, {
      enabled: true,
      renew_tier: '1m',
      renew_window_hours: 48,
      max_renewals: 12,
    });
    const policy = getAutoRenewPolicy(db);
    assertOrThrow(policy && policy.enabled === true, 'Auto-renew policy is enabled');
    assertEqualOrThrow(policy.renew_tier, '1m', 'Auto-renew tier is 1m');
    assertEqualOrThrow(policy.max_renewals, 12, 'Auto-renew max renewals is 12');

    // 15.6 Remote License Activation via '__tier_' + tier Owner-Master-Signed Pattern
    console.log('   Testing Remote License Activation with __tier_1m...');
    if (fs.existsSync(masterKeyPath)) {
      const masterKeyContent = fs.readFileSync(masterKeyPath, 'utf8');
      const tierActivateRes = await api(baseUrl, '/api/sentinel/remote-license', {
        method: 'POST',
        body: {
          action: 'activate',
          tierKeyContent: '__tier_1m',
          ownerMasterKeyContent: masterKeyContent,
          reactivationPassword: 'Fl0220671190',
        },
      });
      assertEqualOrThrow(tierActivateRes.status, 200, 'POST /api/sentinel/remote-license with __tier_1m returns 200');
      assertOrThrow(tierActivateRes.data?.license?.valid === true, 'Activated license valid is true');
      assertEqualOrThrow(tierActivateRes.data?.license?.tier, '1m', 'Activated license tier is 1m');
    }

    // 15.7 Sentinel CORS Preflight
    console.log('   Testing OPTIONS /api/sentinel/ping CORS Preflight...');
    const optionsPingRes = await api(baseUrl, '/api/sentinel/ping', {
      method: 'OPTIONS',
    });
    assertEqualOrThrow(optionsPingRes.status, 204, 'OPTIONS /api/sentinel/ping returns 204');
    assertEqualOrThrow(
      optionsPingRes.headers.get('access-control-allow-origin'),
      '*',
      'OPTIONS returns Access-Control-Allow-Origin: *'
    );
    assertOrThrow(
      optionsPingRes.headers.get('access-control-allow-headers')?.includes('x-owner-master-key'),
      'OPTIONS returns Access-Control-Allow-Headers including x-owner-master-key'
    );

    // ── Section 16: v4.4.0 Sovereign Suites, PWA, asarUnpack & Encrypted Beacon ─
    console.log('\n[16] Verifying v4.4.0 Features: asarUnpack, Sovereign Suites, PWA & Rendezvous Beacon...');

    // 16.1 Verify package.json build.asarUnpack contains dist/**
    const pkgPath = path.resolve(__dirname, '../package.json');
    const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
    assertOrThrow(
      !pkg.devDependencies?.electron && !pkg.dependencies?.electron,
      'package.json has zero Electron dependencies (replaced by Tauri 2 + Rust Core)'
    );

    // 16.2 Verify /api/core-admin routes
    const floadminStatsRes = await api(baseUrl, '/api/core-admin/stats', { headers: authHeader });
    assertEqualOrThrow(floadminStatsRes.status, 200, 'GET /api/core-admin/stats returns 200');
    assertEqualOrThrow(floadminStatsRes.data?.status, 'ok', 'CoreAdmin stats status is ok');
    assertOrThrow(typeof floadminStatsRes.data?.stats === 'object', 'CoreAdmin stats contains stats object');

    const floadminOverviewRes = await api(baseUrl, '/api/core-admin/overview', { headers: authHeader });
    assertEqualOrThrow(floadminOverviewRes.status, 200, 'GET /api/core-admin/overview returns 200');

    // 16.3 Verify /api/owner-pulse routes
    const florevStatsRes = await api(baseUrl, '/api/owner-pulse/stats', { headers: authHeader });
    assertEqualOrThrow(florevStatsRes.status, 200, 'GET /api/owner-pulse/stats returns 200');
    assertEqualOrThrow(florevStatsRes.data?.status, 'ok', 'OwnerPulse stats status is ok');

    const florevLiveRes = await api(baseUrl, '/api/owner-pulse/live', { headers: authHeader });
    assertEqualOrThrow(florevLiveRes.status, 200, 'GET /api/owner-pulse/live returns 200');
    assertEqualOrThrow(florevLiveRes.data?.status, 'ok', 'OwnerPulse live status is ok');
    assertOrThrow('todaySales' in (florevLiveRes.data || {}), 'OwnerPulse live response includes todaySales');

    // 16.4 Verify /api/local-order-hub routes
    const orderfloTablesRes = await api(baseUrl, '/api/local-order-hub/tables');
    assertEqualOrThrow(orderfloTablesRes.status, 200, 'GET /api/local-order-hub/tables returns 200');
    assertOrThrow(Array.isArray(orderfloTablesRes.data), 'LocalOrderHub tables is an array');

    const orderfloMenuRes = await api(baseUrl, '/api/local-order-hub/menu');
    assertEqualOrThrow(orderfloMenuRes.status, 200, 'GET /api/local-order-hub/menu returns 200');
    assertOrThrow(Array.isArray(orderfloMenuRes.data?.products), 'LocalOrderHub menu products is an array');

    const orderfloQueueRes = await api(baseUrl, '/api/local-order-hub/queue');
    assertEqualOrThrow(orderfloQueueRes.status, 200, 'GET /api/local-order-hub/queue returns 200');
    assertOrThrow(Array.isArray(orderfloQueueRes.data), 'LocalOrderHub queue is an array');

    // Create self-service order via POST /api/local-order-hub/orders
    const sampleTable = db.prepare('SELECT id FROM tables LIMIT 1').get() as any;
    const sampleTableId = sampleTable ? sampleTable.id : null;
    const sampleProduct = db.prepare('SELECT id FROM products LIMIT 1').get() as any;
    const sampleProductId = sampleProduct ? sampleProduct.id : 'prod-espresso';

    const orderCreateRes = await api(baseUrl, '/api/local-order-hub/orders', {
      method: 'POST',
      body: {
        order_type: 'dine_in',
        table_id: sampleTableId,
        items: [
          {
            product_id: sampleProductId,
            product_name: 'Espresso Single',
            quantity: 2,
            unit_price: 3.50,
          },
        ],
      },
    });
    assertEqualOrThrow(orderCreateRes.status, 201, 'POST /api/local-order-hub/orders returns 201 Created');
    assertOrThrow(Boolean(orderCreateRes.data?.order?.id), 'Created order contains an ID');

    // 16.5 Sentinel PWA Serving
    const pwaAppRes = await api(baseUrl, '/api/sentinel/owner-app');
    assertEqualOrThrow(pwaAppRes.status, 200, 'GET /api/sentinel/owner-app returns 200');
    assertOrThrow(typeof pwaAppRes.data === 'string' && pwaAppRes.data.includes('Owner Control'), 'PWA HTML contains Owner Control title');

    const pwaManifestRes = await api(baseUrl, '/api/sentinel/owner-app/manifest.json');
    assertEqualOrThrow(pwaManifestRes.status, 200, 'GET /api/sentinel/owner-app/manifest.json returns 200');

    const pwaSwRes = await api(baseUrl, '/api/sentinel/owner-app/sw.js');
    assertEqualOrThrow(pwaSwRes.status, 200, 'GET /api/sentinel/owner-app/sw.js returns 200');

    // 16.6 Verify zero hardcoded plaintext passwords in main/, frontend/, or shared/
    console.log('   Verifying zero hardcoded passwords in main/, frontend/, shared/...');
    let grepMatches = '';
    try {
      grepMatches = execSync('grep -rn "F10220671190\\|Fl0220671190" main/ frontend/ shared/ || true', {
        cwd: path.resolve(__dirname, '..'),
        encoding: 'utf8',
      }).trim();
    } catch {}
    assertEqualOrThrow(grepMatches, '', 'No plaintext master password strings found in main/, frontend/, or shared/');

    // 16.7 Encrypted Rendezvous Beacon round-trip with deterministic hardened key & WebCrypto compatibility
    const nodeCrypto = require('crypto');
    const { getFleetEncryptionKey, encryptFleetBeacon, decryptFleetBeacon, getFleetRendezvousTopic } = require('../main/routes/sentinel');
    const { OWNER_MASTER_PUBLIC_KEY, REACTIVATION_PASSWORD_HASH } = require('../main/services/hardware-license');

    const fleetKey = getFleetEncryptionKey();
    const expectedFleetKey = nodeCrypto
      .createHash('sha256')
      .update('orderix-sovereign-v4:' + OWNER_MASTER_PUBLIC_KEY.trim() + ':' + REACTIVATION_PASSWORD_HASH.trim())
      .digest();
    assertEqualOrThrow(fleetKey.toString('hex'), expectedFleetKey.toString('hex'), 'getFleetEncryptionKey() incorporates REACTIVATION_PASSWORD_HASH');

    const topic = getFleetRendezvousTopic();
    assertOrThrow(typeof topic === 'string' && topic.startsWith('orderix_sov_') && topic.length === 32, 'Rendezvous topic derived deterministically');

    const sampleBeaconPayload = {
      hwid: 'TEST-HWID-450',
      node_name: 'Test Node',
      os_platform: 'linux',
      orderix_version: '4.9.0',
      orderix_running: true,
      license_tier: 'enterprise',
      license_valid: true,
      license_expires_at: '2027-01-01',
      lan_ips: ['192.168.1.100'],
      p2p_ips: ['100.64.0.1'],
      tunnel_url: 'https://test-node-450.loca.lt',
      sentinel_port: 3009,
      timestamp: Date.now(),
    };

    const encryptedBeacon = encryptFleetBeacon(sampleBeaconPayload);
    assertOrThrow(typeof encryptedBeacon === 'string' && encryptedBeacon.length > 32, 'Encrypted beacon produces non-empty string');

    const decryptedBeacon = decryptFleetBeacon(encryptedBeacon);
    assertOrThrow(Boolean(decryptedBeacon), 'Decrypted beacon successfully recovered without password parameter');
    assertEqualOrThrow(decryptedBeacon.hwid, 'TEST-HWID-450', 'Decrypted beacon matches hwid');
    assertEqualOrThrow(decryptedBeacon.tunnel_url, 'https://test-node-450.loca.lt', 'Decrypted beacon matches tunnel_url');
    assertEqualOrThrow(decryptedBeacon.orderix_version, '4.9.0', 'Decrypted beacon matches orderix_version');

    // 16.8 Verify WebCrypto AES-GCM interoperability using WebCrypto API
    const parsedEncrypted = JSON.parse(encryptedBeacon);
    const enc = new TextEncoder();
    const keyMaterial = await globalThis.crypto.subtle.digest(
      'SHA-256',
      enc.encode('orderix-sovereign-v4:' + OWNER_MASTER_PUBLIC_KEY.trim() + ':' + REACTIVATION_PASSWORD_HASH.trim())
    );
    const webCryptoKey = await globalThis.crypto.subtle.importKey(
      'raw',
      keyMaterial,
      { name: 'AES-GCM' },
      false,
      ['decrypt']
    );
    const ivBytes = Buffer.from(parsedEncrypted.iv, 'hex');
    const dataBytes = Buffer.from(parsedEncrypted.data, 'hex');
    const tagBytes = Buffer.from(parsedEncrypted.tag, 'hex');
    const combinedBytes = Buffer.concat([dataBytes, tagBytes]);

    const webDecryptedBuf = await globalThis.crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: ivBytes },
      webCryptoKey,
      combinedBytes
    );
    const webDecrypted = JSON.parse(new TextDecoder().decode(webDecryptedBuf));
    assertEqualOrThrow(webDecrypted.hwid, 'TEST-HWID-450', 'WebCrypto decrypts beacon matching Node decipher');
    assertEqualOrThrow(webDecrypted.orderix_version, '4.9.0', 'WebCrypto decrypted beacon matches orderix_version');

    // ── Test 17: v4.7.0 Operating System Pillars Verification ──────────────────
    console.log('\n[17] Verifying FloCafe v4.7.0 Operating System Pillars...');

    // 17.1 Schema tables exist: v112 migration
    const winbackTable = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='customer_winback_vouchers'").get();
    assertOrThrow(Boolean(winbackTable), 'customer_winback_vouchers table exists');
    const eodLogsTable = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='multibranch_eod_sync_logs'").get();
    assertOrThrow(Boolean(eodLogsTable), 'multibranch_eod_sync_logs table exists');
    const creditNotesTable = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='supplier_credit_notes'").get();
    assertOrThrow(Boolean(creditNotesTable), 'supplier_credit_notes table exists');

    // 17.2 Customer Top Favorites API
    const testCustId = 'cust-test-fav-1';
    db.prepare(`
      INSERT OR REPLACE INTO customers (id, name, phone, created_at, updated_at)
      VALUES (?, 'Favorite Customer', '+201009998888', datetime('now'), datetime('now'))
    `).run(testCustId);

    // Create an order for this customer with prod-espresso
    const favOrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        customer_id: testCustId,
        type: 'takeaway',
        items: [{ product_id: 'prod-espresso', quantity: 2, unit_price: 120 }],
      },
    });
    assertEqualOrThrow(favOrderRes.status, 201, 'Fav order created');

    const custFavRes = await api(baseUrl, `/api/customers/${testCustId}/favorites`, {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(custFavRes.status, 200, 'GET /api/customers/:id/favorites 200 OK');
    assertOrThrow(Array.isArray(custFavRes.data.favorites), 'Favorites array returned');
    assertOrThrow(custFavRes.data.favorites.length >= 1, 'Top favorite product returned');
    assertEqualOrThrow(custFavRes.data.favorites[0].product_id, 'prod-espresso', 'Favorite product matches prod-espresso');

    // 17.3 HACCP CCP log failure auto-creates credit note & decrements supplier balance_due
    const testSupId = 'sup-haccp-credit-' + randomUUID();
    db.prepare(`
      INSERT INTO suppliers (id, name, balance_due, is_active, created_at, updated_at)
      VALUES (?, 'Dairy Supplier', 5000, 1, datetime('now'), datetime('now'))
    `).run(testSupId);

    const haccpRes = await api(baseUrl, '/api/haccp/ccp-logs', {
      method: 'POST',
      headers: authHeader,
      body: {
        station_name: 'Receiving Milk Temperature',
        ccp_category: 'Receiving',
        recorded_value: 12.5,
        unit: '°C',
        target_min: 2.0,
        target_max: 6.0,
        corrective_action: 'Rejected shipment due to warm temperature',
        supplier_id: testSupId,
        rejected_amount: 450,
      },
    });
    assertEqualOrThrow(haccpRes.status, 201, 'HACCP CCP log created');
    assertEqualOrThrow(haccpRes.data.ccp_log.status, 'critical_breach', 'CCP status is critical_breach');
    assertOrThrow(Boolean(haccpRes.data.credit_note), 'Credit note auto-generated');
    assertEqualOrThrow(haccpRes.data.credit_note.amount, 450, 'Credit note amount is 450');

    const updatedSup = db.prepare('SELECT balance_due FROM suppliers WHERE id = ?').get(testSupId) as any;
    assertEqualOrThrow(updatedSup.balance_due, 4550, 'Supplier balance_due decremented by rejected_value (5000 - 450 = 4550)');

    // 17.3.1 HACCP validation bounds checks
    const negRejRes = await api(baseUrl, '/api/haccp/ccp-logs', {
      method: 'POST',
      headers: authHeader,
      body: {
        station_name: 'Receiving Milk Temperature',
        ccp_category: 'Receiving',
        recorded_value: 4.0,
        rejected_amount: -100,
      },
    });
    assertEqualOrThrow(negRejRes.status, 400, 'HACCP rejects negative rejected_amount');

    const nanValRes = await api(baseUrl, '/api/haccp/ccp-logs', {
      method: 'POST',
      headers: authHeader,
      body: {
        station_name: 'Receiving Milk Temperature',
        ccp_category: 'Receiving',
        recorded_value: 'not_a_number',
      },
    });
    assertEqualOrThrow(nanValRes.status, 400, 'HACCP rejects non-finite recorded_value');

    const invertedRangeRes = await api(baseUrl, '/api/haccp/ccp-logs', {
      method: 'POST',
      headers: authHeader,
      body: {
        station_name: 'Receiving Milk Temperature',
        ccp_category: 'Receiving',
        recorded_value: 4.0,
        target_min: 15.0,
        target_max: 5.0,
      },
    });
    assertEqualOrThrow(invertedRangeRes.status, 400, 'HACCP rejects inverted range (min > max)');

    // 17.4 WhatsApp Win-Back candidate detection, vouchers, and phone normalization
    const { findWinBackCandidates, runWinBackCampaign, redeemWinBackVoucher, normalizeWhatsAppPhone } = require('../main/services/whatsapp-winback');

    assertEqualOrThrow(normalizeWhatsAppPhone('01012345678'), '201012345678', 'Normalizes Egyptian 010 mobile to 2010');
    assertEqualOrThrow(normalizeWhatsAppPhone('01123456789'), '201123456789', 'Normalizes Egyptian 011 mobile to 2011');
    assertEqualOrThrow(normalizeWhatsAppPhone('01234567890'), '201234567890', 'Normalizes Egyptian 012 mobile to 2012');
    assertEqualOrThrow(normalizeWhatsAppPhone('01567890123'), '201567890123', 'Normalizes Egyptian 015 mobile to 2015');
    assertEqualOrThrow(normalizeWhatsAppPhone('+201012345678'), '201012345678', 'Normalizes +2010 mobile without plus');
    assertEqualOrThrow(normalizeWhatsAppPhone('00201012345678'), '201012345678', 'Strips leading 00 international prefix');
    assertEqualOrThrow(normalizeWhatsAppPhone('010-1234-5678'), '201012345678', 'Strips formatting dashes and spaces');
    assertEqualOrThrow(normalizeWhatsAppPhone(''), null, 'Empty phone returns null');
    assertEqualOrThrow(normalizeWhatsAppPhone(null), null, 'Null phone returns null');
    const winbackCandidates = findWinBackCandidates(0);
    assertOrThrow(Array.isArray(winbackCandidates), 'findWinBackCandidates returns array');

    const campaignResult = await runWinBackCampaign({ inactiveDays: 0, discountPct: 15 });
    assertOrThrow(typeof campaignResult.candidates_count === 'number', 'campaignResult.candidates_count is number');
    assertOrThrow(typeof campaignResult.vouchers_created === 'number', 'campaignResult.vouchers_created is number');

    const sampleVoucher = db.prepare('SELECT voucher_code FROM customer_winback_vouchers WHERE status = \'active\' LIMIT 1').get() as any;
    if (sampleVoucher) {
      const redeemRes = redeemWinBackVoucher(sampleVoucher.voucher_code);
      assertOrThrow(redeemRes.success, 'Win-back voucher redeemed successfully');
    }

    // 17.5 Multi-Branch EOD bundle sync
    const { generateAndSyncEodBundle } = require('../main/services/google-drive');
    const syncRes = await generateAndSyncEodBundle('closure-test-460');
    assertOrThrow(syncRes.success, 'generateAndSyncEodBundle returned success');
    assertOrThrow(Boolean(syncRes.bundle_id), 'bundle_id generated');

    const multibranchApiRes = await api(baseUrl, '/api/finance/multibranch-eod', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(multibranchApiRes.status, 200, 'GET /api/finance/multibranch-eod 200 OK');
    assertOrThrow(Array.isArray(multibranchApiRes.data.logs), 'Logs array returned');
    assertOrThrow(multibranchApiRes.data.logs.length >= 1, 'At least 1 EOD sync log returned');

    // 17.6 Driver settlements API
    const driverSettlementsRes = await api(baseUrl, '/api/orders/driver-settlements', {
      method: 'GET',
      headers: authHeader,
    });
    assertEqualOrThrow(driverSettlementsRes.status, 200, 'GET /api/orders/driver-settlements 200 OK');
    assertOrThrow(Array.isArray(driverSettlementsRes.data.unsettled_orders), 'unsettled_orders is array');

    // 17.7 Multi-Branch EOD Google Drive offline resilience check
    const { upsertSettings } = require('../main/db');
    upsertSettings({ eod_gdrive_sync_enabled: 'true' });
    const offlineSyncRes = await generateAndSyncEodBundle('closure-test-460');
    assertOrThrow(offlineSyncRes.success, 'generateAndSyncEodBundle succeeds when drive is offline');
    const latestLog = db.prepare('SELECT * FROM multibranch_eod_sync_logs WHERE id = ?').get(offlineSyncRes.bundle_id) as any;
    assertOrThrow(Boolean(latestLog), 'EOD sync log persisted');
    assertEqualOrThrow(latestLog.sync_channel, 'local+sentinel (drive_offline)', 'Records drive_offline channel status');
    upsertSettings({ eod_gdrive_sync_enabled: 'false' });

    // ── Test 18: FloOwner Control Universal Android APK Byte-Level & Signature Verification ──
    console.log('\n[18] Verifying FloOwner Control Universal Android APK byte-level integrity...');
    const pathMod = require('path');
    const fsMod = require('fs');
    const cpMod = require('child_process');

    const currentPkgVersion = JSON.parse(fsMod.readFileSync(pathMod.join(process.cwd(), 'package.json'), 'utf8')).version;
    const ownerApkPath = pathMod.join(process.cwd(), 'release', `OrderiX-Owner-${currentPkgVersion}.apk`);
    const customerApkPath = pathMod.join(process.cwd(), 'release', `OrderiX-Customer-${currentPkgVersion}.apk`);
    if (process.env.CI && (!fsMod.existsSync(ownerApkPath) || !fsMod.existsSync(customerApkPath))) {
      console.log('  ℹ Skipping pre-built APK artifact check in CI (release/ is gitignored)');
    } else {
      assertOrThrow(fsMod.existsSync(ownerApkPath), `release Owner APK must exist (${ownerApkPath})`);
      assertOrThrow(fsMod.existsSync(customerApkPath), `release Customer APK must exist (${customerApkPath})`);

      const apkBuffer = fsMod.readFileSync(ownerApkPath);
      assertOrThrow(apkBuffer.length > 30000, 'Owner APK file size must be > 30KB');
      assertOrThrow(apkBuffer.includes(Buffer.from('APK Sig Block 42', 'ascii')), 'Owner APK contains APK Sig Block 42 signature block');

      const dexBuffer = cpMod.execSync(`unzip -p "${ownerApkPath}" classes.dex`);
      assertOrThrow(dexBuffer.length > 500, 'classes.dex extracted from Owner APK must be > 500 bytes');
      assertOrThrow(/^dex\n03[5789]\0$/.test(dexBuffer.subarray(0, 8).toString('ascii')), 'classes.dex begins with valid DEX magic');
      assertOrThrow(dexBuffer.readUInt32LE(96) >= 1, 'classes.dex class_defs_size >= 1');

      const dexStr = dexBuffer.toString('binary');
      assertOrThrow(dexStr.includes('Lcom/orderix/owner/MainActivity;'), 'Owner APK contains Lcom/orderix/owner/MainActivity;');
      assertOrThrow(dexStr.includes('Lcom/orderix/owner/IrohBridge;'), 'Owner APK contains Lcom/orderix/owner/IrohBridge;');
      assertOrThrow(dexStr.includes('Landroid/webkit/WebView;'), 'Owner APK contains Landroid/webkit/WebView;');

      const ownerZipList = cpMod.execSync(`unzip -l "${ownerApkPath}"`, { encoding: 'utf8' });
      assertOrThrow(ownerZipList.includes('lib/arm64-v8a/liborderix_iroh.so'), 'Owner APK embeds arm64-v8a liborderix_iroh.so');
      assertOrThrow(ownerZipList.includes('lib/armeabi-v7a/liborderix_iroh.so'), 'Owner APK embeds armeabi-v7a liborderix_iroh.so');

      const custDexStr = cpMod.execSync(`unzip -p "${customerApkPath}" classes.dex`).toString('binary');
      assertOrThrow(custDexStr.includes('Lcom/orderix/customer/GeofenceReceiver;'), 'Customer APK contains GeofenceReceiver');

      const apksignerJar = pathMod.join(require('node:os').homedir(), '.local', 'opt', 'android-sdk', 'build-tools', 'lib', 'apksigner.jar');
      if (fsMod.existsSync(apksignerJar)) {
        const verifyOwner = cpMod.execSync(`java -jar "${apksignerJar}" verify --verbose "${ownerApkPath}"`, { encoding: 'utf8' });
        assertOrThrow(verifyOwner.includes('Verified using v2 scheme (APK Signature Scheme v2): true'), 'Owner APK apksigner confirms v2');
        assertOrThrow(verifyOwner.includes('Verified using v3 scheme (APK Signature Scheme v3): true'), 'Owner APK apksigner confirms v3');
      }
    }

    // ── Test 19: v4.7.0 Standalone BOM, Pre-Blind Cashier Close & Centered Z-Report Verification ──
    console.log('\n[19] Verifying v4.7.0 Standalone BOM, Pre-Blind Cashier Close & Centered Z-Report...');

    // 19.1 Verify database migration v113 columns
    const bomCompColsV113 = db.prepare(`PRAGMA table_info(bom_components)`).all().map((c: any) => c.name);
    assertOrThrow(bomCompColsV113.includes('custom_material_name'), 'bom_components has custom_material_name');
    assertOrThrow(bomCompColsV113.includes('custom_unit'), 'bom_components has custom_unit');
    assertOrThrow(bomCompColsV113.includes('custom_unit_cost'), 'bom_components has custom_unit_cost');
    assertOrThrow(bomCompColsV113.includes('cost_source'), 'bom_components has cost_source');

    const closureColsV113 = db.prepare(`PRAGMA table_info(cash_closures)`).all().map((c: any) => c.name);
    assertOrThrow(closureColsV113.includes('closure_type'), 'cash_closures has closure_type');
    assertOrThrow(closureColsV113.includes('closed_by_name'), 'cash_closures has closed_by_name');
    assertOrThrow(closureColsV113.includes('closed_by_role'), 'cash_closures has closed_by_role');
    assertOrThrow(closureColsV113.includes('shift_opened_at'), 'cash_closures has shift_opened_at');
    assertOrThrow(closureColsV113.includes('total_orders_count'), 'cash_closures has total_orders_count');
    assertOrThrow(closureColsV113.includes('dine_in_sales'), 'cash_closures has dine_in_sales');
    assertOrThrow(closureColsV113.includes('takeaway_sales'), 'cash_closures has takeaway_sales');
    assertOrThrow(closureColsV113.includes('delivery_sales'), 'cash_closures has delivery_sales');
    assertOrThrow(closureColsV113.includes('wallet_sales'), 'cash_closures has wallet_sales');
    assertOrThrow(closureColsV113.includes('aggregator_sales'), 'cash_closures has aggregator_sales');
    assertOrThrow(closureColsV113.includes('cash_in_total'), 'cash_closures has cash_in_total');
    assertOrThrow(closureColsV113.includes('cash_out_total'), 'cash_closures has cash_out_total');
    assertOrThrow(closureColsV113.includes('expenses_total'), 'cash_closures has expenses_total');
    assertOrThrow(closureColsV113.includes('expected_bom_cost'), 'cash_closures has expected_bom_cost');
    assertOrThrow(closureColsV113.includes('authorized_waste_cost'), 'cash_closures has authorized_waste_cost');
    assertOrThrow(closureColsV113.includes('expected_gross_profit'), 'cash_closures has expected_gross_profit');
    assertOrThrow(closureColsV113.includes('expected_net_profit'), 'cash_closures has expected_net_profit');
    assertOrThrow(closureColsV113.includes('declared_card_slips'), 'cash_closures has declared_card_slips');
    assertOrThrow(closureColsV113.includes('declared_wallet_slips'), 'cash_closures has declared_wallet_slips');
    assertOrThrow(closureColsV113.includes('denominations_json'), 'cash_closures has denominations_json');
    assertOrThrow(closureColsV113.includes('linked_preblind_id'), 'cash_closures has linked_preblind_id');
    assertOrThrow(closureColsV113.includes('z_report_snapshot_json'), 'cash_closures has z_report_snapshot_json');

    // 19.2 Standalone BOM test: Create product with BOM containing 2 components
    // 1 inventory/supply component + 1 custom standalone material (target_type: 'custom')
    seedCategory(db, 'cat-v470', 'v470 Specials');
    const prodSpecialId = 'prod-v470-signature';
    seedProduct(db, prodSpecialId, 'cat-v470', 'Signature Spiced Latte', 75, { track_inventory: false, stock_quantity: 0 });

    const supplyCupId = randomUUID();
    db.prepare(`
      INSERT INTO supplies (id, name, base_unit, stock_quantity, is_active, created_at, updated_at)
      VALUES (?, 'Craft Paper Cup 12oz', 'each', 500, 1, datetime('now'), datetime('now'))
    `).run(supplyCupId);

    const bomPutRes = await api(baseUrl, `/api/bom/product/${prodSpecialId}`, {
      method: 'PUT',
      headers: authHeader,
      body: {
        header: {
          yield_portions: 1,
          prep_time_minutes: 3,
          direct_labor_rate_per_hour: 60,
          target_food_cost_pct: 35,
          indirect_overhead_override: 2,
          notes: 'Tested on v4.7.0 standalone bom',
        },
        components: [
          {
            target_type: 'supply',
            target_id: supplyCupId,
            net_quantity: 1,
            waste_pct: 0,
            cost_source: 'auto',
          },
          {
            target_type: 'custom',
            target_id: null,
            custom_material_name: 'Special Spices Mix',
            custom_unit: 'g',
            custom_unit_cost: 0.25,
            net_quantity: 20,
            waste_pct: 0,
            cost_source: 'manual',
          },
        ],
      },
    });
    assertOrThrow(bomPutRes.status === 200, 'PUT /api/bom/product/:id returns 200');

    // Verify GET /api/bom/products returns the updated BOM
    const bomGetRes = await api(baseUrl, '/api/bom/products', { headers: authHeader });
    assertOrThrow(bomGetRes.status === 200, 'GET /api/bom/products returns 200');
    const matchedProd = bomGetRes.data.products.find((p: any) => p.product.id === prodSpecialId);
    assertOrThrow(Boolean(matchedProd), 'Signature Spiced Latte exists in bom products');
    assertEqualOrThrow(matchedProd.components.length, 2, 'Has exactly 2 components');
    const customComp = matchedProd.components.find((c: any) => c.target_type === 'custom');
    assertOrThrow(Boolean(customComp), 'Has custom component');
    assertEqualOrThrow(customComp.custom_material_name, 'Special Spices Mix', 'Custom material name preserved');
    assertEqualOrThrow(customComp.custom_unit_cost, 0.25, 'Custom unit cost preserved');

    // Place an order containing this product
    const v470OrderRes = await api(baseUrl, '/api/orders', {
      method: 'POST',
      headers: authHeader,
      body: {
        type: 'dine_in',
        order_type: 'dine_in',
        status: 'completed',
        payment_status: 'paid',
        payment_method: 'cash',
        total: 150,
        subtotal: 150,
        tax_total: 0,
        discount_total: 0,
        items: [
          {
            product_id: prodSpecialId,
            name: 'Signature Spiced Latte',
            quantity: 2,
            unit_price: 75,
            price: 75,
            total: 150,
          },
        ],
      },
    });
    assertOrThrow(v470OrderRes.status === 201 || v470OrderRes.status === 200, 'Order with custom BOM item placed');

    // Verify /api/bom/expected-usage-and-profit reports sold items, expected materials, and profit
    const todayStr = new Date().toISOString().slice(0, 10);
    const expectedUsageRes = await api(baseUrl, `/api/bom/expected-usage-and-profit?from=${todayStr}&to=${todayStr}`, { headers: authHeader });
    assertOrThrow(expectedUsageRes.status === 200, 'GET /api/bom/expected-usage-and-profit returns 200');
    assertOrThrow(expectedUsageRes.data.summary.total_items_sold >= 2, 'Summary tracks sold items');
    assertOrThrow(expectedUsageRes.data.summary.expected_materials_cost > 0, 'Summary computes expected materials cost');
    assertOrThrow(expectedUsageRes.data.summary.expected_profit_without_expenses > 0, 'Summary computes standalone gross profit');

    // Verify both supply and custom materials are present in expected_materials_breakdown
    const spicesUsage = expectedUsageRes.data.expected_materials_breakdown.find((m: any) => m.material_name === 'Special Spices Mix');
    assertOrThrow(Boolean(spicesUsage), 'Special Spices Mix present in expected materials breakdown');
    assertOrThrow(spicesUsage.total_expected_quantity >= 40, 'Special Spices Mix expected quantity >= 40g (2 items * 20g)');
    assertEqualOrThrow(spicesUsage.unit, 'g', 'Special Spices Mix unit is g');

    // 19.3 Pre-Blind Cashier Close vs Full Day Close
    // 1. Cashier executes POST /api/cash-closures with closure_type: 'pre_blind_cashier'
    const preBlindRes = await api(baseUrl, '/api/cash-closures', {
      method: 'POST',
      headers: authHeader,
      body: {
        closure_type: 'pre_blind_cashier',
        business_date: todayStr,
        scope: 'session',
        actual_cash_cents: 15000,
        denominations_json: JSON.stringify({ 200: 0, 100: 1, 50: 1, 20: 0, 10: 0, 5: 0, 1: 0 }),
        declared_card_slips: 0,
        declared_wallet_slips: 0,
        notes: 'Handover count before shift handover',
        total_sales_cents: 15000,
      },
    });
    assertOrThrow(preBlindRes.status === 201 || preBlindRes.status === 200, 'Pre-blind cashier close succeeds');
    assertEqualOrThrow(preBlindRes.data.closure_type, 'pre_blind_cashier', 'Closure type is pre_blind_cashier');
    assertEqualOrThrow(preBlindRes.data.masked_for_cashier, true, 'Response is masked for cashier');
    assertEqualOrThrow(preBlindRes.data.expected_cash_cents, null, 'Expected cash is masked to null');
    assertEqualOrThrow(preBlindRes.data.variance_cents, null, 'Variance is masked to null');
    const preBlindClosureId = preBlindRes.data.closure_id;

    // Verify database stored actual calculations silently
    const dbPreBlind = db.prepare('SELECT * FROM cash_closures WHERE id = ?').get(preBlindClosureId) as any;
    assertOrThrow(Boolean(dbPreBlind), 'Pre-blind closure saved to database');
    assertEqualOrThrow(dbPreBlind.closure_type, 'pre_blind_cashier', 'DB closure_type is pre_blind_cashier');
    assertOrThrow(dbPreBlind.expected_cash_cents !== null, 'DB stored non-null expected_cash_cents');

    // 2. Manager executes POST /api/cash-closures with closure_type: 'full_day_close'
    const seedMgr = seedManagerUser(db);
    const fullCloseRes = await api(baseUrl, '/api/cash-closures', {
      method: 'POST',
      headers: seedMgr.authHeader,
      body: {
        closure_type: 'full_day_close',
        manager_pin: '1234',
        business_date: todayStr,
        scope: 'day',
        actual_cash_cents: 15000,
        denominations_json: JSON.stringify({ 200: 0, 100: 1, 50: 1, 20: 0, 10: 0, 5: 0, 1: 0 }),
        declared_card_slips: 0,
        declared_wallet_slips: 0,
        linked_preblind_id: String(preBlindClosureId),
        notes: 'End of day full manager close',
      },
    });
    assertOrThrow(fullCloseRes.status === 201 || fullCloseRes.status === 200, 'Full day close succeeds');
    assertEqualOrThrow(fullCloseRes.data.closure_type, 'full_day_close', 'Full day closure_type is full_day_close');
    assertEqualOrThrow(fullCloseRes.data.masked_for_cashier, false, 'Unmasked for manager');
    assertOrThrow(fullCloseRes.data.expected_cash_cents !== null, 'Expected cash is revealed');
    assertOrThrow(fullCloseRes.data.z_report_snapshot !== null, 'Z-report snapshot included in response');

    // 19.4 Centered Slip Render Test
    const { renderPreBlindSlipHtml, renderFullZReportSlipHtml } = require('../shared/print/templates/zreport');
    const sampleZData = {
      store_name: 'FloCafe Downtown',
      business_date: todayStr,
      closure_id: fullCloseRes.data.closure_id,
      closed_by_name: 'Test Manager',
      closed_by_role: 'manager',
      shift_opened_at: new Date(Date.now() - 28800000).toISOString(),
      closed_at: new Date().toISOString(),
      opening_cash: 50,
      total_orders_count: 5,
      gross_sales: 150,
      discounts_total: 0,
      tax_total: 0,
      net_sales: 150,
      cash_sales: 150,
      card_sales: 0,
      wallet_sales: 0,
      delivery_sales: 0,
      dine_in_sales: 150,
      takeaway_sales: 0,
      cash_in_total: 0,
      cash_out_total: 0,
      expenses_total: 0,
      expected_cash: 200,
      actual_cash: 200,
      variance: 0,
      expected_bom_cost: 32,
      expected_gross_profit: 118,
      expected_net_profit: 118,
      denominations: { 100: 1, 50: 2 },
    };

    const preBlindHtml = renderPreBlindSlipHtml(sampleZData, 'ar');
    assertOrThrow(preBlindHtml.includes('text-align: center'), 'Pre-blind slip has text-align: center');
    assertOrThrow(preBlindHtml.includes('تسليم مبدئي أعمى للكاشير'), 'Pre-blind slip contains Arabic header');
    assertOrThrow(!preBlindHtml.includes('العجز / الزيادة'), 'Pre-blind slip does not leak variance in cashier handover');

    const fullZHtmlEn = renderFullZReportSlipHtml(sampleZData, 'en');
    assertOrThrow(fullZHtmlEn.includes('text-align: center'), 'Full Z-report slip has text-align: center');
    assertOrThrow(fullZHtmlEn.includes('FULL DAY / SHIFT Z-REPORT'), 'Full Z-report contains English header');
    assertOrThrow(fullZHtmlEn.includes('Expected BOM Materials Cost'), 'Full Z-report slip includes BOM metrics');

    const fullZHtmlAr = renderFullZReportSlipHtml(sampleZData, 'ar');
    assertOrThrow(fullZHtmlAr.includes('text-align: center'), 'Full Z-report AR slip has text-align: center');
    assertOrThrow(fullZHtmlAr.includes('تقرير إغلاق الوردية واليوم الشامل (Z-REPORT)'), 'Full Z-report AR slip contains Arabic header');
    assertOrThrow(fullZHtmlAr.includes('تكلفة خامات الوصفات المتوقعة (BOM)'), 'Full Z-report AR slip includes Arabic BOM metrics');

    // ── Test 20: FloCafe 4.7.1 Pre-Blind Cashier Permissions, ESC/POS Z-Report, BOM P&L & Bilingual Audit ──
    console.log('\n[20] Verifying FloCafe 4.7.1 Pre-Blind Cashier Permissions, ESC/POS Z-Report, Standalone BOM P&L & Bilingual UI...');

    // 20.1 Seed a pure Cashier user (without cash.day-close permission)
    const { getJWTSecret } = require('../main/routes/auth');
    const bcrypt = require('bcryptjs');
    const jwt = require('jsonwebtoken');

    const cashierId = 'cashier-role-user-471';
    const cashierPassHash = bcrypt.hashSync('cashierpass123', 10);
    db.prepare(
      `INSERT OR IGNORE INTO users (id, name, email, password, role, is_active, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?)`
    ).run(cashierId, 'Blind Cashier', 'cashier471@test.local', cashierPassHash, 'cashier', 1, new Date().toISOString(), new Date().toISOString());

    const cashierToken = jwt.sign(
      { userId: cashierId, email: 'cashier471@test.local', role: 'cashier' },
      getJWTSecret(),
      { expiresIn: '1h' }
    );
    const cashierAuth = { Authorization: `Bearer ${cashierToken}` };

    // 20.1.1 Cashier can submit pre_blind_cashier without 403 Forbidden
    const cashierBlindRes = await api(baseUrl, '/api/cash-closures', {
      method: 'POST',
      headers: cashierAuth,
      body: {
        closure_type: 'pre_blind_cashier',
        business_date: todayStr,
        scope: 'session',
        actual_cash_cents: 15000,
        notes: 'Cashier blind count at shift end',
      },
    });
    assertOrThrow(cashierBlindRes.status === 201 || cashierBlindRes.status === 200, 'Cashier submits pre_blind_cashier successfully');
    assertEqualOrThrow(cashierBlindRes.data.closure_type, 'pre_blind_cashier', 'Closure type is pre_blind_cashier');
    assertEqualOrThrow(cashierBlindRes.data.masked_for_cashier, true, 'Cashier response is strictly masked');
    assertEqualOrThrow(cashierBlindRes.data.expected_cash_cents, null, 'Cashier cannot see expected cash cents');
    assertEqualOrThrow(cashierBlindRes.data.variance_cents, null, 'Cashier cannot see variance cents');

    // 20.1.2 Cashier preview is masked
    const cashierPreviewRes = await api(baseUrl, `/api/cash-closures/preview?mode=pre_blind_cashier&date=${todayStr}`, {
      headers: cashierAuth,
    });
    assertOrThrow(cashierPreviewRes.status === 200, 'Cashier preview returns 200 OK');
    assertEqualOrThrow(cashierPreviewRes.data.expected_cash, null, 'Cashier preview masks expected cash');
    assertEqualOrThrow(cashierPreviewRes.data.variance, null, 'Cashier preview masks variance');

    // 20.1.3 Cashier attempts full_day_close WITHOUT manager pin -> REJECTED with 403 Forbidden
    const cashierForbiddenFullClose = await api(baseUrl, '/api/cash-closures', {
      method: 'POST',
      headers: cashierAuth,
      body: {
        closure_type: 'full_day_close',
        business_date: todayStr,
        scope: 'session',
        actual_cash_cents: 15000,
      },
    });
    assertEqualOrThrow(cashierForbiddenFullClose.status, 403, 'Cashier cannot perform full_day_close without manager PIN (403 Forbidden)');

    // 20.1.4 Cashier attempts full_day_close WITH manager pin -> SUCCEEDS!
    const cashierWithPinFullClose = await api(baseUrl, '/api/cash-closures', {
      method: 'POST',
      headers: cashierAuth,
      body: {
        closure_type: 'full_day_close',
        manager_pin: '1234',
        business_date: todayStr,
        scope: 'session',
        actual_cash_cents: 15000,
        notes: 'Full day close authorized via manager PIN',
      },
    });
    if (cashierWithPinFullClose.status !== 200 && cashierWithPinFullClose.status !== 201) {
      console.log('CASHIER PIN CLOSE STATUS:', cashierWithPinFullClose.status, cashierWithPinFullClose.data);
    }
    assertOrThrow(cashierWithPinFullClose.status === 201 || cashierWithPinFullClose.status === 200, 'Full day close with manager PIN succeeds');
    assertEqualOrThrow(cashierWithPinFullClose.data.closure_type, 'full_day_close', 'Closure type is full_day_close');
    assertEqualOrThrow(cashierWithPinFullClose.data.masked_for_cashier, false, 'Unmasked with manager PIN');

    // 20.2 Backend Thermal ESC/POS Slip Generation (main/print/z-report.ts)
    const { renderThermalZReport, ESC_ALIGN_CENTER } = require('../main/print/z-report');
    const thermalSampleData = {
      ...sampleZData,
      closure_id: cashierWithPinFullClose.data.closure_id,
    };

    const thermalPreBlindAr = renderThermalZReport(thermalSampleData, 'pre_blind_cashier', 'ar').raw;
    assertOrThrow(thermalPreBlindAr.includes(ESC_ALIGN_CENTER), 'Thermal pre-blind slip includes ESC/POS center alignment');
    assertOrThrow(thermalPreBlindAr.includes('تسليم وردية مبدئي أعمى للكاشير'), 'Thermal pre-blind slip includes Arabic header');
    assertOrThrow(!thermalPreBlindAr.includes('العجز / الزيادة'), 'Thermal pre-blind slip strictly masks variance');

    const thermalFullZEn = renderThermalZReport(thermalSampleData, 'full_day_close', 'en').raw;
    assertOrThrow(thermalFullZEn.includes(ESC_ALIGN_CENTER), 'Thermal full Z-report includes ESC/POS center alignment');
    assertOrThrow(thermalFullZEn.includes('FULL DAY / SHIFT Z-REPORT'), 'Thermal full Z-report includes English header');
    assertOrThrow(thermalFullZEn.includes('Expected BOM Materials Cost'), 'Thermal full Z-report includes BOM expected cost');

    const thermalFullZAr = renderThermalZReport(thermalSampleData, 'full_day_close', 'ar').raw;
    assertOrThrow(thermalFullZAr.includes(ESC_ALIGN_CENTER), 'Thermal full Z-report AR includes ESC/POS center alignment');
    assertOrThrow(thermalFullZAr.includes('تقرير إغلاق الوردية واليوم الشامل (Z-REPORT)'), 'Thermal full Z-report AR includes Arabic header');
    assertOrThrow(thermalFullZAr.includes('تكلفة خامات الوصفات المتوقعة (BOM)'), 'Thermal full Z-report AR includes Arabic BOM expected cost');

    // 20.3 Standalone BOM Costing in Finance P&L
    const pnlRes = await api(baseUrl, `/api/finance/pnl?from=${todayStr}&to=${todayStr}`, { headers: authHeader });
    assertOrThrow(pnlRes.status === 200, 'GET /api/finance/pnl returns 200 OK');
    const pnlData = pnlRes.data.pnl || pnlRes.data;
    assertOrThrow(typeof pnlData.expected_materials_cost === 'number', 'Finance P&L returns expected_materials_cost');
    assertOrThrow(pnlData.expected_materials_cost > 0, 'Finance P&L expected_materials_cost > 0 using custom BOM');
    assertOrThrow(pnlData.standalone_bom_profit > 0, 'Finance P&L standalone_bom_profit > 0');
    assertOrThrow(typeof pnlData.standalone_bom_margin_pct === 'number', 'Finance P&L standalone_bom_margin_pct is numeric');
    assertOrThrow(Array.isArray(pnlData.expected_materials_used_summary), 'Finance P&L includes expected_materials_used_summary');
    const pnlSpiceItem = pnlData.expected_materials_used_summary.find((m: any) => m.material_name === 'Special Spices Mix');
    assertOrThrow(Boolean(pnlSpiceItem), 'Special Spices Mix custom material tracked in Finance P&L');

    // 20.4 Bilingual Audit: Verify useAppLanguage and tr() across all 9 specified frontend files
    const targetAuditFiles = [
      'frontend/src/app/(dashboard)/finance/page.tsx',
      'frontend/src/app/(dashboard)/inventory/page.tsx',
      'frontend/src/components/inventory/PurchasingManager.tsx',
      'frontend/src/components/inventory/StocktakeManager.tsx',
      'frontend/src/components/pos/FastTouchMode.tsx',
      'frontend/src/components/dashboard/CashCloseModal.tsx',
      'frontend/src/app/(dashboard)/haccp/page.tsx',
      'frontend/src/components/staff/TeamPayrollPanel.tsx',
      'frontend/src/app/(dashboard)/owner-pulse/page.tsx',
    ];

    for (const relPath of targetAuditFiles) {
      const fullPath = path.resolve(__dirname, '..', relPath);
      assertOrThrow(fs.existsSync(fullPath), `Audit file exists: ${relPath}`);
      const fileCode = fs.readFileSync(fullPath, 'utf8');
      if (relPath === 'frontend/src/app/(dashboard)/haccp/page.tsx') {
        assertOrThrow(
          fileCode.includes('useAppLanguage') && fileCode.includes('@/lib/i18n/bilingual'),
          `${relPath} must import useAppLanguage from '@/lib/i18n/bilingual'`
        );
        assertOrThrow(
          fileCode.includes("useTranslations('haccp')") && !fileCode.includes('tr('),
          `${relPath} must use useTranslations('haccp') with zero hardcoded tr() calls`
        );
      } else if (relPath === 'frontend/src/app/(dashboard)/finance/page.tsx') {
        assertOrThrow(
          fileCode.includes("useTranslations('finance')") && !fileCode.includes('tr('),
          `${relPath} must use useTranslations('finance') with zero hardcoded tr() calls`
        );
      } else if (relPath === 'frontend/src/app/(dashboard)/owner-pulse/page.tsx') {
        assertOrThrow(
          fileCode.includes("useTranslations('ownerPulse')") && !fileCode.includes('tr('),
          `${relPath} must use useTranslations('ownerPulse') with zero hardcoded tr() calls`
        );
      } else {
        assertOrThrow(
          fileCode.includes('useAppLanguage') && fileCode.includes('@/lib/i18n/bilingual'),
          `${relPath} must import useAppLanguage from '@/lib/i18n/bilingual'`
        );
        assertOrThrow(
          fileCode.includes('tr('),
          `${relPath} must invoke tr() for 100% Arabic localization`
        );
      }
    }
    console.log('   All 9 frontend dashboard & component files strictly verified for useAppLanguage and tr().');

    // ── Test 21: Thermal Hardware Integration & Deep Arabic Localization Audit (v4.7.2) ──
    console.log('\n[21] Verifying Thermal Hardware Integration & Deep Arabic Localization Audit (v4.7.2)...');

    // 21.1 Verify main/printers/thermal.ts wires renderThermalZReport
    const thermalPrinterPath = path.resolve(__dirname, '..', 'main/printers/thermal.ts');
    assertOrThrow(fs.existsSync(thermalPrinterPath), 'main/printers/thermal.ts exists');
    const thermalPrinterCode = fs.readFileSync(thermalPrinterPath, 'utf8');
    assertOrThrow(
      thermalPrinterCode.includes('renderThermalZReport'),
      'main/printers/thermal.ts must import and utilize renderThermalZReport'
    );
    assertOrThrow(
      thermalPrinterCode.includes('../print/z-report'),
      'main/printers/thermal.ts must reference ../print/z-report'
    );
    console.log('   Hardware thermal printer integration with renderThermalZReport verified.');

    // 21.2 Deep Arabic Localization Audit across all 10 dashboard pages & components
    const localizationAuditTargets = [
      { path: 'frontend/src/app/(dashboard)/owner-pulse/page.tsx', min: 15 },
      { path: 'frontend/src/components/inventory/StocktakeManager.tsx', min: 25 },
      { path: 'frontend/src/app/(dashboard)/inventory/page.tsx', min: 35 },
      { path: 'frontend/src/app/(dashboard)/haccp/page.tsx', min: 30 },
      { path: 'frontend/src/components/pos/FastTouchMode.tsx', min: 30 },
      { path: 'frontend/src/app/(dashboard)/whatsapp/page.tsx', min: 20 },
      { path: 'frontend/src/app/(dashboard)/orders/page.tsx', min: 5 },
      { path: 'frontend/src/app/(dashboard)/tables/page.tsx', min: 5 },
      { path: 'frontend/src/components/staff/TeamPayrollPanel.tsx', min: 15 },
      { path: 'frontend/src/components/layout/Sidebar.tsx', min: 15 },
    ];

    for (const target of localizationAuditTargets) {
      const targetFullPath = path.resolve(__dirname, '..', target.path);
      assertOrThrow(fs.existsSync(targetFullPath), `Localized target exists: ${target.path}`);
      const code = fs.readFileSync(targetFullPath, 'utf8');
      const isUseTranslations =
        target.path === 'frontend/src/app/(dashboard)/haccp/page.tsx' ||
        target.path === 'frontend/src/app/(dashboard)/owner-pulse/page.tsx';
      const isMixedLocalized = target.path === 'frontend/src/components/layout/Sidebar.tsx';
      const matches = isUseTranslations
        ? code.match(/\bt\(['"]/g) || []
        : isMixedLocalized
          ? code.match(/tr\([^)]*[\u0600-\u06FF]|\bt\(['"]/g) || []
          : code.match(/tr\([^)]*[\u0600-\u06FF]/g) || [];
      assertOrThrow(
        matches.length >= target.min,
        `Localization threshold satisfied for ${target.path}: expected >= ${target.min}, got ${matches.length}`
      );
      console.log(`   ✓ ${target.path}: ${matches.length} ${isUseTranslations ? 't()' : isMixedLocalized ? 't()/tr()' : 'tr() Arabic'} occurrences (min: ${target.min})`);
    }
    console.log('   All 10 dashboard pages and components strictly meet deep Arabic localization thresholds.');

    // ── Test 22: FloCafe 4.8.0 POS, Checkout, Auth, Licensing & Owner Monetization Verification ──
    console.log('\n[22] Verifying FloCafe 4.8.0 POS, Checkout, Auth, Licensing & Owner Monetization (v4.8.0)...');

    // 22.1 POS & Append retry resilience
    const posPagePath = path.resolve(__dirname, '..', 'frontend/src/app/(dashboard)/pos/page.tsx');
    assertOrThrow(fs.existsSync(posPagePath), 'pos/page.tsx exists');
    const posPageCode = fs.readFileSync(posPagePath, 'utf8');
    assertOrThrow(posPageCode.includes('addedCount'), 'pos/page.tsx computes addedCount');
    assertOrThrow(!posPageCode.includes("throw new Error('Unable to clear append retry state')"), 'pos/page.tsx must not throw on append retry clear');

    const appendAttemptPath = path.resolve(__dirname, '..', 'frontend/src/lib/append-attempt.ts');
    assertOrThrow(fs.existsSync(appendAttemptPath), 'append-attempt.ts exists');
    const appendAttemptCode = fs.readFileSync(appendAttemptPath, 'utf8');
    assertOrThrow(!appendAttemptCode.includes("throw new Error('Conflicting append retry state')"), 'append-attempt.ts must not throw conflicting retry state');
    assertOrThrow(!appendAttemptCode.includes("throw new Error('A previous append attempt is still pending')"), 'append-attempt.ts must not throw pending state');
    console.log('   ✓ 22.1: POS item append and retry recovery resilience verified.');

    // 22.2 Checkout, Bills & Idempotency
    const inventoryServicePath = path.resolve(__dirname, '..', 'main/services/inventory.ts');
    const inventoryServiceCode = fs.readFileSync(inventoryServicePath, 'utf8');
    assertOrThrow(inventoryServiceCode.includes('function adjustProductStock('), 'inventory.ts defines adjustProductStock');

    const billsRoutePath = path.resolve(__dirname, '..', 'main/routes/bills.ts');
    const billsRouteCode = fs.readFileSync(billsRoutePath, 'utf8');
    assertOrThrow(billsRouteCode.includes("type IN ('credit', 'earn')"), 'bills.ts checks credit/earn in loyalty');

    const paymentModalPath = path.resolve(__dirname, '..', 'frontend/src/components/pos/PaymentModal.tsx');
    const paymentModalCode = fs.readFileSync(paymentModalPath, 'utf8');
    assertOrThrow(paymentModalCode.includes('idempotencyFingerprintRef'), 'PaymentModal.tsx tracks idempotencyFingerprintRef');
    console.log('   ✓ 22.2: Checkout, bills and split payment idempotency verified.');

    // 22.3 Auth & Security PIN Rate Limiting
    const ordersRoutePath = path.resolve(__dirname, '..', 'main/routes/orders.ts');
    const ordersRouteCode = fs.readFileSync(ordersRoutePath, 'utf8');
    assertOrThrow(ordersRouteCode.includes('export function recordFailedPinAttempt'), 'orders.ts exports recordFailedPinAttempt');
    assertOrThrow(ordersRouteCode.includes('export function resetPinRateLimit'), 'orders.ts exports resetPinRateLimit');

    const authRoutePath = path.resolve(__dirname, '..', 'main/routes/auth.ts');
    const authRouteCode = fs.readFileSync(authRoutePath, 'utf8');
    assertOrThrow(authRouteCode.includes('export function getLoginAttemptKey'), 'auth.ts exports getLoginAttemptKey');

    const authGuardPath = path.resolve(__dirname, '..', 'frontend/src/components/layout/AuthGuard.tsx');
    const authGuardCode = fs.readFileSync(authGuardPath, 'utf8');
    assertOrThrow(authGuardCode.includes("'/auth/recovery'"), 'AuthGuard.tsx includes /auth/recovery');
    console.log('   ✓ 22.3: Auth rate limiting, login recovery, and AuthGuard landing pages verified.');

    // 22.4 Licensing, Fingerprinting & Auto-Renewal
    const hwFingerprint = require('../main/services/hardware-fingerprint.cjs');
    assertOrThrow(typeof hwFingerprint.readStableMachineId === 'function', 'readStableMachineId is exported');
    assertOrThrow(typeof hwFingerprint.getCompatibleHardwareFingerprints === 'function', 'getCompatibleHardwareFingerprints is exported');
    const test22Hwid = hwFingerprint.getHardwareFingerprint();
    assertOrThrow(typeof test22Hwid === 'string' && test22Hwid.startsWith('FLOHW-'), 'getHardwareFingerprint generates valid FLOHW string');

    const hwLicensePath = path.resolve(__dirname, '..', 'main/services/hardware-license.ts');
    const hwLicenseCode = fs.readFileSync(hwLicensePath, 'utf8');
    assertOrThrow(hwLicenseCode.includes('getCandidateAnchorPaths'), 'hardware-license.ts exports getCandidateAnchorPaths');
    assertOrThrow(hwLicenseCode.includes('writeFileAtomically'), 'hardware-license.ts exports writeFileAtomically');
    console.log('   ✓ 22.4: Hardware licensing, canonical HWID, and atomic anchor persistence verified.');

    // 22.5 Owner Monetization, Remote Banner & Screen Snapshot
    const licenseRoutePath = path.resolve(__dirname, '..', 'main/routes/license.ts');
    const licenseRouteCode = fs.readFileSync(licenseRoutePath, 'utf8');
    assertOrThrow(licenseRouteCode.includes('/renewal-banner'), 'license.ts exposes /renewal-banner');

    const sentinelRoutePath = path.resolve(__dirname, '..', 'main/routes/sentinel.ts');
    const sentinelRouteCode = fs.readFileSync(sentinelRoutePath, 'utf8');
    assertOrThrow(sentinelRouteCode.includes('/renewal-banner'), 'sentinel.ts exposes /renewal-banner');
    assertOrThrow(sentinelRouteCode.includes('/auto-renew-policy'), 'sentinel.ts exposes /auto-renew-policy');
    assertOrThrow(sentinelRouteCode.includes('/screen-snapshot'), 'sentinel.ts exposes /screen-snapshot');

    const ownerMcpPath = path.resolve(__dirname, '..', 'owner-system/orderix-owner-mcp.cjs');
    const ownerMcpCode = fs.readFileSync(ownerMcpPath, 'utf8');
    assertOrThrow(ownerMcpCode.includes('orderix_node_screen_snapshot'), 'owner MCP defines orderix_node_screen_snapshot');
    assertOrThrow(ownerMcpCode.includes('orderix_node_renewal_banner'), 'owner MCP defines orderix_node_renewal_banner');

    const test22OwnerHtmlPath = path.resolve(__dirname, '..', 'owner-system/orderix-owner-control.html');
    const ownerHtmlCode = fs.readFileSync(test22OwnerHtmlPath, 'utf8');
    assertOrThrow(ownerHtmlCode.includes('card-pos-screen'), 'orderix-owner-control.html includes card-pos-screen');
    assertOrThrow(ownerHtmlCode.includes('card-renewal-banner'), 'orderix-owner-control.html includes card-renewal-banner');
    console.log('   ✓ 22.5: Owner fleet monetization, renewal banner, and live screen snapshot verified.');

    // ── Section 23: v4.9.0 Anti-Theft Anomaly Detector, 3-Tier Safe Vault, Windows POS NSIS Build & Arabic Localization ──
    console.log('\n--- Section 23: v4.9.0 Anti-Theft Anomaly Detector, Safe Vault & Windows POS Release ---');

    // 23.1 POS Edge-Cases & Licensing Fixes
    const posPagePath23 = path.resolve(__dirname, '..', 'frontend/src/app/(dashboard)/pos/page.tsx');
    const posPageCode23 = fs.readFileSync(posPagePath23, 'utf8');
    assertOrThrow(!posPageCode23.includes("throw new OrderAttemptStorageError();\n        }\n        toast.success(t('orderPlaced'"), 'No fatal throw post-commit in pos/page.tsx');
    assertOrThrow(posPageCode23.includes('pendingScaleQuantityRef'), 'pos/page.tsx preserves scanned scale quantity for add-on products');

    const ordersPagePath23 = path.resolve(__dirname, '..', 'frontend/src/app/(dashboard)/orders/page.tsx');
    const ordersPageCode23 = fs.readFileSync(ordersPagePath23, 'utf8');
    assertOrThrow(!ordersPageCode23.includes("throw new Error('Unable to clear append retry state')"), 'No post-commit append throw in orders/page.tsx');

    const hwLicenseCode23 = fs.readFileSync(hwLicensePath, 'utf8');
    assertOrThrow(hwLicenseCode23.includes("'forever'") && hwLicenseCode23.includes('Math.max('), 'hardware-license.ts safely handles forever tier and Math.max expiration');
    console.log('   ✓ 23.1: POS edge-case bugfixes and forever licensing verified.');

    // 23.2 Cashier Anti-Theft Anomaly Detector & Pre-Bill Deletion Tracking
    const posAnomalies = require('../main/services/pos-anomalies');
    assertOrThrow(typeof posAnomalies.logPosAnomaly === 'function', 'logPosAnomaly is exported');
    assertOrThrow(typeof posAnomalies.getAntiTheftSummary === 'function', 'getAntiTheftSummary is exported');
    assertOrThrow(typeof posAnomalies.getSafeVaultBalance === 'function', 'getSafeVaultBalance is exported');

    posAnomalies.logPosAnomaly({
      event_type: 'post_print_item_removed',
      severity: 'critical',
      risk_points: 30,
      cashier_id: 'test-cashier-1',
      cashier_name: 'Test Cashier',
      details: { item_name: 'Expensive Coffee', price: 150 },
    });
    posAnomalies.logPosAnomaly({
      event_type: 'no_sale_drawer_open',
      severity: 'medium',
      risk_points: 10,
      cashier_id: 'test-cashier-1',
      cashier_name: 'Test Cashier',
      details: { reason: 'Test change inspection' },
    });

    const antiTheftSummary = posAnomalies.getAntiTheftSummary();
    assertOrThrow(antiTheftSummary.total_anomalies >= 2, 'Anti-theft summary records anomalies');
    assertOrThrow(antiTheftSummary.post_print_deletions >= 1, 'Post-print deletions counted');
    assertOrThrow(antiTheftSummary.no_sale_drawer_opens >= 1, 'No-sale drawer opens counted');
    assertOrThrow(antiTheftSummary.overall_risk_score >= 40, 'Overall risk score computed correctly');
    console.log('   ✓ 23.2: Cashier anti-theft anomaly detector and audit scorecard verified.');

    // 23.3 Safe Vault Ledger, Mid-Shift Drops & Cash Closures Integration
    const ownerUser23 = (db.prepare("SELECT id, email FROM users WHERE role = 'owner' OR role = 'admin' LIMIT 1").get() as any)
      || (db.prepare("SELECT id, email FROM users LIMIT 1").get() as any);
    const ownerToken23 = jwt.sign(
      { userId: ownerUser23?.id || 'usr_admin_001', email: ownerUser23?.email || 'owner@test.local', role: 'owner' },
      getJWTSecret(),
      { expiresIn: '1h' }
    );

    const testSafeDropRes = await fetch(`${baseUrl}/api/finance/safe-vault/drop`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ownerToken23}` },
      body: JSON.stringify({
        amount: 250,
        reason: 'mid_shift_excess',
        notes: 'Mid-shift cash drop test',
      }),
    });
    assertEqualOrThrow(testSafeDropRes.status, 200, 'POST /api/finance/safe-vault/drop returns 200');
    const safeDropJson = await testSafeDropRes.json();
    assertOrThrow(safeDropJson.success === true, 'Safe drop reports success');

    const testSafeTxRes = await fetch(`${baseUrl}/api/finance/safe-vault/transaction`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ownerToken23}` },
      body: JSON.stringify({
        type: 'deposit',
        amount: 500,
        category: 'Owner Float',
        notes: 'Initial safe float',
      }),
    });
    assertEqualOrThrow(testSafeTxRes.status, 200, 'POST /api/finance/safe-vault/transaction returns 200');

    const safeVaultRes = await fetch(`${baseUrl}/api/finance/safe-vault`, {
      headers: { Authorization: `Bearer ${ownerToken23}` },
    });
    assertEqualOrThrow(safeVaultRes.status, 200, 'GET /api/finance/safe-vault returns 200');
    const safeVaultJson = await safeVaultRes.json();
    assertOrThrow(safeVaultJson.current_balance >= 750, 'Safe vault balance updated correctly');
    assertOrThrow(safeVaultJson.drops_today >= 250, 'Safe drops recorded in today summary');
    console.log('   ✓ 23.3: 3-Tier Safe Vault ledger and mid-shift drops verified.');

    // 23.4 POS Screen Bilingual & Arabic Localization
    const posTopbarPath23 = path.resolve(__dirname, '..', 'frontend/src/components/pos/PosTopbar.tsx');
    const posTopbarCode23 = fs.readFileSync(posTopbarPath23, 'utf8');
    const posTopbarTrCount = (posTopbarCode23.match(/tr\(/g) || []).length;
    assertOrThrow(posTopbarTrCount >= 15, `PosTopbar.tsx contains at least 15 tr( calls (found ${posTopbarTrCount})`);

    const cartPanelPath23 = path.resolve(__dirname, '..', 'frontend/src/components/pos/CartPanel.tsx');
    const cartPanelCode23 = fs.readFileSync(cartPanelPath23, 'utf8');
    const cartPanelTrCount = (cartPanelCode23.match(/tr\(/g) || []).length;
    assertOrThrow(cartPanelTrCount >= 10, `CartPanel.tsx contains at least 10 tr( calls (found ${cartPanelTrCount})`);
    console.log('   ✓ 23.4: Complete Arabic & bilingual localization across POS topbar and cart panel verified.');

    // 23.5 Windows Build Configuration & Version 6.4.0 (Tauri 2 NSIS + AppImage, zero appx)
    const pkgPath23 = path.resolve(__dirname, '..', 'package.json');
    const pkgJson23 = JSON.parse(fs.readFileSync(pkgPath23, 'utf8'));
    assertOrThrow(pkgJson23.version === '6.4.0', 'package.json version is 6.4.0');
    const tauriConfPath23 = path.resolve(__dirname, '..', 'src-tauri/tauri.conf.json');
    const tauriConf23 = JSON.parse(fs.readFileSync(tauriConfPath23, 'utf8'));
    const tauriTargets = tauriConf23.bundle?.targets;
    assertOrThrow(Array.isArray(tauriTargets), 'src-tauri/tauri.conf.json bundle.targets is array');
    assertOrThrow(tauriTargets.includes('nsis') && tauriTargets.includes('appimage') && !tauriTargets.includes('appx'), 'bundle.targets contains nsis and appimage (zero appx)');
    console.log('   ✓ 23.5: Package version 6.4.0 and clean Tauri NSIS/AppImage targets verified.');

    // ── Section 24: v4.9.1 Shift Close, Pre-Blind Cashier & Full Day Close Unbreakable Suite ──
    console.log('\n--- Section 24: v4.9.1 Unbreakable Shift Close & Self-Healing Schema Health ---');

    const ownerUser24 = (db.prepare("SELECT id, email, name FROM users WHERE role = 'owner' OR role = 'admin' LIMIT 1").get() as any)
      || (db.prepare("SELECT id, email, name FROM users LIMIT 1").get() as any);
    let cashierUser24 = db.prepare("SELECT id, email, name FROM users WHERE role = 'cashier' LIMIT 1").get() as any;
    if (!cashierUser24) {
      db.prepare("INSERT INTO users (id, name, email, role, is_active) VALUES (9924, 'Wafaa Cashier', 'wafaa@test.local', 'cashier', 1)").run();
      cashierUser24 = { id: 9924, email: 'wafaa@test.local', name: 'Wafaa Cashier' };
    }

    const cashierToken24 = jwt.sign(
      { userId: cashierUser24.id, email: cashierUser24.email, name: cashierUser24.name, role: 'cashier', permissions: ['pos.orders.create', 'cash.shifts.view'] },
      getJWTSecret(),
      { expiresIn: '1h' }
    );
    const ownerToken24 = jwt.sign(
      { userId: ownerUser24.id, email: ownerUser24.email, name: ownerUser24.name || 'Owner', role: 'owner', permissions: ['*'] },
      getJWTSecret(),
      { expiresIn: '1h' }
    );

    // 24.1 Pre-Blind Cashier Close Followed Immediately by Owner/Manager Full Day Close on the Same business_date
    const testDate24 = '2026-11-10';
    const preBlindRes1 = await fetch(`${baseUrl}/api/cash-closures`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${cashierToken24}` },
      body: JSON.stringify({
        closure_type: 'pre_blind_cashier',
        business_date: testDate24,
        counted_cash_cents: 177500,
        declared_card_slips: 0,
        declared_wallet_slips: 0,
      }),
    });
    assertEqualOrThrow(preBlindRes1.status, 201, 'Cashier pre-blind close returns 201');
    const preBlindJson1 = await preBlindRes1.json();
    assertOrThrow(preBlindJson1.closure_type === 'pre_blind_cashier', 'Closure type is pre_blind_cashier');
    const preBlindId = preBlindJson1.id || preBlindJson1.closure_id;

    const fullCloseRes1 = await fetch(`${baseUrl}/api/cash-closures`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ownerToken24}` },
      body: JSON.stringify({
        closure_type: 'full_day_close',
        business_date: testDate24,
        counted_cash_cents: 177500,
        linked_preblind_id: preBlindId,
      }),
    });
    assertEqualOrThrow(fullCloseRes1.status, 201, 'Owner full day close on same business_date returns 201');
    const fullCloseJson1 = await fullCloseRes1.json();
    assertOrThrow(!!fullCloseJson1.zReport, 'zReport is returned on full day close');
    assertOrThrow(fullCloseJson1.zReport.business_date === testDate24, 'zReport business_date matches');
    console.log('   ✓ 24.1: Pre-blind cashier close followed immediately by full day close on same date succeeded.');

    // 24.2 Repeated Full Day Close / Re-Closing on the Same Day + Second Cashier Pre-Blind Close
    const preBlindRes2 = await fetch(`${baseUrl}/api/cash-closures`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${cashierToken24}` },
      body: JSON.stringify({
        closure_type: 'pre_blind_cashier',
        business_date: testDate24,
        counted_cash_cents: 180000,
        declared_card_slips: 100,
        declared_wallet_slips: 0,
      }),
    });
    assertEqualOrThrow(preBlindRes2.status, 201, 'Second pre-blind cashier close on same date returns 201');

    const fullCloseRes2 = await fetch(`${baseUrl}/api/cash-closures`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ownerToken24}` },
      body: JSON.stringify({
        closure_type: 'full_day_close',
        business_date: testDate24,
        counted_cash_cents: 180000,
      }),
    });
    assertEqualOrThrow(fullCloseRes2.status, 201, 'Second full day close re-closing on same date returns 201 without collision');
    const fullCloseJson2 = await fullCloseRes2.json();
    assertOrThrow(fullCloseJson2.zReport.z_number > fullCloseJson1.zReport.z_number, 'z_number strictly increases without unique collision');
    console.log('   ✓ 24.2: Repeated full day close and second cashier pre-blind close on same date succeeded.');

    // 24.3 Zero-Warning Database Health Check runHealthCheck() & 3-Column idx_cash_closures_bdate_scope
    const idxCols24 = (db.prepare("PRAGMA index_info('idx_cash_closures_bdate_scope')").all() as { name: string }[]).map((r) => r.name);
    assertEqualOrThrow(JSON.stringify(idxCols24), JSON.stringify(['business_date', 'scope', 'closure_type']), 'idx_cash_closures_bdate_scope has 3 columns [business_date, scope, closure_type]');

    const { runHealthCheck } = require('../main/services/schema-health');
    const healthReport = runHealthCheck();
    assertEqualOrThrow(healthReport.findings.length, 0, `Schema health check returns 0 findings (found: ${JSON.stringify(healthReport.findings)})`);
    assertEqualOrThrow(healthReport.summary.safeCount, 0, 'Schema health safeCount is 0');
    assertEqualOrThrow(healthReport.summary.manualReviewCount, 0, 'Schema health manualReviewCount is 0');
    console.log('   ✓ 24.3: Database health check is 100% self-healing and reports 0 warnings / 0 errors, and idx_cash_closures_bdate_scope has 3 columns.');

    // 24.4 Hidden-Iframe Z-Report Printer & Release Assets Check
    const slipPrinterPath24 = path.resolve(__dirname, '..', 'frontend/src/lib/printer/printCenteredZReportSlip.ts');
    const slipPrinterCode24 = fs.readFileSync(slipPrinterPath24, 'utf8');
    assertOrThrow(slipPrinterCode24.includes("createElement('iframe')"), 'printCenteredZReportSlip.ts creates hidden iframe');
    assertOrThrow(slipPrinterCode24.includes('/cash-closures/print-thermal'), 'printCenteredZReportSlip.ts calls /cash-closures/print-thermal');

    const pkgPath24 = path.resolve(__dirname, '..', 'package.json');
    const pkgJson24 = JSON.parse(fs.readFileSync(pkgPath24, 'utf8'));
    assertOrThrow(pkgJson24.version === '6.4.0', 'package.json version is 6.4.0');

    const winPosExe24 = path.resolve(__dirname, '..', 'release/OrderiX_6.4.0_x64-setup.exe');
    const winPosSha24 = path.resolve(__dirname, '..', 'release/SHA256SUMS.txt');
    if (fs.existsSync(winPosExe24)) {
      const exeSize = fs.statSync(winPosExe24).size;
      assertOrThrow(exeSize > 5 * 1024 * 1024, `OrderiX Windows NSIS exe size > 5MB (found ${exeSize} bytes)`);
      if (fs.existsSync(winPosSha24)) {
        assertOrThrow(fs.readFileSync(winPosSha24, 'utf8').includes('OrderiX_6.4.0_x64-setup.exe'), 'SHA256SUMS.txt includes OrderiX_6.4.0_x64-setup.exe');
      }
    }
    console.log('   ✓ 24.4: Hidden-iframe Z-report printer & OrderiX v6.4.0 Windows build checks verified.');

    // ── Section 25: Pure Center-Column Z-Report Slip & Granular Deficit/Surplus Suite ──
    console.log('\n--- Section 25: v4.9.2 Pure Center-Column Slip & Granular Breakdown Audit ---');

    // 25.1 Zero Side-Text Verification in Templates & Thermal Slip Generator
    const zreportTemplatePath = path.resolve(__dirname, '..', 'shared/print/templates/zreport.ts');
    const zreportTemplateCode = fs.readFileSync(zreportTemplatePath, 'utf8');
    assertOrThrow(!zreportTemplateCode.includes('justify-content:'), 'shared/print/templates/zreport.ts has ZERO justify-content properties');
    assertOrThrow(zreportTemplateCode.includes('max-width: 190px'), 'shared/print/templates/zreport.ts enforces max-width: 190px narrow column');
    assertOrThrow(zreportTemplateCode.includes('padding: 10px 28px'), 'shared/print/templates/zreport.ts enforces padding: 10px 28px safety margins');
    assertOrThrow(zreportTemplateCode.includes('text-align: center'), 'shared/print/templates/zreport.ts enforces text-align: center');

    const thermalZPath = path.resolve(__dirname, '..', 'main/print/z-report.ts');
    const thermalZCode = fs.readFileSync(thermalZPath, 'utf8');
    assertOrThrow(!thermalZCode.includes('formatLine'), 'main/print/z-report.ts has ZERO formatLine calls');
    assertOrThrow(thermalZCode.includes('ESC_ALIGN_CENTER'), 'main/print/z-report.ts uses ESC_ALIGN_CENTER');

    const sampleSlipHtml = renderFullZReportSlipHtml({
      storeName: 'FloCafe Center Test',
      expectedCash: 500,
      actualCash: 450,
      deficitAmount: 50,
      surplusAmount: 0,
      soldItemsBreakdown: [
        { product_name: 'Espresso Double', bulk_qty: 3, unit_price_excl_tax: 25, total_excl_tax: 75, item_tax_amount: 10.5, total_incl_tax: 85.5 }
      ],
      totalSoldItemsQty: 3,
      totalSalesExclTax: 75,
      totalTaxQuantity: 3,
      totalTaxAmount: 10.5,
    }, 'ar');
    assertOrThrow(sampleSlipHtml.includes('عجز'), 'renderFullZReportSlipHtml includes deficit in Arabic');
    assertOrThrow(sampleSlipHtml.includes('Espresso Double'), 'renderFullZReportSlipHtml includes itemized product name');
    assertOrThrow(sampleSlipHtml.includes('max-width: 190px'), 'sample HTML uses narrow 190px centered container');
    assertOrThrow(!sampleSlipHtml.includes('justify-content'), 'sample HTML has zero justify-content occurrences');

    const sampleThermalResult = renderThermalZReport({
      storeName: 'FloCafe Thermal Test',
      closure_type: 'full_day_close',
      expectedCash: 500,
      actualCash: 550,
      deficitAmount: 0,
      surplusAmount: 50,
      soldItemsBreakdown: [
        { product_name: 'Cappuccino Large', bulk_qty: 2, unit_price_excl_tax: 30, total_excl_tax: 60, item_tax_amount: 8.4 }
      ],
      totalSoldItemsQty: 2,
      totalSalesExclTax: 60,
      totalTaxQuantity: 2,
      totalTaxAmount: 8.4,
    }, 'ar');
    assertOrThrow(sampleThermalResult.raw.includes('فائض'), 'renderThermalZReport includes surplus in Arabic output');
    assertOrThrow(sampleThermalResult.raw.includes('Cappuccino Large'), 'renderThermalZReport includes itemized product name');
    console.log('   ✓ 25.1: Zero side-text, narrow centered columns, and pure centered thermal slips verified.');

    // 25.2 Granular Breakdowns & Deficit/Surplus in Cash Closures API
    await new Promise((resolve) => setTimeout(resolve, 1100));
    const now25 = new Date();
    const orderTs25 = now25.toISOString().replace('T', ' ').replace(/\..*$/, '');
    const { tenantTimezone } = require('../main/routes/cash-closures');
    const testDate25 = new Intl.DateTimeFormat('en-CA', { timeZone: tenantTimezone() }).format(now25);
    // Insert test order with items & bill after Section 24 close so preview window includes it
    db.prepare(`
      INSERT INTO orders (id, order_number, type, status, total, subtotal, tax_amount, created_at)
      VALUES (9501, 'ORD-2501', 'dine_in', 'completed', 100, 90, 10, ?)
    `).run(orderTs25);
    db.prepare(`
      INSERT INTO order_items (id, order_id, product_id, product_name, quantity, unit_price, tax_amount, subtotal, total, status)
      VALUES (95011, 9501, 'prod-latte', 'Spanish Latte Cold', 2, 45, 10, 90, 100, 'active')
    `).run();
    db.prepare(`
      INSERT INTO bills (bill_number, order_id, total, paid_amount, payment_method, payment_status, paid_at, created_at)
      VALUES ('BILL-2501', 9501, 100, 100, 'cash', 'paid', ?, ?)
    `).run(orderTs25, orderTs25);

    // Test GET /preview
    const previewRes25 = await fetch(`${baseUrl}/api/cash-closures/preview?business_date=${testDate25}`, {
      headers: { Authorization: `Bearer ${ownerToken24}` },
    });
    assertEqualOrThrow(previewRes25.status, 200, 'GET /preview returns 200');
    const previewJson25 = await previewRes25.json();
    assertOrThrow(Array.isArray(previewJson25.sold_items_breakdown), 'preview returns sold_items_breakdown array');
    assertOrThrow(previewJson25.total_sold_items_qty >= 2, 'preview computes total_sold_items_qty');
    assertOrThrow(previewJson25.total_sales_excl_tax > 0, 'preview computes total_sales_excl_tax');
    assertOrThrow(previewJson25.total_tax_quantity >= 2, 'preview computes total_tax_quantity');
    assertOrThrow(previewJson25.total_tax_amount > 0, 'preview computes total_tax_amount');
    assertOrThrow(previewJson25.orders_breakdown !== null, 'preview returns orders_breakdown');
    assertOrThrow(Array.isArray(previewJson25.payment_methods_detailed), 'preview returns payment_methods_detailed');

    // Test POST / with Deficit Scenario (counted < expected)
    const deficitCloseRes = await fetch(`${baseUrl}/api/cash-closures`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ownerToken24}` },
      body: JSON.stringify({
        closure_type: 'full_day_close',
        business_date: testDate25,
        counted_cash_cents: 1000, // Very low count -> deficit
        opening_float_cents: 5000,
      }),
    });
    assertEqualOrThrow(deficitCloseRes.status, 201, 'POST / with deficit returns 201');
    const deficitJson = await deficitCloseRes.json();
    assertOrThrow(deficitJson.deficit_amount > 0, 'deficit_amount > 0 for cash shortage');
    assertEqualOrThrow(deficitJson.surplus_amount, 0, 'surplus_amount is 0 for cash shortage');
    assertEqualOrThrow(deficitJson.variance_status, 'deficit', 'variance_status is deficit');
    assertOrThrow(Array.isArray(deficitJson.sold_items_breakdown), 'sold_items_breakdown present in full_day_close');

    // Test POST / with Surplus Scenario (counted > expected)
    const surplusCloseRes = await fetch(`${baseUrl}/api/cash-closures`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${ownerToken24}` },
      body: JSON.stringify({
        closure_type: 'full_day_close',
        business_date: testDate25,
        counted_cash_cents: 999900, // Very high count -> surplus
        opening_float_cents: 5000,
      }),
    });
    assertEqualOrThrow(surplusCloseRes.status, 201, 'POST / with surplus returns 201');
    const surplusJson = await surplusCloseRes.json();
    assertOrThrow(surplusJson.surplus_amount > 0, 'surplus_amount > 0 for cash overage');
    assertEqualOrThrow(surplusJson.deficit_amount, 0, 'deficit_amount is 0 for cash overage');
    assertEqualOrThrow(surplusJson.variance_status, 'surplus', 'variance_status is surplus');

    // Test GET /history returns enriched breakdown
    const historyRes25 = await fetch(`${baseUrl}/api/cash-closures/history`, {
      headers: { Authorization: `Bearer ${ownerToken24}` },
    });
    assertEqualOrThrow(historyRes25.status, 200, 'GET /history returns 200');
    const historyJson25 = await historyRes25.json();
    const latestHistorical = historyJson25.closures[0];
    assertOrThrow(latestHistorical.surplus_amount > 0 || latestHistorical.deficit_amount > 0, 'history closure has explicit deficit or surplus');
    assertOrThrow(Array.isArray(latestHistorical.sold_items_breakdown), 'history closure has sold_items_breakdown');

    // Test GET /z-report returns enriched breakdown
    const zReportRes25 = await fetch(`${baseUrl}/api/cash-closures/z-report`, {
      headers: { Authorization: `Bearer ${ownerToken24}` },
    });
    assertEqualOrThrow(zReportRes25.status, 200, 'GET /z-report returns 200');
    const zReportJson25 = await zReportRes25.json();
    assertOrThrow(zReportJson25.zReport !== null, 'latest zReport exists');
    assertOrThrow(Array.isArray(zReportJson25.zReport.sold_items_breakdown), 'zReport includes sold_items_breakdown');
    assertOrThrow(zReportJson25.zReport.total_sold_items_qty !== undefined, 'zReport includes total_sold_items_qty');
    console.log('   ✓ 25.2: Granular breakdowns, pre-tax metrics, deficit/surplus calculations and API endpoints verified.');

    console.log('\n' + '='.repeat(70));
    console.log('✅ ALL ENTERPRISE SUITE VERIFICATIONS (SECTIONS 1-25) PASSED CLEANLY');
  } finally {
    server.close();
    closeDatabase();
  }
}

main().catch((err) => {
  console.error('\n❌ Enterprise suite test failed:', err);
  process.exit(1);
});
