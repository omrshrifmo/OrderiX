#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert');
const Database = require('better-sqlite3');

const args = process.argv.slice(2);
const is24h = args.includes('--duration=24h');
const durationMs = is24h ? 24 * 60 * 60 * 1000 : 2000;
const workerCount = 10;

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'orderix-soak-'));
const dbPath = path.join(tmpDir, 'soak.db');
const db = new Database(dbPath);
db.pragma('journal_mode = WAL');
db.pragma('synchronous = NORMAL');
db.pragma('busy_timeout = 5000');

db.exec(`
  CREATE TABLE IF NOT EXISTS soak_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    worker_id INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL
  );
`);

const insertStmt = db.prepare(
  'INSERT INTO soak_events (worker_id, seq, created_at_ms) VALUES (?, ?, ?)'
);
const countStmt = db.prepare('SELECT COUNT(*) AS cnt FROM soak_events');

const startMs = Date.now();
let totalOps = 0;
let seq = 0;

while (Date.now() - startMs < durationMs) {
  const tx = db.transaction(() => {
    for (let w = 0; w < workerCount; w += 1) {
      seq += 1;
      insertStmt.run(w, seq, Date.now());
      totalOps += 1;
    }
  });
  tx();
}

const row = countStmt.get();
assert.strictEqual(row.cnt, totalOps, 'soak row count mismatch');
const rssMb = Math.round(process.memoryUsage().rss / (1024 * 1024));
console.log(
  JSON.stringify({
    ok: true,
    mode: is24h ? '24h' : 'ci-short',
    workers: workerCount,
    total_ops: totalOps,
    elapsed_ms: Date.now() - startMs,
    rss_mb: rssMb,
  })
);
db.close();
fs.rmSync(tmpDir, { recursive: true, force: true });
