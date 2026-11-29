/**
 * OrderiX v5.0.0 Conditional Loyalty, Ed25519 Vouchers, Win-Back & Customer PWA Test (Gate 3)
 * Usage: node tests/run-electron-node-test.cjs tests/loyalty-and-pwa.test.ts
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-loyalty-pwa-'));
process.env.ORDERIX_DATA_DIR = testDir;

const {
  initTestDb, createApp, startServer, seedOwnerUser,
  api, assertOrThrow, assertEqualOrThrow, getResults, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const { customerPwaRoutes } = require('../main/routes/customer-pwa');

async function main() {
  console.log('OrderiX Conditional Loyalty & Customer PWA Suite');
  console.log('='.repeat(60));
  resetCounters();

  const db = initTestDb();
  const { authHeader, userId } = seedOwnerUser(db);

  // Seed inactive customer from 45 days ago for win-back detection
  const oldDate = new Date(Date.now() - 45 * 86_400_000).toISOString();
  db.prepare(`
    INSERT INTO customers (id, name, phone, email, is_active, created_at, updated_at)
    VALUES (991, 'Loyal Sara', '+201099887766', 'sara@example.com', 1, ?, ?)
  `).run(oldDate, oldDate);
  db.prepare(`
    INSERT INTO orders (order_number, type, status, customer_id, subtotal, tax_amount, discount_amount, total, user_id, created_at, updated_at)
    VALUES ('ORD-991', 'takeaway', 'completed', 991, 350, 0, 0, 350, ?, ?, ?)
  `).run(userId, oldDate, oldDate);

  const app = createApp({});
  registerRoutes(app);
  app.use('/', customerPwaRoutes);
  const { baseUrl, server } = await startServer(app);

  try {
    // 1. Create Gold tier rule & evaluate earn multiplier
    const ruleRes = await api(baseUrl, '/api/loyalty/rules', {
      method: 'POST',
      headers: authHeader,
      body: { name: 'Gold 2x', rule_type: 'tier_gold', min_spend: 200, points_multiplier: 2, reward_tier: 'gold' },
    });
    assertEqualOrThrow(ruleRes.status, 201, 'POST /api/loyalty/rules creates Gold tier rule');

    const evalRes = await api(baseUrl, '/api/loyalty/evaluate', {
      method: 'POST',
      headers: authHeader,
      body: { spend_amount: 100, customer_id: '991' },
    });
    assertEqualOrThrow(evalRes.status, 200, 'POST /api/loyalty/evaluate succeeds');
    assertEqualOrThrow(evalRes.data.tier, 'gold', 'Customer with 350 spend qualifies for gold tier');
    assertEqualOrThrow(evalRes.data.total_points, 200, 'Gold 2x multiplier yields 200 points on 100 spend');

    // 2. Bilingual SMS/SMTP guides with Egyptian Arabic constraint check
    const guidesRes = await api(baseUrl, '/api/loyalty/messaging/config', { headers: authHeader });
    assertEqualOrThrow(guidesRes.status, 200, 'GET /api/loyalty/messaging/config succeeds');
    assertOrThrow(Array.isArray(guidesRes.data?.guides) && guidesRes.data.guides.length >= 3, 'Returns setup guides');
    const guidesJson = JSON.stringify(guidesRes.data.guides);
    assertOrThrow(!guidesJson.includes('بيزنسك'), 'Arabic copy strictly avoids banned word');

    // 3. Offline Ed25519 QR Voucher issue, verify & atomic single redemption
    const voucherRes = await api(baseUrl, '/api/loyalty/vouchers', {
      method: 'POST',
      headers: authHeader,
      body: { customer_id: '991', discount_type: 'percent', discount_value: 20, min_spend: 50, valid_days: 14 },
    });
    assertEqualOrThrow(voucherRes.status, 201, 'POST /api/loyalty/vouchers issues Ed25519 voucher');
    assertOrThrow(String(voucherRes.data?.voucher?.code).startsWith('ORX-'), 'Voucher code has ORX- prefix');
    assertOrThrow(String(voucherRes.data?.qr_data_url).startsWith('data:image/png;base64,'), 'QR image generated locally');

    const verifyRes = await api(baseUrl, '/api/loyalty/vouchers/verify', {
      method: 'POST',
      headers: authHeader,
      body: { qr_payload: voucherRes.data.qr_payload, order_total: 200 },
    });
    assertEqualOrThrow(verifyRes.data?.valid, true, 'Offline Ed25519 signature verification passes');
    assertEqualOrThrow(verifyRes.data?.discount_amount, 40, '20% of 200 calculates to 40');

    const redeem1 = await api(baseUrl, '/api/loyalty/vouchers/redeem', {
      method: 'POST',
      headers: authHeader,
      body: { code: voucherRes.data.voucher.code, order_id: '1', order_total: 200 },
    });
    assertEqualOrThrow(redeem1.status, 200, 'First voucher redemption succeeds');

    const redeem2 = await api(baseUrl, '/api/loyalty/vouchers/redeem', {
      method: 'POST',
      headers: authHeader,
      body: { code: voucherRes.data.voucher.code, order_id: '2', order_total: 200 },
    });
    assertEqualOrThrow(redeem2.status, 409, 'Double redemption is atomically blocked (409)');

    // 4. Win-back candidate discovery
    const wbRes = await api(baseUrl, '/api/loyalty/winback/candidates?inactive_days=30', { headers: authHeader });
    assertEqualOrThrow(wbRes.status, 200, 'GET /api/loyalty/winback/candidates succeeds');
    assertOrThrow(wbRes.data.candidates.some((c: { customer_id: number | string }) => String(c.customer_id) === '991'), 'Finds 45-day inactive customer');

    // 5. Offline-capable Customer PWA & Wallet lookup
    const pwaHtml = await api(baseUrl, '/customer-app');
    assertEqualOrThrow(pwaHtml.status, 200, 'GET /customer-app returns 200 HTML');
    assertOrThrow(String(pwaHtml.data).includes('OrderiX'), 'Customer PWA renders OrderiX shell');

    const swRes = await api(baseUrl, '/customer-app/sw.js');
    assertEqualOrThrow(swRes.status, 200, 'GET /customer-app/sw.js returns Service Worker');

    const manifestRes = await api(baseUrl, '/customer-app/manifest.json');
    assertEqualOrThrow(manifestRes.status, 200, 'GET /customer-app/manifest.json returns manifest');

    const walletRes = await api(baseUrl, '/api/loyalty/wallet/+201099887766');
    assertEqualOrThrow(walletRes.status, 200, 'Public /api/loyalty/wallet/:phone returns customer card');

    const { passed, failed } = getResults();
    console.log(`\n${passed} passed, ${failed} failed`);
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
