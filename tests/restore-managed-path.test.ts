import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const testDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-restore-managed-'));
process.env.ORDERIX_DATA_DIR = testDir;

import { closeDatabase, createBackup, initDatabase, isManagedBackupFile } from '../main/db';
import { setMasterPin } from '../main/services/master-pin';

async function run(): Promise<void> {
  setMasterPin('1234');
  delete process.env.GOOGLE_DRIVE_CLIENT_ID;
  delete process.env.GOOGLE_DRIVE_CLIENT_SECRET;
  const backupDir = path.join(testDir, 'backups');
  fs.mkdirSync(backupDir, { recursive: true });

  const managed = path.join(backupDir, 'flo-backup-2026-08-15T00-00-00-000Z-abc123.db');
  fs.writeFileSync(managed, 'sqlite-bytes');
  assert.equal(isManagedBackupFile(managed), true, 'managed backup file is accepted');

  const outside = path.join(testDir, 'outside.db');
  fs.writeFileSync(outside, 'sqlite-bytes');
  assert.equal(isManagedBackupFile(outside), false, 'file outside backups/ is rejected');

  const wrongName = path.join(backupDir, 'evil.db');
  fs.writeFileSync(wrongName, 'sqlite-bytes');
  assert.equal(isManagedBackupFile(wrongName), false, 'non-backup-named file inside backups/ is rejected');

  if (process.platform !== 'win32') {
    const link = path.join(backupDir, 'flo-backup-link.db');
    fs.symlinkSync(outside, link);
    assert.equal(isManagedBackupFile(link), false, 'symlink escaping backups/ is rejected');
  }

  assert.equal(isManagedBackupFile(path.join(backupDir, 'flo-backup-missing.db')), false, 'missing file is rejected');
  assert.equal(isManagedBackupFile(''), false, 'empty path is rejected');
  assert.equal(isManagedBackupFile(123 as unknown as string), false, 'non-string path is rejected');

  initDatabase();
  const validManaged = path.join(backupDir, 'flo-backup-2026-08-15T00-00-00-000Z-valid123.db');
  const backupResult = await createBackup(validManaged);
  assert.equal(backupResult.path, validManaged, 'createBackup writes to managed backup target');
  assert.equal(fs.existsSync(validManaged), true, 'managed backup file exists on disk');
  assert.equal(isManagedBackupFile(validManaged), true, 'created backup passes managed-path boundary');

  console.log('✅ Restore managed-path boundary and backup creation tests passed');
}

run()
  .catch((err) => {
    console.error(err);
    process.exitCode = 1;
  })
  .finally(() => {
    closeDatabase();
    fs.rmSync(testDir, { recursive: true, force: true });
  });
