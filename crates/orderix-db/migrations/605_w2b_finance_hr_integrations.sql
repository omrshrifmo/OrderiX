-- Workstream W2b: Finance, Payment Methods, O5 Statutory Payroll, HR, CRM & Integrations

-- 1. Payment Methods & Merges
CREATE TABLE IF NOT EXISTS payment_methods (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    sort_order INTEGER NOT NULL DEFAULT 0,
    counts_as_cash_drawer_tender INTEGER NOT NULL DEFAULT 0,
    is_free_method INTEGER NOT NULL DEFAULT 0,
    free_accounting_mode TEXT DEFAULT 'promotional',
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_payment_methods_active_sort
    ON payment_methods(is_active, sort_order, id);

CREATE TABLE IF NOT EXISTS payment_method_merges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_name TEXT NOT NULL,
    target_name TEXT NOT NULL,
    affected_payments INTEGER NOT NULL DEFAULT 0,
    merged_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS payment_transaction_refs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    method TEXT NOT NULL,
    transaction_id TEXT NOT NULL,
    bill_id TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- 2. Finance Parity Tables
CREATE TABLE IF NOT EXISTS finance_movements (
    id TEXT PRIMARY KEY,
    business_date TEXT NOT NULL,
    movement_type TEXT NOT NULL,
    amount_cents INTEGER NOT NULL,
    currency TEXT NOT NULL DEFAULT 'EGP',
    direction TEXT NOT NULL CHECK (direction IN ('in', 'out')),
    category TEXT NOT NULL,
    payment_method TEXT NOT NULL DEFAULT 'cash',
    description TEXT,
    created_by TEXT NOT NULL,
    shift_id TEXT,
    branch_id TEXT,
    source_transaction_type TEXT,
    source_transaction_id TEXT,
    related_employee_id TEXT,
    related_supplier_id TEXT,
    approval_status TEXT NOT NULL DEFAULT 'approved',
    approved_by TEXT,
    attachment_ref TEXT,
    is_reversal INTEGER NOT NULL DEFAULT 0,
    reversal_of_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_finance_movements_date ON finance_movements(business_date);
CREATE INDEX IF NOT EXISTS idx_finance_movements_type ON finance_movements(movement_type);

CREATE TABLE IF NOT EXISTS delivery_channels (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    channel_type TEXT NOT NULL DEFAULT 'aggregator',
    commission_pct REAL NOT NULL DEFAULT 0,
    commission_bps INTEGER NOT NULL DEFAULT 0,
    settlement_account TEXT NOT NULL DEFAULT 'aggregator_receivable',
    is_active INTEGER NOT NULL DEFAULT 1
);

INSERT OR IGNORE INTO delivery_channels (id, name, channel_type, commission_pct, commission_bps, settlement_account, is_active) VALUES
    ('chan_inhouse', 'In-House Delivery', 'in_house', 0, 0, 'cash', 1),
    ('chan_talabat', 'Talabat', 'aggregator', 22, 2200, 'aggregator_receivable', 1),
    ('chan_elmenus', 'elmenus', 'aggregator', 18, 1800, 'aggregator_receivable', 1),
    ('chan_breadfast', 'Breadfast', 'aggregator', 15, 1500, 'aggregator_receivable', 1),
    ('chan_instashop', 'Instashop', 'aggregator', 15, 1500, 'aggregator_receivable', 1);

CREATE TABLE IF NOT EXISTS multibranch_eod_sync_logs (
    id TEXT PRIMARY KEY,
    branch_id TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    closure_id TEXT,
    business_date TEXT NOT NULL,
    z_report_json TEXT NOT NULL,
    pnl_summary_json TEXT NOT NULL,
    drive_file_id TEXT,
    encrypted_payload_sha256 TEXT,
    sync_channel TEXT NOT NULL DEFAULT 'local+drive+sentinel',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_multibranch_eod_sync_date ON multibranch_eod_sync_logs(business_date);

CREATE TABLE IF NOT EXISTS price_override_logs (
    id TEXT PRIMARY KEY,
    order_id TEXT,
    order_number TEXT,
    product_id TEXT NOT NULL,
    product_name TEXT NOT NULL,
    original_unit_price_minor INTEGER NOT NULL DEFAULT 0,
    override_unit_price_minor INTEGER NOT NULL DEFAULT 0,
    quantity_micro INTEGER NOT NULL DEFAULT 1000000,
    price_delta_total_minor INTEGER NOT NULL DEFAULT 0,
    reason TEXT NOT NULL DEFAULT '',
    approved_by TEXT NOT NULL DEFAULT 'system',
    cash_session_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS cash_drawer_movements (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    business_date TEXT NOT NULL,
    movement_type TEXT NOT NULL CHECK (movement_type IN ('opening_float', 'pay_in', 'pay_out', 'safe_drop')),
    amount_cents INTEGER NOT NULL CHECK (amount_cents >= 0),
    reason TEXT,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    cash_session_id TEXT,
    voided_at TEXT,
    voided_by TEXT,
    void_reason TEXT
);

-- 3. Override O5: Employee IBANs, Egypt NOSI / KSA GOSI Config & Progressive Income-Tax Brackets
CREATE TABLE IF NOT EXISTS employee_ibans (
    employee_id TEXT PRIMARY KEY,
    iban TEXT NOT NULL,
    bank_code TEXT NOT NULL DEFAULT '',
    account_holder_name TEXT,
    verified INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS statutory_payroll_configs (
    country_code TEXT PRIMARY KEY,
    social_ins_employee_bps INTEGER NOT NULL,
    social_ins_employer_bps INTEGER NOT NULL,
    insurable_wage_floor_minor INTEGER NOT NULL,
    insurable_wage_cap_minor INTEGER NOT NULL,
    annual_personal_exemption_minor INTEGER NOT NULL DEFAULT 0,
    currency_code TEXT NOT NULL DEFAULT 'EGP',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT OR IGNORE INTO statutory_payroll_configs
    (country_code, social_ins_employee_bps, social_ins_employer_bps, insurable_wage_floor_minor, insurable_wage_cap_minor, annual_personal_exemption_minor, currency_code)
VALUES
    ('EG', 1100, 1875, 230000, 1450000, 2000000, 'EGP'),
    ('SA', 975, 1175, 0, 4500000, 0, 'SAR');

CREATE TABLE IF NOT EXISTS statutory_tax_brackets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    country_code TEXT NOT NULL,
    bracket_order INTEGER NOT NULL,
    min_annual_minor INTEGER NOT NULL,
    max_annual_minor INTEGER,
    rate_bps INTEGER NOT NULL,
    UNIQUE(country_code, bracket_order)
);

INSERT OR IGNORE INTO statutory_tax_brackets (country_code, bracket_order, min_annual_minor, max_annual_minor, rate_bps) VALUES
    ('EG', 1, 0, 4000000, 0),
    ('EG', 2, 4000000, 5500000, 1000),
    ('EG', 3, 5500000, 7000000, 1500),
    ('EG', 4, 7000000, 20000000, 2000),
    ('EG', 5, 20000000, 40000000, 2250),
    ('EG', 6, 40000000, 120000000, 2500),
    ('EG', 7, 120000000, NULL, 2750);

CREATE TABLE IF NOT EXISTS hr_attendance_punches (
    id TEXT PRIMARY KEY,
    employee_id TEXT NOT NULL,
    employee_name TEXT NOT NULL,
    shift_id TEXT,
    clock_in TEXT NOT NULL DEFAULT (datetime('now')),
    clock_out TEXT,
    minutes_worked INTEGER NOT NULL DEFAULT 0,
    notes TEXT
);

CREATE TABLE IF NOT EXISTS statutory_payroll_runs (
    run_id TEXT PRIMARY KEY,
    period_label TEXT NOT NULL,
    country_code TEXT NOT NULL,
    employee_count INTEGER NOT NULL,
    total_gross_minor INTEGER NOT NULL,
    total_social_ins_minor INTEGER NOT NULL,
    total_employer_social_ins_minor INTEGER NOT NULL,
    total_income_tax_minor INTEGER NOT NULL,
    total_advances_minor INTEGER NOT NULL DEFAULT 0,
    net_pay_minor INTEGER NOT NULL,
    journal_entry_id TEXT,
    slips_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 4. CRM / Loyalty Ledger
CREATE TABLE IF NOT EXISTS loyalty_ledger (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    customer_id TEXT NOT NULL,
    bill_id TEXT,
    type TEXT NOT NULL CHECK (type IN ('credit', 'debit')),
    amount_minor INTEGER NOT NULL DEFAULT 0,
    amount REAL NOT NULL DEFAULT 0,
    description TEXT,
    expires_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_loyalty_ledger_customer ON loyalty_ledger(customer_id);

-- 5. WhatsApp Integration Tables
CREATE TABLE IF NOT EXISTS whatsapp_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    phone_e164 TEXT NOT NULL,
    direction TEXT NOT NULL CHECK (direction IN ('inbound', 'outbound')),
    body TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'manual_reply',
    status TEXT NOT NULL DEFAULT 'queued',
    bill_id TEXT,
    customer_id TEXT,
    actor_user_id TEXT,
    external_id TEXT,
    error_message TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_whatsapp_messages_dir_created ON whatsapp_messages(direction, created_at DESC);

CREATE TABLE IF NOT EXISTS whatsapp_blocklist (
    phone_e164 TEXT PRIMARY KEY,
    reason TEXT,
    created_by TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS whatsapp_winback_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    auto_receipt_enabled INTEGER NOT NULL DEFAULT 0,
    winback_enabled INTEGER NOT NULL DEFAULT 0,
    inactive_days INTEGER NOT NULL DEFAULT 14,
    discount_pct INTEGER NOT NULL DEFAULT 10,
    template TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT OR IGNORE INTO whatsapp_winback_settings (id, auto_receipt_enabled, winback_enabled, inactive_days, discount_pct, template)
VALUES (1, 0, 0, 14, 10, '');

-- 6. Google Drive Backup Jobs
CREATE TABLE IF NOT EXISTS drive_backup_jobs (
    id TEXT PRIMARY KEY,
    operation TEXT NOT NULL CHECK (operation IN ('backup', 'restore')),
    state TEXT NOT NULL DEFAULT 'failed',
    error_code TEXT,
    bytes_sent INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER NOT NULL DEFAULT 0,
    file_id TEXT,
    sha256 TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 7. Support Ticket Outbox (Authenticated & Pre-login)
CREATE TABLE IF NOT EXISTS support_ticket_outbox (
    client_ticket_id TEXT PRIMARY KEY,
    subject TEXT NOT NULL,
    message TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'general',
    severity TEXT NOT NULL DEFAULT 'normal',
    event_code TEXT,
    correlation_id TEXT,
    contact_name TEXT,
    contact_email TEXT,
    contact_phone TEXT,
    diagnostics_json TEXT,
    log_tail TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    support_code TEXT,
    last_error TEXT,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    delivered_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_support_ticket_outbox_retry
    ON support_ticket_outbox(status, next_attempt_at, created_at);

-- 8. Mobile Paired Devices & Diagnostics Log
CREATE TABLE IF NOT EXISTS mobile_paired_devices (
    device_id TEXT PRIMARY KEY,
    device_name TEXT NOT NULL,
    platform TEXT NOT NULL DEFAULT 'android',
    paired_at TEXT NOT NULL DEFAULT (datetime('now')),
    last_seen_at TEXT NOT NULL DEFAULT (datetime('now')),
    revoked_at TEXT
);

CREATE TABLE IF NOT EXISTS diagnostic_events_log (
    event_id TEXT PRIMARY KEY,
    event_code TEXT NOT NULL,
    severity TEXT NOT NULL,
    correlation_id TEXT,
    message TEXT,
    metadata_json TEXT,
    occurred_at TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
