-- O4 Foundation: Eagerly create migration_import_batches and integer-unit indexes.
-- Operational *_minor / *_micro / *_bps columns and exact CAST(ROUND(...) AS INTEGER)
-- backfills are applied idempotently in the same migration transaction by
-- orderix_db::migrations::apply_o4_integer_migration so both fresh installs and
-- drifted v6.1.0 Rust/Node snapshots upgrade safely without dropping append-only triggers.

CREATE TABLE IF NOT EXISTS migration_import_batches (
    batch_id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'committed',
    inserted_records_json TEXT NOT NULL,
    row_count INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    rolled_back_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_migration_import_batches_created
    ON migration_import_batches(created_at_ms DESC);
