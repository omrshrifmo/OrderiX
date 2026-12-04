CREATE TABLE IF NOT EXISTS fiscal_sequences (
    terminal_id     TEXT NOT NULL,
    authority       TEXT NOT NULL,
    last_icv        INTEGER NOT NULL DEFAULT 0,
    last_doc_hash   TEXT NOT NULL,
    last_signed_ms  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (terminal_id, authority)
);

CREATE TABLE IF NOT EXISTS fiscal_documents (
    doc_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_uuid        TEXT NOT NULL UNIQUE,
    terminal_id     TEXT NOT NULL,
    authority       TEXT NOT NULL,
    doc_type        TEXT NOT NULL,
    icv             INTEGER NOT NULL,
    prev_hash       TEXT NOT NULL,
    doc_hash        TEXT NOT NULL,
    order_id        TEXT NOT NULL,
    orig_doc_uuid   TEXT,
    payload_blob    TEXT NOT NULL,
    tlv_qr_b64      TEXT NOT NULL,
    submit_status   TEXT NOT NULL DEFAULT 'QUEUED',
    deadline_ms     INTEGER NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    UNIQUE(terminal_id, authority, icv)
);
