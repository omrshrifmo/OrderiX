import crypto from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import tls from 'node:tls';
import QRCode from 'qrcode';
import type Database from 'better-sqlite3';
import { getSettingValue, now } from '../db';
import { runtimeApp } from '../runtime-env';

export interface LoyaltyRuleRecord {
  id: string;
  name: string;
  rule_type: 'points_per_currency' | 'tier_silver' | 'tier_gold' | 'slow_hour_bonus' | 'birthday_bonus' | 'winback_inactive_days';
  min_spend: number;
  points_multiplier: number;
  reward_tier: string;
  is_active: number;
  created_at: string;
}

export interface LoyaltyVoucherRecord {
  id: string;
  code: string;
  customer_id: string | null;
  discount_type: 'percent' | 'fixed';
  discount_value: number;
  min_spend: number;
  expires_at: string;
  signature_hex: string;
  status: 'active' | 'redeemed' | 'expired';
  redeemed_order_id: string | null;
  created_at: string;
}

export interface SmtpConfig {
  host: string;
  port: number;
  secure: boolean;
  user: string;
  pass: string;
  from: string;
}

export interface SmsConfig {
  provider: 'lan_android' | 'smsmisr' | 'victorylink' | 'custom_webhook';
  endpointUrl: string;
  username: string;
  passwordOrToken: string;
  senderId: string;
}

interface Ed25519KeyPairFiles {
  publicKeyPem: string;
  privateKeyPem: string;
}

function getKeyPairPath(): string {
  const userDir = runtimeApp.getPath('userData');
  return path.join(userDir, 'keys', 'loyalty-ed25519.json');
}

function loadOrCreateEd25519KeyPair(): Ed25519KeyPairFiles {
  const keyPath = getKeyPairPath();
  if (fs.existsSync(keyPath)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(keyPath, 'utf8')) as Partial<Ed25519KeyPairFiles>;
      if (parsed.publicKeyPem && parsed.privateKeyPem) {
        return { publicKeyPem: parsed.publicKeyPem, privateKeyPem: parsed.privateKeyPem };
      }
    } catch {
      // Regenerate below if corrupted
    }
  }
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
  const pair: Ed25519KeyPairFiles = {
    publicKeyPem: publicKey.export({ type: 'spki', format: 'pem' }).toString(),
    privateKeyPem: privateKey.export({ type: 'pkcs8', format: 'pem' }).toString(),
  };
  fs.mkdirSync(path.dirname(keyPath), { recursive: true });
  fs.writeFileSync(keyPath, JSON.stringify(pair, null, 2), { mode: 0o600 });
  return pair;
}

export function buildVoucherSigningPayload(v: {
  code: string;
  discount_type: string;
  discount_value: number;
  min_spend: number;
  expires_at: string;
  customer_id: string | null;
}): string {
  return [
    'ORX-V1',
    v.code,
    v.discount_type,
    Number(v.discount_value).toFixed(2),
    Number(v.min_spend).toFixed(2),
    v.expires_at,
    v.customer_id || 'ANY',
  ].join('|');
}

export function signOfflineVoucherPayload(payload: string): string {
  const { privateKeyPem } = loadOrCreateEd25519KeyPair();
  const sig = crypto.sign(null, Buffer.from(payload, 'utf8'), crypto.createPrivateKey(privateKeyPem));
  return sig.toString('hex');
}

export function verifyOfflineVoucherSignature(payload: string, signatureHex: string): boolean {
  try {
    const { publicKeyPem } = loadOrCreateEd25519KeyPair();
    const sigBuf = Buffer.from(signatureHex, 'hex');
    return crypto.verify(null, Buffer.from(payload, 'utf8'), crypto.createPublicKey(publicKeyPem), sigBuf);
  } catch {
    return false;
  }
}

export async function issueOfflineVoucher(
  db: Database.Database,
  input: {
    customer_id?: string | null;
    discount_type?: 'percent' | 'fixed';
    discount_value: number;
    min_spend?: number;
    valid_days?: number;
    code_prefix?: string;
  },
): Promise<{
  voucher: LoyaltyVoucherRecord;
  qr_payload: string;
  qr_data_url: string;
  qr_svg: string;
}> {
  const id = crypto.randomUUID();
  const prefix = (input.code_prefix || 'ORX').replace(/[^A-Za-z0-9]/g, '').toUpperCase().slice(0, 6) || 'ORX';
  const code = `${prefix}-${crypto.randomBytes(4).toString('hex').toUpperCase()}`;
  const discountType: 'percent' | 'fixed' = input.discount_type === 'fixed' ? 'fixed' : 'percent';
  const discountValue = Math.max(0.01, Number(input.discount_value));
  const minSpend = Math.max(0, Number(input.min_spend || 0));
  const validDays = Math.max(1, Math.min(3650, Number(input.valid_days || 30)));
  const expiresAt = new Date(Date.now() + validDays * 86_400_000).toISOString();
  const customerId = input.customer_id ? String(input.customer_id) : null;

  const signingPayload = buildVoucherSigningPayload({
    code,
    discount_type: discountType,
    discount_value: discountValue,
    min_spend: minSpend,
    expires_at: expiresAt,
    customer_id: customerId,
  });
  const signatureHex = signOfflineVoucherPayload(signingPayload);
  const createdAt = now();

  db.prepare(`
    INSERT INTO loyalty_vouchers (
      id, code, customer_id, discount_type, discount_value, min_spend, expires_at, signature_hex, status, created_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'active', ?)
  `).run(id, code, customerId, discountType, discountValue, minSpend, expiresAt, signatureHex, createdAt);

  const voucher = db.prepare('SELECT * FROM loyalty_vouchers WHERE id = ?').get(id) as LoyaltyVoucherRecord;
  const qrPayload = JSON.stringify({
    v: 1,
    code,
    discount_type: discountType,
    discount_value: discountValue,
    min_spend: minSpend,
    expires_at: expiresAt,
    customer_id: customerId,
    sig: signatureHex,
  });
  const [qrDataUrl, qrSvg] = await Promise.all([
    QRCode.toDataURL(qrPayload, { margin: 1, width: 220 }),
    QRCode.toString(qrPayload, { type: 'svg', margin: 1, width: 220 }),
  ]);

  return {
    voucher,
    qr_payload: qrPayload,
    qr_data_url: qrDataUrl,
    qr_svg: qrSvg,
  };
}

export function verifyVoucher(
  db: Database.Database,
  codeOrPayload: string,
  orderTotal = 0,
): {
  valid: boolean;
  reason?: string;
  voucher?: LoyaltyVoucherRecord;
  discount_amount: number;
} {
  let code = codeOrPayload.trim();
  if (code.startsWith('{')) {
    try {
      const parsed = JSON.parse(code) as { code?: string };
      if (parsed.code) code = parsed.code;
    } catch {
      return { valid: false, reason: 'malformed_qr_payload', discount_amount: 0 };
    }
  }
  const voucher = db.prepare('SELECT * FROM loyalty_vouchers WHERE code = ?').get(code) as LoyaltyVoucherRecord | undefined;
  if (!voucher) return { valid: false, reason: 'voucher_not_found', discount_amount: 0 };

  const expectedPayload = buildVoucherSigningPayload(voucher);
  if (!verifyOfflineVoucherSignature(expectedPayload, voucher.signature_hex)) {
    return { valid: false, reason: 'invalid_ed25519_signature', discount_amount: 0 };
  }
  if (voucher.status === 'redeemed') {
    return { valid: false, reason: 'already_redeemed', voucher, discount_amount: 0 };
  }
  if (Date.now() > Date.parse(voucher.expires_at)) {
    db.prepare("UPDATE loyalty_vouchers SET status = 'expired' WHERE id = ?").run(voucher.id);
    return { valid: false, reason: 'expired', voucher, discount_amount: 0 };
  }
  if (orderTotal > 0 && orderTotal < Number(voucher.min_spend || 0)) {
    return { valid: false, reason: 'below_min_spend', voucher, discount_amount: 0 };
  }
  const discountAmount =
    voucher.discount_type === 'percent'
      ? Number(((orderTotal * Number(voucher.discount_value)) / 100).toFixed(2))
      : Number(Math.min(orderTotal || Number(voucher.discount_value), Number(voucher.discount_value)).toFixed(2));
  return { valid: true, voucher, discount_amount: discountAmount };
}

export function redeemVoucher(
  db: Database.Database,
  codeOrPayload: string,
  orderId: string,
  orderTotal: number,
): {
  redeemed: boolean;
  reason?: string;
  voucher?: LoyaltyVoucherRecord;
  discount_amount: number;
} {
  const check = verifyVoucher(db, codeOrPayload, orderTotal);
  if (!check.valid || !check.voucher) {
    return { redeemed: false, reason: check.reason, voucher: check.voucher, discount_amount: 0 };
  }
  const res = db.prepare(`
    UPDATE loyalty_vouchers
    SET status = 'redeemed', redeemed_order_id = ?
    WHERE id = ? AND status = 'active'
  `).run(orderId, check.voucher.id);
  if (res.changes === 0) {
    return { redeemed: false, reason: 'already_redeemed', discount_amount: 0 };
  }
  const updated = db.prepare('SELECT * FROM loyalty_vouchers WHERE id = ?').get(check.voucher.id) as LoyaltyVoucherRecord;
  return { redeemed: true, voucher: updated, discount_amount: check.discount_amount };
}

export function evaluateLoyaltyEarn(
  db: Database.Database,
  spendAmount: number,
  customerId?: string | null,
  currentHour = new Date().getHours(),
): {
  base_points: number;
  bonus_multiplier: number;
  total_points: number;
  tier: string;
  applied_rules: string[];
} {
  const amount = Math.max(0, Number(spendAmount) || 0);
  const rules = db.prepare('SELECT * FROM loyalty_rules WHERE is_active = 1 ORDER BY min_spend DESC').all() as LoyaltyRuleRecord[];

  let lifetimeSpend = amount;
  if (customerId) {
    const row = db.prepare(`
      SELECT COALESCE(SUM(total), 0) as s FROM orders WHERE customer_id = ? AND status != 'cancelled'
    `).get(customerId) as { s?: number } | undefined;
    lifetimeSpend = Number(row?.s || 0);
  }

  let multiplier = 1;
  let tier = 'bronze';
  const appliedRules: string[] = [];

  for (const rule of rules) {
    if (rule.rule_type === 'tier_gold' && lifetimeSpend >= Number(rule.min_spend || 0)) {
      tier = 'gold';
      multiplier = Math.max(multiplier, Number(rule.points_multiplier || 1));
      appliedRules.push(rule.name);
    } else if (rule.rule_type === 'tier_silver' && tier === 'bronze' && lifetimeSpend >= Number(rule.min_spend || 0)) {
      tier = 'silver';
      multiplier = Math.max(multiplier, Number(rule.points_multiplier || 1));
      appliedRules.push(rule.name);
    } else if (rule.rule_type === 'slow_hour_bonus' && currentHour >= 14 && currentHour < 17 && amount >= Number(rule.min_spend || 0)) {
      multiplier *= Number(rule.points_multiplier || 1);
      appliedRules.push(rule.name);
    } else if (rule.rule_type === 'points_per_currency' && amount >= Number(rule.min_spend || 0)) {
      multiplier = Math.max(multiplier, Number(rule.points_multiplier || 1));
      appliedRules.push(rule.name);
    }
  }

  const basePoints = Math.floor(amount);
  const totalPoints = Math.floor(amount * multiplier);
  return {
    base_points: basePoints,
    bonus_multiplier: Number(multiplier.toFixed(2)),
    total_points: totalPoints,
    tier,
    applied_rules: appliedRules,
  };
}

export function findInactiveWinbackCandidates(
  db: Database.Database,
  inactiveDays = 30,
  limit = 100,
): Array<{
  customer_id: string;
  name: string;
  phone: string | null;
  email: string | null;
  last_order_at: string;
  days_inactive: number;
  lifetime_spend: number;
}> {
  const days = Math.max(1, Math.min(3650, Math.floor(inactiveDays)));
  const lim = Math.max(1, Math.min(500, Math.floor(limit)));
  return db.prepare(`
    SELECT
      c.id as customer_id,
      c.name as name,
      c.phone as phone,
      c.email as email,
      MAX(o.created_at) as last_order_at,
      CAST(julianday('now') - julianday(MAX(o.created_at)) AS INTEGER) as days_inactive,
      COALESCE(SUM(o.total), 0) as lifetime_spend
    FROM customers c
    JOIN orders o ON o.customer_id = c.id AND o.status != 'cancelled'
    WHERE COALESCE(c.is_active, 1) = 1
    GROUP BY c.id
    HAVING days_inactive >= ?
    ORDER BY lifetime_spend DESC
    LIMIT ?
  `).all(days, lim) as Array<{
    customer_id: string;
    name: string;
    phone: string | null;
    email: string | null;
    last_order_at: string;
    days_inactive: number;
    lifetime_spend: number;
  }>;
}

export function readSmtpConfig(): SmtpConfig {
  return {
    host: getSettingValue('loyalty_smtp_host') || '',
    port: Number(getSettingValue('loyalty_smtp_port') || 465),
    secure: (getSettingValue('loyalty_smtp_secure') || '1') !== '0',
    user: getSettingValue('loyalty_smtp_user') || '',
    pass: getSettingValue('loyalty_smtp_pass') || '',
    from: getSettingValue('loyalty_smtp_from') || getSettingValue('loyalty_smtp_user') || '',
  };
}

export function readSmsConfig(): SmsConfig {
  const providerRaw = getSettingValue('loyalty_sms_provider') || 'lan_android';
  const provider: SmsConfig['provider'] =
    providerRaw === 'smsmisr' || providerRaw === 'victorylink' || providerRaw === 'custom_webhook'
      ? providerRaw
      : 'lan_android';
  return {
    provider,
    endpointUrl: getSettingValue('loyalty_sms_endpoint') || '',
    username: getSettingValue('loyalty_sms_username') || '',
    passwordOrToken: getSettingValue('loyalty_sms_token') || '',
    senderId: getSettingValue('loyalty_sms_sender_id') || 'OrderiX',
  };
}

async function readSmtpLine(socket: net.Socket | tls.TLSSocket): Promise<string> {
  return new Promise((resolve, reject) => {
    let buffer = '';
    const onData = (chunk: Buffer) => {
      buffer += chunk.toString('utf8');
      const lines = buffer.split(/\r?\n/);
      const lastComplete = lines.length >= 2 ? lines[lines.length - 2] : '';
      if (lastComplete && /^\d{3}\s/.test(lastComplete)) {
        cleanup();
        resolve(buffer.trim());
      }
    };
    const onErr = (err: Error) => {
      cleanup();
      reject(err);
    };
    const cleanup = () => {
      socket.off('data', onData);
      socket.off('error', onErr);
    };
    socket.on('data', onData);
    socket.on('error', onErr);
  });
}

async function sendSmtpCmd(socket: net.Socket | tls.TLSSocket, cmd: string, expectedPrefix: string): Promise<string> {
  socket.write(`${cmd}\r\n`);
  const reply = await readSmtpLine(socket);
  if (!reply.startsWith(expectedPrefix)) {
    throw new Error(`SMTP error on "${cmd.split(' ')[0]}": ${reply}`);
  }
  return reply;
}

export async function sendSmtpEmail(
  config: SmtpConfig,
  toEmail: string,
  subject: string,
  bodyText: string,
): Promise<{ sent: boolean; messageId: string }> {
  if (!config.host || !config.user || !config.pass) {
    throw new Error('SMTP host, username, and password are required');
  }
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(toEmail)) {
    throw new Error('Invalid recipient email address');
  }

  let socket: net.Socket | tls.TLSSocket = config.secure
    ? tls.connect({ host: config.host, port: config.port, servername: config.host, rejectUnauthorized: true })
    : net.connect({ host: config.host, port: config.port });

  socket.setTimeout(15000, () => {
    socket.destroy(new Error('SMTP connection timed out'));
  });

  try {
    const greeting = await readSmtpLine(socket);
    if (!greeting.startsWith('220')) throw new Error(`SMTP greeting failed: ${greeting}`);
    await sendSmtpCmd(socket, 'EHLO orderix.local', '250');

    if (!config.secure && config.port === 587) {
      await sendSmtpCmd(socket, 'STARTTLS', '220');
      socket = tls.connect({ socket, servername: config.host, rejectUnauthorized: true });
      await sendSmtpCmd(socket, 'EHLO orderix.local', '250');
    }

    await sendSmtpCmd(socket, 'AUTH LOGIN', '334');
    await sendSmtpCmd(socket, Buffer.from(config.user, 'utf8').toString('base64'), '334');
    await sendSmtpCmd(socket, Buffer.from(config.pass, 'utf8').toString('base64'), '235');

    const fromAddr = config.from || config.user;
    await sendSmtpCmd(socket, `MAIL FROM:<${fromAddr}>`, '250');
    await sendSmtpCmd(socket, `RCPT TO:<${toEmail}>`, '250');
    await sendSmtpCmd(socket, 'DATA', '354');

    const messageId = `<${crypto.randomUUID()}@orderix.local>`;
    const encodedSubject = `=?UTF-8?B?${Buffer.from(subject, 'utf8').toString('base64')}?=`;
    const encodedBody = Buffer.from(bodyText, 'utf8').toString('base64');
    const mime = [
      `From: <${fromAddr}>`,
      `To: <${toEmail}>`,
      `Subject: ${encodedSubject}`,
      `Message-ID: ${messageId}`,
      'MIME-Version: 1.0',
      'Content-Type: text/plain; charset=UTF-8',
      'Content-Transfer-Encoding: base64',
      '',
      encodedBody,
      '.',
    ].join('\r\n');

    await sendSmtpCmd(socket, mime, '250');
    socket.write('QUIT\r\n');
    return { sent: true, messageId };
  } finally {
    socket.end();
  }
}

export async function dispatchSmsMessage(
  config: SmsConfig,
  phone: string,
  message: string,
): Promise<{ sent: boolean; provider: SmsConfig['provider']; status: number }> {
  const endpoint = config.endpointUrl.trim();
  if (!endpoint) {
    throw new Error('SMS endpoint URL is not configured');
  }
  const cleanPhone = phone.replace(/[^\d+]/g, '');
  if (!cleanPhone) {
    throw new Error('Recipient phone number is empty');
  }

  let headers: Record<string, string> = { 'Content-Type': 'application/json' };
  let payload: Record<string, unknown>;

  if (config.provider === 'lan_android') {
    if (config.username && config.passwordOrToken) {
      headers.Authorization = `Basic ${Buffer.from(`${config.username}:${config.passwordOrToken}`).toString('base64')}`;
    } else if (config.passwordOrToken) {
      headers.Authorization = `Bearer ${config.passwordOrToken}`;
    }
    payload = { phoneNumbers: [cleanPhone], message };
  } else if (config.provider === 'smsmisr') {
    payload = {
      username: config.username,
      password: config.passwordOrToken,
      sender: config.senderId,
      mobile: cleanPhone.replace(/^\+/, ''),
      language: /[\u0600-\u06FF]/.test(message) ? 2 : 1,
      message,
    };
  } else if (config.provider === 'victorylink') {
    payload = {
      UserName: config.username,
      Password: config.passwordOrToken,
      SMSSender: config.senderId,
      SMSReceiver: cleanPhone.replace(/^\+/, ''),
      SMSText: message,
      SMSLang: /[\u0600-\u06FF]/.test(message) ? 'A' : 'E',
    };
  } else {
    if (config.passwordOrToken) headers.Authorization = `Bearer ${config.passwordOrToken}`;
    payload = { to: cleanPhone, from: config.senderId, text: message };
  }

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 12000);
  try {
    const resp = await fetch(endpoint, {
      method: 'POST',
      headers,
      body: JSON.stringify(payload),
      signal: controller.signal,
    });
    if (!resp.ok) {
      throw new Error(`SMS gateway returned HTTP ${resp.status}`);
    }
    return { sent: true, provider: config.provider, status: resp.status };
  } finally {
    clearTimeout(timer);
  }
}

export function getLoyaltyMessagingGuides(): Array<{
  id: string;
  title_en: string;
  title_ar: string;
  steps_en: string[];
  steps_ar: string[];
}> {
  return [
    {
      id: 'lan_android_sms',
      title_en: 'Local LAN Android SMS Gateway (Zero Cloud Fees)',
      title_ar: 'بوابة رسائل أندرويد المحلية عبر الشبكة (بدون رسوم سحابية)',
      steps_en: [
        '1. Connect any spare Android SIM phone with your store SIM card to the same Wi-Fi LAN as OrderiX.',
        '2. Install Android SMS Gateway (LAN Local Server mode) and note its local IP (e.g. http://192.168.1.50:8080/message).',
        '3. Paste the LAN URL and credentials into OrderiX Loyalty -> SMS Settings and click Test Send.',
      ],
      steps_ar: [
        '1. وصّل أي موبايل أندرويد بشريحة المحل على نفس شبكة الواي فاي المحلية مع OrderiX.',
        '2. فعّل تطبيق بوابة الرسائل المحلية (LAN Server) وانسخ العنوان مثل http://192.168.1.50:8080/message.',
        '3. أدخل العنوان وبيانات الدخول في إعدادات رسائل الولاء لـ شغلك واضغط إرسال تجريبي.',
      ],
    },
    {
      id: 'smtp_email',
      title_en: 'Encrypted Email SMTP (TLS / App Password)',
      title_ar: 'البريد الإلكتروني المشفر SMTP لشغلك',
      steps_en: [
        '1. Use smtp.gmail.com (port 465 SSL or 587 STARTTLS) or your custom domain mail host.',
        '2. Generate a dedicated App Password (do not use your main account login password).',
        '3. Save credentials locally inside OrderiX and trigger a win-back test email.',
      ],
      steps_ar: [
        '1. استخدم خادم البريد مثل smtp.gmail.com على منفذ 465 المشفر أو 587 STARTTLS.',
        '2. أنشئ كلمة مرور تطبيق مخصصة (App Password) ولا تستخدم كلمة مرور الحساب الأساسية.',
        '3. احفظ البيانات محلياً في مشروعك وجرّب الإرسال الفوري لعملائك.',
      ],
    },
    {
      id: 'offline_qr_vouchers',
      title_en: 'Offline Ed25519 Signed QR Vouchers',
      title_ar: 'قسائم خصم QR موقعة رقمياً (تعمل بدون إنترنت)',
      steps_en: [
        '1. Generate a voucher with percentage or fixed discount, optional minimum spend, and expiry window.',
        '2. Share the generated QR via WhatsApp, Email, SMS, or thermal print without internet access.',
        '3. Cashiers scan or enter the ORX- code on POS; OrderiX verifies its Ed25519 signature locally.',
      ],
      steps_ar: [
        '1. أنشئ قسيمة خصم بنسبة أو مبلغ ثابت مع حد أدنى للطلب وتاريخ صلاحية.',
        '2. أرسل رمز QR للعميل عبر واتساب أو الإيميل أو الرسائل أو طباعة الكاشير حتى بدون إنترنت.',
        '3. عند مسح الرمز في نقطة البيع يتحقق OrderiX من التوقيع الرقمي Ed25519 محلياً ويخصم القسيمة.',
      ],
    },
  ];
}
