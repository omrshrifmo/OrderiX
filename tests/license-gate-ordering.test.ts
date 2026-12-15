/**
 * License gate ordering (F-1B-1): the hardware-license middleware must run
 * after route matching. Unknown paths must 404 (not 402) even when the
 * license is invalid; mounted protected routes must still 402.
 *
 * Usage: node tests/run-electron-node-test.cjs tests/license-gate-ordering.test.ts
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-license-gate-'));
process.env.ORDERIX_DATA_DIR = testDir;

const {
  initTestDb, createApp, startServer, seedOwnerUser,
  assertEqualOrThrow, getResults, resetCounters, closeDatabase,
} = require('./helpers/test-setup');
const { registerRoutes } = require('../main/routes/index');
const hwLicense = require('../main/services/hardware-license');

async function main() {
  console.log('License Gate Ordering Suite');
  console.log('='.repeat(60));
  resetCounters();

  const db = initTestDb();
  const { authHeader } = seedOwnerUser(db);
  const app = createApp({});
  registerRoutes(app);
  const { baseUrl, server } = await startServer(app);

  try {
    hwLicense.setTestForceStatus({ valid: false, reason: 'not_activated', hwid: 'test-hwid' });

    const unknown = await fetch(`${baseUrl}/api/recipes`, { headers: authHeader });
    assertEqualOrThrow(unknown.status, 404, 'Unknown route returns 404 (not 402) when unlicensed');

    const unknownDeep = await fetch(`${baseUrl}/api/does-not-exist`, { headers: authHeader });
    assertEqualOrThrow(unknownDeep.status, 404, 'Unknown deep path returns 404 when unlicensed');

    const protectedRes = await fetch(`${baseUrl}/api/orders`, { headers: authHeader });
    assertEqualOrThrow(protectedRes.status, 402, 'Mounted protected route /api/orders returns 402 when unlicensed');
    const protectedBody = (await protectedRes.json()) as { error?: string };
    assertEqualOrThrow(protectedBody.error, 'HARDWARE_LICENSE_LOCKED', '402 body carries HARDWARE_LICENSE_LOCKED');

    // /api/health is registered by main/server.ts, not registerRoutes; in this
    // harness it must NOT 402 (404 = gate passed it through, handler absent).
    const health = await fetch(`${baseUrl}/api/health`);
    assertEqualOrThrow(health.status, 404, 'Health path exempt from license gate (no 402)');

    hwLicense.setTestForceStatus({ valid: true, tier: 'forever', hwid: 'test-hwid' });
    const licensed = await fetch(`${baseUrl}/api/orders`, { headers: authHeader });
    assertEqualOrThrow(licensed.status, 200, 'Protected route reachable when licensed');

    const { passed, failed, total } = getResults();
    console.log(`\n${passed}/${total} passed, ${failed} failed`);
    process.exit(failed === 0 ? 0 : 1);
  } finally {
    hwLicense.setTestForceStatus(null);
    server.close();
    closeDatabase();
    fs.rmSync(testDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
