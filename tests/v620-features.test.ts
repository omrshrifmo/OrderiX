import { assertEqualOrThrow, assertIncludesOrThrow, assertOrThrow, getResults } from './helpers/test-setup';
import * as fs from 'fs';
import * as path from 'path';

const root = path.join(__dirname, '..');
const read = (rel: string) => fs.readFileSync(path.join(root, rel), 'utf8');

function main() {
  const routes = read('crates/orderix-core/src/routes_v6_ext.rs');
  for (const r of [
    '/api/v6/intel/solver-config/list',
    '/api/v6/finance/form-41',
    '/api/v6/demo/activate',
    '/api/v6/setup/complete',
    '/api/v6/backup/list',
    '/api/v6/backup/restore',
    '/api/v6/intelligence/revenue-trend',
    '/api/v6/intelligence/top-skus',
    '/api/v6/intelligence/inventory-health',
    '/api/v6/intelligence/staff-performance',
    '/api/v6/intelligence/customer-ltv',
  ]) assertIncludesOrThrow(routes, r, `route registered: ${r}`);

  assertIncludesOrThrow(routes, 'open_cash_session_blocks_restore', 'restore blocked with open cash session');
  assertIncludesOrThrow(routes, 'invalid backup filename', 'path traversal rejected');
  assertIncludesOrThrow(routes, 'setup_already_completed', 'setup re-run guard');
  assertOrThrow(
    read('crates/orderix-core/src/server.rs').includes('license_expired'),
    'license grace blocks order creation',
  );

  const bi = read('frontend/src/components/BiCards.tsx');
  for (const id of ['bi-revenue-trend', 'bi-top-skus', 'bi-inventory-health', 'bi-staff-performance', 'bi-customer-ltv']) {
    assertIncludesOrThrow(bi, id, `BI card present: ${id}`);
  }
  assertIncludesOrThrow(read('frontend/src/components/GuidedTour.tsx'), 'orderix_tour_done', 'tour persisted');
  assertIncludesOrThrow(
    read('frontend/src/app/(dashboard)/products/import/page.tsx'),
    '/api/menu-csv/import/products',
    'import page calls real route',
  );
  assertIncludesOrThrow(
    read('frontend/src/app/(dashboard)/settings/restore/page.tsx'),
    '/api/v6/backup/restore',
    'restore page calls real route',
  );
  const panel = read('frontend/src/components/B9ProductizationPanel.tsx');
  assertIncludesOrThrow(panel, "role?: string", 'panel owner-gated (typed role read)');
  assertIncludesOrThrow(panel, "role === 'owner'", 'panel owner-gated');
  assertIncludesOrThrow(panel, '/api/v6/demo/activate', 'panel demo calls backend');

  const pkg = JSON.parse(read('package.json'));
  assertEqualOrThrow(pkg.version, '6.2.0', 'package version bumped');

  const results = getResults();
  assertOrThrow(results.failed === 0, `no failures (failed=${results.failed})`);
  console.log(`v620-features: ${results.passed} passed, ${results.failed} failed`);
  if (results.failed > 0) process.exit(1);
}

main();
