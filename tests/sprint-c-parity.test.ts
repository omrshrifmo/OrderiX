import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';

const Module = require('module');
const originalLoad = Module._load;
const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sprint-c-test-'));

Module._load = function (request: string, parent: unknown, isMain: boolean) {
  if (request === 'electron') {
    return {
      app: {
        isPackaged: true,
        getPath: () => testDir,
        getVersion: () => '6.0.0',
      },
    };
  }
  return originalLoad.apply(this, arguments as any);
};

process.env.JWT_SECRET = 'test-secret-sprint-c';

import {
  initDatabase,
  getDatabase,
  closeDatabase,
  getKdsStationCategoryIds,
  now,
} from '../main/db';
import { buildSimplePdf } from '../main/lib/pdf';

async function runTests() {
  console.log('--- Starting Sprint C Parity Test Suite ---');
  await initDatabase();
  const db = getDatabase();

  // 1. Minimal zero-dep PDF generator emits valid %PDF-1.4 binary
  const pdf = buildSimplePdf([
    { title: 'Invoice #101', lines: ['Order #101', 'Total: 150.00'] },
    { title: 'X-Report', lines: ['Gross: 1200.00', 'Net: 1150.00'] },
  ]);
  assert.ok(pdf.subarray(0, 8).toString('utf8').startsWith('%PDF-1.4'), 'Expected %PDF-1.4 header');
  assert.ok(pdf.toString('utf8').includes('%%EOF'), 'Expected %%EOF trailer');

  // 2. KDS subcategory routing expands child categories under parent_id
  const ts = now();
  db.prepare(`INSERT OR IGNORE INTO categories (id, name, sort_order, is_active, created_at, updated_at) VALUES ('cat-parent', 'Beverages', 1, 1, ?, ?)`).run(ts, ts);
  db.prepare(`INSERT OR IGNORE INTO categories (id, name, parent_id, sort_order, is_active, created_at, updated_at) VALUES ('cat-child', 'Iced Coffee', 'cat-parent', 2, 1, ?, ?)`).run(ts, ts);
  db.prepare(`INSERT OR IGNORE INTO kitchen_stations (id, name, category_ids, is_active, created_at, updated_at) VALUES ('st-bar', 'Bar', ?, 1, ?, ?)`).run(JSON.stringify(['cat-parent']), ts, ts);
  const routedCats = getKdsStationCategoryIds(db, ['st-bar']);
  assert.ok(routedCats && routedCats.includes('cat-parent') && routedCats.includes('cat-child'), 'Expected subcategory cat-child to route to parent station');

  // 3. White-label mobile template script dry-run
  const out = execFileSync(process.execPath, ['scripts/apply-mobile-whitelabel.cjs', '--dry-run'], {
    cwd: path.resolve(__dirname, '..'),
    encoding: 'utf8',
  });
  assert.ok(out.includes('[whitelabel] iOS Info.plist (dry-run)'), 'Expected whitelabel iOS output');

  // 4. /lite ES5 bundle size < 51.2 KB
  const serverRs = fs.readFileSync(path.resolve(__dirname, '../crates/orderix-core/src/server.rs'), 'utf8');
  const liteMatch = serverRs.match(/const LITE_POS_HTML: &str = r#"([\s\S]*?)"#;/);
  assert.ok(liteMatch, 'Expected LITE_POS_HTML in server.rs');
  const liteBytes = Buffer.byteLength(liteMatch![1], 'utf8');
  assert.ok(liteBytes > 0 && liteBytes < 51.2 * 1024, `Expected /lite < 51.2 KB, got ${liteBytes} bytes`);

  closeDatabase();
  fs.rmSync(testDir, { recursive: true, force: true });
  console.log('Sprint C Parity Test Suite passed!');
}

runTests().catch((err) => {
  console.error('Sprint C test failed:', err);
  process.exit(1);
});
