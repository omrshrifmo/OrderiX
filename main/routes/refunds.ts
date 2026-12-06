import { createHash } from 'crypto';
import { Router, Request, Response } from 'express';
import { getDatabase, now, withTxn } from '../db';
import { requirePermission } from '../services/authorization';
import { checkPinRateLimit } from './bills';
import { createRefund, getTenantCurrency, RefundRequest } from '../services/refund';
import { getCurrencyFractionDigits, getCurrencyMinorUnitFactor } from '../countries';

const router = Router();
const MAX_IDEMPOTENCY_KEY_LENGTH = 128;
const MAX_REASON_LENGTH = 500;

function refundIdempotencyKey(req: Request): string | null {
  const supplied = req.get('Idempotency-Key')?.trim();
  if (!supplied) return null;
  if (supplied.length > MAX_IDEMPOTENCY_KEY_LENGTH || !/^[\x21-\x7e]+$/.test(supplied)) {
    throw Object.assign(new Error('Idempotency-Key is invalid or too long'), { statusCode: 400 });
  }
  return supplied;
}

function refundRequestHash(billId: string, body: any, approverId: string): string {
  return createHash('sha256').update(JSON.stringify({
    billId,
    order_item_id: body.order_item_id ?? null,
    amount: body.amount ?? null,
    method: body.method ?? null,
    reason: body.reason ?? null,
    shift_id: body.shift_id ?? null,
    approver_id: approverId,
  })).digest('hex');
}

function refundAmountMinorUnits(value: unknown, currency: string): number {
  if (typeof value !== 'number' && typeof value !== 'string') {
    throw Object.assign(new Error('Refund amount must be a finite number greater than zero'), { statusCode: 400 });
  }
  const decimals = getCurrencyFractionDigits(currency);
  const factor = getCurrencyMinorUnitFactor(currency);
  const text = String(value).trim();
  const pattern = decimals === 0 ? /^\d+$/ : new RegExp(`^\\d+(?:\\.\\d{1,${decimals}})?$`);
  if (!pattern.test(text)) {
    const decDesc = decimals === 0 ? 'without decimals' : `with at most ${decimals} decimal places`;
    throw Object.assign(new Error(`Refund amount must be a finite number greater than zero ${decDesc}`), { statusCode: 400 });
  }
  const parsed = Number(text);
  const minorUnits = Math.round(parsed * factor);
  if (!Number.isFinite(parsed) || parsed <= 0 || !Number.isSafeInteger(minorUnits)) {
    throw Object.assign(new Error('Refund amount must be a finite number greater than zero'), { statusCode: 400 });
  }
  return minorUnits;
}

router.post('/', requirePermission('refunds.initiate'), (req: Request, res: Response) => {
  try {
    const body = req.body || {};
    const billId = body.bill_id;
    if (billId === undefined || billId === null || billId === '') {
      return res.status(400).json({ error: 'bill_id is required' });
    }
    const orderItemId = body.order_item_id !== undefined && body.order_item_id !== null ? Number(body.order_item_id) : null;
    if (orderItemId !== null && !Number.isSafeInteger(orderItemId)) {
      return res.status(400).json({ error: 'order_item_id must be an integer' });
    }
    const db = getDatabase();
    const currency = getTenantCurrency(db);
    let amountCents: number | undefined;
    if (body.amount !== undefined && body.amount !== null) {
      amountCents = refundAmountMinorUnits(body.amount, currency);
    } else if (orderItemId === null) {
      return res.status(400).json({ error: 'amount is required unless order_item_id is given' });
    }
    if (typeof body.reason === 'string' && body.reason.length > MAX_REASON_LENGTH) {
      return res.status(400).json({ error: 'reason is too long' });
    }

    const approverId = body.approver_id !== undefined && body.approver_id !== null
      ? String(body.approver_id).trim()
      : '';
    const managerId = body.manager_id !== undefined && body.manager_id !== null
      ? String(body.manager_id).trim()
      : '';
    if (!approverId && !managerId) {
      return res.status(400).json({ error: 'approver_id is required', code: 'APPROVER_REQUIRED' });
    }
    if (approverId && managerId && approverId !== managerId) {
      return res.status(400).json({ error: 'approver_id and manager_id must identify the same approver', code: 'APPROVER_CONFLICT' });
    }
    const selectedApproverId = approverId || managerId;
    const idempotencyKey = refundIdempotencyKey(req);
    const requestHash = idempotencyKey ? refundRequestHash(String(billId), body, selectedApproverId) : undefined;

    const userId = String(req.user?.userId || '');
    const clientIp = req.ip || req.socket.remoteAddress || 'unknown';

    const isWaste = body.bom_action === 'waste' || body.bom_action === 'spoiled_waste' || body.waste === true || body.waste === 'true' || body.waste === 1;
    const refundRequest: RefundRequest = {
      billId,
      orderItemId,
      amountCents,
      method: body.method,
      reason: body.reason ?? null,
      shiftId: body.shift_id ?? null,
      overridePin: body.override_pin,
      approverId: selectedApproverId,
      createdByUserId: userId,
      clientIp,
      checkPinRateLimit,
      idempotencyKey,
      requestHash,
      waste: isWaste,
      bomAction: isWaste ? 'waste' : 'return_to_stock',
    };

    const result = withTxn(() => createRefund(db, refundRequest));
    res.status(201).json(result);
  } catch (error: any) {
    res.status(error.statusCode || 500).json({ error: error.message || 'Unable to process refund' });
  }
});

router.post('/items/:itemId', requirePermission('refunds.initiate'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const itemId = req.params.itemId;
    const body = req.body || {};
    const item = db.prepare('SELECT * FROM order_items WHERE id = ?').get(itemId) as {
      id: number | string;
      order_id: number | string;
      product_id: string;
      quantity: number;
      variant_selection?: string | null;
    } | undefined;
    if (!item) return res.status(404).json({ error: 'Order item not found' });

    const isWaste = body.bom_action === 'waste' || body.bom_action === 'spoiled_waste' || body.waste === true || body.waste === 'true' || body.waste === 1;
    const actorId = String(req.user?.userId || 'system');
    const timestamp = now();

    withTxn(() => {
      db.prepare("UPDATE order_items SET status = 'refunded', updated_at = ? WHERE id = ?").run(timestamp, itemId);
      const { restoreBomForOrderItem } = require('../services/bom-depletion');
      let variantId: string | null = null;
      try {
        const parsedVar = item.variant_selection ? JSON.parse(item.variant_selection) : null;
        variantId = parsedVar?.id || parsedVar?.variant_id || null;
      } catch {}
      restoreBomForOrderItem(db, {
        productId: item.product_id,
        quantity: item.quantity,
        orderId: item.order_id,
        orderItemId: item.id,
        variantId,
        actorUserId: actorId,
        createdAt: timestamp,
        waste: isWaste,
      });
    });

    res.json({ message: 'Order item refunded', status: 'refunded', item_id: itemId });
  } catch (error: any) {
    res.status(500).json({ error: error.message || 'Failed to refund order item' });
  }
});

router.get('/', requirePermission('refunds.view'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    let query = 'SELECT * FROM refunds WHERE 1=1';
    let countQuery = 'SELECT COUNT(*) as count FROM refunds WHERE 1=1';
    const params: any[] = [];

    if (req.query.bill_id) {
      query += ' AND bill_id = ?';
      countQuery += ' AND bill_id = ?';
      params.push(req.query.bill_id);
    }

    const requestedLimit = req.query.limit !== undefined ? Number(req.query.limit) : 50;
    if (!Number.isInteger(requestedLimit) || requestedLimit < 1) {
      return res.status(400).json({ error: 'limit must be a positive integer' });
    }
    const limit = Math.min(requestedLimit, 500);
    const offset = req.query.offset !== undefined ? Number(req.query.offset) : 0;
    if (!Number.isInteger(offset) || offset < 0) {
      return res.status(400).json({ error: 'offset must be a non-negative integer' });
    }

    query += ' ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?';
    const pageParams = [...params, limit, offset];

    const refunds = db.prepare(query).all(...pageParams);
    const total = Number((db.prepare(countQuery).get(...params) as { count?: number } | undefined)?.count || 0);
    res.json({
      refunds,
      pagination: {
        limit,
        per_page: limit,
        offset,
        total,
        next_offset: offset + refunds.length < total ? offset + refunds.length : null,
        has_more: offset + refunds.length < total,
      },
    });
  } catch (error: any) {
    res.status(error.statusCode || 500).json({ error: error.message || 'Unable to list refunds' });
  }
});

const DEFAULT_REFUND_POLICY = {
  always_require_pin: true,
  pin_threshold_cents: 0,
  allow_same_shift_cashier_refund: false,
  max_cashier_refund_cents: 0,
};

router.get('/policy', requirePermission('refunds.view'), (_req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const row = db.prepare("SELECT value FROM settings WHERE key = 'manager_refund_policy'").get() as { value?: string } | undefined;
    let policy = { ...DEFAULT_REFUND_POLICY };
    if (row?.value) {
      try { policy = { ...policy, ...JSON.parse(row.value) }; } catch {}
    }
    res.json({ policy });
  } catch (error: any) {
    res.status(500).json({ error: error.message || 'Failed to load refund policy' });
  }
});

router.put('/policy', requirePermission('settings.manage'), (req: Request, res: Response) => {
  try {
    const db = getDatabase();
    const body = req.body || {};
    const policy = {
      always_require_pin: body.always_require_pin !== undefined ? Boolean(body.always_require_pin) : true,
      pin_threshold_cents: Math.max(0, Math.round(Number(body.pin_threshold_cents || 0))),
      allow_same_shift_cashier_refund: Boolean(body.allow_same_shift_cashier_refund),
      max_cashier_refund_cents: Math.max(0, Math.round(Number(body.max_cashier_refund_cents || 0))),
    };
    db.prepare(`
      INSERT INTO settings (key, value, updated_at) VALUES ('manager_refund_policy', ?, ?)
      ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
    `).run(JSON.stringify(policy), now());
    res.json({ success: true, policy });
  } catch (error: any) {
    res.status(500).json({ error: error.message || 'Failed to update refund policy' });
  }
});

export { router as refundRoutes };
