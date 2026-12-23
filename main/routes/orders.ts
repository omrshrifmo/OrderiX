import { createHash } from 'crypto';
import { Router, Request, Response } from 'express';
import { getDatabase, generateOrderNumber, now, parseItemJson, parseRowJson, withTxn, verifyPin, getSettingValue, insertOrderItemAddons, attachEffectiveAddons, utcDayBounds, utcTodayDate, recordOrderAudit } from '../db';
import {
  calculateConfiguredChargeTaxes,
  calculateItemTax,
  combineItemAndChargeTaxes,
  getActiveCountryPack,
  getConfiguredChargeTaxCategories,
  invertTaxBreakdown,
  invertTaxSnapshot,
  normalizeChargeAmount,
} from '../services/tax';
import { applyPayableRounding } from '../services/tax-engine';
import { calculateOrderTotals, recomputeOrderTotals } from '../services/orders';
import { adjustProductStock, resolveInventoryDeduction } from '../services/inventory';
import { requireConfirmedIdentity, requireOpenSessionForOrder, getOpenSession } from '../services/shift-session-gate';
import { notifyKdsUpdate, notifyOrderUpdated, broadcastWsEvent } from '../services/kds';
import { cloudSync } from '../services/cloud-sync';
import { validateOrderNotes, validateItemNotes, validateProductQuantity } from './orders-validation';
import { hasPermission, requirePermission } from '../services/authorization';
import { ROLE_ACCESS, hasRole } from '../../shared/role-permissions';
import { getCurrencyFractionDigits, getCurrencyMinorUnitFactor } from '../countries';
import { getTenantCurrency, syncUnpaidBillsForOrder, getOrCreateBillForOrder, applyPaymentBatch } from './bills';
import { rateLimit as expressRateLimit } from 'express-rate-limit';
import { randomUUID } from 'crypto';
import { depleteBomForOrderItem, restoreBomForOrderItem } from '../services/bom-depletion';
import { isAllowedPrivateIp } from '../middleware/security';
import { logPosAnomaly } from '../services/pos-anomalies';

const router = Router();

type OrderRow = Record<string, unknown> & {
  id: number;
  order_number?: string;
  type?: string;
  status?: string;
  table_id?: number | null;
  customer_id?: string | number | null;
  user_id?: string | number | null;
  subtotal: number;
  tax_amount?: number;
  discount_amount: number;
  delivery_charge?: number;
  packaging_charge?: number;
  service_charge?: number;
  total?: number;
  notes?: string | null;
  tax_snapshot?: string | null;
  tax_breakdown?: string | null;
};

type OrderItemRow = Record<string, unknown> & {
  id: number;
  order_id: number;
  product_id: string;
  product_name?: string;
  quantity: number;
  unit_price: number;
  subtotal: number;
  total: number;
  status: string;
};

type ProductRow = Record<string, unknown> & {
  id: string;
  name: string;
  price: number;
  tax_type: string;
  tax_rate: number;
  tags?: string | null;
  is_active?: number;
  track_inventory?: number;
  inventory_item_id?: string | null;
  inventory_deduct_qty?: number | null;
  tax_category_id?: string;
  tax_behavior?: 'country_default' | 'inclusive' | 'exclusive' | 'exempt';
};

type CustomerRow = Record<string, unknown> & {
  id: string | number;
  tag_counts?: string | null;
  is_tax_exempt?: number | boolean | null;
  tax_exemption_reason?: string | null;
  tax_exempt_reason?: string | null;
};

type UserPinRow = Record<string, unknown> & {
  id: string | number;
  role: string;
  pin_hash: string;
  is_active?: number;
};

function roundQuantity(value: number): number {
  return Math.round(value * 10000) / 10000;
}

function hasUnifiedBomHeader(db: ReturnType<typeof getDatabase>, productId: string): boolean {
  try {
    return Boolean(db.prepare('SELECT 1 FROM bom_headers WHERE product_id = ?').get(productId));
  } catch {
    return false;
  }
}
const orderReadRateLimit = expressRateLimit({
  windowMs: 60 * 1000,
  limit: (req: Request) => (isAllowedPrivateIp(req.ip || req.socket.remoteAddress || '') ? 1200 : 120),
  standardHeaders: true,
  legacyHeaders: false,
});
const orderWriteRateLimit = expressRateLimit({
  windowMs: 60 * 1000,
  limit: (req: Request) => (isAllowedPrivateIp(req.ip || req.socket.remoteAddress || '') ? 600 : 60),
  standardHeaders: true,
  legacyHeaders: false,
});
// Kept as its own bucket rather than folded into orderWriteRateLimit: this limit
// had its own counter when the route lived in the registrar, and sharing a
// counter would let unrelated order writes exhaust the item-void budget.
const orderItemCancelRateLimit = expressRateLimit({ windowMs: 60 * 1000, limit: 60, standardHeaders: true, legacyHeaders: false });
const MAX_ORDER_IDEMPOTENCY_KEY_LENGTH = 128;
const MAX_ORDER_ITEMS = 200;
const ACTIVE_ORDER_STATUS_SQL = "(status IN ('open', 'pending', 'preparing', 'ready', 'served', 'in_progress') OR (status NOT IN ('completed', 'cancelled')) OR (status = 'completed' AND EXISTS (SELECT 1 FROM bills b WHERE b.order_id = orders.id AND b.payment_status NOT IN ('paid', 'refunded') AND COALESCE(b.balance, b.total, 0) > 0)))";

function reportOrderCreateFailure(status: number, itemCount: number, stage: 'inventory_validation' | 'order_insert'): void {
  try {
    cloudSync.reportDiagnostic({
      event_id: randomUUID(),
      event_code: 'order.create.failed',
      severity: 'error',
      message: 'Order creation failed',
      metadata: { stage, status, item_count: itemCount },
      occurred_at: new Date().toISOString(),
    });
  } catch { /* diagnostics must never mask the original failure */ }
}

function orderIdempotencyKey(req: Request): string | null {
  const raw = req.get('Idempotency-Key');
  if (raw === undefined) return null;
  const supplied = raw.trim();
  if (!supplied) return null;
  if (supplied.length > MAX_ORDER_IDEMPOTENCY_KEY_LENGTH || !/^[\x21-\x7e]+$/.test(supplied)) {
    throw Object.assign(new Error('Idempotency-Key is invalid or too long'), { statusCode: 400 });
  }
  return supplied;
}

function getStoredOrderReplay(
  db: ReturnType<typeof getDatabase>,
  userId: string,
  idempotencyKey: string,
  requestHash: string,
): unknown | null {
  const prior = db.prepare(`
    SELECT request_hash, response_json
    FROM order_idempotency
    WHERE (user_id = ? OR user_id = 'legacy') AND idempotency_key = ?
    ORDER BY CASE WHEN user_id = ? THEN 0 ELSE 1 END
    LIMIT 1
  `).get(userId, idempotencyKey, userId) as { request_hash: string; response_json: string } | undefined;
  if (!prior) return null;
  if (prior.request_hash !== requestHash) {
    throw Object.assign(new Error('Idempotency-Key was already used for a different order request'), { statusCode: 409 });
  }
  try {
    return JSON.parse(prior.response_json);
  } catch {
    throw Object.assign(new Error('Stored order response is invalid'), { statusCode: 500 });
  }
}

// Rate limiting for PIN validation (simple in-memory)
const pinAttempts = new Map<string, { count: number; resetAt: number }>();
const PIN_MAX_ATTEMPTS = 5;
const PIN_WINDOW_MS = 15 * 60 * 1000; // 15 minutes

export function checkPinRateLimit(key: string): boolean {
  const now = Date.now();
  // Sweep expired rate limit entries when map grows beyond threshold.
  if (pinAttempts.size > 500) {
    for (const [k, v] of pinAttempts.entries()) {
      if (now > v.resetAt) pinAttempts.delete(k);
    }
  }
  const entry = pinAttempts.get(key);
  if (!entry || now > entry.resetAt) {
    return true;
  }
  return entry.count < PIN_MAX_ATTEMPTS;
}

export function recordFailedPinAttempt(key: string): void {
  const now = Date.now();
  const entry = pinAttempts.get(key);
  if (!entry || now > entry.resetAt) {
    pinAttempts.set(key, { count: 1, resetAt: now + PIN_WINDOW_MS });
  } else {
    entry.count++;
  }
}

export function resetPinRateLimit(key: string): void {
  pinAttempts.delete(key);
}

export function resetPinRateLimitForTests(): void {
  pinAttempts.clear();
}

function syncCustomerTagCounts(db: ReturnType<typeof getDatabase>, customerId: string, items: { product_id: string; quantity: number }[]) {
  const row = db.prepare('SELECT tag_counts FROM customers WHERE id = ?').get(customerId) as { tag_counts?: string | null } | undefined;
  if (!row) return;
  let counts: Record<string, number> = {};
  try { counts = row.tag_counts ? JSON.parse(row.tag_counts) : {}; } catch { counts = {}; }
  for (const item of items) {
    const product = db.prepare('SELECT tags FROM products WHERE id = ?').get(item.product_id) as { tags?: string | null } | undefined;
    if (!product?.tags) continue;
    let tags: string[] = [];
    try { tags = JSON.parse(product.tags); } catch { continue; }
    for (const tag of tags) {
      if (tag && typeof tag === 'string') counts[tag] = (counts[tag] || 0) + (item.quantity || 1);
    }
  }
  db.prepare('UPDATE customers SET tag_counts = ?, updated_at = ? WHERE id = ?')
    .run(JSON.stringify(counts), now(), customerId);
}

/** Resolves and validates item add-ons against catalog to enforce authoritative pricing. */
export function resolveItemAddons(
  db: ReturnType<typeof getDatabase>,
  productId: string,
  addons: any[] | null | undefined,
): { id: string; name: string; price: number; quantity: number }[] {
  const addonInputs = Array.isArray(addons) ? addons : [];

  const linkedGroupIds = new Set(
    (db.prepare('SELECT addon_group_id FROM addon_group_product WHERE product_id = ?').all(productId) as { addon_group_id: string }[])
      .map((row) => row.addon_group_id),
  );

  const resolved: { id: string; name: string; price: number; quantity: number }[] = [];
  const groupSelections = new Map<string, { totalQty: number; hasMultiQty: boolean }>();

  for (const addon of addonInputs) {
    if (!addon) continue;
    if (!addon.id || typeof addon.id !== 'string') {
      throw new Error('Each add-on must reference a valid catalog add-on ID');
    }
    const catalog = db.prepare('SELECT * FROM addons WHERE id = ?').get(addon.id) as
      | { id: string; addon_group_id: string; name: string; price: number; is_active: number }
      | undefined;
    if (!catalog) {
      throw new Error(`Add-on "${addon.id}" was not found`);
    }
    if (catalog.is_active !== 1) {
      throw new Error(`Add-on "${catalog.name}" is not available`);
    }
    if (!linkedGroupIds.has(catalog.addon_group_id)) {
      throw new Error(`Add-on "${catalog.name}" is not available for this product`);
    }

    const quantity = addon.quantity ?? 1;
    if (typeof quantity !== 'number' || !Number.isInteger(quantity) || quantity <= 0) {
      throw new Error(`Invalid add-on quantity for "${catalog.name}": must be a positive integer`);
    }

    resolved.push({ id: catalog.id, name: catalog.name, price: Number(catalog.price) || 0, quantity });

    const qty = Math.max(1, Math.floor(quantity));
    const current = groupSelections.get(catalog.addon_group_id) || { totalQty: 0, hasMultiQty: false };
    groupSelections.set(catalog.addon_group_id, {
      totalQty: current.totalQty + qty,
      hasMultiQty: current.hasMultiQty || qty > 1,
    });
  }

  // Validate every group linked to the product, not just ones with a selection —
  // otherwise a required group (e.g. Size) can be silently skipped by omitting `addons`.
  for (const groupId of linkedGroupIds) {
    const group = db.prepare('SELECT * FROM addon_groups WHERE id = ? AND is_active = 1').get(groupId) as {
      name: string;
      allow_multiple_quantities?: number;
      max_selection?: number | null;
      is_required?: number;
      min_selection?: number | null;
    } | undefined;
    if (!group) continue;
    const selection = groupSelections.get(groupId) || { totalQty: 0, hasMultiQty: false };

    if (!group.allow_multiple_quantities && selection.hasMultiQty) {
      throw new Error(`Add-on group "${group.name}" does not allow multiple quantities`);
    }

    if (group.max_selection !== null && group.max_selection !== undefined && selection.totalQty > group.max_selection) {
      throw new Error(`Total add-on quantity for group "${group.name}" exceeds maximum allowed (${group.max_selection})`);
    }

    const requiredMin = group.is_required ? Math.max(1, group.min_selection || 1) : (group.min_selection || 0);
    if (requiredMin > 0 && selection.totalQty < requiredMin) {
      throw new Error(`Selection for group "${group.name}" requires at least ${requiredMin} item(s)`);
    }
  }

  return resolved;
}

router.get('/', orderReadRateLimit, requirePermission('orders.read'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const wheres: string[] = [];
    const params: any[] = [];

    if (req.query.status) {
      const statuses = (req.query.status as string).split(',');
      if (statuses.length === 1) {
        wheres.push('status = ?');
        params.push(statuses[0]);
      } else {
        wheres.push(`status IN (${statuses.map(() => '?').join(',')})`);
        params.push(...statuses);
      }
    }
    if (req.query.type) {
      wheres.push('type = ?');
      params.push(req.query.type);
    }
    // Filter by UTC day or date range across indexed created_at column.
    if (req.query.today && req.query.today !== '0' && req.query.today !== 'false') {
      const [s, e] = utcDayBounds(utcTodayDate());
      wheres.push('created_at >= ? AND created_at < ?');
      params.push(s, e);
    } else {
      const startDate = typeof req.query.start_date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(req.query.start_date) ? req.query.start_date : null;
      const endDate = typeof req.query.end_date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(req.query.end_date) ? req.query.end_date : null;
      if (startDate) {
        wheres.push('created_at >= ?');
        params.push(utcDayBounds(startDate)[0]);
      }
      if (endDate) {
        wheres.push('created_at < ?');
        params.push(utcDayBounds(endDate)[1]);
      }
    }
    if (req.query.table_id) {
      wheres.push('table_id = ?');
      params.push(req.query.table_id);
    }
    if (req.query.internal_label) {
      wheres.push('internal_label LIKE ?');
      params.push(`%${String(req.query.internal_label).trim()}%`);
    }
    if (req.query.payment_status) {
      const paymentStatuses = (req.query.payment_status as string).split(',').map((s) => s.trim()).filter(Boolean);
      if (paymentStatuses.length > 0) {
        wheres.push(`id IN (SELECT order_id FROM bills WHERE payment_status IN (${paymentStatuses.map(() => '?').join(',')}))`);
        params.push(...paymentStatuses);
      }
    }
    if (req.query.search) {
      const raw = String(req.query.search).trim();
      const term = `%${raw}%`;
      const idMatch = /^\d+$/.test(raw) ? 'id = ? OR ' : '';
      if (idMatch) params.push(Number(raw));
      wheres.push(
        `(${idMatch}order_number LIKE ? OR internal_label LIKE ? OR table_id IN (SELECT id FROM tables WHERE name LIKE ?) OR user_id IN (SELECT id FROM users WHERE name LIKE ?) OR customer_id IN (SELECT id FROM customers WHERE name LIKE ? OR phone LIKE ?) OR id IN (SELECT order_id FROM bills WHERE payment_method LIKE ?))`,
      );
      params.push(term, term, term, term, term, term, term);
    }
    // Cursor pagination: `before` / `after` are ORDER BY keys (created_at),
    // composed with `id` to break ties when many orders share a second.
    if (typeof req.query.before_id === 'string' && /^\d+$/.test(req.query.before_id)) {
      const oid = parseInt(req.query.before_id, 10);
      const ref = db.prepare('SELECT created_at FROM orders WHERE id = ?').get(oid) as { created_at: string } | undefined;
      if (ref) {
        wheres.push('(created_at, id) < (?, ?)');
        params.push(ref.created_at, oid);
      }
    }

    const whereSql = wheres.length > 0 ? `WHERE ${wheres.join(' AND ')}` : '';
    // Limit per-page items with default 50 and maximum 500.
    const requestedPerPage = req.query.per_page ? parseInt(req.query.per_page as string, 10) : NaN;
    const perPage = Number.isInteger(requestedPerPage) && requestedPerPage > 0
      ? Math.min(requestedPerPage, 500)
      : 50;
    const perPagePlusOne = perPage + 1;

    const orders = db.prepare(`
      SELECT * FROM orders
      ${whereSql}
      ORDER BY created_at DESC, id DESC
      LIMIT ?
    `).all(...params, perPagePlusOne) as OrderRow[];

    const hasMore = orders.length > perPage;
    const pageOrders = hasMore ? orders.slice(0, perPage) : orders;
    const nextCursor = hasMore ? pageOrders[pageOrders.length - 1].id : null;

    // Batch hydrate relations for page orders.
    const ordersWithRelations = batchHydrateOrders(db, pageOrders);

    res.json({
      orders: ordersWithRelations,
      ...(nextCursor !== null && { nextCursor }),
    });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(500).json({ error: "Internal server error" });
  }
});

router.get('/export', orderReadRateLimit, requirePermission('orders.read'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const wheres: string[] = [];
    const params: unknown[] = [];
    const startDate = typeof req.query.start_date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(req.query.start_date) ? req.query.start_date : null;
    const endDate = typeof req.query.end_date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(req.query.end_date) ? req.query.end_date : null;
    if (startDate) {
      wheres.push('o.created_at >= ?');
      params.push(utcDayBounds(startDate)[0]);
    }
    if (endDate) {
      wheres.push('o.created_at < ?');
      params.push(utcDayBounds(endDate)[1]);
    }
    if (req.query.status) {
      wheres.push('o.status = ?');
      params.push(String(req.query.status));
    }
    if (req.query.search) {
      const term = `%${String(req.query.search).trim()}%`;
      wheres.push('(o.order_number LIKE ? OR o.internal_label LIKE ?)');
      params.push(term, term);
    }
    const whereSql = wheres.length > 0 ? `WHERE ${wheres.join(' AND ')}` : '';
    const rows = db.prepare(`
      SELECT o.id, o.order_number, o.type, o.status, o.subtotal, o.tax_amount, o.discount_amount, o.total,
             o.created_at, u.name as cashier_name, COALESCE(t.internal_label, CAST(t.number AS TEXT)) as table_name, c.name as customer_name, c.phone as customer_phone
      FROM orders o
      LEFT JOIN users u ON u.id = o.user_id
      LEFT JOIN tables t ON t.id = o.table_id
      LEFT JOIN customers c ON c.id = o.customer_id
      ${whereSql}
      ORDER BY o.created_at DESC, o.id DESC
    `).all(...params) as Array<Record<string, unknown>>;

    const csvCell = (val: unknown): string => {
      const s = String(val ?? '');
      const safe = /^[=+\-@\t\r]/.test(s) ? `'${s}` : s;
      return `"${safe.replace(/"/g, '""')}"`;
    };
    const header = ['ID', 'Order Number', 'Type', 'Status', 'Subtotal', 'Tax', 'Discount', 'Total', 'Cashier', 'Table', 'Customer', 'Phone', 'Created At'];
    const lines = [
      header.join(','),
      ...rows.map((r) =>
        [
          r.id, r.order_number, r.type, r.status, r.subtotal, r.tax_amount, r.discount_amount, r.total,
          r.cashier_name, r.table_name, r.customer_name, r.customer_phone, r.created_at,
        ]
          .map(csvCell)
          .join(','),
      ),
    ];
    res.setHeader('Content-Type', 'text/csv; charset=utf-8');
    res.setHeader('Content-Disposition', 'attachment; filename="orderix-orders-history.csv"');
    res.send(`\uFEFF${lines.join('\r\n')}`);
  } catch (error: unknown) {
    console.error('[API] Orders export error:', error);
    res.status(500).json({ error: 'Failed to export orders history' });
  }
});

/** Batches order relations and WhatsApp receipt status into IN queries. */
type WhatsAppReceiptStatus = 'sent' | 'partial' | 'pending' | 'failed' | null;

function summarizeWhatsAppReceiptStatuses(statuses: (string | null)[]): WhatsAppReceiptStatus {
  const positiveStatuses = statuses.filter((status) => status === 'sent' || status === 'delivered' || status === 'read');
  if (positiveStatuses.length === statuses.length && statuses.length > 0) return 'sent';
  if (positiveStatuses.length > 0) return 'partial';
  if (statuses.some((status) => status === 'queued' || status === 'typing')) return 'pending';
  if (statuses.some((status) => status === 'failed')) return 'failed';
  return null;
}

function batchHydrateOrders(db: ReturnType<typeof getDatabase>, orders: OrderRow[]) {
  if (orders.length === 0) return [];
  // Normalize JSON text columns on orders and items.
  const parsedOrders = orders.map(parseRowJson) as OrderRow[];
  const ids = parsedOrders.map((o) => o.id);
  const tableIds = Array.from(new Set(parsedOrders.map((o) => o.table_id).filter(Boolean)));
  const customerIds = Array.from(new Set(parsedOrders.map((o) => o.customer_id).filter(Boolean)));

  const orderIdsCsv = `(${ids.map(() => '?').join(',')})`;
  const itemsRows = db.prepare(`SELECT * FROM order_items WHERE order_id IN ${orderIdsCsv} ORDER BY order_id, id`).all(...ids).map(parseItemJson);
  // Attach resolved addons and regroup by order_id.
  const itemsWithAddons = attachEffectiveAddons(db, itemsRows as Array<{ id: number; order_id: number; [key: string]: unknown }>);
  const itemsByOrder = new Map<number, any[]>();
  for (const it of itemsWithAddons) {
    const list = itemsByOrder.get(it.order_id) || [];
    list.push(it);
    itemsByOrder.set(it.order_id, list);
  }

  const tablesById = new Map<string, any>();
  if (tableIds.length > 0) {
    const ph = tableIds.map(() => '?').join(',');
    const rows = db.prepare(`SELECT * FROM tables WHERE id IN (${ph})`).all(...tableIds) as Array<{ id: string; [key: string]: unknown }>;
    for (const t of rows) tablesById.set(t.id, t);
  }
  const customersById = new Map<string, any>();
  if (customerIds.length > 0) {
    const ph = customerIds.map(() => '?').join(',');
    const rows = db.prepare(`SELECT * FROM customers WHERE id IN (${ph})`).all(...customerIds) as Array<{ id: string; [key: string]: unknown }>;
    for (const c of rows) customersById.set(c.id, parseRowJson(c));
  }
  const billsByOrderId = new Map<number, any[]>();
  const billsById = new Map<number, any>();
  const billRows = db.prepare(`SELECT * FROM bills WHERE order_id IN ${orderIdsCsv}`).all(...ids) as Array<Record<string, unknown>>;
  for (const b of billRows) {
    const parsed = parseRowJson(b);
    const siblings = billsByOrderId.get(parsed.order_id) || [];
    siblings.push(parsed);
    billsByOrderId.set(parsed.order_id, siblings);
    billsById.set(parsed.id, parsed);
  }
  const loyaltyByBillId = new Map<number, { earned: number; redeemed: number }>();
  if (billsById.size > 0) {
    const billIds = Array.from(billsById.keys());
    const ph = billIds.map(() => '?').join(',');
    const rows = db.prepare(`SELECT bill_id, type, COALESCE(SUM(amount),0) as total FROM loyalty_ledger WHERE bill_id IN (${ph}) AND type IN ('credit', 'debit') GROUP BY bill_id, type`).all(...billIds) as { bill_id: number; type: 'credit' | 'debit'; total: number }[];
    for (const r of rows) {
      const current = loyaltyByBillId.get(r.bill_id) || { earned: 0, redeemed: 0 };
      if (r.type === 'credit') current.earned = Number(r.total) || 0;
      if (r.type === 'debit') current.redeemed = Number(r.total) || 0;
      loyaltyByBillId.set(r.bill_id, current);
    }
  }
  const whatsappReceiptStatusByBillId = new Map<number, string>();
  const paidBillIdsByOrderId = new Map<number, number[]>();
  const receiptBillIds = Array.from(billsByOrderId.entries()).flatMap(([orderId, bills]) => {
    const paidBillIds = bills.filter((bill) => bill.payment_status === 'paid').map((bill) => bill.id);
    paidBillIdsByOrderId.set(orderId, paidBillIds);
    return paidBillIds;
  });
  if (receiptBillIds.length > 0) {
    const ph = receiptBillIds.map(() => '?').join(',');
    const rows = db.prepare(`
      SELECT bill_id, status
      FROM whatsapp_messages
      WHERE direction = 'outbound'
        AND kind = 'bill_receipt'
        AND bill_id IN (${ph})
      ORDER BY id DESC
    `).all(...receiptBillIds) as { bill_id: number; status: string }[];
    for (const row of rows) {
      if (!whatsappReceiptStatusByBillId.has(row.bill_id)) {
        whatsappReceiptStatusByBillId.set(row.bill_id, row.status);
      }
    }
  }
  const whatsappReceiptStatusByOrderId = new Map<number, WhatsAppReceiptStatus>();
  for (const [orderId, billIds] of paidBillIdsByOrderId) {
    whatsappReceiptStatusByOrderId.set(
      orderId,
      summarizeWhatsAppReceiptStatuses(
        billIds.map((billId) => whatsappReceiptStatusByBillId.get(billId) ?? null),
      ),
    );
  }
  const loyaltyEnabled = ['true', '1'].includes(getSettingValue('loyalty_enabled') || '');
  const loyaltyByCustomerId = new Map<string, { credits: number; debits: number }>();
  const billCustomerIds = Array.from(new Set(Array.from(billsById.values()).map((bill) => bill.customer_id).filter(Boolean)));
  if (loyaltyEnabled && billCustomerIds.length > 0) {
    const ph = billCustomerIds.map(() => '?').join(',');
    const rows = db.prepare(`
      SELECT customer_id, type, COALESCE(SUM(amount), 0) as total
      FROM loyalty_ledger
      WHERE customer_id IN (${ph})
        AND type IN ('credit', 'debit')
      GROUP BY customer_id, type
    `).all(...billCustomerIds) as { customer_id: string | number; type: 'credit' | 'debit'; total: number }[];
    for (const r of rows) {
      const key = String(r.customer_id);
      const current = loyaltyByCustomerId.get(key) || { credits: 0, debits: 0 };
      if (r.type === 'credit') current.credits = Number(r.total) || 0;
      if (r.type === 'debit') current.debits = Number(r.total) || 0;
      loyaltyByCustomerId.set(key, current);
    }
  }

  return parsedOrders.map((order) => {
    const itemList = itemsByOrder.get(order.id) || [];
    const tableRow = order.table_id ? tablesById.get(String(order.table_id)) : null;
    const table = tableRow ? { ...tableRow, name: tableRow.number } : null;
    const customer = order.customer_id ? customersById.get(String(order.customer_id)) : null;
    const bills = billsByOrderId.get(order.id) || [];
    for (const billRow of bills) {
      if (billRow.customer_id) {
        const billLoyalty = loyaltyByBillId.get(billRow.id) || { earned: 0, redeemed: 0 };
        const customerLoyalty = loyaltyByCustomerId.get(String(billRow.customer_id));
        billRow.points_earned = billLoyalty.earned;
        billRow.points_redeemed = billLoyalty.redeemed;
        billRow.points_balance = loyaltyEnabled && customerLoyalty
          ? Math.max(0, customerLoyalty.credits - customerLoyalty.debits)
          : null;
      }
    }
    const bill = bills.find((row) => row.payment_status !== 'paid') || bills[0] || null;
    return {
      ...order,
      items: itemList,
      table,
      customer,
      bill,
      bills,
      whatsapp_receipt_status: whatsappReceiptStatusByOrderId.get(order.id) ?? null,
    };
  });
}

// ==========================================
// In-House Courier Dispatch & COD Settlement
// ==========================================
router.get('/courier-unsettled', requirePermission('orders.read'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const { courier_staff_id } = req.query;
    let sql = `
      SELECT id, order_number, total, created_at, courier_staff_id, courier_name, delivery_channel_name
      FROM orders
      WHERE (type = 'delivery' OR courier_staff_id IS NOT NULL)
        AND status != 'cancelled'
        AND courier_settled_at IS NULL
    `;
    const params: any[] = [];
    if (courier_staff_id) {
      sql += ' AND courier_staff_id = ?';
      params.push(String(courier_staff_id));
    }
    sql += ' ORDER BY created_at ASC';
    const orders = db.prepare(sql).all(...params);
    res.json({ unsettled_orders: orders });
  } catch (error: any) {
    console.error('[Orders] Error fetching unsettled courier orders:', error);
    res.status(500).json({ error: error.message || 'Failed to fetch unsettled courier orders' });
  }
});

router.post('/courier-settle', requirePermission('orders.create'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const user = req.user;
    const actorId = user?.id || user?.userId || 'system';
    const { courier_staff_id, order_ids, shift_id } = req.body;

    let targetOrders: any[] = [];
    if (Array.isArray(order_ids) && order_ids.length > 0) {
      const placeholders = order_ids.map(() => '?').join(',');
      targetOrders = db.prepare(`SELECT * FROM orders WHERE id IN (${placeholders}) AND courier_settled_at IS NULL`).all(...order_ids);
    } else if (courier_staff_id) {
      targetOrders = db.prepare(`SELECT * FROM orders WHERE courier_staff_id = ? AND courier_settled_at IS NULL AND status != 'cancelled'`).all(courier_staff_id);
    } else {
      return res.status(400).json({ error: 'courier_staff_id or order_ids is required' });
    }

    if (targetOrders.length === 0) {
      return res.json({ success: true, settled_count: 0, total_settled: 0, message: 'No unsettled orders found' });
    }

    const timestamp = now();
    const effectiveShiftId = shift_id !== undefined && shift_id !== null ? Number(shift_id) : (getOpenSession(db)?.id ?? null);
    const shiftStr = effectiveShiftId ? String(effectiveShiftId) : null;
    let totalSettled = 0;

    withTxn(() => {
      for (const ord of targetOrders) {
        totalSettled += Number(ord.total) || 0;
        db.prepare('UPDATE orders SET courier_settled_at = ?, courier_settlement_session_id = ?, updated_at = ? WHERE id = ?')
          .run(timestamp, shiftStr, timestamp, ord.id);
      }

      if (totalSettled > 0 && effectiveShiftId) {
        const minorFactor = getCurrencyMinorUnitFactor(getTenantCurrency());
        const amountCents = Math.round(totalSettled * minorFactor);
        const courierLabel = targetOrders[0]?.courier_name || courier_staff_id || 'Courier';
        let drawerMovementId: number | null = null;

        try {
          const dRes = db.prepare(`
            INSERT INTO cash_drawer_movements (
              business_date, movement_type, amount_cents, reason, created_by, created_at, cash_session_id
            ) VALUES (date('now'), 'pay_in', ?, ?, ?, ?, ?)
          `).run(
            amountCents,
            `Courier cash settlement (${targetOrders.length} orders) - ${courierLabel}`,
            actorId,
            timestamp,
            effectiveShiftId,
          );
          drawerMovementId = Number(dRes.lastInsertRowid);
        } catch (dErr) {
          console.error('[Orders] Error inserting cash_drawer_movements for courier settlement:', dErr);
        }

        db.prepare(`
          INSERT INTO cash_movements (
            id, session_id, movement_type, category, amount, payment_method, reference_type, reference_id, notes, created_by, created_at, cash_drawer_movement_id
          ) VALUES (?, ?, 'cash_in', 'Courier Settlement', ?, 'cash', 'courier_settlement', ?, ?, ?, ?, ?)
        `).run(
          randomUUID(),
          shiftStr,
          totalSettled,
          courier_staff_id || String(targetOrders[0]?.id),
          `Settled ${targetOrders.length} delivery orders for ${courierLabel}`,
          actorId,
          timestamp,
          drawerMovementId,
        );
      }
    });

    res.json({ success: true, settled_count: targetOrders.length, total_settled: totalSettled });
  } catch (error: any) {
    console.error('[Orders] Error settling courier orders:', error);
    res.status(500).json({ error: error.message || 'Failed to settle courier orders' });
  }
});

router.get('/driver-settlements', requirePermission('orders.read'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const { courier_staff_id } = req.query;
    let sql = `
      SELECT id, order_number, total, created_at, courier_staff_id, courier_name, delivery_channel_name
      FROM orders
      WHERE (type = 'delivery' OR courier_staff_id IS NOT NULL)
        AND status != 'cancelled'
        AND courier_settled_at IS NULL
    `;
    const params: any[] = [];
    if (courier_staff_id) {
      sql += ' AND courier_staff_id = ?';
      params.push(String(courier_staff_id));
    }
    sql += ' ORDER BY created_at ASC';
    const orders = db.prepare(sql).all(...params);
    res.json({ success: true, unsettled_orders: orders });
  } catch (error: any) {
    console.error('[Orders] Error fetching driver settlements:', error);
    res.status(500).json({ error: error.message || 'Failed to fetch driver settlements' });
  }
});

router.post('/driver-settlements/settle', requirePermission('orders.create'), (req: Request, res: Response) => {
  // Delegate directly to courier settle handler logic
  try {
    const db = getDatabase();
    const user = req.user;
    const actorId = user?.id || user?.userId || 'system';
    const { courier_staff_id, order_ids, shift_id } = req.body;

    let targetOrders: any[] = [];
    if (Array.isArray(order_ids) && order_ids.length > 0) {
      const placeholders = order_ids.map(() => '?').join(',');
      targetOrders = db.prepare(`SELECT * FROM orders WHERE id IN (${placeholders}) AND courier_settled_at IS NULL`).all(...order_ids);
    } else if (courier_staff_id) {
      targetOrders = db.prepare(`SELECT * FROM orders WHERE courier_staff_id = ? AND courier_settled_at IS NULL AND status != 'cancelled'`).all(courier_staff_id);
    } else {
      targetOrders = db.prepare(`SELECT * FROM orders WHERE (type = 'delivery' OR courier_staff_id IS NOT NULL) AND courier_settled_at IS NULL AND status != 'cancelled'`).all();
    }

    if (targetOrders.length === 0) {
      return res.json({ success: true, settled_count: 0, total_settled: 0, message: 'No unsettled driver orders found' });
    }

    const timestamp = now();
    const effectiveShiftId = shift_id !== undefined && shift_id !== null ? Number(shift_id) : (getOpenSession(db)?.id ?? null);
    const shiftStr = effectiveShiftId ? String(effectiveShiftId) : null;
    let totalSettled = 0;

    withTxn(() => {
      for (const ord of targetOrders) {
        totalSettled += Number(ord.total) || 0;
        db.prepare('UPDATE orders SET courier_settled_at = ?, courier_settlement_session_id = ?, updated_at = ? WHERE id = ?')
          .run(timestamp, shiftStr, timestamp, ord.id);
      }

      if (totalSettled > 0 && effectiveShiftId) {
        const minorFactor = getCurrencyMinorUnitFactor(getTenantCurrency());
        const amountCents = Math.round(totalSettled * minorFactor);
        const courierLabel = targetOrders[0]?.courier_name || courier_staff_id || 'Courier';
        let drawerMovementId: number | null = null;

        try {
          const dRes = db.prepare(`
            INSERT INTO cash_drawer_movements (
              business_date, movement_type, amount_cents, reason, created_by, created_at, cash_session_id
            ) VALUES (date('now'), 'pay_in', ?, ?, ?, ?, ?)
          `).run(
            amountCents,
            `Driver COD settlement (${targetOrders.length} orders) - ${courierLabel}`,
            actorId,
            timestamp,
            effectiveShiftId,
          );
          drawerMovementId = Number(dRes.lastInsertRowid);
        } catch (dErr) {
          console.error('[Orders] Error inserting cash_drawer_movements for driver settlement:', dErr);
        }

        db.prepare(`
          INSERT INTO cash_movements (
            id, session_id, movement_type, category, amount, payment_method, reference_type, reference_id, notes, created_by, created_at, cash_drawer_movement_id
          ) VALUES (?, ?, 'cash_in', 'Driver Settlement', ?, 'cash', 'driver_settlement', ?, ?, ?, ?, ?)
        `).run(
          randomUUID(),
          shiftStr,
          totalSettled,
          courier_staff_id || String(targetOrders[0]?.id),
          `Settled ${targetOrders.length} delivery orders for ${courierLabel}`,
          actorId,
          timestamp,
          drawerMovementId,
        );
      }
    });

    res.json({ success: true, settled_count: targetOrders.length, total_settled: totalSettled });
  } catch (error: any) {
    console.error('[Orders] Error settling driver orders:', error);
    res.status(500).json({ error: error.message || 'Failed to settle driver orders' });
  }
});

router.get('/:id', orderReadRateLimit, requirePermission('orders.read'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const order = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id));
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }

    // Hydrate relations using batchHydrateOrders.
    const [hydrated] = batchHydrateOrders(db, [order]);
    res.json({ order: hydrated });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(500).json({ error: "Internal server error" });
  }
});

router.post('/', orderWriteRateLimit, requirePermission('orders.create'), (req: Request, res: Response) => {
  try {
    requireConfirmedIdentity(req);
    requireOpenSessionForOrder(getDatabase(), req);
    const body = req.body || {};
    const {
      table_id, customer_id, type, guest_count, special_instructions,
      packaging_charge, delivery_charge, service_charge, items,
      online_platform, external_order_id, internal_label,
      delivery_channel_id, delivery_channel_name, aggregator_order_ref,
      courier_staff_id, courier_name, scheduled_for,
    } = body;
    let scheduledForIso: string | null = null;
    let isScheduledFuture = false;
    if (typeof scheduled_for === 'string' && scheduled_for.trim().length > 0) {
      const parsedScheduledMs = Date.parse(scheduled_for.trim());
      if (!Number.isFinite(parsedScheduledMs)) {
        return res.status(400).json({ error: 'scheduled_for must be a valid ISO date/time' });
      }
      scheduledForIso = new Date(parsedScheduledMs).toISOString();
      isScheduledFuture = parsedScheduledMs > Date.now();
    }
    // Carries optional service charge without automatic calculation policy.
    const idempotencyKey = orderIdempotencyKey(req);
    const idempotencyUserId = String(req.user?.userId || '');
    const requestHash = idempotencyKey
      ? createHash('sha256').update(JSON.stringify(body)).digest('hex')
      : null;
    // Always use authenticated user ID to ensure correct server visibility and attribution.
    const authenticatedUserId = req.user?.userId;

    if (!Array.isArray(items) || items.length === 0) {
      reportOrderCreateFailure(400, 0, 'order_insert');
      return res.status(400).json({ error: 'At least one item is required' });
    }
    if (items.length > MAX_ORDER_ITEMS) {
      return res.status(400).json({ error: `A maximum of ${MAX_ORDER_ITEMS} items is allowed per request` });
    }

    if (!type || !['dine_in', 'takeaway', 'delivery', 'online'].includes(type)) {
      return res.status(400).json({ error: 'Valid type is required (dine_in, takeaway, delivery, online)' });
    }
    if (guest_count !== undefined && guest_count !== null && (!Number.isSafeInteger(guest_count) || guest_count < 1 || guest_count > 99)) {
      return res.status(400).json({ error: 'guest_count must be a whole number between 1 and 99' });
    }

    let pkgCharge: number;
    let delCharge: number;
    let serviceCharge: number;
    try {
      pkgCharge = normalizeChargeAmount(packaging_charge, 'packaging');
      delCharge = normalizeChargeAmount(delivery_charge, 'delivery');
      serviceCharge = normalizeChargeAmount(service_charge, 'service_charge');
    } catch (error: unknown) {
      const statusCode = typeof error === 'object' && error !== null && 'statusCode' in error && typeof error.statusCode === 'number'
        ? error.statusCode
        : 400;
      const message = error instanceof Error ? error.message : 'Invalid charge amount';
      return res.status(statusCode).json({ error: message });
    }

    if (online_platform !== undefined && online_platform !== null && typeof online_platform !== 'string') {
      return res.status(400).json({ error: 'online_platform must be a string' });
    }
    if (external_order_id !== undefined && external_order_id !== null && typeof external_order_id !== 'string') {
      return res.status(400).json({ error: 'external_order_id must be a string' });
    }
    const onlinePlatform = typeof online_platform === 'string' ? online_platform.trim().slice(0, 100) : null;
    const externalOrderId = typeof external_order_id === 'string' ? external_order_id.trim().slice(0, 100) : null;
    const internalLabel = typeof internal_label === 'string' ? internal_label.trim().slice(0, 100) || null : null;

    const db = getDatabase();

    let deliveryChannelId = delivery_channel_id || null;
    let deliveryChannelName = delivery_channel_name || null;
    let commissionRate = 0;
    let channelType = 'in_house';
    if (deliveryChannelId) {
      const dChan = db.prepare('SELECT * FROM delivery_channels WHERE id = ?').get(deliveryChannelId) as { name?: string; commission_pct?: number; channel_type?: string } | undefined;
      if (dChan) {
        deliveryChannelName = dChan.name;
        commissionRate = Number(dChan.commission_pct) || 0;
        channelType = dChan.channel_type || '';
      }
    }

    try {
      validateOrderNotes(db, special_instructions);
      for (const item of items) {
        validateItemNotes(db, item.special_instructions);
        item.addons = resolveItemAddons(db, item.product_id, item.addons);
      }
    } catch (err: any) {
      return res.status(400).json({ error: err.message });
    }
    const result = withTxn(() => {
      if (idempotencyKey) {
        // Preserve exact replay for pre-user-scoped records whose creator is
        // unavailable. New records never use the `legacy` compatibility owner.
        const prior = db.prepare(`
          SELECT request_hash, response_json
          FROM order_idempotency
          WHERE (user_id = ? OR user_id = 'legacy') AND idempotency_key = ?
          ORDER BY CASE WHEN user_id = ? THEN 0 ELSE 1 END
          LIMIT 1
        `).get(idempotencyUserId, idempotencyKey, idempotencyUserId) as { request_hash: string; response_json: string } | undefined;
        if (prior) {
          if (prior.request_hash !== requestHash) {
            throw Object.assign(new Error('Idempotency-Key was already used for a different order request'), { statusCode: 409 });
          }
          try {
            const response = JSON.parse(prior.response_json);
            return { order: response.order, orderItems: response.order?.items || [], idempotentReplay: true };
          } catch {
            throw Object.assign(new Error('Stored order response is invalid'), { statusCode: 500 });
          }
        }
      }
      // Generate order number inside transaction to prevent race conditions
      let orderNumber = generateOrderNumber();

      // Get settings for tax calculation
      const settings: Record<string, string> = {};
      (db.prepare('SELECT key, value FROM settings').all() as Array<{ key: string; value: string }>).forEach((row) => {
        settings[row.key] = row.value;
      });

      const tenantInfo = {
        country: settings.country || '',
        business_type: settings.business_type || 'restaurant',
        state_code: settings.state_code || '',
        currency: getTenantCurrency(),
        taxes_enabled: settings.taxes_enabled === 'true',
      };
      const chargeCategories = getConfiguredChargeTaxCategories(tenantInfo.country);
      const chargeContext = {
        packaging_charge: pkgCharge,
        delivery_charge: delCharge,
        service_charge: serviceCharge,
        packaging_tax_category_id: chargeCategories.packaging?.categoryId || null,
        delivery_tax_category_id: chargeCategories.delivery?.categoryId || null,
        service_charge_tax_category_id: chargeCategories.service_charge?.categoryId || null,
      };

      const reservedCustomerId = type === 'dine_in' && table_id
        ? (db.prepare("SELECT reservation_customer_id FROM tables WHERE id = ? AND status = 'reserved'").get(table_id) as { reservation_customer_id: string | null } | undefined)?.reservation_customer_id || null
        : null;
      const orderCustomerId = customer_id || reservedCustomerId || null;

      const existingActiveOrder = type === 'dine_in' && table_id
        ? (db.prepare(`SELECT * FROM orders WHERE table_id = ? AND ${ACTIVE_ORDER_STATUS_SQL} LIMIT 1`).get(table_id) as { id: number; order_number: string } | undefined) ?? null
        : null;

      let orderId: number | string;
      if (existingActiveOrder) {
        orderId = existingActiveOrder.id;
        orderNumber = existingActiveOrder.order_number;
      } else {
        const businessDate = utcTodayDate();
        const tokenRow = db.prepare(`
          SELECT COALESCE(MAX(daily_token), 0) + 1 AS next_token
          FROM orders
          WHERE COALESCE(business_date, substr(created_at, 1, 10)) = ?
        `).get(businessDate) as { next_token: number } | undefined;
        const dailyToken = tokenRow?.next_token ?? 1;
        const initialOrderStatus = isScheduledFuture ? 'scheduled' : 'pending';
        const orderResult = db.prepare(`
          INSERT INTO orders (order_number, daily_token, business_date, scheduled_for, table_id, customer_id, user_id, type, guest_count, special_instructions,
            packaging_charge, delivery_charge, packaging_tax_category_id, delivery_tax_category_id,
            service_charge, service_charge_tax_category_id, online_platform, external_order_id, internal_label,
            delivery_channel_id, delivery_channel_name, aggregator_order_ref, aggregator_commission_rate, aggregator_commission_amount,
            courier_staff_id, courier_name, status, created_at, updated_at)
          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?, ?)
        `).run(orderNumber, dailyToken, businessDate, scheduledForIso, table_id || null, orderCustomerId, authenticatedUserId, type, guest_count || null,
          special_instructions || null, pkgCharge, delCharge,
          chargeContext.packaging_tax_category_id, chargeContext.delivery_tax_category_id,
          serviceCharge, chargeContext.service_charge_tax_category_id,
          onlinePlatform || null, externalOrderId || null, internalLabel,
          deliveryChannelId, deliveryChannelName, aggregator_order_ref || externalOrderId || null, commissionRate,
          courier_staff_id || null, courier_name || null, initialOrderStatus, now(), now());
        orderId = Number(orderResult.lastInsertRowid);
      }

      let subtotal = 0;
      let totalTax = 0;
      let exclusiveTax = 0;
      const allTaxBreakdowns: any[] = [];
      const allTaxSnapshots: (string | null)[] = [];
      const customer = orderCustomerId
        ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(orderCustomerId) as Parameters<typeof calculateConfiguredChargeTaxes>[2]) ?? null
        : null;

      const insertItem = db.prepare(`
        INSERT INTO order_items (order_id, product_id, product_name, product_sku, unit_price, quantity, inventory_deducted_quantity, inventory_product_id,
          subtotal, tax_amount, tax_breakdown, tax_snapshot, tax_type, discount_amount, total, variant_selection,
          modifier_selection, special_instructions, recipe_snapshot, skip_kitchen, status, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      `);
      let hasKitchenItems = false;

      for (const item of items) {
        const product = db.prepare('SELECT * FROM products WHERE id = ?').get(item.product_id) as ProductRow | undefined;
        if (!product) {
          throw Object.assign(new Error(`Product ${item.product_id} not found`), { statusCode: 400 });
        }

        const originalUnitPrice = parseFloat(String(product.price));
        const hasPriceOverride = (item.override_price !== undefined && item.override_price !== null) ||
                                 (item.override_unit_price !== undefined && item.override_unit_price !== null);
        const unitPrice = hasPriceOverride
          ? Math.max(0, Number(item.override_price ?? item.override_unit_price))
          : originalUnitPrice;
        const quantity = item.quantity;
        // Item discounts are applied via dedicated discount routes, not creation.
        const itemDiscount = 0;

        // Validate quantity and price
        validateProductQuantity(product, quantity);
        const useBom = hasUnifiedBomHeader(db, product.id);
        const deduction = useBom ? null : resolveInventoryDeduction(product, quantity);
        if (unitPrice < 0 || !Number.isFinite(unitPrice)) {
          throw Object.assign(new Error(`Invalid price for ${product.name}: must be a non-negative number`), { statusCode: 400 });
        }

        const itemCreatedAt = now();
        if (hasPriceOverride) {
          const delta = (unitPrice - originalUnitPrice) * quantity;
          const openSession = getOpenSession(db);
          db.prepare(`
            INSERT INTO price_override_logs (
              id, order_id, order_number, product_id, product_name, original_unit_price, override_unit_price,
              quantity, price_delta_total, reason, approved_by, cash_session_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
          `).run(
            randomUUID(),
            String(orderId),
            orderNumber,
            product.id,
            product.name,
            originalUnitPrice,
            unitPrice,
            quantity,
            delta,
            item.override_reason || item.reason || 'Manager Override',
            item.override_approved_by || authenticatedUserId,
            openSession?.id ? String(openSession.id) : null,
            itemCreatedAt
          );

          if (unitPrice < originalUnitPrice) {
            logPosAnomaly(db, {
              event_type: 'price_override_down',
              severity: 'medium',
              risk_points: 10,
              order_id: String(orderId),
              order_number: orderNumber,
              actor_user_id: authenticatedUserId,
              actor_user_name: req.user?.name || req.user?.username || 'Staff',
              actor_role: req.user?.role || 'cashier',
              item_name: product.name,
              quantity,
              amount_impact: (originalUnitPrice - unitPrice) * quantity,
              reason: item.override_reason || item.reason || 'Downward Price Override',
            });
          }
        }

        let itemSubtotal = unitPrice * quantity;
        if (item.addons && Array.isArray(item.addons)) {
          for (const addon of item.addons) {
            if (!addon) continue;
            if (addon.quantity !== undefined) {
              if (typeof addon.quantity !== 'number' || !Number.isInteger(addon.quantity) || addon.quantity <= 0) {
                throw new Error(`Invalid add-on quantity for ${addon.name || 'addon'}: must be a positive integer`);
              }
            }
            const addonQty = addon.quantity || 1;
            itemSubtotal += (addon.price || 0) * addonQty * quantity;
          }
        }
        itemSubtotal = Math.max(0, itemSubtotal - itemDiscount);

        const taxResult = calculateItemTax(tenantInfo, product, itemSubtotal, customer);

        totalTax += taxResult.tax_amount;
        if (taxResult.tax_type !== 'inclusive') {
          exclusiveTax += taxResult.tax_amount;
        }
        if (taxResult.tax_breakdown) {
          allTaxBreakdowns.push(taxResult.tax_breakdown);
        }
        const itemTaxSnapshotJson = taxResult.tax_snapshot ? JSON.stringify(taxResult.tax_snapshot) : null;
        allTaxSnapshots.push(itemTaxSnapshotJson);

        const itemTotal = itemSubtotal + (taxResult.tax_type === 'inclusive' ? 0 : taxResult.tax_amount);
        subtotal += itemSubtotal;

        const skipKitchen = item.skip_kitchen !== undefined
          ? (item.skip_kitchen ? 1 : 0)
          : (Number((product as ProductRow & { skip_kitchen?: number | boolean }).skip_kitchen) === 1 ? 1 : 0);
        if (!skipKitchen) hasKitchenItems = true;
        const itemStatus = skipKitchen ? 'served' : (isScheduledFuture ? 'scheduled' : 'pending');

        const insertItemResult = insertItem.run(
          orderId, product.id, product.name, product.sku, unitPrice, quantity,
          deduction ? deduction.deductedQuantity : 0, deduction ? deduction.productId : null,
          itemSubtotal, taxResult.tax_amount, JSON.stringify(taxResult.tax_breakdown), itemTaxSnapshotJson,
          taxResult.tax_type, itemDiscount, itemTotal,
          JSON.stringify(item.variant_selection || null),
          JSON.stringify(item.modifier_selection || null),
          item.special_instructions || null,
          null,
          skipKitchen,
          itemStatus,
          itemCreatedAt, itemCreatedAt
        );
        insertOrderItemAddons(db, insertItemResult.lastInsertRowid, item.addons, itemCreatedAt);

        const variantId = item.variant_id || item.variant_selection?.id || item.variant_selection?.variant_id || null;
        const addonIds = (item.addons || []).map((a: { addon_id?: string | number; id?: string | number }) => a.addon_id || a.id).filter(Boolean);
        if (useBom) {
          depleteBomForOrderItem(db, {
            productId: product.id,
            variantId,
            addonIds,
            orderItemId: Number(insertItemResult.lastInsertRowid),
            quantity,
            orderId: String(orderId),
            orderNumber,
            actorUserId: authenticatedUserId,
            createdAt: itemCreatedAt,
          });
        } else if (deduction) {
          adjustProductStock(
            db,
            deduction.productId,
            -deduction.deductedQuantity,
            `POS Order #${orderNumber}`,
            'order_item',
            String(insertItemResult.lastInsertRowid),
            authenticatedUserId
          );
        }
      }

      const chargeTaxes = calculateConfiguredChargeTaxes(tenantInfo, chargeContext, customer);
      const currency = getTenantCurrency();
      const decimals = getCurrencyFractionDigits(currency);
      const minorFactor = getCurrencyMinorUnitFactor(currency);
      const taxRollup = combineItemAndChargeTaxes({
        itemTaxAmount: totalTax,
        itemExclusiveTaxAmount: exclusiveTax,
        itemBreakdowns: allTaxBreakdowns,
        itemSnapshots: allTaxSnapshots,
        itemTaxRatio: 1,
        chargeTaxes,
        minorFactor,
      });
      const preRoundTotal = subtotal + taxRollup.exclusiveTaxAmount
        + delCharge + pkgCharge + serviceCharge;
      const total = Number(preRoundTotal.toFixed(decimals));
      const roundOff = 0;
      const commissionAmount = commissionRate > 0 ? Number(((total * commissionRate) / 100).toFixed(2)) : 0;

      if (existingActiveOrder) {
        recalculateAndPersistOrder(db, orderId);
      } else {
        const nextStatus = isScheduledFuture ? 'scheduled' : (!hasKitchenItems ? 'ready' : 'pending');
        db.prepare(`
          UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, total = ?,
            round_off = ?, aggregator_commission_amount = ?, status = ?, updated_at = ? WHERE id = ?
        `).run(
          subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns),
          taxRollup.snapshotJson, total, roundOff, commissionAmount, nextStatus, now(), orderId,
        );
      }

      if (table_id && type === 'dine_in') {
        db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?").run(now(), table_id);
      }

      let order = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId)) as OrderRow;

      // Handle delivery aggregator direct settlement or explicit payment
      let effectivePayments = body.payments;
      let effectivePaymentMethod = body.payment_method;
      if (channelType === 'aggregator' && deliveryChannelName && !effectivePayments && !effectivePaymentMethod) {
        effectivePaymentMethod = 'aggregator:' + deliveryChannelName;
      }

      if (effectivePayments || effectivePaymentMethod) {
        const generated = getOrCreateBillForOrder(db, orderId);
        if (generated?.id) {
          let directPayments: any[] = [];
          if (Array.isArray(effectivePayments)) {
            directPayments = effectivePayments;
          } else {
            directPayments = [{
              method: effectivePaymentMethod,
              payment_method_id: body.payment_method_id ?? body.method_id,
              method_name: body.payment_method_name ?? body.method_name ?? effectivePaymentMethod,
              amount: body.paid_amount ?? order.total,
              tendered: body.tendered ?? body.paid_amount ?? order.total,
              change: body.change ?? 0,
            }];
          }
          applyPaymentBatch(db, String(generated.id), directPayments, customer_id, true);
          order = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId)) as OrderRow;
        }
      }
      const orderItems = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(orderId).map(parseItemJson) as OrderItemRow[]);
      const response = { order: Object.assign({}, order, { items: orderItems }) };
      if (idempotencyKey && requestHash) {
        db.prepare('INSERT INTO order_idempotency (user_id, idempotency_key, request_hash, response_json, created_at) VALUES (?, ?, ?, ?, ?)')
          .run(idempotencyUserId, idempotencyKey, requestHash, JSON.stringify(response), now());
      }
      return { order, orderItems, idempotentReplay: false, shouldNotifyKds: !isScheduledFuture && (hasKitchenItems || Boolean(existingActiveOrder)) };
    });

    if (!result.idempotentReplay) {
      if (result.shouldNotifyKds) {
        notifyKdsUpdate();
      }
      notifyOrderUpdated();
      broadcastWsEvent('orders_updated', { order: result.order });
      if (result.order.table_id) {
        broadcastWsEvent('tables_updated', { table_id: result.order.table_id });
      }
      cloudSync.recordOrderChanged(result.order.id, 'order.created');

      if (result.order.customer_id) {
        try {
          syncCustomerTagCounts(db, result.order.customer_id, items);
        } catch (err) {
          console.error('[Orders] Tag sync failed:', err);
        }
      }

      if (body.payments || body.payment_method || body.method) {
        try {
          const { sendAutoCheckoutReceipt } = require('../services/whatsapp-winback');
          void sendAutoCheckoutReceipt(result.order.id).catch(() => {});
        } catch {}
      }
    }

    res.status(result.idempotentReplay ? 200 : 201).json({ order: Object.assign({}, result.order, { items: result.orderItems }) });
  } catch (error: any) {
    const statusCode = error.statusCode || 500;
    if (statusCode >= 500) {
      console.error('[Orders] Create error:', error.name ?? 'Error', error.message, error.stack);
    }
    reportOrderCreateFailure(
      statusCode,
      Array.isArray(req.body?.items) ? req.body.items.length : 0,
      error.message === 'Insufficient stock' ? 'inventory_validation' : 'order_insert',
    );
    res.status(statusCode).json({ error: error.statusCode ? error.message : 'Internal server error' });
  }
});

router.post('/:id/items', orderWriteRateLimit, requirePermission('orders.create'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    requireConfirmedIdentity(req);
    requireOpenSessionForOrder(db, req);
    const body = req.body || {};
    const { items, special_instructions } = body;
    const idempotencyKey = orderIdempotencyKey(req);
    const idempotencyUserId = String(req.user?.userId || '');
    const requestHash = idempotencyKey
      ? createHash('sha256').update(JSON.stringify({ order_id: req.params.id, items, special_instructions })).digest('hex')
      : null;

    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }

    // Return stored idempotent replay if already processed.
    if (idempotencyKey && requestHash) {
      const replayResponse = getStoredOrderReplay(db, idempotencyUserId, idempotencyKey, requestHash);
      if (replayResponse) return res.json(replayResponse);
    }

    if (!Array.isArray(items) || items.length === 0) {
      return res.status(400).json({ error: 'At least one item is required' });
    }
    if (items.length > MAX_ORDER_ITEMS) {
      return res.status(400).json({ error: `A maximum of ${MAX_ORDER_ITEMS} items is allowed per request` });
    }

    // Get settings
    const settings: Record<string, string> = {};
    (db.prepare('SELECT key, value FROM settings').all() as Array<{ key: string; value: string }>).forEach((row) => {
      settings[row.key] = row.value;
    });

    const tenantInfo = {
      country: settings.country || '',
      business_type: settings.business_type || 'restaurant',
      state_code: settings.state_code || '',
      currency: getTenantCurrency(),
      taxes_enabled: settings.taxes_enabled === 'true',
    };

    const result = withTxn(() => {
      // Re-fetch and re-validate order state inside transaction to prevent concurrency races.
      const currentOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as (OrderRow & { status: string; discount_type?: string | null; discount_value?: number | null }) | undefined;
      if (!currentOrder) {
        throw Object.assign(new Error('Order not found'), { statusCode: 404 });
      }

      // Re-check idempotency under transaction lock.
      if (idempotencyKey && requestHash) {
        const replayResponse = getStoredOrderReplay(db, idempotencyUserId, idempotencyKey, requestHash);
        if (replayResponse) return { replayResponse };
      }

      if (db.prepare('SELECT 1 FROM bills WHERE order_id = ? AND split_group_id IS NOT NULL LIMIT 1').get(req.params.id)) {
        throw Object.assign(new Error('Items cannot be changed after a check has been split'), { statusCode: 409 });
      }
      const paidBill = db.prepare("SELECT 1 FROM bills WHERE order_id = ? AND payment_status = 'paid' LIMIT 1").get(req.params.id);
      if (currentOrder.status === 'cancelled' || (currentOrder.status === 'completed' && paidBill)) {
        throw Object.assign(new Error('Cannot add items to a completed or cancelled order'), { statusCode: 400 });
      }
      if (currentOrder.status === 'completed' && !paidBill) {
        db.prepare("UPDATE orders SET status = 'pending', updated_at = ? WHERE id = ?").run(now(), req.params.id);
        currentOrder.status = 'pending';
      }
      const refundedBill = db.prepare(
        `SELECT 1 FROM bills WHERE order_id = ? AND payment_status IN ('refunded', 'partially_refunded') LIMIT 1`,
      ).get(req.params.id);
      if (refundedBill) {
        throw Object.assign(new Error('Cannot add items to a refunded order'), { statusCode: 409 });
      }

      try {
        for (const item of items) {
          validateItemNotes(db, item.special_instructions);
          item.addons = resolveItemAddons(db, item.product_id, item.addons);
        }
        if (special_instructions !== undefined) {
          validateOrderNotes(db, special_instructions);
        }
      } catch (err: unknown) {
        throw Object.assign(new Error(err instanceof Error ? err.message : 'Invalid order item'), { statusCode: 400 });
      }

      const customer = currentOrder.customer_id
        ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(currentOrder.customer_id) as Parameters<typeof calculateItemTax>[3]) ?? null
        : null;

      const insertItem = db.prepare(`
        INSERT INTO order_items (order_id, product_id, product_name, product_sku, unit_price, quantity, inventory_deducted_quantity, inventory_product_id,
          subtotal, tax_amount, tax_breakdown, tax_snapshot, tax_type, discount_amount, total, variant_selection,
          modifier_selection, special_instructions, recipe_snapshot, skip_kitchen, status, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      `);

      const insertedItemIds: (number | bigint)[] = [];
      for (const item of items) {
        const product = db.prepare('SELECT * FROM products WHERE id = ?').get(item.product_id) as ProductRow | undefined;
        if (!product) {
          throw Object.assign(new Error(`Product ${item.product_id} not found`), { statusCode: 400 });
        }
        const unitPrice = parseFloat(String(product.price));
        const quantity = item.quantity;
        // Item discounts are applied via dedicated discount routes, not creation.
        const itemDiscount = 0;

        // Validate quantity and price
        validateProductQuantity(product, quantity);
        const useBom = hasUnifiedBomHeader(db, product.id);
        const deduction = useBom ? null : resolveInventoryDeduction(product, quantity);
        if (unitPrice < 0 || !Number.isFinite(unitPrice)) {
          throw Object.assign(new Error(`Invalid price for ${product.name}: must be a non-negative number`), { statusCode: 400 });
        }

        let itemSubtotal = unitPrice * quantity;
        if (item.addons && Array.isArray(item.addons)) {
          for (const addon of item.addons) {
            if (!addon) continue;
            if (addon.quantity !== undefined) {
              if (typeof addon.quantity !== 'number' || !Number.isInteger(addon.quantity) || addon.quantity <= 0) {
                throw new Error(`Invalid add-on quantity for ${addon.name || 'addon'}: must be a positive integer`);
              }
            }
            const addonQty = addon.quantity || 1;
            itemSubtotal += (addon.price || 0) * addonQty * quantity;
          }
        }
        itemSubtotal = Math.max(0, itemSubtotal - itemDiscount);

        const taxResult = calculateItemTax(tenantInfo, product, itemSubtotal, customer);
        const itemTotal = itemSubtotal + (taxResult.tax_type === 'inclusive' ? 0 : taxResult.tax_amount);
        const itemTaxSnapshotJson = taxResult.tax_snapshot ? JSON.stringify(taxResult.tax_snapshot) : null;

        const itemCreatedAt = now();
        const itemSkipKitchen = item.skip_kitchen !== undefined
          ? (item.skip_kitchen ? 1 : 0)
          : (Number((product as ProductRow & { skip_kitchen?: number | boolean }).skip_kitchen) === 1 ? 1 : 0);
        const itemStatus = itemSkipKitchen ? 'served' : (currentOrder.status === 'scheduled' ? 'scheduled' : 'pending');

        const insertItemResult = insertItem.run(
          req.params.id, product.id, product.name, product.sku, unitPrice, quantity,
          deduction ? deduction.deductedQuantity : 0, deduction ? deduction.productId : null,
          itemSubtotal, taxResult.tax_amount, JSON.stringify(taxResult.tax_breakdown), itemTaxSnapshotJson,
          taxResult.tax_type, itemDiscount, itemTotal,
          JSON.stringify(item.variant_selection || null),
          JSON.stringify(item.modifier_selection || null),
          item.special_instructions || null,
          null,
          itemSkipKitchen,
          itemStatus,
          itemCreatedAt, itemCreatedAt
        );
        insertOrderItemAddons(db, insertItemResult.lastInsertRowid, item.addons, itemCreatedAt);
        insertedItemIds.push(insertItemResult.lastInsertRowid);

        const variantId = item.variant_id || item.variant_selection?.id || item.variant_selection?.variant_id || null;
        const addonIds = (item.addons || []).map((a: { addon_id?: string | number; id?: string | number }) => a.addon_id || a.id).filter(Boolean);
        if (useBom) {
          depleteBomForOrderItem(db, {
            productId: product.id,
            variantId,
            addonIds,
            orderItemId: Number(insertItemResult.lastInsertRowid),
            quantity: item.quantity,
            orderId: String(req.params.id),
            orderNumber: currentOrder.order_number,
            actorUserId: idempotencyUserId,
            createdAt: itemCreatedAt,
          });
        } else if (deduction) {
          adjustProductStock(db, {
            productId: deduction.productId,
            quantityDelta: -deduction.deductedQuantity,
            movementType: 'sale',
            referenceType: 'order_item',
            referenceId: String(insertItemResult.lastInsertRowid),
            actorUserId: idempotencyUserId,
            createdAt: itemCreatedAt,
          });
        }
      }

      // BUG #3 FIX: Filter out terminal items from total recalculation.
      const totals = calculateOrderTotals(db, req.params.id as string);
      const { subtotal } = totals;

      // BUG #12 FIX: Preserve order-level discount (scale percentage proportionally)
      const currency = getTenantCurrency();
      const decimals = getCurrencyFractionDigits(currency);
      const existingDiscountAmount = currentOrder.discount_amount || 0;
      let newDiscountAmount = existingDiscountAmount;
      if (existingDiscountAmount > 0 && currentOrder.subtotal > 0) {
        if (currentOrder.discount_type === 'percentage') {
          const pct = Number(currentOrder.discount_value || 0);
          newDiscountAmount = Number((subtotal * pct / 100).toFixed(decimals));
        }
        // amount type: keep same value
      }

      const { taxRollup, total, roundOff } = recomputeOrderTotals({
        tenantInfo,
        chargeContext: currentOrder,
        customer,
        totals,
        discountAmount: newDiscountAmount,
        taxScaling: 'when-discounted',
      });

      // Update order totals and optionally update order-level notes
      if (special_instructions !== undefined) {
        db.prepare(`
          UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?, special_instructions = ?, updated_at = ? WHERE id = ?
        `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, special_instructions || null, now(), req.params.id);
      } else {
        db.prepare(`
          UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?, updated_at = ? WHERE id = ?
        `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, now(), req.params.id);
      }

      if (currentOrder.status === 'served') {
        db.prepare("UPDATE orders SET status = 'pending', updated_at = ? WHERE id = ?").run(now(), req.params.id);
        if (currentOrder.table_id) {
          db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?").run(now(), currentOrder.table_id);
        }
      }

      // BUG #4 FIX: Sync bill if it exists (add-items didn't update the bill)
      const existingBill = db.prepare("SELECT * FROM bills WHERE order_id = ? AND payment_status != 'paid'").get(req.params.id) as { id: number; paid_amount?: number } | undefined;
      if (existingBill) {
        const pack = getActiveCountryPack(tenantInfo.country);
        const { total: billTotal, adjustment: billRoundOff } = applyPayableRounding(total, pack, currency);
        const newBillBalance = Math.max(0, billTotal - (existingBill.paid_amount || 0));
        db.prepare(`UPDATE bills SET subtotal = ?, total = ?, balance = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, service_charge = ?, round_off = ?, updated_at = ? WHERE id = ?`)
          .run(subtotal, billTotal, newBillBalance, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, currentOrder.service_charge || 0, billRoundOff, now(), existingBill.id);
      }

      recordOrderAudit(db, { orderId: req.params.id as string, actorUserId: idempotencyUserId, action: 'items_added', details: { item_ids: insertedItemIds } });

      const updatedOrder = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id)) as OrderRow;
      const updatedItems = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(req.params.id).map(parseItemJson) as OrderItemRow[]);
      const response = { order: Object.assign({}, updatedOrder, { items: updatedItems }) };
      if (idempotencyKey && requestHash) {
        db.prepare('INSERT INTO order_idempotency (user_id, idempotency_key, request_hash, response_json, created_at) VALUES (?, ?, ?, ?, ?)')
          .run(idempotencyUserId, idempotencyKey, requestHash, JSON.stringify(response), now());
      }
      return { updatedOrder, updatedItems, replayResponse: null };
    });

    if (result.replayResponse) return res.json(result.replayResponse);
    cloudSync.recordOrderChanged(req.params.id as string, 'order.updated');
    notifyKdsUpdate();

    res.json({ order: Object.assign({}, result.updatedOrder, { items: result.updatedItems }) });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

router.post('/:id/checkout-prepaid', orderWriteRateLimit, requirePermission('orders.create'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    requireConfirmedIdentity(req);
    const orderId = String(req.params.id);
    const { payments, customer_id } = req.body || {};
    const userId = String(req.user?.userId || 'unknown');
    const idempotencyKey = orderIdempotencyKey(req);
    const requestHash = idempotencyKey
      ? createHash('sha256').update(JSON.stringify({ order_id: orderId, payments, customer_id })).digest('hex')
      : undefined;

    const result = withTxn(() => {
      const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow | undefined;
      if (!order) {
        throw Object.assign(new Error('Order not found'), { statusCode: 404 });
      }
      const bill = getOrCreateBillForOrder(db, orderId);
      const normalizedPayments = Array.isArray(payments) ? payments : [];
      const payResult = applyPaymentBatch(
        db,
        String(bill.id),
        normalizedPayments,
        customer_id,
        false,
        idempotencyKey,
        requestHash,
        userId
      );
      const updatedOrder = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId)) as OrderRow;
      const orderItems = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(orderId).map(parseItemJson) as OrderItemRow[]);
      return {
        ...payResult,
        order: { ...updatedOrder, items: orderItems },
      };
    });

    notifyKdsUpdate();
    notifyOrderUpdated();
    broadcastWsEvent('orders_updated', { order: result.order });

    res.json(result);
  } catch (error: any) {
    const statusCode = error.statusCode || 500;
    res.status(statusCode).json({ error: error.message || 'Failed to complete prepaid checkout' });
  }
});

router.patch('/:id/status', orderWriteRateLimit, requirePermission('orders.status.update'), (req: Request, res: Response) => {
  try {
    const { status, reason, override_pin, free_table } = req.body;

    if (!status) {
      return res.status(400).json({ error: 'Status is required' });
    }

    const validStatuses = ['preparing', 'ready', 'served', 'completed', 'cancelled'];
    if (!validStatuses.includes(status)) {
      return res.status(400).json({ error: `Invalid status. Use: ${validStatuses.join(', ')}` });
    }

    // reason is optional for cancellation

    const db = getDatabase();
    // Validate order existence before beginning authoritative transaction.
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id);
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }

    const nowStr = now();

    const { updatedOrder, orderItems, table, changed } = withTxn(() => {
      const currentOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow & { status: string; pre_bill_print_count?: number } | undefined;
      if (!currentOrder) {
        throw Object.assign(new Error('Order not found'), { statusCode: 404 });
      }

      const authUser = req.user;
      if (!authUser?.userId || !hasPermission(authUser.userId, 'orders.status.update')) {
        throw Object.assign(new Error('Insufficient permissions'), { statusCode: 403 });
      }

      if (currentOrder.status === status) {
        // Idempotent same-state request for order
        const items = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(req.params.id).map(parseItemJson) as OrderItemRow[]);
        const tableRow = currentOrder.table_id ? db.prepare('SELECT * FROM tables WHERE id = ?').get(currentOrder.table_id) as { number?: string | number; [key: string]: unknown } | undefined : null;
        const tableObj = tableRow ? { ...tableRow, name: tableRow.number } : null;
        return { updatedOrder: parseRowJson(currentOrder), orderItems: items, table: tableObj, changed: false };
      }

      const VALID_TRANSITIONS: Record<string, string[]> = {
        open: ['pending', 'preparing', 'ready', 'served', 'completed', 'cancelled'],
        pending: ['preparing', 'ready', 'served', 'completed', 'cancelled'],
        preparing: ['ready', 'served', 'completed', 'cancelled'],
        ready: ['served', 'completed', 'cancelled'],
        served: ['completed', 'cancelled', 'pending', 'preparing', 'ready'],
        completed: [],
        cancelled: [],
      };

      const allowedTargets = VALID_TRANSITIONS[currentOrder.status] || [];
      if (!allowedTargets.includes(status)) {
        throw Object.assign(new Error(`Cannot transition order status from '${currentOrder.status}' to '${status}'`), { statusCode: 400 });
      }

      // Cancellation authorization is based on the same transaction-local
      // order and item snapshot that will be mutated below.
      const hasItemsInProgress = db.prepare(`
        SELECT 1 FROM order_items
        WHERE order_id = ? AND status IN ('preparing', 'ready', 'served', 'completed')
        LIMIT 1
      `).get(req.params.id) !== undefined;
      const statusOrder = ['pending', 'preparing', 'ready', 'served', 'completed'];
      const currentStatusIndex = statusOrder.indexOf(currentOrder.status);
      const requiresOverride = (currentStatusIndex > 0 || hasItemsInProgress) && status === 'cancelled';

      let approvedByUserId: string | undefined;
      if (requiresOverride) {
        if (!override_pin) {
          throw Object.assign(new Error('Manager PIN required to cancel order in progress'), { statusCode: 400 });
        }

        const clientIp = req.ip || req.socket.remoteAddress || 'unknown';
        // Rate-limit cancellation attempts per client.
        const rateLimitKey = `pin:${clientIp}:order-cancel`;
        if (!checkPinRateLimit(rateLimitKey)) {
          throw Object.assign(new Error('Too many PIN attempts. Try again in 15 minutes.'), { statusCode: 429 });
        }

        const user = (db.prepare('SELECT * FROM users WHERE is_active = 1 AND pin_hash IS NOT NULL').all() as UserPinRow[])
          .find((candidate) => hasRole(candidate.role, ROLE_ACCESS.ownerManager) && hasPermission(String(candidate.id), 'orders.item.cancel') && verifyPin(candidate.pin_hash, override_pin));

        if (!user) {
          recordFailedPinAttempt(rateLimitKey);
          throw Object.assign(new Error('Invalid manager PIN'), { statusCode: 403 });
        }
        resetPinRateLimit(rateLimitKey);
        approvedByUserId = String(user.id);
      }

      switch (status) {
        case 'pending':
          db.prepare('UPDATE orders SET status = ?, updated_at = ? WHERE id = ?')
            .run(status, nowStr, req.params.id);
          if (currentOrder.table_id) {
            db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?")
              .run(nowStr, currentOrder.table_id);
          }
          break;

        case 'preparing':
          db.prepare('UPDATE orders SET status = ?, cooking_started_at = ?, updated_at = ? WHERE id = ?')
            .run(status, nowStr, nowStr, req.params.id);
          if (currentOrder.table_id) {
            db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?")
              .run(nowStr, currentOrder.table_id);
          }
          break;

        case 'ready':
          db.prepare('UPDATE orders SET status = ?, ready_at = ?, updated_at = ? WHERE id = ?')
            .run(status, nowStr, nowStr, req.params.id);
          if (currentOrder.table_id) {
            db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?")
              .run(nowStr, currentOrder.table_id);
          }
          break;

        case 'served':
          db.prepare('UPDATE orders SET status = ?, served_at = COALESCE(served_at, ?), updated_at = ? WHERE id = ?')
            .run(status, nowStr, nowStr, req.params.id);
          db.prepare(`
            UPDATE order_items SET status = 'served', updated_at = ?
            WHERE order_id = ? AND status IN ('pending', 'preparing', 'ready')
          `).run(nowStr, req.params.id);
          if (currentOrder.table_id) {
            db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?")
              .run(nowStr, currentOrder.table_id);
          }
          break;

        case 'completed': {
          const bill = db.prepare("SELECT payment_status, balance, total FROM bills WHERE order_id = ? ORDER BY id DESC LIMIT 1").get(req.params.id) as { payment_status?: string; balance?: number; total?: number } | undefined;
          const isPaid = bill && (bill.payment_status === 'paid' || (Number(bill.balance) <= 0 && Number(bill.total) > 0));
          if (!isPaid) {
            // Unpaid orders must NOT be marked completed! Transition to 'served' and keep table occupied.
            db.prepare('UPDATE orders SET status = ?, served_at = COALESCE(served_at, ?), updated_at = ? WHERE id = ?')
              .run('served', nowStr, nowStr, req.params.id);
            db.prepare(`
              UPDATE order_items SET status = 'served', updated_at = ?
              WHERE order_id = ? AND status IN ('pending', 'preparing', 'ready')
            `).run(nowStr, req.params.id);
            if (currentOrder.table_id) {
              db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?")
                .run(nowStr, currentOrder.table_id);
            }
          } else {
            db.prepare('UPDATE orders SET status = ?, completed_at = ?, updated_at = ? WHERE id = ?')
              .run('completed', nowStr, nowStr, req.params.id);
            db.prepare(`
              UPDATE order_items SET status = 'served', updated_at = ?
              WHERE order_id = ? AND status IN ('pending', 'preparing', 'ready')
            `).run(nowStr, req.params.id);
            if (currentOrder.table_id) {
              db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?")
                .run(nowStr, currentOrder.table_id);
            }
          }
          break;
        }

        case 'cancelled': {
          if ((currentOrder.pre_bill_print_count ?? 0) > 0) {
            logPosAnomaly(db, {
              event_type: 'post_print_order_cancelled',
              severity: 'critical',
              risk_points: 25,
              order_id: String(currentOrder.id),
              order_number: currentOrder.order_number,
              actor_user_id: String(authUser.userId || ''),
              actor_user_name: authUser.name || authUser.username,
              actor_role: authUser.role,
              amount_impact: currentOrder.total,
              reason: reason || 'Order cancelled after pre-bill print',
            });
          }

          // Select only items eligible for restocking (exclude already cancelled, voided, or accounting adjustments)
          const eligibleItems = db.prepare(`
            SELECT * FROM order_items
            WHERE order_id = ? AND status NOT IN ('cancelled', 'voided', 'void_adjustment', 'refunded')
          `).all(req.params.id) as Array<OrderItemRow & { inventory_product_id?: string | null; inventory_deducted_quantity?: number; updated_at?: string }>;

          for (const item of eligibleItems) {
            const restoreProductId = item.inventory_product_id || item.product_id;
            const product = db.prepare('SELECT * FROM products WHERE id = ?').get(restoreProductId) as ProductRow | undefined;
            const useBom = Boolean(product) && hasUnifiedBomHeader(db, String(product!.id));
            if (useBom && product) {
              restoreBomForOrderItem(db, {
                productId: String(product.id),
                quantity: Number(item.quantity),
                orderId: String(req.params.id),
                orderItemId: item.id,
                actorUserId: String(authUser.userId || ''),
                waste: false,
              });
            } else if (product && (item.inventory_deducted_quantity ?? 0) > 0) {
              adjustProductStock(db, {
                productId: product.id,
                quantityDelta: item.inventory_deducted_quantity!,
                movementType: 'cancel_restore',
                referenceType: 'order_item',
                referenceId: `${item.id}:${item.updated_at}`,
                reason: reason || 'Order cancelled',
                actorUserId: String(authUser.userId || ''),
              });
            }
          }

          db.prepare(`
            UPDATE order_items SET status = 'cancelled', updated_at = ?
            WHERE order_id = ? AND status NOT IN ('cancelled', 'voided', 'void_adjustment', 'refunded')
          `).run(nowStr, req.params.id);

          db.prepare('UPDATE orders SET status = ?, cancelled_at = ?, cancellation_reason = ?, updated_at = ? WHERE id = ?')
            .run(status, nowStr, reason, nowStr, req.params.id);
          // Only free table if explicitly requested (default: true for backward compatibility)
          if (currentOrder.table_id && free_table !== false) {
            db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?")
              .run(nowStr, currentOrder.table_id);
          }
          break;
        }
      }

      recordOrderAudit(db, {
        orderId: req.params.id as string,
        actorUserId: authUser.userId,
        action: 'status_changed',
        details: { from: currentOrder.status, to: status, ...(approvedByUserId && { approved_by: approvedByUserId }) },
      });

      const updatedOrder = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id)) as OrderRow;
      const orderItems = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(req.params.id).map(parseItemJson) as OrderItemRow[]);
      const tableRow2 = updatedOrder.table_id ? db.prepare('SELECT * FROM tables WHERE id = ?').get(updatedOrder.table_id) as { number?: string | number; [key: string]: unknown } | undefined : null;
      const table = tableRow2 ? { ...tableRow2, name: tableRow2.number } : null;
      return { updatedOrder, orderItems, table, changed: true };
    });

    if (changed) {
      cloudSync.recordOrderChanged(req.params.id as string, `order.${status}`);
      notifyKdsUpdate();
    }

    res.json({ order: Object.assign({}, updatedOrder, { items: orderItems, table }) });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

router.patch('/:id/customer', orderWriteRateLimit, requirePermission('orders.customer.update'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }

    const { customer_id } = req.body;

    // Validate customer exists if providing one
    if (customer_id) {
      const customer = db.prepare('SELECT * FROM customers WHERE id = ?').get(customer_id);
      if (!customer) {
        return res.status(404).json({ error: 'Customer not found' });
      }
    }

    const nowStr = now();
    const updatedOrder = withTxn(() => {
      db.prepare('UPDATE orders SET customer_id = ?, updated_at = ? WHERE id = ?')
        .run(customer_id || null, nowStr, req.params.id);

      // Keep every unpaid guest check attached to the same customer.
      db.prepare("UPDATE bills SET customer_id = ?, updated_at = ? WHERE order_id = ? AND payment_status != 'paid'")
        .run(customer_id || null, nowStr, req.params.id);

      return parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id)) as OrderRow;
    });

    const customer = updatedOrder.customer_id
      ? db.prepare('SELECT * FROM customers WHERE id = ?').get(updatedOrder.customer_id)
      : null;

    cloudSync.recordOrderChanged(req.params.id as string, 'order.updated');
    notifyOrderUpdated();

    res.json({ order: { ...updatedOrder, customer } });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(500).json({ error: "Internal server error" });
  }
});

router.patch('/:id/convert-to-takeaway', orderWriteRateLimit, requirePermission('orders.create'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const nowStr = now();

    withTxn(() => {
      const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
      if (!order) {
        throw Object.assign(new Error('Order not found'), { statusCode: 404 });
      }
      if (order.type !== 'dine_in') {
        throw Object.assign(new Error('Only dine-in orders can be converted to takeaway'), { statusCode: 400 });
      }
      if (['completed', 'cancelled'].includes(order.status || '')) {
        throw Object.assign(new Error('Cannot convert a completed or cancelled order'), { statusCode: 400 });
      }
      if (db.prepare('SELECT 1 FROM bills WHERE order_id = ? AND split_group_id IS NOT NULL LIMIT 1').get(req.params.id)) {
        throw Object.assign(new Error('A split dine-in check cannot be converted to takeaway'), { statusCode: 409 });
      }

      db.prepare("UPDATE orders SET type = 'takeaway', table_id = NULL, updated_at = ? WHERE id = ?")
        .run(nowStr, req.params.id);

      if (order.table_id) {
        db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?")
          .run(nowStr, order.table_id);
      }
      return order.table_id;
    });

    const updatedOrder = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id)) as OrderRow;
    const orderItems = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(req.params.id).map(parseItemJson) as OrderItemRow[]);

    cloudSync.recordOrderChanged(req.params.id as string, 'order.type_changed');
    notifyKdsUpdate();

    res.json({ order: Object.assign({}, updatedOrder, { items: orderItems, table: null }) });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

router.patch('/:id/discount', orderWriteRateLimit, (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }
    if (db.prepare('SELECT 1 FROM bills WHERE order_id = ? AND split_group_id IS NOT NULL LIMIT 1').get(req.params.id)) {
      return res.status(409).json({ error: 'Discounts cannot be changed after a check has been split' });
    }

    // Cannot apply discount to completed or cancelled orders
    if (['completed', 'cancelled'].includes(order.status || '')) {
      return res.status(400).json({ error: 'Cannot apply discount to a completed or cancelled order' });
    }

    const requestUserId = String(req.user?.userId || '');
    const userRole = String(req.user?.role || '');
    const hasDirectDiscountPerm =
      ['owner', 'admin', 'manager'].includes(userRole) ||
      hasPermission(requestUserId, 'orders.discount.apply');
    if (!hasDirectDiscountPerm && !req.body?.override_pin) {
      return res.status(403).json({ error: 'Manager override PIN or discount permission is required' });
    }

    const { discount_type, discount_value, discount_reason } = req.body || {};

    // Validate discount_type
    if (discount_value !== 0 && (!discount_type || !['percentage', 'amount'].includes(discount_type))) {
      return res.status(400).json({ error: 'discount_type must be "percentage" or "amount"' });
    }

    // Validate discount_value is a non-negative finite number
    if (discount_value === undefined || discount_value === null || typeof discount_value !== 'number' || discount_value < 0 || !Number.isFinite(discount_value)) {
      return res.status(400).json({ error: 'discount_value must be a non-negative number' });
    }

    // Check if approval is required
    let approvedByUserId: string | undefined;
    if (discount_value > 0) {
      const requiresApproval = !hasDirectDiscountPerm || getSettingValue('discount_requires_approval') === 'true';
      if (requiresApproval) {
        const { override_pin } = req.body || {};
        if (!override_pin) {
          return res.status(403).json({ error: 'Manager PIN required for discounts', requiresApproval: true });
        }
        const clientIp = req.ip || req.socket.remoteAddress || 'unknown';
        const rateLimitKey = `pin:${clientIp}:discount`;
        if (!checkPinRateLimit(rateLimitKey)) {
          return res.status(429).json({ error: 'Too many PIN attempts. Try again in 15 minutes.' });
        }
        const user = (db.prepare('SELECT * FROM users WHERE is_active = 1 AND pin_hash IS NOT NULL').all() as UserPinRow[])
          .find((candidate) => hasRole(candidate.role, ROLE_ACCESS.ownerManager) && hasPermission(String(candidate.id), 'orders.discount.apply') && verifyPin(candidate.pin_hash, override_pin));
        if (!user) {
          recordFailedPinAttempt(rateLimitKey);
          return res.status(403).json({ error: 'Invalid manager PIN' });
        }
        resetPinRateLimit(rateLimitKey);
        approvedByUserId = String(user.id);
      }
    }

    // Check discount mode
    if (discount_value > 0) {
      const discountMode = getSettingValue('discount_mode') || 'percentage';
      if (discountMode === 'none') {
        return res.status(400).json({ error: 'Discounts are disabled' });
      }
      if (discountMode === 'flat' && discount_type === 'percentage') {
        return res.status(400).json({ error: 'Percentage discounts are disabled' });
      }
      if (discountMode === 'percentage' && discount_type === 'amount') {
        return res.status(400).json({ error: 'Flat amount discounts are disabled' });
      }
    }

    // Check against limits from settings (0 = no limit)
    if (discount_value > 0) {
      if (discount_type === 'percentage') {
        const maxPercentage = parseFloat(getSettingValue('discount_max_percentage') || '25');
        if (maxPercentage > 0 && discount_value > maxPercentage) {
          return res.status(400).json({ error: `discount_value exceeds maximum percentage of ${maxPercentage}` });
        }
      } else if (discount_type === 'amount') {
        const maxAmount = parseFloat(getSettingValue('discount_max_amount') || '0');
        if (maxAmount > 0 && discount_value > maxAmount) {
          return res.status(400).json({ error: `discount_value exceeds maximum amount of ${maxAmount}` });
        }
      }
    }
    const tenantInfo = {
      country: getSettingValue('country') || '',
      business_type: getSettingValue('business_type') || 'restaurant',
      state_code: getSettingValue('state_code') || '',
      currency: getTenantCurrency(),
      taxes_enabled: getSettingValue('taxes_enabled') === 'true',
    };
    // Wrap discount, tax recalculation, and bill sync in transaction.
    const result = withTxn(() => {
      // Re-fetch and re-validate under transaction lock to prevent races with concurrent edits.
      const currentOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
      if (!currentOrder) {
        throw Object.assign(new Error('Order not found'), { statusCode: 404 });
      }
      if (['completed', 'cancelled'].includes(currentOrder.status || '')) {
        throw Object.assign(new Error('Cannot apply discount to a completed or cancelled order'), { statusCode: 400 });
      }
      const refundedBill = db.prepare(
        `SELECT 1 FROM bills WHERE order_id = ? AND payment_status IN ('refunded', 'partially_refunded') LIMIT 1`,
      ).get(req.params.id);
      if (refundedBill) {
        throw Object.assign(new Error('Cannot apply discount to a refunded bill'), { statusCode: 409 });
      }

      const customer = currentOrder.customer_id
        ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(currentOrder.customer_id) as Parameters<typeof recomputeOrderTotals>[0]['customer']) ?? null
        : null;
      const currency = getTenantCurrency();
      const decimals = getCurrencyFractionDigits(currency);

      // Calculate discount amount
      let discountAmount = 0;
      const orderSubtotal = Number(currentOrder.subtotal || 0);
      if (discount_value > 0) {
        if (discount_type === 'percentage') {
          discountAmount = (orderSubtotal * discount_value) / 100;
        } else {
          discountAmount = Math.min(discount_value, orderSubtotal);
        }
        discountAmount = Number(discountAmount.toFixed(decimals));
      }

      // Recalculate tax from item-level data to avoid compounding on repeated discount edits.
      // This site has always scaled tax against the STORED orders.subtotal rather
      // than a freshly summed one, and unlike every other site it does not rewrite
      // that column. The shared recomputation keeps that denominator; changing it
      // is a money-formula decision, not a refactor.
      const { taxRollup, total: newTotal, roundOff } = recomputeOrderTotals({
        tenantInfo,
        chargeContext: currentOrder,
        customer,
        totals: calculateOrderTotals(db, req.params.id as string),
        subtotalBasis: 'stored-order',
        storedSubtotal: orderSubtotal,
        discountAmount,
        taxScaling: 'when-discounted',
      });

      db.prepare(`
        UPDATE orders SET discount_amount = ?, discount_type = ?, discount_value = ?,
          discount_reason = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, total = ?, round_off = ?, updated_at = ? WHERE id = ?
      `).run(
        discountAmount,
        discount_value > 0 ? discount_type : null,
        discount_value > 0 ? discount_value : null,
        discount_value > 0 ? (discount_reason || null) : null,
        taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newTotal, roundOff, now(), req.params.id
      );

      // Sync discount to bill if it exists and is unpaid
      const existingBill = db.prepare('SELECT * FROM bills WHERE order_id = ? AND payment_status != ?')
        .get(req.params.id, 'paid') as { id: number; paid_amount?: number } | undefined;
      if (existingBill) {
        const pack = getActiveCountryPack(tenantInfo.country);
        const { total: billTotal, adjustment: billRoundOff } = applyPayableRounding(newTotal, pack, currency);
        const newBillBalance = Math.max(0, billTotal - (existingBill.paid_amount || 0));
        db.prepare(`
          UPDATE bills SET discount_amount = ?, discount_type = ?, discount_value = ?,
            discount_reason = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, total = ?, balance = ?, service_charge = ?, round_off = ?, updated_at = ?
          WHERE id = ?
        `).run(
          discountAmount,
          discount_value > 0 ? discount_type : null,
          discount_value > 0 ? discount_value : null,
          discount_value > 0 ? (discount_reason || null) : null,
          taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, billTotal, newBillBalance, currentOrder.service_charge || 0, billRoundOff, now(), existingBill.id
        );
      }

      recordOrderAudit(db, {
        orderId: req.params.id as string,
        actorUserId: String(req.user?.userId || ''),
        action: 'order_discount_applied',
        details: { discount_type, discount_value, ...(approvedByUserId && { approved_by: approvedByUserId }) },
      });

      const updatedOrder = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id)) as OrderRow;
      return updatedOrder;
    });

    if (result && result.subtotal > 0 && result.discount_amount > 0 && (result.discount_amount / result.subtotal) >= 0.20) {
      logPosAnomaly(db, {
        event_type: 'excessive_discount',
        severity: 'medium',
        risk_points: 10,
        order_id: String(result.id),
        order_number: result.order_number,
        actor_user_id: requestUserId,
        actor_user_name: req.user?.name || req.user?.username || 'Staff',
        actor_role: userRole,
        amount_impact: result.discount_amount,
        reason: discount_reason || 'Discount >= 20% applied',
      });
    }

    notifyOrderUpdated();
    res.json({ order: result });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

router.patch('/:id/items/:itemId/discount', orderWriteRateLimit, requirePermission('orders.discount.apply'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }
    if (db.prepare('SELECT 1 FROM bills WHERE order_id = ? AND split_group_id IS NOT NULL LIMIT 1').get(req.params.id)) {
      return res.status(409).json({ error: 'Discounts cannot be changed after a check has been split' });
    }

    const refundedBill = db.prepare(
      `SELECT 1 FROM bills WHERE order_id = ? AND payment_status IN ('refunded', 'partially_refunded') LIMIT 1`,
    ).get(req.params.id);
    if (refundedBill) {
      return res.status(409).json({ error: 'Cannot apply discount to a refunded bill' });
    }
    // Cannot apply discount to completed or cancelled orders
    if (['completed', 'cancelled'].includes(order.status || '')) {
      return res.status(400).json({ error: 'Cannot apply discount to a completed or cancelled order' });
    }

    const item = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(req.params.itemId, req.params.id) as OrderItemRow | undefined;
    if (!item) {
      return res.status(404).json({ error: 'Item not found' });
    }
    if (['cancelled', 'voided', 'void_adjustment', 'refunded'].includes(item.status)) {
      return res.status(400).json({ error: 'Cannot apply discount to a cancelled, voided, or refunded item' });
    }

    const { discount_type, discount_value } = req.body;

    // Validate discount_type
    if (!discount_type || !['percentage', 'amount'].includes(discount_type)) {
      return res.status(400).json({ error: 'discount_type must be "percentage" or "amount"' });
    }

    // Validate discount_value is a positive number
    if (discount_value === undefined || discount_value === null || typeof discount_value !== 'number' || discount_value <= 0) {
      return res.status(400).json({ error: 'discount_value must be a positive number' });
    }

    // Check if approval is required
    let approvedByUserId: string | undefined;
    const requiresApproval = getSettingValue('discount_requires_approval') === 'true';
    if (requiresApproval) {
      const { override_pin } = req.body;
      if (!override_pin) {
        return res.status(403).json({ error: 'Manager PIN required for discounts', requiresApproval: true });
      }
      const clientIp = req.ip || req.socket.remoteAddress || 'unknown';
      const rateLimitKey = `pin:${clientIp}:item-discount`;
      if (!checkPinRateLimit(rateLimitKey)) {
        return res.status(429).json({ error: 'Too many PIN attempts. Try again in 15 minutes.' });
      }
      const user = (db.prepare('SELECT * FROM users WHERE is_active = 1 AND pin_hash IS NOT NULL').all() as UserPinRow[])
        .find((candidate) => hasRole(candidate.role, ROLE_ACCESS.ownerManager) && hasPermission(String(candidate.id), 'orders.discount.apply') && verifyPin(candidate.pin_hash, override_pin));
      if (!user) {
        recordFailedPinAttempt(rateLimitKey);
        return res.status(403).json({ error: 'Invalid manager PIN' });
      }
      resetPinRateLimit(rateLimitKey);
      approvedByUserId = String(user.id);
    }

    // Check discount mode
    const discountMode = getSettingValue('discount_mode') || 'percentage';
    if (discountMode === 'none') {
      return res.status(400).json({ error: 'Discounts are disabled' });
    }
    if (discountMode === 'flat' && discount_type === 'percentage') {
      return res.status(400).json({ error: 'Percentage discounts are disabled' });
    }
    if (discountMode === 'percentage' && discount_type === 'amount') {
      return res.status(400).json({ error: 'Flat amount discounts are disabled' });
    }

    // BUG #14 FIX: Check item-level discount against max settings (0 = no limit)
    if (discount_type === 'percentage') {
      const maxPercentage = parseFloat(getSettingValue('discount_max_percentage') || '25');
      if (maxPercentage > 0 && discount_value > maxPercentage) {
        return res.status(400).json({ error: `discount_value exceeds maximum percentage of ${maxPercentage}` });
      }
    } else if (discount_type === 'amount') {
      const maxAmount = parseFloat(getSettingValue('discount_max_amount') || '0');
      if (maxAmount > 0 && discount_value > maxAmount) {
        return res.status(400).json({ error: `discount_value exceeds maximum amount of ${maxAmount}` });
      }
    }

    // Calculate item discount amount (include addon prices)
    const addonRows = db.prepare('SELECT price, quantity FROM order_item_addons WHERE order_item_id = ?').all(item.id) as { price: number; quantity?: number }[];
    const addonTotal = addonRows.reduce((sum, addon) => sum + (addon.price || 0) * (addon.quantity || 1) * item.quantity, 0);
    const itemBaseTotal = item.unit_price * item.quantity + addonTotal;
    const currency = getTenantCurrency();
    const decimals = getCurrencyFractionDigits(currency);

    let discountAmount: number;
    if (discount_type === 'percentage') {
      discountAmount = (itemBaseTotal * discount_value) / 100;
    } else {
      discountAmount = Math.min(discount_value, itemBaseTotal);
    }
    discountAmount = Number(discountAmount.toFixed(decimals));

    // Recalculate item subtotal after discount
    const newSubtotal = Math.max(0, itemBaseTotal - discountAmount);

    // Recalculate tax on discounted subtotal
    const product = db.prepare('SELECT * FROM products WHERE id = ?').get(item.product_id) as ProductRow | undefined;
    const customer = order.customer_id
      ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(order.customer_id) as Parameters<typeof calculateItemTax>[3]) ?? null
      : null;
    const settings = db.prepare("SELECT * FROM settings WHERE key IN ('country', 'business_type', 'state_code', 'taxes_enabled')").all() as Array<{ key: string; value: string }>;
    const settingsMap = Object.fromEntries(settings.map((s) => [s.key, s.value]));
    const tenantInfo = {
      country: settingsMap.country || '',
      business_type: settingsMap.business_type || 'restaurant',
      state_code: settingsMap.state_code || '',
      currency: getTenantCurrency(),
      taxes_enabled: settingsMap.taxes_enabled === 'true',
    };
    const taxResult = calculateItemTax(tenantInfo, product as Parameters<typeof calculateItemTax>[1], newSubtotal, customer);
    const newTaxAmount = taxResult.tax_amount;
    const newTaxBreakdown = taxResult.tax_breakdown;
    const newTaxSnapshotJson = taxResult.tax_snapshot ? JSON.stringify(taxResult.tax_snapshot) : null;

    const newTotal = newSubtotal + (taxResult.tax_type === 'inclusive' ? 0 : newTaxAmount);

    const updatedItem = withTxn(() => {
      // Update item with recalculated tax
      db.prepare(`
        UPDATE order_items SET discount_amount = ?,
          subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, tax_type = ?,
          total = ?, updated_at = ? WHERE id = ?
      `).run(
        discountAmount, newSubtotal, newTaxAmount, JSON.stringify(newTaxBreakdown),
        newTaxSnapshotJson, taxResult.tax_type, newTotal, now(), req.params.itemId,
      );

      // Update order totals excluding terminal items.
      const orderTotals = calculateOrderTotals(db, req.params.id as string);

      // Recalculate order-level discount proportionally on new subtotal
      const existingDiscountAmount = order.discount_amount || 0;
      let newOrderDiscount = existingDiscountAmount;
      if (existingDiscountAmount > 0 && order.subtotal > 0) {
        // Scale discount proportionally to new subtotal
        newOrderDiscount = Number((existingDiscountAmount * (orderTotals.subtotal / order.subtotal)).toFixed(decimals));
      }

      // Recalculate tax on discounted subtotal
      const { taxRollup, total: orderTotal, roundOff } = recomputeOrderTotals({
        tenantInfo,
        chargeContext: order,
        customer,
        totals: orderTotals,
        discountAmount: newOrderDiscount,
        taxScaling: 'when-discounted',
      });

      db.prepare(`
        UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?, updated_at = ? WHERE id = ?
      `).run(orderTotals.subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newOrderDiscount, orderTotal, roundOff, now(), req.params.id);

      // BUG #15 FIX: Sync item-level discount to bill
      const existingBill = db.prepare("SELECT * FROM bills WHERE order_id = ? AND payment_status != 'paid'").get(req.params.id) as { id: number; paid_amount?: number } | undefined;
      if (existingBill) {
        const pack = getActiveCountryPack(tenantInfo.country);
        const { total: billTotal, adjustment: billRoundOff } = applyPayableRounding(orderTotal, pack, currency);
        const newBillBalance = Math.max(0, billTotal - (existingBill.paid_amount || 0));
        db.prepare(`UPDATE bills SET subtotal = ?, total = ?, balance = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, service_charge = ?, round_off = ?, updated_at = ? WHERE id = ?`)
          .run(orderTotals.subtotal, billTotal, newBillBalance, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newOrderDiscount, order.service_charge || 0, billRoundOff, now(), existingBill.id);
      }

      recordOrderAudit(db, {
        orderId: req.params.id as string,
        orderItemId: req.params.itemId as string,
        actorUserId: String(req.user?.userId || ''),
        action: 'item_discount_applied',
        details: { discount_type, discount_value, ...(approvedByUserId && { approved_by: approvedByUserId }) },
      });

      return db.prepare('SELECT * FROM order_items WHERE id = ?').get(req.params.itemId) as OrderItemRow | undefined;
    });

    res.json({ item: updatedItem });
  } catch (error: any) {
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

// Cancel or void an order item (frontend calls this)
router.patch('/:orderId/items/:itemId/cancel', orderItemCancelRateLimit, (req: Request, res: Response) => {
  try {
    const orderId = String(req.params.orderId);
    const itemId = String(req.params.itemId);
    const { override_pin, reason } = req.body;

    // requireAuth (main/server.ts) already verified the token and attached
    // the user's current DB role to req.user — use that, not the JWT claim.
    const actorId = String(req.user?.userId || '');
    if (!actorId) return res.status(403).json({ error: 'Authentication required' });

    const db = getDatabase();
    // Look up pre-transaction rows for initial 404 validation.
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }
    const item = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(itemId, orderId) as OrderItemRow | undefined;
    if (!item) {
      return res.status(404).json({ error: 'Item not found in this order' });
    }

    // Wrap item cancel and total recalculation in transaction.
    const result = withTxn(() => {
      const currentOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as (OrderRow & { status: string; pre_bill_print_count?: number }) | undefined;
      const currentItem = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(itemId, orderId) as (OrderItemRow & {
        product_sku?: string | null;
        tax_amount?: number;
        tax_breakdown?: string | null;
        tax_snapshot?: string | null;
        tax_type?: string | null;
        discount_amount?: number;
        variant_selection?: string | null;
        modifier_selection?: string | null;
        inventory_product_id?: string | null;
        inventory_deducted_quantity?: number;
        updated_at?: string;
      }) | undefined;
      if (!currentItem || !currentOrder) {
        throw Object.assign(new Error('Item or order not found'), { statusCode: 404 });
      }
      const actor = db.prepare('SELECT id FROM users WHERE id = ? AND is_active = 1').get(actorId) as { id: string } | undefined;
      if (!actor) {
        throw Object.assign(new Error('Authentication required'), { statusCode: 403 });
      }
      // Idempotent no-op for already-terminal items.
      if (['cancelled', 'voided', 'void_adjustment', 'refunded'].includes(currentItem.status)) {
        const terminalPermission = currentItem.status === 'cancelled' ? 'orders.item.cancel' : 'orders.item.void';
        if (!hasPermission(actorId, terminalPermission)) {
          throw Object.assign(new Error('Only owner or manager can cancel this item'), { statusCode: 403 });
        }
        const items = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(orderId).map(parseItemJson) as OrderItemRow[]);
        return {
          updatedOrder: currentOrder,
          items,
          orderCancelled: currentOrder.status === 'cancelled',
          eventType: null,
        };
      }

      if (db.prepare(`
        SELECT 1
        FROM bills
        WHERE order_id = ?
          AND NOT (COALESCE(payment_status, '') = 'paid' AND COALESCE(paid_amount, 0) = 0)
          AND (
            COALESCE(payment_status, 'unpaid') <> 'unpaid'
            OR COALESCE(paid_amount, 0) > 0
            OR (payment_details IS NOT NULL AND TRIM(payment_details) NOT IN ('', '[]', '{}', 'null'))
          )
        LIMIT 1
      `).get(orderId)) {
        throw Object.assign(new Error('Cannot cancel items on a paid or partially paid order'), { statusCode: 409 });
      }

      // Completed and cancelled orders are terminal.
      if (['completed', 'cancelled'].includes(currentOrder.status)) {
        throw Object.assign(new Error('Cannot cancel items on completed or cancelled orders'), { statusCode: 400 });
      }

      // Voiding items in preparation requires manager PIN and records a void adjustment line.
      const isItemVoid = ['preparing', 'ready'].includes(currentItem.status);
      const requiredPermission = isItemVoid ? 'orders.item.void' : 'orders.item.cancel';
      if (!hasPermission(actorId, requiredPermission)) {
        throw Object.assign(new Error('Only owner or manager can cancel this item'), { statusCode: 403 });
      }
      let approvedByUserId: string | undefined;
      if (isItemVoid) {
        if (!override_pin) {
          throw Object.assign(new Error('Manager PIN required to void an item already in progress'), { statusCode: 400 });
        }

        const clientIp = req.ip || req.socket.remoteAddress || 'unknown';
        // Rate-limit attempts per client rather than per item to prevent brute force attacks.
        const rateLimitKey = `pin:${clientIp}:item-void`;
        if (!checkPinRateLimit(rateLimitKey)) {
          throw Object.assign(new Error('Too many PIN attempts. Try again in 15 minutes.'), { statusCode: 429 });
        }

        const managerId = req.body.manager_id || req.body.user_id;
        let pinUser: UserPinRow | null = null;
        if (managerId) {
          const candidate = db.prepare('SELECT * FROM users WHERE id = ? AND pin_hash IS NOT NULL AND is_active = 1').get(managerId) as UserPinRow | undefined;
          if (candidate && hasRole(candidate.role, ROLE_ACCESS.ownerManager) && hasPermission(String(candidate.id), 'orders.item.void') && verifyPin(candidate.pin_hash, override_pin)) {
            pinUser = candidate;
          }
        }
        if (!pinUser) {
          const managers = db.prepare('SELECT * FROM users WHERE pin_hash IS NOT NULL AND is_active = 1').all() as UserPinRow[];
          for (const u of managers) {
            if (hasRole(u.role, ROLE_ACCESS.ownerManager) && hasPermission(String(u.id), 'orders.item.void') && verifyPin(u.pin_hash, override_pin)) {
              pinUser = u;
              break;
            }
          }
        }
        if (!pinUser) {
          recordFailedPinAttempt(rateLimitKey);
          throw Object.assign(new Error('Invalid manager PIN'), { statusCode: 403 });
        }
        resetPinRateLimit(rateLimitKey);
        approvedByUserId = String(pinUser.id);
      }

      if (isItemVoid) {
        // Record mirrored negative line to adjust bill total while preserving original item line.
        db.prepare(`
          INSERT INTO order_items (
            order_id, product_id, product_name, product_sku, unit_price, quantity,
            subtotal, tax_amount, tax_breakdown, tax_snapshot, tax_type, discount_amount, total,
            variant_selection, modifier_selection, status, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'void_adjustment', ?, ?)
        `).run(
          orderId, currentItem.product_id, `Void: ${currentItem.product_name}`, currentItem.product_sku,
          -currentItem.unit_price, currentItem.quantity, -currentItem.subtotal, -(currentItem.tax_amount || 0),
          invertTaxBreakdown(currentItem.tax_breakdown), invertTaxSnapshot(currentItem.tax_snapshot), currentItem.tax_type,
          -(currentItem.discount_amount || 0), -currentItem.total,
          currentItem.variant_selection, currentItem.modifier_selection, now(), now(),
        );
        // Mark item voided without restoring deducted inventory.
        db.prepare("UPDATE order_items SET status = 'voided', voided_at = ?, updated_at = ? WHERE id = ?")
          .run(now(), now(), itemId);
      } else {
        // Cancel the item and restore the inventory quantity recorded when it was added.
        db.prepare("UPDATE order_items SET status = 'cancelled', updated_at = ? WHERE id = ?")
          .run(now(), itemId);

        const restoreProductId = currentItem.inventory_product_id || currentItem.product_id;
        const product = db.prepare('SELECT * FROM products WHERE id = ?').get(restoreProductId) as ProductRow | undefined;
        const useBom = Boolean(product) && hasUnifiedBomHeader(db, String(product!.id));
        if (useBom && product) {
          restoreBomForOrderItem(db, {
            productId: String(currentItem.product_id),
            quantity: Number(currentItem.quantity),
            orderId,
            orderItemId: currentItem.id,
            actorUserId: actorId,
            waste: false,
          });
        } else if (product && (currentItem.inventory_deducted_quantity ?? 0) > 0) {
          adjustProductStock(db, {
            productId: product.id,
            quantityDelta: currentItem.inventory_deducted_quantity!,
            movementType: 'cancel_restore',
            referenceType: 'order_item',
            referenceId: `${currentItem.id}:${currentItem.updated_at}`,
            reason: reason || 'Item cancelled',
            actorUserId: actorId,
          });
        }
      }

      // Recalculate order totals excluding terminal items.
      const orderTotals = calculateOrderTotals(db, orderId);
      const { activeItems, subtotal } = orderTotals;
      // BUG #13 FIX: Preserve order-level discount (scale percentage proportionally)
      const currency = getTenantCurrency();
      const decimals = getCurrencyFractionDigits(currency);
      const existingDiscountAmount = currentOrder.discount_amount || 0;
      let newDiscountAmount = existingDiscountAmount;
      if (existingDiscountAmount > 0 && currentOrder.subtotal > 0) {
        if (currentOrder.discount_type === 'percentage') {
          const pct = Number(currentOrder.discount_value || 0);
          newDiscountAmount = Number((subtotal * pct / 100).toFixed(decimals));
        }
        // amount type: keep same value
      }

      const tenantInfo = {
        country: getSettingValue('country') || '',
        business_type: getSettingValue('business_type') || 'restaurant',
        state_code: getSettingValue('state_code') || '',
        currency: getTenantCurrency(),
        taxes_enabled: getSettingValue('taxes_enabled') === 'true',
      };
      const customer = currentOrder.customer_id
        ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(currentOrder.customer_id) as Parameters<typeof recomputeOrderTotals>[0]['customer']) ?? null
        : null;
      // BUG #5 FIX: Correct round-off formula; BUG #24 FIX: include delivery_charge (was missing, causing total mismatch with bill generation)
      const { taxRollup, total, roundOff } = recomputeOrderTotals({
        tenantInfo,
        chargeContext: currentOrder,
        customer,
        totals: orderTotals,
        discountAmount: newDiscountAmount,
        taxScaling: 'when-discounted',
      });

      // Cancelling the last active item marks the entire order cancelled and frees table.
      const orderCancelled = activeItems.length === 0 && currentOrder.status !== 'cancelled';

      if (orderCancelled) {
        db.prepare(`
          UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?,
            status = 'cancelled', cancelled_at = ?, cancellation_reason = ?, updated_at = ? WHERE id = ?
        `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, now(), 'All items cancelled', now(), orderId);
        if (currentOrder.table_id) {
          db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?")
            .run(now(), currentOrder.table_id);
        }
      } else {
        db.prepare(`
          UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?, updated_at = ? WHERE id = ?
        `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, now(), orderId);
      }

      syncUnpaidBillsForOrder(db, orderId, {
        subtotal,
        taxAmount: taxRollup.taxAmount,
        taxBreakdown: JSON.stringify(taxRollup.breakdowns),
        taxSnapshot: taxRollup.snapshotJson,
        discountAmount: newDiscountAmount,
        deliveryCharge: order.delivery_charge || 0,
        packagingCharge: order.packaging_charge || 0,
        serviceCharge: order.service_charge || 0,
        total,
      }, tenantInfo.country);

      recordOrderAudit(db, {
        orderId,
        orderItemId: itemId,
        actorUserId: actorId,
        action: isItemVoid ? 'item_voided' : 'item_cancelled',
        details: { ...(approvedByUserId && { approved_by: approvedByUserId }) },
      });

      if ((currentOrder.pre_bill_print_count ?? 0) > 0) {
        logPosAnomaly(db, {
          event_type: 'post_print_item_removed',
          severity: 'critical',
          risk_points: 25,
          order_id: String(currentOrder.id),
          order_number: currentOrder.order_number,
          actor_user_id: actorId,
          actor_user_name: req.user?.name || req.user?.username || 'Staff',
          actor_role: req.user?.role || 'cashier',
          item_name: currentItem.product_name,
          quantity: currentItem.quantity,
          amount_impact: currentItem.total || (currentItem.unit_price * currentItem.quantity),
          reason: reason || 'Item cancelled after pre-bill print',
        });
      }

      const updatedOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow;
      const items = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(orderId).map(parseItemJson) as OrderItemRow[]);
      return {
        updatedOrder,
        items,
        orderCancelled,
        eventType: orderCancelled ? 'order.cancelled' : (isItemVoid ? 'order.item_voided' : 'order.item_cancelled'),
      };
    });

    if (result.eventType) {
      cloudSync.recordOrderChanged(orderId, result.eventType);
      notifyKdsUpdate();
    }
    res.json({ order: { ...result.updatedOrder, items: result.items } });
  } catch (error: any) {
    console.error('[Orders] Cancel item error:', error);
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

// ── Pre-Bill Printed Tracking & Direct Item Deletion ──────────────────────────

router.post('/:id/pre-bill-printed', orderWriteRateLimit, (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }

    db.prepare(`
      UPDATE orders
      SET pre_bill_printed_at = COALESCE(pre_bill_printed_at, datetime('now')),
          pre_bill_print_count = COALESCE(pre_bill_print_count, 0) + 1,
          pre_bill_last_total = total
      WHERE id = ?
    `).run(req.params.id);

    const updated = db.prepare('SELECT * FROM orders WHERE id = ?').get(req.params.id);
    res.json({ success: true, order: updated });
  } catch (err: any) {
    console.error('[Orders] pre-bill-printed error:', err);
    res.status(500).json({ error: err.message || 'Failed to record pre-bill print' });
  }
});

router.delete('/:id/items/:itemId', orderItemCancelRateLimit, (req: Request, res: Response) => {
  try {
    const orderId = String(req.params.id);
    const itemId = String(req.params.itemId);
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as (OrderRow & { pre_bill_print_count?: number }) | undefined;
    if (!order) return res.status(404).json({ error: 'Order not found' });
    const item = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(itemId, orderId) as (OrderItemRow & {
      name?: string;
      inventory_product_id?: string | null;
      inventory_deducted_quantity?: number;
    }) | undefined;
    if (!item) return res.status(404).json({ error: 'Item not found in this order' });

    const actorId = String(req.user?.userId || '');
    const actorName = String(req.user?.name || req.user?.username || 'Staff');
    const userRole = String(req.user?.role || 'cashier');

    if ((order.pre_bill_print_count ?? 0) > 0) {
      logPosAnomaly(db, {
        event_type: 'post_print_item_removed',
        severity: 'critical',
        risk_points: 25,
        order_id: String(order.id),
        order_number: order.order_number,
        actor_user_id: actorId,
        actor_user_name: actorName,
        actor_role: userRole,
        item_name: item.product_name || item.name,
        quantity: item.quantity,
        amount_impact: item.total || ((item.unit_price ?? 0) * item.quantity),
        reason: req.body?.reason || 'Item removed after pre-bill print',
      });
    }

    db.prepare("UPDATE order_items SET status = 'cancelled', updated_at = datetime('now') WHERE id = ?").run(itemId);

    if ((item.inventory_deducted_quantity ?? 0) > 0) {
      adjustProductStock(db, {
        productId: item.inventory_product_id || item.product_id,
        quantityDelta: item.inventory_deducted_quantity!,
        movementType: 'cancel_restore',
        referenceType: 'order_item',
        referenceId: `${item.id}:${now()}`,
        reason: 'Item deleted',
        actorUserId: actorId,
      });
    }

    // Recalculate order totals
    recalculateAndPersistOrder(db, orderId);

    notifyOrderUpdated();
    res.json({ success: true, message: 'Item removed successfully' });
  } catch (error: any) {
    console.error('[Orders] DELETE item error:', error);
    res.status(500).json({ error: error.message || 'Failed to delete item' });
  }
});

// Restore cancelled order item (frontend calls this)
router.patch('/:orderId/items/:itemId/restore', (req: Request, res: Response) => {
  try {
    const orderId = String(req.params.orderId);
    const itemId = String(req.params.itemId);

    // requireAuth (main/server.ts) already verified the token and attached
    // the user's current DB role to req.user — use that, not the JWT claim.
    const actorId = String(req.user?.userId || '');
    if (!actorId) return res.status(403).json({ error: 'Authentication required' });

    const db = getDatabase();
    // Keep these lookups only for the inexpensive not-found response. The
    // transaction repeats all mutable state and policy checks authoritatively.
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow | undefined;
    if (!order) {
      return res.status(404).json({ error: 'Order not found' });
    }

    const item = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(itemId, orderId) as OrderItemRow | undefined;
    if (!item) {
      return res.status(404).json({ error: 'Item not found in this order' });
    }

    // BUG #17 FIX: Wrap restore + total recalc in transaction
    const result = withTxn(() => {
      const currentOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as (OrderRow & { status: string; discount_type?: string | null; discount_value?: number | null }) | undefined;
      const currentItem = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(itemId, orderId) as (OrderItemRow & {
        inventory_product_id?: string | null;
        inventory_deducted_quantity?: number;
        updated_at?: string;
      }) | undefined;
      if (!currentItem || !currentOrder) {
        throw Object.assign(new Error('Item or order not found'), { statusCode: 404 });
      }
      const actor = db.prepare('SELECT id FROM users WHERE id = ? AND is_active = 1').get(actorId) as { id: string } | undefined;
      if (!actor || !hasPermission(actorId, 'orders.item.restore')) {
        throw Object.assign(new Error('Only owner or manager can restore items'), { statusCode: 403 });
      }

      if (['completed', 'cancelled'].includes(currentOrder.status)) {
        throw Object.assign(new Error('Cannot restore items on completed or cancelled orders'), { statusCode: 400 });
      }
      if (db.prepare("SELECT id FROM bills WHERE order_id = ? AND payment_status IN ('paid', 'partial') AND COALESCE(paid_amount, 0) > 0").get(orderId)) {
        throw Object.assign(new Error('Cannot restore items on a paid order'), { statusCode: 400 });
      }

      // Only cancelled items can be restored; ignore if already active or voided
      if (currentItem.status !== 'cancelled') {
        const items = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(orderId).map(parseItemJson) as OrderItemRow[]);
        return { updatedOrder: currentOrder, items, changed: false };
      }

      // Re-deduct the inventory quantity originally consumed by the item
      const restoreProductId = currentItem.inventory_product_id || currentItem.product_id;
      const product = db.prepare('SELECT * FROM products WHERE id = ?').get(restoreProductId) as ProductRow | undefined;
      const useBom = Boolean(product) && hasUnifiedBomHeader(db, String(product!.id));
      if (useBom) {
        depleteBomForOrderItem(db, {
          productId: String(currentItem.product_id),
          quantity: Number(currentItem.quantity),
          orderId,
          orderItemId: currentItem.id,
          actorUserId: actorId,
        });
      } else if (product && (currentItem.inventory_deducted_quantity ?? 0) > 0) {
        adjustProductStock(db, {
          productId: product.id,
          quantityDelta: -(currentItem.inventory_deducted_quantity ?? 0),
          movementType: 'cancel_restore',
          referenceType: 'order_item',
          referenceId: `${currentItem.id}:${currentItem.updated_at}`,
          reason: 'Cancelled item restored',
          actorUserId: actorId,
        });
      }

      // Restore - mark as pending
      db.prepare("UPDATE order_items SET status = 'pending', updated_at = ? WHERE id = ?")
        .run(now(), itemId);

      // Recalculate order totals
      const orderTotals = calculateOrderTotals(db, orderId);
      const { subtotal } = orderTotals;
      // BUG #13 FIX: Preserve order-level discount (scale percentage proportionally)
      const currency = getTenantCurrency();
      const decimals = getCurrencyFractionDigits(currency);
      const existingDiscountAmount = currentOrder.discount_amount || 0;
      let newDiscountAmount = existingDiscountAmount;
      if (existingDiscountAmount > 0 && currentOrder.subtotal > 0) {
        if (currentOrder.discount_type === 'percentage') {
          const pct = Number(currentOrder.discount_value || 0);
          newDiscountAmount = Number((subtotal * pct / 100).toFixed(decimals));
        }
        // amount type: keep same value
      }

      const tenantInfo = {
        country: getSettingValue('country') || '',
        business_type: getSettingValue('business_type') || 'restaurant',
        state_code: getSettingValue('state_code') || '',
        currency: getTenantCurrency(),
        taxes_enabled: getSettingValue('taxes_enabled') === 'true',
      };
      const customer = currentOrder.customer_id
        ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(currentOrder.customer_id) as Parameters<typeof recomputeOrderTotals>[0]['customer']) ?? null
        : null;
      // BUG #5 FIX: Correct round-off formula; BUG #24 FIX: include delivery_charge (was missing, causing total mismatch with bill generation)
      const { taxRollup, total, roundOff } = recomputeOrderTotals({
        tenantInfo,
        chargeContext: currentOrder,
        customer,
        totals: orderTotals,
        discountAmount: newDiscountAmount,
        taxScaling: 'when-discounted',
      });

      db.prepare(`
        UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?, updated_at = ? WHERE id = ?
      `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, now(), orderId);

      syncUnpaidBillsForOrder(db, orderId, {
        subtotal,
        taxAmount: taxRollup.taxAmount,
        taxBreakdown: JSON.stringify(taxRollup.breakdowns),
        taxSnapshot: taxRollup.snapshotJson,
        discountAmount: newDiscountAmount,
        deliveryCharge: order.delivery_charge || 0,
        packagingCharge: order.packaging_charge || 0,
        serviceCharge: order.service_charge || 0,
        total,
      }, tenantInfo.country);

      recordOrderAudit(db, { orderId, orderItemId: itemId, actorUserId: actorId, action: 'item_restored' });

      const updatedOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow;
      const items = attachEffectiveAddons(db, db.prepare('SELECT * FROM order_items WHERE order_id = ?').all(orderId).map(parseItemJson) as OrderItemRow[]);
      return { updatedOrder, items, changed: true };
    });

    if (result.changed) {
      cloudSync.recordOrderChanged(orderId, 'order.item_restored');
      notifyKdsUpdate();
    }
    res.json({ order: { ...result.updatedOrder, items: result.items } });
  } catch (error: any) {
    console.error('[Orders] Restore item error:', error);
    console.error("[API] Internal error:", error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : "Internal server error" });
  }
});

export function recalculateAndPersistOrder(db: ReturnType<typeof getDatabase>, orderId: number | string): any {
  const currentOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as (OrderRow & { discount_type?: string | null; discount_value?: number | null }) | undefined;
  if (!currentOrder) return null;

  const orderTotals = calculateOrderTotals(db, orderId);
  const subtotal = orderTotals.subtotal;
  const currency = getTenantCurrency();
  const decimals = getCurrencyFractionDigits(currency);

  const existingDiscountAmount = currentOrder.discount_amount || 0;
  let newDiscountAmount = existingDiscountAmount;
  if (existingDiscountAmount > 0 && (currentOrder.subtotal ?? 0) > 0) {
    if (currentOrder.discount_type === 'percentage') {
      const pct = currentOrder.discount_value || 0;
      newDiscountAmount = Number((subtotal * pct / 100).toFixed(decimals));
    } else {
      newDiscountAmount = Math.min(existingDiscountAmount, subtotal);
    }
  }

  const tenantInfo = {
    country: getSettingValue('country') || '',
    business_type: getSettingValue('business_type') || 'restaurant',
    state_code: getSettingValue('state_code') || '',
    currency,
    taxes_enabled: getSettingValue('taxes_enabled') === 'true',
  };
  const customer = currentOrder.customer_id
    ? (db.prepare('SELECT * FROM customers WHERE id = ?').get(currentOrder.customer_id) as Parameters<typeof recomputeOrderTotals>[0]['customer']) ?? null
    : null;

  const { taxRollup, total, roundOff } = recomputeOrderTotals({
    tenantInfo,
    chargeContext: currentOrder,
    customer,
    totals: orderTotals,
    discountAmount: newDiscountAmount,
    taxScaling: 'when-discounted',
  });

  const activeItemsCount = orderTotals.activeItems.length;
  if (activeItemsCount === 0 && currentOrder.status !== 'cancelled' && currentOrder.status !== 'completed') {
    db.prepare(`
      UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?,
        status = 'cancelled', cancelled_at = ?, cancellation_reason = ?, updated_at = ? WHERE id = ?
    `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, now(), 'All items transferred or cancelled', now(), orderId);
    if (currentOrder.table_id) {
      const remainingOrder = db.prepare("SELECT 1 FROM orders WHERE table_id = ? AND id != ? AND status NOT IN ('completed', 'cancelled') LIMIT 1").get(currentOrder.table_id, orderId);
      if (!remainingOrder) {
        db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?")
          .run(now(), currentOrder.table_id);
      }
    }
  } else {
    db.prepare(`
      UPDATE orders SET subtotal = ?, tax_amount = ?, tax_breakdown = ?, tax_snapshot = ?, discount_amount = ?, total = ?, round_off = ?, updated_at = ? WHERE id = ?
    `).run(subtotal, taxRollup.taxAmount, JSON.stringify(taxRollup.breakdowns), taxRollup.snapshotJson, newDiscountAmount, total, roundOff, now(), orderId);
  }

  syncUnpaidBillsForOrder(db, orderId, {
    subtotal,
    taxAmount: taxRollup.taxAmount,
    taxBreakdown: JSON.stringify(taxRollup.breakdowns),
    taxSnapshot: taxRollup.snapshotJson,
    discountAmount: newDiscountAmount,
    deliveryCharge: currentOrder.delivery_charge || 0,
    packagingCharge: currentOrder.packaging_charge || 0,
    serviceCharge: currentOrder.service_charge || 0,
    total,
  }, tenantInfo.country);

  return db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId);
}

router.patch('/:id/internal-label', orderWriteRateLimit, requirePermission('tables.orders.move'), (req: Request, res: Response) => {
  try {
    const orderId = String(req.params.id);
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow | undefined;
    if (!order) return res.status(404).json({ error: 'Order not found' });
    const rawLabel = req.body?.internal_label;
    const label = typeof rawLabel === 'string' ? rawLabel.trim().slice(0, 100) || null : null;
    db.prepare('UPDATE orders SET internal_label = ?, updated_at = ? WHERE id = ?').run(label, now(), orderId);
    const actorId = String(req.user?.userId || '');
    if (actorId) {
      recordOrderAudit(db, {
        orderId,
        actorUserId: actorId,
        action: 'order.internal_label_updated',
        details: { internal_label: label },
      });
    }
    const updated = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId);
    res.json({ order: parseRowJson(updated) });
  } catch (error: any) {
    console.error('[Orders] internal-label update failed:', error);
    res.status(500).json({ error: 'Internal server error' });
  }
});

router.post('/:id/finish-later', orderWriteRateLimit, requirePermission('held-orders.manage'), (req: Request, res: Response) => {
  try {
    const orderId = String(req.params.id);
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow | undefined;
    if (!order) return res.status(404).json({ error: 'Order not found' });
    if (['completed', 'cancelled'].includes(order.status || '')) {
      return res.status(400).json({ error: 'Cannot finish later a completed or cancelled order' });
    }
    const paidBill = db.prepare("SELECT 1 FROM bills WHERE order_id = ? AND payment_status = 'paid' LIMIT 1").get(orderId);
    if (paidBill) {
      return res.status(400).json({ error: 'Cannot finish later a paid order' });
    }

    const keepTable = Boolean(req.body?.keep_table);
    const actorId = String(req.user?.userId || '');
    const nowStr = now();

    withTxn(() => {
      if (!keepTable && order.table_id) {
        db.prepare('UPDATE orders SET table_id = NULL, updated_at = ? WHERE id = ?').run(nowStr, orderId);
        const remainingTableOrder = db.prepare(`
          SELECT 1 FROM orders WHERE table_id = ? AND id != ? AND status NOT IN ('completed', 'cancelled') LIMIT 1
        `).get(order.table_id, orderId);
        if (!remainingTableOrder) {
          db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?").run(nowStr, order.table_id);
        }
      }
      if (actorId) {
        recordOrderAudit(db, {
          orderId,
          actorUserId: actorId,
          action: 'order.finished_later',
          details: { keep_table: keepTable, detached_table_id: !keepTable ? order.table_id : null },
        });
      }
    });

    const updated = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId);
    res.json({ order: parseRowJson(updated) });
  } catch (error: any) {
    console.error('[Orders] finish-later failed:', error);
    res.status(500).json({ error: 'Internal server error' });
  }
});

router.post('/:id/defer-payment', orderWriteRateLimit, requirePermission('orders.status.update'), (req: Request, res: Response) => {
  try {
    const orderId = String(req.params.id);
    const db = getDatabase();
    const order = db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId) as OrderRow | undefined;
    if (!order) return res.status(404).json({ error: 'Order not found' });
    if (['completed', 'cancelled'].includes(order.status || '')) {
      return res.status(400).json({ error: 'Cannot defer payment for completed or cancelled order' });
    }

    // Customer requirement
    const customerId = req.body?.customer_id || order.customer_id;
    if (!customerId) {
      return res.status(400).json({ error: 'A customer must be linked to defer payment' });
    }
    const customer = db.prepare('SELECT * FROM customers WHERE id = ?').get(customerId);
    if (!customer) {
      return res.status(400).json({ error: 'Customer not found' });
    }

    // Reason requirement
    const reason = typeof req.body?.reason === 'string' ? req.body.reason.trim() : '';
    if (!reason) {
      return res.status(400).json({ error: 'A deferred payment reason is required' });
    }

    // Manager / Owner authorization requirement
    const currentUser = req.user;
    let authorizedBy = '';
    if (currentUser && hasRole(String(currentUser.role || ''), ROLE_ACCESS.ownerManager)) {
      authorizedBy = String(currentUser.userId || '');
    } else {
      const overridePin = req.body?.manager_pin || req.body?.override_pin;
      if (!overridePin) {
        return res.status(403).json({ error: 'Manager or owner PIN authorization required' });
      }
      const clientIp = req.ip || req.socket.remoteAddress || 'unknown';
      const rateLimitKey = `pin:${clientIp}:defer_payment`;
      if (!checkPinRateLimit(rateLimitKey)) {
        return res.status(429).json({ error: 'Too many PIN attempts. Try again in 15 minutes.' });
      }
      const managerUser = (db.prepare('SELECT * FROM users WHERE is_active = 1 AND pin_hash IS NOT NULL').all() as UserPinRow[])
        .find((candidate) => hasRole(candidate.role, ROLE_ACCESS.ownerManager) && verifyPin(candidate.pin_hash, overridePin));
      if (!managerUser) {
        recordFailedPinAttempt(rateLimitKey);
        return res.status(403).json({ error: 'Invalid manager PIN' });
      }
      resetPinRateLimit(rateLimitKey);
      authorizedBy = String(managerUser.id);
    }

    // Financial lifecycle: single source of truth is bills.payment_status = 'deferred'
    const bill = getOrCreateBillForOrder(db, orderId);
    if (bill.payment_status === 'paid') {
      return res.status(400).json({ error: 'Bill is already fully paid' });
    }

    const actorId = String(currentUser?.userId || '');
    const nowStr = now();

    withTxn(() => {
      if (customerId !== order.customer_id) {
        db.prepare('UPDATE orders SET customer_id = ?, updated_at = ? WHERE id = ?').run(customerId, nowStr, orderId);
        db.prepare('UPDATE bills SET customer_id = ?, updated_at = ? WHERE id = ?').run(customerId, nowStr, bill.id);
      }
      db.prepare(`
        UPDATE bills
        SET payment_status = 'deferred',
            deferred_at = ?,
            deferred_by_user_id = ?,
            deferred_reason = ?,
            deferred_authorized_by = ?,
            updated_at = ?
        WHERE id = ?
      `).run(nowStr, actorId, reason, authorizedBy, nowStr, bill.id);

      // Service order completed; table released
      db.prepare("UPDATE orders SET status = 'completed', updated_at = ? WHERE id = ?").run(nowStr, orderId);
      if (order.table_id) {
        const remainingTableOrder = db.prepare(`
          SELECT 1 FROM orders WHERE table_id = ? AND id != ? AND status NOT IN ('completed', 'cancelled') LIMIT 1
        `).get(order.table_id, orderId);
        if (!remainingTableOrder) {
          db.prepare("UPDATE tables SET status = 'available', updated_at = ? WHERE id = ?").run(nowStr, order.table_id);
        }
      }

      recordOrderAudit(db, {
        orderId,
        actorUserId: actorId,
        action: 'bill.payment_deferred',
        details: {
          bill_id: bill.id,
          customer_id: customerId,
          amount: bill.balance,
          reason,
          authorized_by: authorizedBy,
          timestamp: nowStr,
        },
      });
    });

    const updatedOrder = parseRowJson(db.prepare('SELECT * FROM orders WHERE id = ?').get(orderId));
    const updatedBill = parseRowJson(db.prepare('SELECT * FROM bills WHERE id = ?').get(bill.id));
    res.json({ order: updatedOrder, bill: updatedBill });
  } catch (error: any) {
    console.error('[Orders] defer-payment failed:', error);
    res.status(500).json({ error: 'Internal server error' });
  }
});

router.post('/:id/transfer-items', orderWriteRateLimit, requirePermission('tables.orders.move'), (req: Request, res: Response) => {
  try {
    const sourceOrderId = String(req.params.id);
    const db = getDatabase();
    const sourceOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(sourceOrderId) as OrderRow | undefined;
    if (!sourceOrder) return res.status(404).json({ error: 'Source order not found' });
    if (['completed', 'cancelled'].includes(sourceOrder.status || '')) {
      return res.status(400).json({ error: 'Cannot transfer items from a completed or cancelled order' });
    }

    // Block item transfer/splitting after ANY confirmed payment has been recorded
    const bill = db.prepare('SELECT * FROM bills WHERE order_id = ? ORDER BY id LIMIT 1').get(sourceOrderId) as { paid_amount?: number; payment_status?: string } | undefined;
    if (bill && (Number(bill.paid_amount || 0) > 0 || ['paid', 'partial', 'refunded', 'partially_refunded'].includes(bill.payment_status || ''))) {
      return res.status(409).json({ error: 'Cannot split or transfer items from an order with confirmed payments. Settle or refund the bill first.' });
    }

    const itemsToTransfer = req.body?.items;
    if (!Array.isArray(itemsToTransfer) || itemsToTransfer.length === 0) {
      return res.status(400).json({ error: 'At least one item must be specified for transfer' });
    }

    // Validate requested items
    for (const reqItem of itemsToTransfer) {
      const orderItemId = Number(reqItem.order_item_id);
      const qty = Number(reqItem.quantity);
      if (!Number.isSafeInteger(orderItemId) || orderItemId <= 0) {
        return res.status(400).json({ error: 'Invalid order_item_id' });
      }
      if (!Number.isSafeInteger(qty) || qty <= 0) {
        return res.status(400).json({ error: 'Quantity must be a positive integer' });
      }
      const existingItem = db.prepare('SELECT * FROM order_items WHERE id = ? AND order_id = ?').get(orderItemId, sourceOrderId) as OrderItemRow | undefined;
      if (!existingItem) {
        return res.status(404).json({ error: `Item ${orderItemId} does not belong to source order` });
      }
      if (['cancelled', 'voided'].includes(existingItem.status)) {
        return res.status(400).json({ error: `Cannot transfer cancelled or voided item ${orderItemId}` });
      }
      if (qty > existingItem.quantity) {
        return res.status(400).json({ error: `Cannot transfer quantity ${qty} greater than existing quantity ${existingItem.quantity}` });
      }
    }

    let targetOrderId: number | string | null = req.body?.target_order_id ? Number(req.body.target_order_id) : null;
    if (targetOrderId && Number(targetOrderId) === Number(sourceOrderId)) {
      return res.status(400).json({ error: 'Cannot transfer items to the same order' });
    }

    const authenticatedUserId = String(req.user?.userId || sourceOrder.user_id || 'system');
    const nowStr = now();

    const transferResult = withTxn(() => {
      if (targetOrderId) {
        const targetOrder = db.prepare('SELECT * FROM orders WHERE id = ?').get(targetOrderId) as OrderRow | undefined;
        if (!targetOrder) throw Object.assign(new Error('Target order not found'), { statusCode: 404 });
        if (['completed', 'cancelled'].includes(targetOrder.status || '')) {
          throw Object.assign(new Error('Target order is completed or cancelled'), { statusCode: 400 });
        }
        const targetBill = db.prepare('SELECT * FROM bills WHERE order_id = ? ORDER BY id LIMIT 1').get(targetOrderId) as { paid_amount?: number; payment_status?: string } | undefined;
        if (targetBill && (Number(targetBill.paid_amount || 0) > 0 || ['paid', 'partial'].includes(targetBill.payment_status || ''))) {
          throw Object.assign(new Error('Cannot transfer items into an order with confirmed payments'), { statusCode: 409 });
        }
      } else if (req.body?.target_table_id) {
        const targetTableId = req.body.target_table_id;
        const targetTable = db.prepare('SELECT * FROM tables WHERE id = ?').get(targetTableId) as { id: string } | undefined;
        if (!targetTable) throw Object.assign(new Error('Target table not found'), { statusCode: 404 });

        const activeTableOrder = db.prepare("SELECT * FROM orders WHERE table_id = ? AND status NOT IN ('completed', 'cancelled') ORDER BY id DESC LIMIT 1").get(targetTableId) as OrderRow | undefined;
        if (activeTableOrder) {
          const targetBill = db.prepare('SELECT * FROM bills WHERE order_id = ? ORDER BY id LIMIT 1').get(activeTableOrder.id) as { paid_amount?: number; payment_status?: string } | undefined;
          if (targetBill && (Number(targetBill.paid_amount || 0) > 0 || ['paid', 'partial'].includes(targetBill.payment_status || ''))) {
            throw Object.assign(new Error('Target table active order has confirmed payments'), { statusCode: 409 });
          }
          targetOrderId = Number(activeTableOrder.id);
        } else {
          const newOrderNumber = generateOrderNumber();
          const insOrder = db.prepare(`
            INSERT INTO orders (order_number, table_id, customer_id, user_id, type, internal_label, status, created_at, updated_at)
            VALUES (?, ?, ?, ?, 'dine_in', ?, 'pending', ?, ?)
          `).run(newOrderNumber, targetTableId, sourceOrder.customer_id, authenticatedUserId, req.body?.target_internal_label || null, nowStr, nowStr);
          targetOrderId = Number(insOrder.lastInsertRowid);
          db.prepare("UPDATE tables SET status = 'occupied', updated_at = ? WHERE id = ?").run(nowStr, targetTableId);
        }
      } else {
        const newOrderNumber = generateOrderNumber();
        const targetType = ['takeaway', 'delivery', 'online', 'dine_in'].includes(req.body?.target_type) ? req.body.target_type : 'takeaway';
        const insOrder = db.prepare(`
          INSERT INTO orders (order_number, table_id, customer_id, user_id, type, internal_label, status, created_at, updated_at)
          VALUES (?, NULL, ?, ?, ?, ?, 'pending', ?, ?)
        `).run(newOrderNumber, sourceOrder.customer_id, authenticatedUserId, targetType, req.body?.target_internal_label || null, nowStr, nowStr);
        targetOrderId = Number(insOrder.lastInsertRowid);
      }

      if (targetOrderId === null) {
        throw Object.assign(new Error('Target order could not be established'), { statusCode: 500 });
      }

      // Transfer items
      for (const reqItem of itemsToTransfer) {
        const orderItemId = Number(reqItem.order_item_id);
        const qty = Number(reqItem.quantity);
        const itemRow = db.prepare('SELECT * FROM order_items WHERE id = ?').get(orderItemId) as (OrderItemRow & {
          inventory_deducted_quantity?: number;
          inventory_product_id?: string | null;
          recipe_snapshot?: string | null;
          product_sku?: string | null;
          tax_amount?: number;
          tax_breakdown?: string | null;
          tax_snapshot?: string | null;
          tax_type?: string | null;
          discount_amount?: number;
          variant_selection?: string | null;
          modifier_selection?: string | null;
          special_instructions?: string | null;
        }) | undefined;
        if (!itemRow) continue;

        if (qty === itemRow.quantity) {
          // Whole item transfer: move item row intact
          db.prepare('UPDATE order_items SET order_id = ?, updated_at = ? WHERE id = ?').run(targetOrderId, nowStr, itemRow.id);
        } else {
          // Partial quantity split: prorate inventory and amounts
          const r = qty / itemRow.quantity;
          const curInvQty = itemRow.inventory_deducted_quantity || 0;
          const targetInvQty = Number((curInvQty * r).toFixed(4));
          const sourceInvQty = Number((curInvQty - targetInvQty).toFixed(4));
          const remQty = itemRow.quantity - qty;

          let sourceRecipeSnapshotStr = itemRow.recipe_snapshot;
          let targetRecipeSnapshotStr = itemRow.recipe_snapshot;

          if (itemRow.recipe_snapshot) {
            try {
              const snap = JSON.parse(itemRow.recipe_snapshot);
              if (snap && Array.isArray(snap.components)) {
                const targetComponents = snap.components.map((c: any) => ({
                  ...c,
                  quantity: roundQuantity(c.quantity * r),
                }));
                const sourceComponents = snap.components.map((c: any) => ({
                  ...c,
                  quantity: roundQuantity(c.quantity * (1 - r)),
                }));
                targetRecipeSnapshotStr = JSON.stringify({ ...snap, components: targetComponents });
                sourceRecipeSnapshotStr = JSON.stringify({ ...snap, components: sourceComponents });
              }
            } catch {}
          }

          db.prepare(`
            UPDATE order_items
            SET quantity = ?, inventory_deducted_quantity = ?, subtotal = ?, recipe_snapshot = ?, updated_at = ?
            WHERE id = ?
          `).run(remQty, sourceInvQty, remQty * itemRow.unit_price, sourceRecipeSnapshotStr, nowStr, itemRow.id);

          const insNewItem = db.prepare(`
            INSERT INTO order_items (
              order_id, product_id, product_name, product_sku, unit_price, quantity,
              inventory_deducted_quantity, inventory_product_id, subtotal, tax_amount,
              tax_breakdown, tax_snapshot, tax_type, discount_amount, total,
              variant_selection, modifier_selection, special_instructions,
              recipe_snapshot, status, created_at, updated_at
            ) VALUES (
              ?, ?, ?, ?, ?, ?,
              ?, ?, ?, ?,
              ?, ?, ?, ?, ?,
              ?, ?, ?,
              ?, ?, ?, ?
            )
          `).run(
            targetOrderId, itemRow.product_id, itemRow.product_name, itemRow.product_sku, itemRow.unit_price, qty,
            targetInvQty, itemRow.inventory_product_id, qty * itemRow.unit_price, (itemRow.tax_amount ? itemRow.tax_amount * r : 0),
            itemRow.tax_breakdown, itemRow.tax_snapshot, itemRow.tax_type, (itemRow.discount_amount ? itemRow.discount_amount * r : 0), (itemRow.total ? itemRow.total * r : 0),
            itemRow.variant_selection, itemRow.modifier_selection, itemRow.special_instructions,
            targetRecipeSnapshotStr, itemRow.status, nowStr, nowStr
          );
          const newOrderItemId = insNewItem.lastInsertRowid;

          const addons = db.prepare('SELECT * FROM order_item_addons WHERE order_item_id = ?').all(itemRow.id) as Array<{
            addon_id: string;
            addon_name: string;
            price: number;
            quantity: number;
          }>;
          for (const addon of addons) {
            db.prepare(`
              INSERT INTO order_item_addons (order_item_id, addon_id, addon_name, price, quantity, created_at)
              VALUES (?, ?, ?, ?, ?, ?)
            `).run(newOrderItemId, addon.addon_id, addon.addon_name, addon.price, addon.quantity, nowStr);
          }
        }
      }

      const updatedSource = recalculateAndPersistOrder(db, sourceOrderId);
      const updatedTarget = recalculateAndPersistOrder(db, targetOrderId);

      recordOrderAudit(db, {
        orderId: sourceOrderId,
        actorUserId: authenticatedUserId,
        action: 'order.items_transferred_out',
        details: { target_order_id: targetOrderId, items: itemsToTransfer },
      });
      recordOrderAudit(db, {
        orderId: targetOrderId,
        actorUserId: authenticatedUserId,
        action: 'order.items_transferred_in',
        details: { source_order_id: sourceOrderId, items: itemsToTransfer },
      });

      const sourceTable = sourceOrder.table_id ? db.prepare('SELECT * FROM tables WHERE id = ?').get(sourceOrder.table_id) as Record<string, unknown> | undefined : null;
      const targetTable = updatedTarget && typeof updatedTarget === 'object' && 'table_id' in updatedTarget && (updatedTarget as { table_id?: unknown }).table_id
        ? db.prepare('SELECT * FROM tables WHERE id = ?').get((updatedTarget as { table_id: string }).table_id) as Record<string, unknown> | undefined
        : null;

      return {
        source_order: updatedSource,
        target_order: updatedTarget,
        sourceOrder: updatedSource,
        targetOrder: updatedTarget,
        sourceTable,
        targetTable,
      };
    });

    notifyKdsUpdate();
    notifyOrderUpdated();
    broadcastWsEvent('tables_updated', {
      sourceTable: transferResult.sourceTable,
      targetTable: transferResult.targetTable,
    });
    broadcastWsEvent('orders_updated', {
      source_order: transferResult.source_order,
      target_order: transferResult.target_order,
      sourceOrder: transferResult.sourceOrder,
      targetOrder: transferResult.targetOrder,
    });
    res.json(transferResult);
  } catch (error: any) {
    console.error('[Orders] transfer-items failed:', error);
    res.status(error.statusCode || 500).json({ error: error.statusCode ? error.message : 'Internal server error' });
  }
});

export function releaseDueScheduledOrders(): number {
  const db = getDatabase();
  const currentIso = now();
  const dueOrders = db.prepare(`
    SELECT id FROM orders
    WHERE status = 'scheduled'
      AND scheduled_for IS NOT NULL
      AND scheduled_for <= ?
  `).all(currentIso) as Array<{ id: number }>;

  if (dueOrders.length === 0) return 0;

  const releasedIds: number[] = [];
  withTxn(() => {
    for (const row of dueOrders) {
      const hasKitchenItems = Boolean(db.prepare(`
        SELECT 1 FROM order_items
        WHERE order_id = ? AND status = 'scheduled' AND COALESCE(skip_kitchen, 0) = 0
        LIMIT 1
      `).get(row.id));

      db.prepare(`
        UPDATE order_items
        SET status = 'pending', updated_at = ?
        WHERE order_id = ? AND status = 'scheduled' AND COALESCE(skip_kitchen, 0) = 0
      `).run(currentIso, row.id);

      const nextStatus = hasKitchenItems ? 'pending' : 'ready';
      const updated = db.prepare(`
        UPDATE orders
        SET status = ?, updated_at = ?
        WHERE id = ? AND status = 'scheduled'
      `).run(nextStatus, currentIso, row.id);
      if (updated.changes > 0) {
        releasedIds.push(row.id);
      }
    }
  });

  if (releasedIds.length > 0) {
    notifyKdsUpdate();
    notifyOrderUpdated();
    broadcastWsEvent('orders_updated', { released_order_ids: releasedIds });
  }
  return releasedIds.length;
}

export const orderRoutes = router;
