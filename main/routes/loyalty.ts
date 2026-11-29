import crypto from 'node:crypto';
import { Router, type Request, type Response } from 'express';
import { getDatabase, setSettingValue, now } from '../db';
import { asyncHandler } from '../middleware/async-handler';
import { requirePermission } from '../services/authorization';
import {
  dispatchSmsMessage,
  evaluateLoyaltyEarn,
  findInactiveWinbackCandidates,
  getLoyaltyMessagingGuides,
  issueOfflineVoucher,
  readSmsConfig,
  readSmtpConfig,
  redeemVoucher,
  sendSmtpEmail,
  verifyVoucher,
  type LoyaltyRuleRecord,
} from '../services/loyalty-engine';
import { getStatus as getWhatsappStatus, sendMessage as sendWhatsappMessage } from '../services/whatsapp';

export const loyaltyRoutes = Router();

loyaltyRoutes.get('/rules', requirePermission('customers.view'), (_req: Request, res: Response) => {
  const db = getDatabase();
  const rules = db.prepare('SELECT * FROM loyalty_rules ORDER BY created_at DESC').all() as LoyaltyRuleRecord[];
  res.json({ rules, guides: getLoyaltyMessagingGuides() });
});

loyaltyRoutes.post('/rules', requirePermission('customers.maintenance'), (req: Request, res: Response) => {
  const db = getDatabase();
  const body = (req.body || {}) as Record<string, unknown>;
  const name = String(body.name || '').trim();
  if (!name) {
    return res.status(400).json({ error: 'Rule name is required' });
  }
  const id = crypto.randomUUID();
  const ruleType = String(body.rule_type || 'points_per_currency');
  const minSpend = Math.max(0, Number(body.min_spend || 0));
  const multiplier = Math.max(0.1, Number(body.points_multiplier || 1));
  const rewardTier = String(body.reward_tier || 'bronze');
  const isActive = body.is_active === false || body.is_active === 0 ? 0 : 1;

  db.prepare(`
    INSERT INTO loyalty_rules (id, name, rule_type, min_spend, points_multiplier, reward_tier, is_active, created_at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?)
  `).run(id, name, ruleType, minSpend, multiplier, rewardTier, isActive, now());

  const rule = db.prepare('SELECT * FROM loyalty_rules WHERE id = ?').get(id) as LoyaltyRuleRecord;
  return res.status(201).json({ rule });
});

loyaltyRoutes.delete('/rules/:id', requirePermission('customers.maintenance'), (req: Request, res: Response) => {
  const db = getDatabase();
  const result = db.prepare('DELETE FROM loyalty_rules WHERE id = ?').run(String(req.params.id));
  if (result.changes === 0) return res.status(404).json({ error: 'Rule not found' });
  return res.json({ success: true });
});

loyaltyRoutes.post('/evaluate', requirePermission('customers.view'), (req: Request, res: Response) => {
  const db = getDatabase();
  const body = (req.body || {}) as Record<string, unknown>;
  const spend = Number(body.spend_amount || 0);
  const customerId = body.customer_id ? String(body.customer_id) : null;
  const hour = body.hour !== undefined ? Number(body.hour) : undefined;
  return res.json(evaluateLoyaltyEarn(db, spend, customerId, hour));
});

loyaltyRoutes.get('/vouchers', requirePermission('customers.view'), (_req: Request, res: Response) => {
  const db = getDatabase();
  const vouchers = db.prepare('SELECT * FROM loyalty_vouchers ORDER BY created_at DESC LIMIT 200').all();
  res.json({ vouchers });
});

loyaltyRoutes.post('/vouchers', requirePermission('customers.maintenance'), asyncHandler(async (req: Request, res: Response) => {
  const db = getDatabase();
  const body = (req.body || {}) as Record<string, unknown>;
  const discountValue = Number(body.discount_value);
  if (!Number.isFinite(discountValue) || discountValue <= 0) {
    return res.status(400).json({ error: 'Positive discount_value is required' });
  }
  const issued = await issueOfflineVoucher(db, {
    customer_id: body.customer_id ? String(body.customer_id) : null,
    discount_type: body.discount_type === 'fixed' ? 'fixed' : 'percent',
    discount_value: discountValue,
    min_spend: Number(body.min_spend || 0),
    valid_days: Number(body.valid_days || 30),
    code_prefix: body.code_prefix ? String(body.code_prefix) : undefined,
  });
  return res.status(201).json(issued);
}));

loyaltyRoutes.post('/vouchers/verify', (req: Request, res: Response) => {
  const db = getDatabase();
  const body = (req.body || {}) as Record<string, unknown>;
  const codeOrPayload = String(body.code || body.qr_payload || '').trim();
  if (!codeOrPayload) return res.status(400).json({ error: 'Voucher code or QR payload is required' });
  const orderTotal = Number(body.order_total || 0);
  return res.json(verifyVoucher(db, codeOrPayload, orderTotal));
});

loyaltyRoutes.post('/vouchers/redeem', requirePermission('pos.use'), (req: Request, res: Response) => {
  const db = getDatabase();
  const body = (req.body || {}) as Record<string, unknown>;
  const codeOrPayload = String(body.code || body.qr_payload || '').trim();
  const orderId = String(body.order_id || '').trim();
  const orderTotal = Number(body.order_total || 0);
  if (!codeOrPayload || !orderId) {
    return res.status(400).json({ error: 'code and order_id are required' });
  }
  const outcome = redeemVoucher(db, codeOrPayload, orderId, orderTotal);
  if (!outcome.redeemed) {
    return res.status(409).json(outcome);
  }
  return res.json(outcome);
});

loyaltyRoutes.get('/winback/candidates', requirePermission('customers.view'), (req: Request, res: Response) => {
  const db = getDatabase();
  const days = Number(req.query.inactive_days || 30);
  const limit = Number(req.query.limit || 100);
  const candidates = findInactiveWinbackCandidates(db, days, limit);
  res.json({ inactive_days: days, count: candidates.length, candidates });
});

loyaltyRoutes.get('/messaging/config', requirePermission('settings.view'), (_req: Request, res: Response) => {
  const smtp = readSmtpConfig();
  const sms = readSmsConfig();
  res.json({
    smtp: { ...smtp, pass: smtp.pass ? '***' : '' },
    sms: { ...sms, passwordOrToken: sms.passwordOrToken ? '***' : '' },
    guides: getLoyaltyMessagingGuides(),
  });
});

loyaltyRoutes.post('/messaging/config', requirePermission('settings.manage'), (req: Request, res: Response) => {
  const body = (req.body || {}) as {
    smtp?: Partial<ReturnType<typeof readSmtpConfig>>;
    sms?: Partial<ReturnType<typeof readSmsConfig>>;
  };
  if (body.smtp) {
    if (body.smtp.host !== undefined) setSettingValue('loyalty_smtp_host', String(body.smtp.host));
    if (body.smtp.port !== undefined) setSettingValue('loyalty_smtp_port', String(body.smtp.port));
    if (body.smtp.secure !== undefined) setSettingValue('loyalty_smtp_secure', body.smtp.secure ? '1' : '0');
    if (body.smtp.user !== undefined) setSettingValue('loyalty_smtp_user', String(body.smtp.user));
    if (body.smtp.pass !== undefined && body.smtp.pass !== '***') setSettingValue('loyalty_smtp_pass', String(body.smtp.pass));
    if (body.smtp.from !== undefined) setSettingValue('loyalty_smtp_from', String(body.smtp.from));
  }
  if (body.sms) {
    if (body.sms.provider !== undefined) setSettingValue('loyalty_sms_provider', String(body.sms.provider));
    if (body.sms.endpointUrl !== undefined) setSettingValue('loyalty_sms_endpoint', String(body.sms.endpointUrl));
    if (body.sms.username !== undefined) setSettingValue('loyalty_sms_username', String(body.sms.username));
    if (body.sms.passwordOrToken !== undefined && body.sms.passwordOrToken !== '***') {
      setSettingValue('loyalty_sms_token', String(body.sms.passwordOrToken));
    }
    if (body.sms.senderId !== undefined) setSettingValue('loyalty_sms_sender_id', String(body.sms.senderId));
  }
  res.json({ success: true });
});

loyaltyRoutes.post('/messaging/test-email', requirePermission('settings.manage'), asyncHandler(async (req: Request, res: Response) => {
  const body = (req.body || {}) as Record<string, unknown>;
  const to = String(body.to || '').trim();
  const subject = String(body.subject || 'OrderiX Loyalty Test');
  const message = String(body.message || 'Encrypted SMTP test from OrderiX.');
  const result = await sendSmtpEmail(readSmtpConfig(), to, subject, message);
  res.json(result);
}));

loyaltyRoutes.post('/messaging/test-sms', requirePermission('settings.manage'), asyncHandler(async (req: Request, res: Response) => {
  const body = (req.body || {}) as Record<string, unknown>;
  const phone = String(body.phone || '').trim();
  const message = String(body.message || 'OrderiX LAN SMS test');
  const result = await dispatchSmsMessage(readSmsConfig(), phone, message);
  res.json(result);
}));

loyaltyRoutes.post('/winback/dispatch', requirePermission('customers.maintenance'), asyncHandler(async (req: Request, res: Response) => {
  const db = getDatabase();
  const body = (req.body || {}) as Record<string, unknown>;
  const inactiveDays = Math.max(1, Number(body.inactive_days || 30));
  const channel = String(body.channel || 'whatsapp');
  const messageTemplate = String(body.message_template || 'We miss you! Enjoy {voucher} on your next visit.');
  const attachVoucher = body.attach_voucher !== false;
  const discountValue = Number(body.discount_value || 15);
  const candidates = findInactiveWinbackCandidates(db, inactiveDays, Number(body.limit || 25));

  const results: Array<{ customer_id: string; status: string; voucher_code?: string; error?: string }> = [];
  for (const c of candidates) {
    let voucherCode = '';
    if (attachVoucher) {
      const issued = await issueOfflineVoucher(db, {
        customer_id: c.customer_id,
        discount_type: body.discount_type === 'fixed' ? 'fixed' : 'percent',
        discount_value: discountValue,
        valid_days: Number(body.valid_days || 14),
        code_prefix: 'WBK',
      });
      voucherCode = issued.voucher.code;
    }
    const text = messageTemplate
      .replace(/\{name\}/g, c.name)
      .replace(/\{voucher\}/g, voucherCode || 'a special reward');

    try {
      if (channel === 'email' && c.email) {
        await sendSmtpEmail(readSmtpConfig(), c.email, 'Special Reward for You', text);
        results.push({ customer_id: c.customer_id, status: 'sent', voucher_code: voucherCode || undefined });
      } else if (channel === 'sms' && c.phone) {
        await dispatchSmsMessage(readSmsConfig(), c.phone, text);
        results.push({ customer_id: c.customer_id, status: 'sent', voucher_code: voucherCode || undefined });
      } else if (channel === 'whatsapp' && c.phone) {
        const waStatus = getWhatsappStatus();
        if (waStatus.state === 'connected') {
          await sendWhatsappMessage({
            phoneE164: c.phone,
            body: text,
            billId: null,
            customerId: Number(c.customer_id) || null,
            kind: 'auto_followup',
            userId: null,
          });
          results.push({ customer_id: c.customer_id, status: 'sent', voucher_code: voucherCode || undefined });
        } else {
          results.push({ customer_id: c.customer_id, status: 'queued_offline', voucher_code: voucherCode || undefined });
        }
      } else {
        results.push({ customer_id: c.customer_id, status: 'skipped_missing_contact', voucher_code: voucherCode || undefined });
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      results.push({ customer_id: c.customer_id, status: 'failed', voucher_code: voucherCode || undefined, error: msg });
    }
  }

  res.json({ dispatched: results.length, channel, results });
}));

loyaltyRoutes.get('/wallet/:phone', (req: Request, res: Response) => {
  const db = getDatabase();
  const rawPhone = String(req.params.phone || '').replace(/[^\d+]/g, '');
  if (!rawPhone) return res.status(400).json({ error: 'Phone required' });
  const customer = db.prepare(`
    SELECT id, name, phone, email, created_at FROM customers
    WHERE REPLACE(phone, '+', '') = ? OR phone = ?
    LIMIT 1
  `).get(rawPhone.replace(/^\+/, ''), rawPhone) as { id: string; name: string; phone: string; email?: string | null } | undefined;

  if (!customer) return res.status(404).json({ error: 'Customer not found' });

  const pointsRow = db.prepare(`
    SELECT
      COALESCE(SUM(CASE WHEN type = 'credit' THEN amount ELSE 0 END), 0) -
      COALESCE(SUM(CASE WHEN type = 'debit' THEN amount ELSE 0 END), 0) as balance
    FROM loyalty_ledger WHERE customer_id = ?
  `).get(customer.id) as { balance?: number } | undefined;

  const vouchers = db.prepare(`
    SELECT code, discount_type, discount_value, min_spend, expires_at, status, signature_hex
    FROM loyalty_vouchers
    WHERE (customer_id = ? OR customer_id IS NULL) AND status = 'active'
    ORDER BY created_at DESC LIMIT 20
  `).all(customer.id);

  return res.json({
    customer_id: customer.id,
    name: customer.name,
    points_balance: Number(pointsRow?.balance || 0),
    vouchers,
  });
});
