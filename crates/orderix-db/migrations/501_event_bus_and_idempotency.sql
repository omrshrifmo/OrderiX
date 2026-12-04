CREATE TABLE IF NOT EXISTS event_bus_log (
    event_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    event_uuid      TEXT NOT NULL UNIQUE,
    event_type      TEXT NOT NULL,
    aggregate_type  TEXT NOT NULL,
    aggregate_id    TEXT NOT NULL,
    branch_id       TEXT NOT NULL,
    terminal_id     TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_event_bus_type_time ON event_bus_log(event_type, created_at_ms);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    idempotency_key TEXT PRIMARY KEY,
    route           TEXT NOT NULL,
    request_hash    TEXT NOT NULL,
    response_status INTEGER NOT NULL,
    response_body   TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS outbox_events (
    outbox_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    event_uuid      TEXT NOT NULL UNIQUE,
    channel         TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_retry_ms   INTEGER NOT NULL,
    status          TEXT NOT NULL DEFAULT 'PENDING',
    last_error      TEXT,
    created_at_ms   INTEGER NOT NULL
);
