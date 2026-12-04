CREATE TABLE IF NOT EXISTS accounts (
    account_id      TEXT PRIMARY KEY,
    parent_id       TEXT REFERENCES accounts(account_id),
    name_en         TEXT NOT NULL,
    name_ar         TEXT NOT NULL,
    human_label_en  TEXT NOT NULL,
    human_label_ar  TEXT NOT NULL,
    account_type    TEXT NOT NULL,
    is_active       INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS journal_entries (
    je_id           INTEGER PRIMARY KEY AUTOINCREMENT,
    je_uuid         TEXT NOT NULL UNIQUE,
    branch_id       TEXT NOT NULL,
    cost_center_id  TEXT,
    entry_date      TEXT NOT NULL,
    fiscal_period   TEXT NOT NULL,
    source_type     TEXT NOT NULL,
    source_id       TEXT NOT NULL,
    currency_code   TEXT NOT NULL DEFAULT 'EGP',
    fx_rate_micro   INTEGER NOT NULL DEFAULT 1000000,
    memo            TEXT,
    reverses_je_id  INTEGER REFERENCES journal_entries(je_id),
    created_by      TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    prev_hash       TEXT NOT NULL,
    entry_hash      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS journal_lines (
    line_id         INTEGER PRIMARY KEY AUTOINCREMENT,
    je_id           INTEGER NOT NULL REFERENCES journal_entries(je_id),
    account_id      TEXT NOT NULL REFERENCES accounts(account_id),
    debit_minor     INTEGER NOT NULL DEFAULT 0 CHECK (debit_minor >= 0),
    credit_minor    INTEGER NOT NULL DEFAULT 0 CHECK (credit_minor >= 0),
    partner_id      TEXT,
    CHECK ((debit_minor > 0 AND credit_minor = 0) OR (credit_minor > 0 AND debit_minor = 0))
);

CREATE TABLE IF NOT EXISTS fiscal_periods (
    period_code     TEXT PRIMARY KEY,
    status          TEXT NOT NULL DEFAULT 'OPEN',
    locked_by       TEXT,
    locked_at_ms    INTEGER
);

CREATE TABLE IF NOT EXISTS payments (
    payment_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    payment_uuid    TEXT NOT NULL UNIQUE,
    order_id        TEXT NOT NULL,
    shift_id        TEXT NOT NULL,
    tender_type     TEXT NOT NULL,
    amount_minor    INTEGER NOT NULL CHECK (amount_minor > 0),
    mdr_fee_minor   INTEGER NOT NULL DEFAULT 0,
    external_ref    TEXT,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS payment_reversals (
    reversal_id     INTEGER PRIMARY KEY AUTOINCREMENT,
    reversal_uuid   TEXT NOT NULL UNIQUE,
    payment_id      INTEGER NOT NULL REFERENCES payments(payment_id),
    order_id        TEXT NOT NULL,
    amount_minor    INTEGER NOT NULL CHECK (amount_minor > 0),
    refund_tender   TEXT NOT NULL,
    reason_code     TEXT NOT NULL,
    approved_by     TEXT NOT NULL,
    bom_disposition TEXT NOT NULL,
    credit_note_uuid TEXT,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS inventory_ledger (
    inv_tx_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    item_id         TEXT NOT NULL,
    branch_id       TEXT NOT NULL,
    station_id      TEXT,
    delta_micro     INTEGER NOT NULL,
    unit_cost_minor INTEGER NOT NULL,
    landed_cost_minor INTEGER NOT NULL DEFAULT 0,
    lot_batch_no    TEXT,
    expiry_date     TEXT,
    serial_imei     TEXT,
    reason_code     TEXT NOT NULL,
    source_id       TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS drawer_declarations (
    decl_id         INTEGER PRIMARY KEY AUTOINCREMENT,
    shift_id        TEXT NOT NULL,
    cashier_id      TEXT NOT NULL,
    declared_cash_minor INTEGER NOT NULL,
    expected_cash_minor INTEGER NOT NULL,
    variance_minor  INTEGER NOT NULL,
    denominations_json TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS cash_closures (
    id              TEXT PRIMARY KEY,
    z_number        INTEGER,
    closure_number  TEXT,
    closure_type    TEXT NOT NULL DEFAULT 'full_z',
    scope           TEXT NOT NULL DEFAULT 'day',
    shift_id        TEXT,
    business_date   TEXT NOT NULL,
    period_start    TEXT NOT NULL,
    period_end      TEXT NOT NULL,
    opening_cash    REAL NOT NULL DEFAULT 0,
    expected_cash   REAL NOT NULL DEFAULT 0,
    actual_cash     REAL NOT NULL DEFAULT 0,
    deficit_amount  REAL NOT NULL DEFAULT 0,
    surplus_amount  REAL NOT NULL DEFAULT 0,
    total_sales     REAL NOT NULL DEFAULT 0,
    total_tax       REAL NOT NULL DEFAULT 0,
    total_refunds   REAL NOT NULL DEFAULT 0,
    report_json     TEXT,
    closed_by       TEXT,
    created_at      TEXT DEFAULT (datetime('now'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_cash_closures_bdate_scope
    ON cash_closures(business_date, scope, closure_type);

CREATE TABLE IF NOT EXISTS shareholder_ledger (
    eq_id           INTEGER PRIMARY KEY AUTOINCREMENT,
    shareholder_id  TEXT NOT NULL,
    tx_type         TEXT NOT NULL,
    amount_minor    INTEGER NOT NULL,
    share_bps       INTEGER NOT NULL,
    je_id           INTEGER REFERENCES journal_entries(je_id),
    notes           TEXT,
    created_at_ms   INTEGER NOT NULL
);
