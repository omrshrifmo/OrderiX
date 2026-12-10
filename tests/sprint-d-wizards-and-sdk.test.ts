import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import express from 'express';
import http from 'node:http';

const Module = require('module');
const originalLoad = Module._load;
const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sprint-d-test-'));

Module._load = function (request: string, parent: unknown, isMain: boolean) {
  if (request === 'electron') {
    return {
      app: {
        isPackaged: true,
        getPath: () => testDir,
        getVersion: () => '6.1.1',
      },
    };
  }
  return originalLoad.apply(this, arguments as unknown as [string, unknown, boolean]);
};

process.env.JWT_SECRET = 'test-secret-sprint-d';

import { initDatabase, getDatabase, closeDatabase } from '../main/db';
import { migrationWizardRoutes } from '../main/routes/migration-wizard';

async function reqJson(baseUrl: string, urlPath: string, method: string, body?: unknown) {
  const res = await fetch(`${baseUrl}${urlPath}`, {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  return { status: res.status, data: await res.json() as Record<string, any> };
}

async function runTests() {
  console.log('--- Starting Sprint D Migration Wizards & Partner SDK Test Suite ---');
  await initDatabase();
  const db = getDatabase();

  // Ensure an owner user record exists for requirePermission('settings.manage')
  db.prepare(
    `INSERT OR IGNORE INTO users (id, name, email, password, role, is_active, created_at, updated_at)
     VALUES ('owner-1', 'Owner', 'owner@orderix.local', 'not-used', 'owner', 1, datetime('now'), datetime('now'))`,
  ).run();

  const app = express();
  app.use(express.json());
  // Inject owner user for authorization middleware in unit test harness
  app.use((req, _res, next) => {
    (req as any).user = { userId: 'owner-1', role: 'owner', permissions: ['settings.manage'] };
    next();
  });
  app.use('/api/v6/migration', migrationWizardRoutes);

  const server = await new Promise<http.Server>((resolve) => {
    const s = app.listen(0, '127.0.0.1', () => resolve(s));
  });
  const addr = server.address() as { port: number };
  const baseUrl = `http://127.0.0.1:${addr.port}`;

  try {
    // 1. Catalog dry-run + commit + rollback
    const odooCsv = '\uFEFFname,sku,price,cost,stock,category\nTurkish Coffee,TRK-01,٤٠٫٠٠,١٠٫٠٠,50,Coffee\n';
    const dryCat = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'odoo',
      kind: 'catalog',
      payload: odooCsv,
      dry_run: true,
    });
    assert.equal(dryCat.status, 200);
    assert.equal(dryCat.data.valid_rows, 1);
    assert.equal(dryCat.data.batch_id, null);

    const commitCat = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'foodics',
      kind: 'catalog',
      payload: odooCsv,
      dry_run: false,
    });
    assert.equal(commitCat.status, 200);
    assert.ok(commitCat.data.batch_id);

    // 2. Recipes/BOM import + rollback
    const bomRes = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'loyverse',
      kind: 'recipes',
      payload: 'product_sku,ingredient_name,quantity,unit,waste_pct\nTRK-01,Turkish Roast,12,g,5\n',
      dry_run: false,
    });
    assert.equal(bomRes.status, 200);
    assert.equal(bomRes.data.valid_rows, 1);
    const rbBom = await reqJson(baseUrl, '/api/v6/migration/rollback', 'POST', {
      batch_id: bomRes.data.batch_id,
    });
    assert.equal(rbBom.status, 200);
    assert.equal(rbBom.data.status, 'rolled_back');

    // 3. Customers & Suppliers
    const custRes = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'daftra',
      kind: 'customers',
      payload: JSON.stringify([{ name: 'Karim Adel', phone: '+201009998877', loyalty_points: 100 }]),
      dry_run: false,
    });
    assert.equal(custRes.status, 200, JSON.stringify(custRes.data));
    assert.equal(custRes.data.valid_rows, 1);

    const supRes = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'zoho',
      kind: 'suppliers',
      payload: 'name,payment_terms,lead_time_days,balance_due\nNile Dairy,NET15,2,500\n',
      dry_run: false,
    });
    assert.equal(supRes.data.valid_rows, 1);

    // 4. Opening balances unbalanced rejection & balanced commit + rollback
    const unbal = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'quickbooks',
      kind: 'opening_balances',
      payload: 'account_id,account_name,debit,credit\n1010,Cash,1000,0\n3010,Equity,0,900\n',
      dry_run: false,
    });
    assert.equal(unbal.data.batch_id, null);
    assert.ok(unbal.data.errors.length > 0);

    const bal = await reqJson(baseUrl, '/api/v6/migration/import', 'POST', {
      source: 'quickbooks',
      kind: 'opening_balances',
      payload: 'account_id,account_name,debit,credit\n1010,Cash,1000,0\n3010,Equity,0,1000\n',
      dry_run: false,
    });
    assert.ok(bal.data.batch_id);
    const rbBal = await reqJson(baseUrl, '/api/v6/migration/rollback', 'POST', {
      batch_id: bal.data.batch_id,
    });
    assert.equal(rbBal.data.status, 'rolled_back');
    const jeCount = db.prepare('SELECT COUNT(*) as c FROM journal_entries').get() as { c: number };
    assert.equal(jeCount.c, 0);

    // 5. Partner SDK CLI keygen, sign, verify on orxmod-industrial-mrp
    const sdkTmp = path.join(testDir, 'sdk-mrp');
    fs.cpSync(path.resolve(__dirname, '../templates/orxmod-industrial-mrp'), sdkTmp, { recursive: true });
    const keysDir = path.join(testDir, 'keys');
    execFileSync(process.execPath, ['scripts/orxmod-sdk.mjs', 'keygen', '--out-dir', keysDir], {
      cwd: path.resolve(__dirname, '..'),
    });
    execFileSync(
      process.execPath,
      [
        'scripts/orxmod-sdk.mjs',
        'sign',
        '--manifest',
        path.join(sdkTmp, 'manifest.json'),
        '--wasm',
        path.join(sdkTmp, 'plugin.wat'),
        '--key',
        path.join(keysDir, 'orxmod-signing.key.pem'),
        '--bundle',
        path.join(sdkTmp, 'orx-industrial-mrp.orxmod'),
      ],
      { cwd: path.resolve(__dirname, '..') },
    );
    const verifyOut = execFileSync(
      process.execPath,
      [
        'scripts/orxmod-sdk.mjs',
        'verify',
        '--manifest',
        path.join(sdkTmp, 'manifest.json'),
        '--wasm',
        path.join(sdkTmp, 'plugin.wat'),
        '--pubkey',
        path.join(keysDir, 'orxmod-verify.pub.pem'),
      ],
      { cwd: path.resolve(__dirname, '..'), encoding: 'utf8' },
    );
    assert.equal(JSON.parse(verifyOut).ok, true);
    assert.ok(fs.existsSync(path.join(sdkTmp, 'orx-industrial-mrp.orxmod')));
  } finally {
    server.close();
    closeDatabase();
    fs.rmSync(testDir, { recursive: true, force: true });
  }

  console.log('Sprint D Migration Wizards & Partner SDK Test Suite passed!');
}

runTests().catch((err) => {
  console.error('Sprint D test failed:', err);
  process.exit(1);
});
