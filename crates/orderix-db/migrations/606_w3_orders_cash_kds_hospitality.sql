-- Migration 606: W3 Orders, Cash, KDS, Hospitality, and Print/Settlement tables
-- Idempotent DDL only (column additions on pre-existing tables are guarded in Rust ensure_w3_schema).

CREATE TABLE IF NOT EXISTS held_orders (
    id TEXT PRIMARY KEY,
    table_id TEXT NOT NULL UNIQUE,
    items TEXT NOT NULL DEFAULT '[]',
    customer_id TEXT,
    guest_count INTEGER NOT NULL DEFAULT 1,
    order_notes TEXT DEFAULT '',
    created_by TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_held_orders_table ON held_orders(table_id);

CREATE TABLE IF NOT EXISTS cash_drawer_movements (
    id TEXT PRIMARY KEY,
    business_date TEXT NOT NULL,
    movement_type TEXT NOT NULL,
    amount_cents INTEGER NOT NULL,
    reason TEXT DEFAULT '',
    reference_id TEXT,
    reference_type TEXT,
    created_by TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    cash_session_id TEXT,
    voided_at TEXT,
    voided_by TEXT,
    void_reason TEXT
);

CREATE INDEX IF NOT EXISTS idx_cash_drawer_movements_date ON cash_drawer_movements(business_date, movement_type);
CREATE INDEX IF NOT EXISTS idx_cash_drawer_movements_session ON cash_drawer_movements(cash_session_id);

CREATE TABLE IF NOT EXISTS print_history (
    id TEXT PRIMARY KEY,
    bill_id TEXT,
    order_id TEXT,
    closure_id TEXT,
    print_type TEXT NOT NULL DEFAULT 'bill',
    printed_by TEXT,
    reprint_reason TEXT,
    is_reprint INTEGER NOT NULL DEFAULT 0,
    payload_json TEXT,
    printed_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_print_history_bill ON print_history(bill_id);
CREATE INDEX IF NOT EXISTS idx_print_history_order ON print_history(order_id);

CREATE TABLE IF NOT EXISTS driver_settlements (
    id TEXT PRIMARY KEY,
    order_id TEXT NOT NULL,
    order_number TEXT,
    courier_staff_id TEXT,
    courier_name TEXT,
    amount_cents INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'unsettled',
    cash_session_id TEXT,
    settled_by TEXT,
    settled_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_driver_settlements_status ON driver_settlements(status, courier_staff_id);

CREATE TABLE IF NOT EXISTS hospitality_drive_thru_lanes (
    id TEXT PRIMARY KEY,
    lane INTEGER NOT NULL DEFAULT 1,
    order_number TEXT NOT NULL,
    car_label TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    sla_target_sec INTEGER NOT NULL DEFAULT 120,
    status TEXT NOT NULL DEFAULT 'active',
    completed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_drive_thru_status ON hospitality_drive_thru_lanes(status, lane);

CREATE TABLE IF NOT EXISTS hospitality_seat_courses (
    id TEXT PRIMARY KEY,
    table_id TEXT NOT NULL,
    seat_number INTEGER NOT NULL DEFAULT 1,
    course TEXT NOT NULL DEFAULT 'main',
    item_name TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'held',
    fired_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_seat_courses_table ON hospitality_seat_courses(table_id, course);

CREATE TABLE IF NOT EXISTS order_item_addons (
    id TEXT PRIMARY KEY,
    order_item_id TEXT NOT NULL,
    addon_id TEXT,
    addon_name TEXT NOT NULL,
    unit_price REAL NOT NULL DEFAULT 0,
    quantity REAL NOT NULL DEFAULT 1,
    total REAL NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_order_item_addons_item ON order_item_addons(order_item_id);

CREATE TABLE IF NOT EXISTS station_users (
    id TEXT PRIMARY KEY,
    station_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    assigned_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(station_id, user_id)
);

CREATE TABLE IF NOT EXISTS order_audit_log (
    id TEXT PRIMARY KEY,
    order_id TEXT NOT NULL,
    action TEXT NOT NULL,
    actor_id TEXT,
    details TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_order_audit_log_order ON order_audit_log(order_id);
