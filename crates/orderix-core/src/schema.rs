use anyhow::Result;
use rusqlite::Connection;

/// Single source of truth lives in the db crate (migration runner).
pub use orderix_db::LATEST_SCHEMA_VERSION;

/// Version `init_schema` stamps on pre-v6-shaped databases. The migration
/// runner owns every version above this (501+); stamping current here would
/// skip its pre-upgrade snapshot. Preserves the pre-6.3.2 boot semantics.
pub const PRE_V6_STAMP_VERSION: i64 = 500;

pub fn configure_connection_pragmas(conn: &Connection, read_only: bool) -> Result<()> {
    conn.execute_batch(
        "
        PRAGMA busy_timeout = 10000;
        PRAGMA foreign_keys = ON;
        PRAGMA temp_store = MEMORY;
        PRAGMA cache_size = -16000;
        ",
    )?;
    if !read_only {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            ",
        )?;
    } else {
        conn.execute_batch("PRAGMA query_only = ON;")?;
    }
    Ok(())
}

pub fn init_schema(conn: &Connection) -> Result<()> {
    configure_connection_pragmas(conn, false)?;
    conn.execute_batch(SCHEMA_SQL)?;
    crate::schema_v6_ext::ensure_v6_extended_tables(conn)?;
    // W2B tables (support outbox, statutory configs, finance/HR integrations)
    // must exist before read-only reader connections serve requests — readers
    // open SQLITE_OPEN_READ_ONLY and would 500 on missing-table DDL. This is
    // the single startup guarantee site (idempotent; replaces per-request
    // ensure calls inside read closures, removed 6.3.0).
    crate::routes_integrations::ensure_w2b_tables(conn)?;
    ensure_forward_compatible_columns(conn)?;
    // Pre-v6 databases are stamped at the legacy marker only; migrate_to_v6
    // owns upgrades above it and must see the old version to snapshot first.
    let existing_ver: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if i64::from(existing_ver) < PRE_V6_STAMP_VERSION {
        conn.pragma_update(None, "user_version", PRE_V6_STAMP_VERSION)?;
    }
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let sql = format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\""));
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
        return false;
    };
    rows.flatten().any(|c| c == column)
}

fn ensure_column(conn: &Connection, table: &str, column: &str, col_def: &str) -> Result<()> {
    if !has_column(conn, table, column) {
        let sql = format!(
            "ALTER TABLE \"{}\" ADD COLUMN {} {}",
            table.replace('"', "\"\""),
            column,
            col_def
        );
        conn.execute(&sql, [])?;
    }
    Ok(())
}

pub fn ensure_forward_compatible_columns(conn: &Connection) -> Result<()> {
    // Legacy drifted columns on products (3.x / 4.x -> v5.0.0)
    ensure_column(conn, "products", "name_ar", "TEXT")?;
    ensure_column(conn, "products", "category_id", "TEXT")?;
    ensure_column(conn, "products", "sku", "TEXT")?;
    ensure_column(conn, "products", "barcode", "TEXT")?;
    ensure_column(conn, "products", "sort_order", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "products", "is_active", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "products", "ready_made", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "products", "deleted_at", "TEXT")?;
    ensure_column(
        conn,
        "products",
        "track_inventory",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "products", "inventory_item_id", "TEXT")?;
    ensure_column(conn, "products", "supply_id", "TEXT")?;
    ensure_column(
        conn,
        "products",
        "unit_deduction_micro",
        "INTEGER NOT NULL DEFAULT 1000000",
    )?;
    ensure_column(
        conn,
        "products",
        "tax_rate_bps",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    // Canonical i64 micro/minor columns on products, supplies, and inventory_items
    ensure_column(
        conn,
        "products",
        "price_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "products", "cost_minor", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(
        conn,
        "products",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "supplies",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "supplies",
        "price_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "supplies",
        "low_stock_threshold_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "supplies",
        "critical_level_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "supplies", "last_counted_micro", "INTEGER")?;
    ensure_column(conn, "supplies", "supplier_id", "TEXT")?;
    ensure_column(conn, "supplies", "is_active", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "supplies", "deleted_at", "TEXT")?;
    ensure_column(
        conn,
        "inventory_items",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "inventory_items",
        "price_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "inventory_items", "last_counted_micro", "INTEGER")?;

    // Legacy drifted columns on users
    ensure_column(conn, "users", "email", "TEXT")?;
    ensure_column(conn, "users", "is_active", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "users", "tokens_valid_after", "TEXT")?;
    ensure_column(conn, "users", "category_ids", "TEXT")?;

    // Reserved Egyptian Tax Authority (ETA) e-Receipt columns on bills
    ensure_column(conn, "bills", "receipt_uuid", "TEXT")?;
    ensure_column(conn, "bills", "previous_uuid", "TEXT")?;
    ensure_column(conn, "bills", "issuer_rin", "TEXT")?;
    ensure_column(conn, "bills", "issuer_branch_code", "TEXT")?;
    ensure_column(conn, "bills", "tax_breakdown_json", "TEXT")?;
    ensure_column(conn, "bills", "eta_status", "TEXT DEFAULT 'pending'")?;
    ensure_column(conn, "bills", "paid_at", "TEXT")?;

    // OrderiX Unified BOM & Par-level integer micro columns
    ensure_column(
        conn,
        "inventory_items",
        "min_par_level_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "inventory_items",
        "max_par_level_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "inventory_items", "supplier_id", "TEXT")?;
    ensure_column(
        conn,
        "inventory_items",
        "is_active",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(
        conn,
        "supplies",
        "min_par_level_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "supplies",
        "max_par_level_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    // Shift-scoped Z-report & business_date indexing on orders
    ensure_column(conn, "orders", "shift_id", "TEXT")?;
    ensure_column(conn, "orders", "business_date", "TEXT")?;
    ensure_column(conn, "orders", "created_at", "TEXT")?;
    ensure_column(conn, "bills", "shift_id", "TEXT")?;
    ensure_column(
        conn,
        "refunds",
        "bom_action",
        "TEXT DEFAULT 'return_to_stock'",
    )?;

    // Permanent 5+ year composite indexes (ZERO auto-purge)
    conn.execute_batch(
        "
        CREATE INDEX IF NOT EXISTS idx_orders_bdate_shift_created
            ON orders(business_date, shift_id, created_at);
        CREATE INDEX IF NOT EXISTS idx_orders_shift_created
            ON orders(shift_id, created_at);
        CREATE INDEX IF NOT EXISTS idx_orders_created_at
            ON orders(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bills_order_paid
            ON bills(order_id, paid_at);
        CREATE INDEX IF NOT EXISTS idx_bills_eta_uuid
            ON bills(receipt_uuid);
        CREATE INDEX IF NOT EXISTS idx_stock_logs_created
            ON stock_logs(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_products_active_cat
            ON products(is_active, deleted_at, category_id, sort_order);
        CREATE INDEX IF NOT EXISTS idx_order_items_order_id
            ON order_items(order_id);
        CREATE INDEX IF NOT EXISTS idx_order_items_product_id
            ON order_items(product_id);
        CREATE INDEX IF NOT EXISTS idx_orders_table_status_created
            ON orders(table_id, status, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_orders_status_created
            ON orders(status, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_orders_customer_id
            ON orders(customer_id);
        CREATE INDEX IF NOT EXISTS idx_bills_paid_at_desc
            ON bills(paid_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bills_created_at_desc
            ON bills(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bills_shift_id
            ON bills(shift_id);
        CREATE INDEX IF NOT EXISTS idx_refunds_bill_id
            ON refunds(bill_id);
        CREATE INDEX IF NOT EXISTS idx_refunds_shift_created
            ON refunds(shift_id, created_at);
        CREATE INDEX IF NOT EXISTS idx_cash_sessions_status_opened
            ON cash_sessions(status, opened_at DESC);
        CREATE INDEX IF NOT EXISTS idx_cash_closures_created_desc
            ON cash_closures(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_refunds_order_id
            ON refunds(order_id);
        ",
    )?;
    Ok(())
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS _flo_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT,
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    email TEXT UNIQUE,
    password_hash TEXT,
    pin_hash TEXT,
    role TEXT NOT NULL DEFAULT 'cashier',
    category_ids TEXT,
    tokens_valid_after TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS revoked_tokens (
    jti TEXT PRIMARY KEY,
    user_id TEXT,
    expires_at TEXT,
    revoked_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS categories (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_ar TEXT,
    parent_id TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    deleted_at TEXT,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS products (
    id TEXT PRIMARY KEY,
    category_id TEXT,
    name TEXT NOT NULL,
    name_ar TEXT,
    sku TEXT,
    barcode TEXT,
    price_minor INTEGER NOT NULL DEFAULT 0,
    cost_minor INTEGER NOT NULL DEFAULT 0,
    track_inventory INTEGER NOT NULL DEFAULT 0,
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    unit_deduction_micro INTEGER NOT NULL DEFAULT 1000000,
    ready_made INTEGER NOT NULL DEFAULT 0,
    kitchen_station_id TEXT,
    tax_type TEXT DEFAULT 'inclusive',
    tax_rate_bps INTEGER NOT NULL DEFAULT 0,
    tax_category_id TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    deleted_at TEXT,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE VIRTUAL TABLE IF NOT EXISTS products_fts USING fts5(
    product_id UNINDEXED,
    name,
    name_ar,
    sku,
    barcode,
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS trg_products_fts_insert AFTER INSERT ON products BEGIN
    INSERT INTO products_fts(product_id, name, name_ar, sku, barcode)
    VALUES (new.id, COALESCE(new.name, ''), COALESCE(new.name_ar, ''), COALESCE(new.sku, ''), COALESCE(new.barcode, ''));
END;

CREATE TRIGGER IF NOT EXISTS trg_products_fts_update AFTER UPDATE ON products BEGIN
    DELETE FROM products_fts WHERE product_id = old.id;
    INSERT INTO products_fts(product_id, name, name_ar, sku, barcode)
    VALUES (new.id, COALESCE(new.name, ''), COALESCE(new.name_ar, ''), COALESCE(new.sku, ''), COALESCE(new.barcode, ''));
END;

CREATE TRIGGER IF NOT EXISTS trg_products_fts_delete AFTER DELETE ON products BEGIN
    DELETE FROM products_fts WHERE product_id = old.id;
END;

CREATE TABLE IF NOT EXISTS addon_groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    min_selection INTEGER NOT NULL DEFAULT 0,
    max_selection INTEGER NOT NULL DEFAULT 1,
    sort_order INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS addons (
    id TEXT PRIMARY KEY,
    addon_group_id TEXT NOT NULL,
    name TEXT NOT NULL,
    price REAL NOT NULL DEFAULT 0,
    price_minor INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS addon_group_product (
    product_id TEXT NOT NULL,
    addon_group_id TEXT NOT NULL,
    PRIMARY KEY (product_id, addon_group_id)
);

CREATE TABLE IF NOT EXISTS suppliers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    contact_person TEXT,
    phone TEXT,
    email TEXT,
    category TEXT,
    payment_terms TEXT DEFAULT 'COD',
    lead_time_days INTEGER DEFAULT 1,
    balance_due REAL NOT NULL DEFAULT 0,
    balance_due_minor INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS inventory_items (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    sku TEXT,
    category TEXT DEFAULT 'ingredient',
    unit TEXT NOT NULL DEFAULT 'g',
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    price_minor INTEGER NOT NULL DEFAULT 0,
    reorder_level REAL NOT NULL DEFAULT 0,
    critical_level REAL NOT NULL DEFAULT 0,
    min_par_level REAL NOT NULL DEFAULT 0,
    max_par_level REAL NOT NULL DEFAULT 0,
    reorder_level_micro INTEGER NOT NULL DEFAULT 0,
    critical_level_micro INTEGER NOT NULL DEFAULT 0,
    min_par_level_micro INTEGER NOT NULL DEFAULT 0,
    max_par_level_micro INTEGER NOT NULL DEFAULT 0,
    last_counted_micro INTEGER,
    supplier_id TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS supplies (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    base_unit TEXT NOT NULL DEFAULT 'g',
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    price_minor INTEGER NOT NULL DEFAULT 0,
    low_stock_threshold REAL NOT NULL DEFAULT 0,
    critical_level REAL NOT NULL DEFAULT 0,
    min_par_level REAL NOT NULL DEFAULT 0,
    max_par_level REAL NOT NULL DEFAULT 0,
    low_stock_threshold_micro INTEGER NOT NULL DEFAULT 0,
    critical_level_micro INTEGER NOT NULL DEFAULT 0,
    min_par_level_micro INTEGER NOT NULL DEFAULT 0,
    max_par_level_micro INTEGER NOT NULL DEFAULT 0,
    last_counted_micro INTEGER,
    supplier_id TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    deleted_at TEXT,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS bom_headers (
    id TEXT PRIMARY KEY,
    product_id TEXT NOT NULL UNIQUE,
    yield_portions REAL NOT NULL DEFAULT 1,
    yield_portions_micro INTEGER NOT NULL DEFAULT 1000000,
    prep_time_minutes REAL NOT NULL DEFAULT 0,
    prep_time_seconds INTEGER NOT NULL DEFAULT 0,
    direct_labor_rate_per_hour REAL NOT NULL DEFAULT 60,
    direct_labor_rate_per_hour_minor INTEGER NOT NULL DEFAULT 6000,
    target_food_cost_pct REAL NOT NULL DEFAULT 30,
    target_food_cost_bps INTEGER NOT NULL DEFAULT 3000,
    indirect_overhead_override REAL,
    indirect_overhead_override_minor INTEGER,
    notes TEXT,
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS bom_components (
    id TEXT PRIMARY KEY,
    bom_id TEXT NOT NULL,
    target_type TEXT NOT NULL DEFAULT 'inventory',
    target_id TEXT NOT NULL,
    component_name TEXT,
    unit TEXT NOT NULL DEFAULT 'g',
    net_quantity REAL NOT NULL DEFAULT 0,
    net_quantity_micro INTEGER NOT NULL DEFAULT 0,
    waste_pct REAL NOT NULL DEFAULT 0,
    waste_bps INTEGER NOT NULL DEFAULT 0,
    gross_quantity REAL NOT NULL DEFAULT 0,
    gross_quantity_micro INTEGER NOT NULL DEFAULT 0,
    variant_id TEXT,
    addon_id TEXT,
    portion_multiplier REAL NOT NULL DEFAULT 1,
    portion_multiplier_micro INTEGER NOT NULL DEFAULT 1000000,
    replaces_target_id TEXT,
    cost_source TEXT DEFAULT 'live',
    custom_unit_cost REAL,
    custom_unit_cost_minor INTEGER,
    custom_material_name TEXT,
    custom_unit TEXT
);

CREATE TABLE IF NOT EXISTS stock_logs (
    id TEXT PRIMARY KEY,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    change_qty REAL NOT NULL,
    previous_qty REAL NOT NULL,
    new_qty REAL NOT NULL,
    change_qty_micro INTEGER NOT NULL DEFAULT 0,
    previous_qty_micro INTEGER NOT NULL DEFAULT 0,
    new_qty_micro INTEGER NOT NULL DEFAULT 0,
    reason TEXT NOT NULL,
    reference_id TEXT,
    actor_user_id TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS waste_logs (
    id TEXT PRIMARY KEY,
    waste_type TEXT NOT NULL DEFAULT 'spoiled_refund',
    source_type TEXT NOT NULL DEFAULT 'inventory',
    source_id TEXT NOT NULL,
    item_name TEXT NOT NULL DEFAULT 'Ingredient',
    quantity REAL NOT NULL,
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    unit TEXT NOT NULL DEFAULT 'g',
    total_cost REAL NOT NULL DEFAULT 0,
    total_cost_minor INTEGER NOT NULL DEFAULT 0,
    shift_session_id TEXT,
    reason TEXT,
    logged_by TEXT NOT NULL DEFAULT 'system',
    logged_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS purchase_orders (
    id TEXT PRIMARY KEY,
    po_number TEXT NOT NULL UNIQUE,
    supplier_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft',
    payment_status TEXT NOT NULL DEFAULT 'unpaid',
    subtotal REAL NOT NULL DEFAULT 0,
    tax_amount REAL NOT NULL DEFAULT 0,
    shipping_cost REAL NOT NULL DEFAULT 0,
    total_amount REAL NOT NULL DEFAULT 0,
    paid_amount REAL NOT NULL DEFAULT 0,
    subtotal_minor INTEGER NOT NULL DEFAULT 0,
    tax_amount_minor INTEGER NOT NULL DEFAULT 0,
    shipping_cost_minor INTEGER NOT NULL DEFAULT 0,
    total_amount_minor INTEGER NOT NULL DEFAULT 0,
    paid_amount_minor INTEGER NOT NULL DEFAULT 0,
    due_date TEXT,
    notes TEXT,
    created_by TEXT,
    received_at TEXT,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS purchase_order_items (
    id TEXT PRIMARY KEY,
    purchase_order_id TEXT NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    item_name TEXT NOT NULL,
    unit TEXT NOT NULL DEFAULT 'each',
    ordered_qty REAL NOT NULL DEFAULT 0,
    received_qty REAL NOT NULL DEFAULT 0,
    unit_cost REAL NOT NULL DEFAULT 0,
    line_total REAL NOT NULL DEFAULT 0,
    ordered_qty_micro INTEGER NOT NULL DEFAULT 0,
    received_qty_micro INTEGER NOT NULL DEFAULT 0,
    unit_cost_minor INTEGER NOT NULL DEFAULT 0,
    line_total_minor INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS tables (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL,
    floor TEXT DEFAULT 'Main',
    section TEXT DEFAULT 'Floor',
    capacity INTEGER NOT NULL DEFAULT 4,
    status TEXT NOT NULL DEFAULT 'available',
    pos_x REAL DEFAULT 0,
    pos_y REAL DEFAULT 0,
    kitchen_station_id TEXT,
    reservation_customer_id TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS kitchen_stations (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    printer_id TEXT,
    is_active INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS cash_sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    user_name TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    opening_cash REAL NOT NULL DEFAULT 0,
    closing_cash REAL,
    expected_cash REAL,
    opening_cash_minor INTEGER NOT NULL DEFAULT 0,
    closing_cash_minor INTEGER,
    expected_cash_minor INTEGER,
    business_date TEXT,
    opened_at TEXT DEFAULT (datetime('now')),
    closed_at TEXT
);

CREATE TABLE IF NOT EXISTS cash_closures (
    id TEXT PRIMARY KEY,
    z_number INTEGER,
    closure_number TEXT,
    closure_type TEXT NOT NULL DEFAULT 'full_z',
    shift_id TEXT,
    business_date TEXT NOT NULL,
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL,
    opening_cash REAL NOT NULL DEFAULT 0,
    expected_cash REAL NOT NULL DEFAULT 0,
    actual_cash REAL NOT NULL DEFAULT 0,
    deficit_amount REAL NOT NULL DEFAULT 0,
    surplus_amount REAL NOT NULL DEFAULT 0,
    total_sales REAL NOT NULL DEFAULT 0,
    total_tax REAL NOT NULL DEFAULT 0,
    total_refunds REAL NOT NULL DEFAULT 0,
    opening_cash_minor INTEGER NOT NULL DEFAULT 0,
    expected_cash_minor INTEGER NOT NULL DEFAULT 0,
    actual_cash_minor INTEGER NOT NULL DEFAULT 0,
    deficit_amount_minor INTEGER NOT NULL DEFAULT 0,
    surplus_amount_minor INTEGER NOT NULL DEFAULT 0,
    total_sales_minor INTEGER NOT NULL DEFAULT 0,
    total_tax_minor INTEGER NOT NULL DEFAULT 0,
    total_refunds_minor INTEGER NOT NULL DEFAULT 0,
    report_json TEXT,
    closed_by TEXT,
    closed_by_name TEXT,
    closed_at TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS cash_movements (
    id TEXT PRIMARY KEY,
    shift_id TEXT,
    type TEXT NOT NULL,
    amount REAL NOT NULL,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    reason TEXT,
    actor_user_id TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS safe_vault_ledger (
    id TEXT PRIMARY KEY,
    tx_type TEXT NOT NULL DEFAULT 'safe_drop',
    direction TEXT NOT NULL,
    amount REAL NOT NULL,
    balance_after REAL NOT NULL DEFAULT 0,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    balance_after_minor INTEGER NOT NULL DEFAULT 0,
    shift_id TEXT,
    closure_id TEXT,
    reference_note TEXT,
    actor_user_id TEXT,
    actor_user_name TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS orders (
    id TEXT PRIMARY KEY,
    order_number TEXT NOT NULL,
    daily_token INTEGER,
    type TEXT NOT NULL DEFAULT 'dine_in',
    status TEXT NOT NULL DEFAULT 'open',
    table_id TEXT,
    customer_id TEXT,
    user_id TEXT,
    shift_id TEXT,
    business_date TEXT,
    subtotal REAL NOT NULL DEFAULT 0,
    discount_amount REAL NOT NULL DEFAULT 0,
    tax_amount REAL NOT NULL DEFAULT 0,
    total REAL NOT NULL DEFAULT 0,
    subtotal_minor INTEGER NOT NULL DEFAULT 0,
    discount_amount_minor INTEGER NOT NULL DEFAULT 0,
    tax_amount_minor INTEGER NOT NULL DEFAULT 0,
    total_minor INTEGER NOT NULL DEFAULT 0,
    payment_method TEXT,
    delivery_channel_id TEXT,
    aggregator_commission_rate REAL DEFAULT 0,
    aggregator_commission_bps INTEGER NOT NULL DEFAULT 0,
    courier_staff_id TEXT,
    scheduled_release_at TEXT,
    notes TEXT,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS order_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    order_id TEXT NOT NULL,
    product_id TEXT NOT NULL,
    product_name TEXT NOT NULL,
    variant_id TEXT,
    variant_name TEXT,
    quantity REAL NOT NULL DEFAULT 1,
    quantity_micro INTEGER NOT NULL DEFAULT 1000000,
    unit_price REAL NOT NULL DEFAULT 0,
    discount_amount REAL NOT NULL DEFAULT 0,
    tax_amount REAL NOT NULL DEFAULT 0,
    subtotal REAL NOT NULL DEFAULT 0,
    total REAL NOT NULL DEFAULT 0,
    unit_price_minor INTEGER NOT NULL DEFAULT 0,
    discount_amount_minor INTEGER NOT NULL DEFAULT 0,
    tax_amount_minor INTEGER NOT NULL DEFAULT 0,
    subtotal_minor INTEGER NOT NULL DEFAULT 0,
    total_minor INTEGER NOT NULL DEFAULT 0,
    modifier_selection TEXT,
    special_instructions TEXT,
    kitchen_station_id TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS bills (
    id TEXT PRIMARY KEY,
    bill_number TEXT,
    order_id TEXT NOT NULL,
    shift_id TEXT,
    subtotal REAL NOT NULL DEFAULT 0,
    discount_amount REAL NOT NULL DEFAULT 0,
    tax_amount REAL NOT NULL DEFAULT 0,
    total REAL NOT NULL DEFAULT 0,
    paid_amount REAL NOT NULL DEFAULT 0,
    tendered_amount REAL NOT NULL DEFAULT 0,
    change_amount REAL NOT NULL DEFAULT 0,
    balance REAL NOT NULL DEFAULT 0,
    subtotal_minor INTEGER NOT NULL DEFAULT 0,
    discount_amount_minor INTEGER NOT NULL DEFAULT 0,
    tax_amount_minor INTEGER NOT NULL DEFAULT 0,
    total_minor INTEGER NOT NULL DEFAULT 0,
    paid_amount_minor INTEGER NOT NULL DEFAULT 0,
    tendered_amount_minor INTEGER NOT NULL DEFAULT 0,
    change_amount_minor INTEGER NOT NULL DEFAULT 0,
    balance_minor INTEGER NOT NULL DEFAULT 0,
    payment_status TEXT NOT NULL DEFAULT 'unpaid',
    payment_method TEXT DEFAULT 'cash',
    payment_method_id TEXT,
    payment_details TEXT,
    receipt_uuid TEXT,
    previous_uuid TEXT,
    issuer_rin TEXT,
    issuer_branch_code TEXT,
    tax_breakdown_json TEXT,
    eta_status TEXT DEFAULT 'pending',
    paid_at TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS refunds (
    id TEXT PRIMARY KEY,
    bill_id TEXT NOT NULL,
    order_id TEXT,
    order_item_id INTEGER,
    amount REAL NOT NULL,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    method TEXT NOT NULL DEFAULT 'cash',
    reason TEXT,
    bom_action TEXT NOT NULL DEFAULT 'return_to_stock',
    shift_id TEXT,
    approver_id TEXT,
    created_by TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS pos_anomaly_logs (
    id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    severity TEXT NOT NULL,
    risk_points INTEGER NOT NULL DEFAULT 10,
    order_id TEXT,
    order_number TEXT,
    bill_id TEXT,
    shift_id TEXT,
    actor_user_id TEXT,
    actor_user_name TEXT,
    actor_role TEXT,
    item_name TEXT,
    quantity REAL DEFAULT 0,
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    amount_impact REAL DEFAULT 0,
    amount_impact_minor INTEGER NOT NULL DEFAULT 0,
    reason TEXT,
    details_json TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS customers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    phone TEXT,
    phone_digits TEXT,
    email TEXT,
    loyalty_points INTEGER NOT NULL DEFAULT 0,
    wallet_balance REAL NOT NULL DEFAULT 0,
    wallet_balance_minor INTEGER NOT NULL DEFAULT 0,
    tier TEXT NOT NULL DEFAULT 'bronze',
    last_visit_at TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now')),
    updated_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS loyalty_rules (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_ar TEXT,
    rule_type TEXT NOT NULL DEFAULT 'points_per_currency',
    condition_json TEXT NOT NULL,
    reward_json TEXT NOT NULL,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS customer_winback_vouchers (
    id TEXT PRIMARY KEY,
    customer_id TEXT,
    code TEXT NOT NULL UNIQUE,
    discount_type TEXT NOT NULL DEFAULT 'percent',
    discount_value REAL NOT NULL DEFAULT 10,
    discount_bps INTEGER NOT NULL DEFAULT 1000,
    min_order_total REAL NOT NULL DEFAULT 0,
    min_order_total_minor INTEGER NOT NULL DEFAULT 0,
    signature_hex TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    redeemed_at TEXT,
    redeemed_order_id TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS haccp_equipment (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    equipment_type TEXT NOT NULL DEFAULT 'fridge',
    min_temp_c REAL NOT NULL DEFAULT 0,
    max_temp_c REAL NOT NULL DEFAULT 4,
    is_active INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS haccp_ccp_logs (
    id TEXT PRIMARY KEY,
    equipment_id TEXT,
    batch_id TEXT,
    measured_temp_c REAL,
    status TEXT NOT NULL DEFAULT 'ok',
    notes TEXT,
    actor_user_id TEXT,
    recorded_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS haccp_batches (
    id TEXT PRIMARY KEY,
    inventory_item_id TEXT,
    batch_code TEXT NOT NULL,
    expiry_date TEXT NOT NULL,
    quantity REAL NOT NULL DEFAULT 0,
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS haccp_checklists (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    business_date TEXT NOT NULL,
    is_completed INTEGER NOT NULL DEFAULT 0,
    completed_by TEXT,
    completed_at TEXT
);

CREATE TABLE IF NOT EXISTS printers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'receipt',
    transport TEXT NOT NULL DEFAULT 'tcp',
    address TEXT NOT NULL,
    paper_width_mm INTEGER NOT NULL DEFAULT 80,
    raster_mode INTEGER NOT NULL DEFAULT 1,
    kot_text_size INTEGER DEFAULT 1,
    bill_text_size INTEGER DEFAULT 1,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS _flo_hardware_license (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    payload TEXT NOT NULL,
    signature TEXT NOT NULL,
    tier TEXT NOT NULL,
    hwid TEXT NOT NULL,
    activated_at INTEGER NOT NULL,
    expires_at INTEGER,
    max_seen_timestamp INTEGER NOT NULL,
    auto_renew_policy TEXT,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS _flo_hardware_license_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tier TEXT NOT NULL,
    hwid TEXT NOT NULL,
    activated_at INTEGER NOT NULL,
    expires_at INTEGER,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS core_admin_nodes (
    node_id TEXT PRIMARY KEY,
    hostname TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'terminal',
    iroh_endpoint_id TEXT,
    lan_ip TEXT,
    app_version TEXT NOT NULL DEFAULT '6.2.0',
    last_seen_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    external_order_id TEXT,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'received',
    mapped_order_id TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS backup_manifests (
    id TEXT PRIMARY KEY,
    backup_type TEXT NOT NULL,
    file_path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    encrypted INTEGER NOT NULL DEFAULT 0,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS operating_expenses (
    id TEXT PRIMARY KEY,
    category TEXT NOT NULL,
    cost_type TEXT NOT NULL DEFAULT 'direct',
    amount REAL NOT NULL DEFAULT 0,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    notes TEXT,
    business_date TEXT,
    actor_user_id TEXT,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS hr_employee_profiles (
    id TEXT PRIMARY KEY,
    user_id TEXT,
    name TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'staff',
    hourly_rate REAL NOT NULL DEFAULT 0,
    monthly_salary REAL NOT NULL DEFAULT 0,
    hourly_rate_minor INTEGER NOT NULL DEFAULT 0,
    monthly_salary_minor INTEGER NOT NULL DEFAULT 0,
    tax_rate_bps INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS hr_attendance_summaries (
    id TEXT PRIMARY KEY,
    employee_id TEXT NOT NULL,
    shift_id TEXT,
    business_date TEXT NOT NULL,
    clock_in TEXT,
    clock_out TEXT,
    hours_worked REAL NOT NULL DEFAULT 0,
    hours_worked_micro INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS hr_employee_loans (
    id TEXT PRIMARY KEY,
    employee_id TEXT NOT NULL,
    amount REAL NOT NULL,
    remaining_balance REAL NOT NULL,
    monthly_installment REAL NOT NULL DEFAULT 0,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    remaining_balance_minor INTEGER NOT NULL DEFAULT 0,
    monthly_installment_minor INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS hr_payroll_runs (
    id TEXT PRIMARY KEY,
    employee_id TEXT NOT NULL,
    period_label TEXT NOT NULL,
    gross_pay REAL NOT NULL,
    loan_deduction REAL NOT NULL DEFAULT 0,
    net_payable REAL NOT NULL,
    gross_pay_minor INTEGER NOT NULL DEFAULT 0,
    loan_deduction_minor INTEGER NOT NULL DEFAULT 0,
    net_payable_minor INTEGER NOT NULL DEFAULT 0,
    paid_at TEXT DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS sequences (
    name TEXT PRIMARY KEY,
    value INTEGER NOT NULL DEFAULT 0
);
"#;
