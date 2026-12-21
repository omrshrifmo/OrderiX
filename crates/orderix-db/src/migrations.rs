use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{DbResult, OrderixDbError};

pub const LATEST_SCHEMA_VERSION: i64 = 607;

struct MigrationDef {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[MigrationDef] = &[
    MigrationDef {
        version: 501,
        name: "501_event_bus_and_idempotency",
        sql: include_str!("../migrations/501_event_bus_and_idempotency.sql"),
    },
    MigrationDef {
        version: 502,
        name: "502_immutable_ledgers",
        sql: include_str!("../migrations/502_immutable_ledgers.sql"),
    },
    MigrationDef {
        version: 503,
        name: "503_fiscal_chains",
        sql: include_str!("../migrations/503_fiscal_chains.sql"),
    },
    MigrationDef {
        version: 504,
        name: "504_ops_intel_privacy",
        sql: include_str!("../migrations/504_ops_intel_privacy.sql"),
    },
    MigrationDef {
        version: 600,
        name: "600_v6_core_lock",
        sql: include_str!("../migrations/600_v6_core_lock.sql"),
    },
    MigrationDef {
        version: 601,
        name: "601_intel_v60_hardening",
        sql: include_str!("../migrations/601_intel_v60_hardening.sql"),
    },
    MigrationDef {
        version: 602,
        name: "602_o4_integer_money_qty_tax",
        sql: include_str!("../migrations/602_o4_integer_money_qty_tax.sql"),
    },
    MigrationDef {
        version: 603,
        name: "603_w1_auth_security_sessions",
        sql: include_str!("../migrations/603_w1_auth_security_sessions.sql"),
    },
    MigrationDef {
        version: 604,
        name: "604_w2a_catalog_inventory_tax_packs",
        sql: include_str!("../migrations/604_w2a_catalog_inventory_tax_packs.sql"),
    },
    MigrationDef {
        version: 605,
        name: "605_w2b_finance_hr_integrations",
        sql: include_str!("../migrations/605_w2b_finance_hr_integrations.sql"),
    },
    MigrationDef {
        version: 606,
        name: "606_w3_orders_cash_kds_hospitality",
        sql: include_str!("../migrations/606_w3_orders_cash_kds_hospitality.sql"),
    },
    MigrationDef {
        version: 607,
        name: "607_minor_money_backfill",
        sql: include_str!("../migrations/607_minor_money_backfill.sql"),
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpgradeReport {
    pub from_version: i64,
    pub to_version: i64,
    pub snapshot_path: Option<PathBuf>,
    pub snapshot_sha256: Option<String>,
    pub integrity_check: String,
    pub applied_versions: Vec<i64>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn table_exists(conn: &Connection, table: &str) -> DbResult<bool> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> DbResult<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for c in cols {
        if c? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_col(conn: &Connection, table: &str, column: &str, col_def: &str) -> DbResult<()> {
    if table_exists(conn, table)? && !column_exists(conn, table, column)? {
        let sql = format!("ALTER TABLE \"{table}\" ADD COLUMN {column} {col_def}");
        conn.execute_batch(&sql)?;
    }
    Ok(())
}

/// Heal pre-v6 `revoked_tokens` shapes before migration 603 runs.
/// TS-era installs have (token_hash PK, expires_at, revoked_at); the Rust
/// schema wants (jti PK, user_id, expires_at, expires_at_ms, revoked_at).
/// CREATE TABLE IF NOT EXISTS in 603 is a no-op on the old shape, so its
/// `CREATE INDEX ... ON revoked_tokens(user_id)` aborts the whole boot.
/// Rebuilds the table preserving every row (token_hash carried into jti).
fn ensure_revoked_tokens_shape(conn: &Connection) -> DbResult<()> {
    if !table_exists(conn, "revoked_tokens")? {
        return Ok(());
    }
    if column_exists(conn, "revoked_tokens", "jti")? {
        return Ok(());
    }
    // Read legacy rows into memory first (temp-table snapshots misbehave
    // inside rusqlite execute_batch), then rebuild and re-insert.
    let legacy_rows: Vec<(String, rusqlite::types::Value, Option<String>)> = {
        let mut stmt =
            conn.prepare("SELECT token_hash, expires_at, revoked_at FROM revoked_tokens")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, rusqlite::types::Value>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out
    };
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF;\
         DROP TABLE revoked_tokens;\
         CREATE TABLE revoked_tokens (\
             jti TEXT PRIMARY KEY,\
             user_id TEXT,\
             expires_at TEXT,\
             expires_at_ms INTEGER,\
             revoked_at TEXT DEFAULT (datetime('now'))\
         );\
         PRAGMA foreign_keys = ON;",
    )?;
    for (token_hash, expires_at, revoked_at) in legacy_rows {
        let (expires_text, expires_ms): (Option<String>, Option<i64>) = match &expires_at {
            rusqlite::types::Value::Integer(ms) => (None, Some(*ms)),
            rusqlite::types::Value::Text(s) => (Some(s.clone()), None),
            _ => (None, None),
        };
        let expires_text = match (&expires_text, expires_ms) {
            (Some(s), _) => Some(s.clone()),
            (None, Some(ms)) => conn
                .query_row("SELECT datetime(?1 / 1000, 'unixepoch')", [ms], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?,
            _ => None,
        };
        conn.execute(
            "INSERT OR IGNORE INTO revoked_tokens (jti, expires_at, expires_at_ms, revoked_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![token_hash, expires_text, expires_ms, revoked_at],
        )?;
    }
    Ok(())
}

/// Repair the legacy `payment_reversals.payment_id REFERENCES payments(payment_id)`
/// FK mismatch (payments PK is `id`): rebuilds the table with a corrected FK,
/// preserving all rows. Prevents "foreign key mismatch" on foreign_key_check.
fn ensure_payment_reversals_fk(conn: &Connection) -> DbResult<()> {
    if !table_exists(conn, "payment_reversals")? {
        return Ok(());
    }
    let broken: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE name='payment_reversals' AND sql LIKE '%REFERENCES payments(payment_id)%'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if broken.is_none() {
        return Ok(());
    }
    // Only rewrite when `payment_id` is NOT the PK of payments. TS-era
    // installs use payments.id PK (broken ref); Rust-era installs (migration
    // 502) use payments.payment_id PK, where the same reference is valid and
    // rewriting it to (id) would break foreign_key_check.
    let payment_id_is_pk = {
        let mut stmt = conn.prepare("PRAGMA table_info(payments)")?;
        let cols = stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))?;
        let mut found = false;
        for c in cols {
            let (name, pk) = c?;
            if name == "payment_id" && pk > 0 {
                found = true;
            }
        }
        found
    };
    if payment_id_is_pk {
        return Ok(());
    }
    let col_list: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(payment_reversals)")?;
        let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
        let mut names = Vec::new();
        for c in cols {
            names.push(c?);
        }
        names
    };
    if col_list.is_empty() {
        return Ok(());
    }
    let cols_csv = col_list.join(", ");
    // Read rows into memory (temp-table snapshot unreliable via execute_batch),
    // rebuild with the corrected FK, re-insert with bound parameters.
    let placeholders = col_list.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
    let legacy_rows: Vec<Vec<rusqlite::types::Value>> = {
        let sql = format!("SELECT {cols_csv} FROM payment_reversals");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            let mut vals = Vec::with_capacity(col_list.len());
            for i in 0..col_list.len() {
                vals.push(r.get::<_, rusqlite::types::Value>(i)?);
            }
            Ok(vals)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out
    };
    // foreign_keys=OFF first: the broken FK makes any DML against the parent
    // (and the drop itself) fail with "foreign key mismatch".
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF;\
         DROP TABLE payment_reversals;\
         CREATE TABLE payment_reversals (\
             reversal_id INTEGER PRIMARY KEY AUTOINCREMENT,\
             reversal_uuid TEXT NOT NULL UNIQUE,\
             payment_id INTEGER NOT NULL REFERENCES payments(id),\
             order_id TEXT NOT NULL,\
             amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),\
             refund_tender TEXT NOT NULL,\
             reason_code TEXT NOT NULL,\
             approved_by TEXT NOT NULL,\
             bom_disposition TEXT NOT NULL,\
             credit_note_uuid TEXT,\
             created_at_ms INTEGER NOT NULL DEFAULT 0\
         );\
         PRAGMA foreign_keys = ON;",
    )?;
    let insert_sql =
        format!("INSERT OR IGNORE INTO payment_reversals ({cols_csv}) VALUES ({placeholders})");
    for row in legacy_rows {
        conn.execute(&insert_sql, rusqlite::params_from_iter(row.iter()))?;
    }
    Ok(())
}

fn backfill_scaled_col(
    conn: &Connection,
    table: &str,
    dst_col: &str,
    src_col: &str,
    scale: f64,
    only_when_zero_or_null: bool,
) -> DbResult<()> {
    if !table_exists(conn, table)?
        || !column_exists(conn, table, dst_col)?
        || !column_exists(conn, table, src_col)?
    {
        return Ok(());
    }
    let where_clause = if only_when_zero_or_null {
        format!("WHERE ({dst_col} IS NULL OR {dst_col} = 0) AND {src_col} IS NOT NULL")
    } else {
        format!("WHERE {src_col} IS NOT NULL")
    };
    let sql = format!(
        "UPDATE \"{table}\" SET {dst_col} = CAST(ROUND(COALESCE({src_col}, 0.0) * {scale:.1}) AS INTEGER) {where_clause}"
    );
    conn.execute_batch(&sql)?;
    Ok(())
}

fn apply_o4_integer_migration(conn: &Connection) -> DbResult<()> {
    // 1. products: unit_deduction_micro, tax_rate_bps, price_minor, cost_minor, quantity_micro, low_stock_threshold_micro, cb_bps
    ensure_col(
        conn,
        "products",
        "unit_deduction_micro",
        "INTEGER NOT NULL DEFAULT 1000000",
    )?;
    ensure_col(
        conn,
        "products",
        "tax_rate_bps",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "products",
        "price_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(conn, "products", "cost_minor", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_col(
        conn,
        "products",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "products",
        "low_stock_threshold_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(conn, "products", "cb_bps", "INTEGER NOT NULL DEFAULT 0")?;
    if table_exists(conn, "products")? {
        if column_exists(conn, "products", "unit_deduction_qty")? {
            conn.execute_batch(
                "UPDATE products SET unit_deduction_micro = CAST(ROUND(COALESCE(unit_deduction_qty, 1.0) * 1000000.0) AS INTEGER)
                 WHERE unit_deduction_qty IS NOT NULL AND unit_deduction_micro = 1000000 AND ABS(unit_deduction_qty - 1.0) > 1e-9",
            )?;
        }
        if column_exists(conn, "products", "inventory_deduction_quantity")? {
            conn.execute_batch(
                "UPDATE products SET unit_deduction_micro = CAST(ROUND(COALESCE(inventory_deduction_quantity, 1.0) * 1000000.0) AS INTEGER)
                 WHERE inventory_deduction_quantity IS NOT NULL AND unit_deduction_micro = 1000000 AND ABS(inventory_deduction_quantity - 1.0) > 1e-9",
            )?;
        }
        backfill_scaled_col(conn, "products", "tax_rate_bps", "tax_rate", 100.0, true)?;
        backfill_scaled_col(conn, "products", "price_minor", "price", 100.0, true)?;
        backfill_scaled_col(conn, "products", "cost_minor", "cost", 100.0, true)?;
        backfill_scaled_col(
            conn,
            "products",
            "quantity_micro",
            "stock_quantity",
            1000000.0,
            true,
        )?;
        backfill_scaled_col(
            conn,
            "products",
            "low_stock_threshold_micro",
            "low_stock_threshold",
            1000000.0,
            true,
        )?;
        backfill_scaled_col(conn, "products", "cb_bps", "cb_percent", 100.0, true)?;
    }

    // 2. addons & suppliers
    ensure_col(conn, "addons", "price_minor", "INTEGER NOT NULL DEFAULT 0")?;
    backfill_scaled_col(conn, "addons", "price_minor", "price", 100.0, true)?;
    ensure_col(
        conn,
        "suppliers",
        "balance_due_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "suppliers",
        "balance_due_minor",
        "balance_due",
        100.0,
        true,
    )?;

    // 3. inventory_items & supplies
    for (tbl, qty_src, price_src, price_scale, thresh_src) in [
        (
            "inventory_items",
            "quantity",
            "cost_per_unit",
            100.0,
            "reorder_level",
        ),
        (
            "supplies",
            "stock_quantity",
            "cost_cents",
            1.0,
            "low_stock_threshold",
        ),
    ] {
        ensure_col(conn, tbl, "quantity_micro", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_col(conn, tbl, "price_minor", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_col(
            conn,
            tbl,
            "critical_level_micro",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_col(
            conn,
            tbl,
            "min_par_level_micro",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_col(
            conn,
            tbl,
            "max_par_level_micro",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_col(conn, tbl, "last_counted_micro", "INTEGER")?;
        backfill_scaled_col(conn, tbl, "quantity_micro", qty_src, 1000000.0, true)?;
        if tbl == "supplies" {
            backfill_scaled_col(conn, tbl, "quantity_micro", "quantity", 1000000.0, true)?;
            ensure_col(
                conn,
                tbl,
                "low_stock_threshold_micro",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            backfill_scaled_col(
                conn,
                tbl,
                "low_stock_threshold_micro",
                thresh_src,
                1000000.0,
                true,
            )?;
        } else {
            ensure_col(
                conn,
                tbl,
                "reorder_level_micro",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            backfill_scaled_col(
                conn,
                tbl,
                "reorder_level_micro",
                thresh_src,
                1000000.0,
                true,
            )?;
        }
        backfill_scaled_col(conn, tbl, "price_minor", price_src, price_scale, true)?;
        backfill_scaled_col(
            conn,
            tbl,
            "critical_level_micro",
            "critical_level",
            1000000.0,
            true,
        )?;
        backfill_scaled_col(
            conn,
            tbl,
            "min_par_level_micro",
            "min_par_level",
            1000000.0,
            true,
        )?;
        backfill_scaled_col(
            conn,
            tbl,
            "max_par_level_micro",
            "max_par_level",
            1000000.0,
            true,
        )?;
        backfill_scaled_col(
            conn,
            tbl,
            "last_counted_micro",
            "last_counted_qty",
            1000000.0,
            true,
        )?;
    }

    // 4. bom_headers & bom_components
    ensure_col(
        conn,
        "bom_headers",
        "yield_portions_micro",
        "INTEGER NOT NULL DEFAULT 1000000",
    )?;
    ensure_col(
        conn,
        "bom_headers",
        "prep_time_seconds",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "bom_headers",
        "direct_labor_rate_per_hour_minor",
        "INTEGER NOT NULL DEFAULT 6000",
    )?;
    ensure_col(
        conn,
        "bom_headers",
        "target_food_cost_bps",
        "INTEGER NOT NULL DEFAULT 3000",
    )?;
    ensure_col(
        conn,
        "bom_headers",
        "indirect_overhead_override_minor",
        "INTEGER",
    )?;
    if table_exists(conn, "bom_headers")? {
        if column_exists(conn, "bom_headers", "yield_portions")? {
            conn.execute_batch(
                "UPDATE bom_headers SET yield_portions_micro = CAST(ROUND(COALESCE(yield_portions, 1.0) * 1000000.0) AS INTEGER)
                 WHERE yield_portions IS NOT NULL AND yield_portions_micro = 1000000 AND ABS(yield_portions - 1.0) > 1e-9",
            )?;
        }
        backfill_scaled_col(
            conn,
            "bom_headers",
            "prep_time_seconds",
            "prep_time_minutes",
            60.0,
            true,
        )?;
        if column_exists(conn, "bom_headers", "direct_labor_rate_per_hour")? {
            conn.execute_batch(
                "UPDATE bom_headers SET direct_labor_rate_per_hour_minor = CAST(ROUND(COALESCE(direct_labor_rate_per_hour, 60.0) * 100.0) AS INTEGER)
                 WHERE direct_labor_rate_per_hour IS NOT NULL AND direct_labor_rate_per_hour_minor = 6000 AND ABS(direct_labor_rate_per_hour - 60.0) > 1e-9",
            )?;
        }
        if column_exists(conn, "bom_headers", "target_food_cost_pct")? {
            conn.execute_batch(
                "UPDATE bom_headers SET target_food_cost_bps = CAST(ROUND(COALESCE(target_food_cost_pct, 30.0) * 100.0) AS INTEGER)
                 WHERE target_food_cost_pct IS NOT NULL AND target_food_cost_bps = 3000 AND ABS(target_food_cost_pct - 30.0) > 1e-9",
            )?;
        }
        backfill_scaled_col(
            conn,
            "bom_headers",
            "indirect_overhead_override_minor",
            "indirect_overhead_override",
            100.0,
            true,
        )?;
    }

    ensure_col(
        conn,
        "bom_components",
        "net_quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "bom_components",
        "waste_bps",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "bom_components",
        "gross_quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "bom_components",
        "portion_multiplier_micro",
        "INTEGER NOT NULL DEFAULT 1000000",
    )?;
    ensure_col(conn, "bom_components", "custom_unit_cost_minor", "INTEGER")?;
    ensure_col(
        conn,
        "bom_components",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "bom_components",
        "net_quantity_micro",
        "net_quantity",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "bom_components",
        "waste_bps",
        "waste_pct",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "bom_components",
        "gross_quantity_micro",
        "gross_quantity",
        1000000.0,
        true,
    )?;
    if table_exists(conn, "bom_components")?
        && column_exists(conn, "bom_components", "portion_multiplier")?
    {
        conn.execute_batch(
            "UPDATE bom_components SET portion_multiplier_micro = CAST(ROUND(COALESCE(portion_multiplier, 1.0) * 1000000.0) AS INTEGER)
             WHERE portion_multiplier IS NOT NULL AND portion_multiplier_micro = 1000000 AND ABS(portion_multiplier - 1.0) > 1e-9",
        )?;
    }
    backfill_scaled_col(
        conn,
        "bom_components",
        "custom_unit_cost_minor",
        "custom_unit_cost",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "bom_components",
        "quantity_micro",
        "quantity",
        1000000.0,
        true,
    )?;

    // 5. stock_logs & waste_logs
    ensure_col(
        conn,
        "stock_logs",
        "change_qty_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "stock_logs",
        "previous_qty_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "stock_logs",
        "new_qty_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "stock_logs",
        "change_qty_micro",
        "change_qty",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "stock_logs",
        "change_qty_micro",
        "quantity_delta",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "stock_logs",
        "previous_qty_micro",
        "previous_qty",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "stock_logs",
        "new_qty_micro",
        "new_qty",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "stock_logs",
        "new_qty_micro",
        "stock_after",
        1000000.0,
        true,
    )?;

    ensure_col(
        conn,
        "waste_logs",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "waste_logs",
        "total_cost_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "waste_logs",
        "quantity_micro",
        "quantity",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "waste_logs",
        "total_cost_minor",
        "total_cost",
        100.0,
        true,
    )?;

    // 6. purchase_orders & purchase_order_items
    for col in [
        "subtotal",
        "tax_amount",
        "shipping_cost",
        "total_amount",
        "paid_amount",
    ] {
        let dst = format!("{col}_minor");
        ensure_col(conn, "purchase_orders", &dst, "INTEGER NOT NULL DEFAULT 0")?;
        backfill_scaled_col(conn, "purchase_orders", &dst, col, 100.0, true)?;
    }
    ensure_col(
        conn,
        "purchase_order_items",
        "ordered_qty_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "purchase_order_items",
        "received_qty_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "purchase_order_items",
        "unit_cost_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "purchase_order_items",
        "line_total_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "purchase_order_items",
        "ordered_qty_micro",
        "ordered_qty",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "purchase_order_items",
        "received_qty_micro",
        "received_qty",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "purchase_order_items",
        "unit_cost_minor",
        "unit_cost",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "purchase_order_items",
        "line_total_minor",
        "line_total",
        100.0,
        true,
    )?;

    // 7. cash_sessions, cash_closures, cash_movements, safe_vault_ledger
    ensure_col(
        conn,
        "cash_sessions",
        "opening_cash_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(conn, "cash_sessions", "closing_cash_minor", "INTEGER")?;
    ensure_col(conn, "cash_sessions", "expected_cash_minor", "INTEGER")?;
    backfill_scaled_col(
        conn,
        "cash_sessions",
        "opening_cash_minor",
        "opening_cash",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "cash_sessions",
        "closing_cash_minor",
        "closing_cash",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "cash_sessions",
        "expected_cash_minor",
        "expected_cash",
        100.0,
        true,
    )?;

    for (dst, src, scale) in [
        ("opening_cash_minor", "opening_cash", 100.0),
        ("expected_cash_minor", "expected_cash", 100.0),
        ("actual_cash_minor", "actual_cash", 100.0),
        ("deficit_amount_minor", "deficit_amount", 100.0),
        ("surplus_amount_minor", "surplus_amount", 100.0),
        ("total_sales_minor", "total_sales", 100.0),
        ("total_tax_minor", "total_tax", 100.0),
        ("total_refunds_minor", "total_refunds", 100.0),
    ] {
        ensure_col(conn, "cash_closures", dst, "INTEGER NOT NULL DEFAULT 0")?;
        backfill_scaled_col(conn, "cash_closures", dst, src, scale, true)?;
    }
    backfill_scaled_col(
        conn,
        "cash_closures",
        "expected_cash_minor",
        "expected_cash_cents",
        1.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "cash_closures",
        "actual_cash_minor",
        "counted_cash_cents",
        1.0,
        true,
    )?;

    ensure_col(
        conn,
        "cash_movements",
        "amount_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "cash_movements",
        "amount_minor",
        "amount",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "safe_vault_ledger",
        "amount_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "safe_vault_ledger",
        "balance_after_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "safe_vault_ledger",
        "amount_minor",
        "amount",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "safe_vault_ledger",
        "balance_after_minor",
        "balance_after",
        100.0,
        true,
    )?;

    // 8. orders, order_items, bills, refunds, pos_anomaly_logs
    for (dst, src) in [
        ("subtotal_minor", "subtotal"),
        ("discount_amount_minor", "discount_amount"),
        ("tax_amount_minor", "tax_amount"),
        ("total_minor", "total"),
        ("round_off_minor", "round_off"),
        ("packaging_charge_minor", "packaging_charge"),
        ("delivery_charge_minor", "delivery_charge"),
        ("service_charge_minor", "service_charge"),
    ] {
        ensure_col(conn, "orders", dst, "INTEGER NOT NULL DEFAULT 0")?;
        backfill_scaled_col(conn, "orders", dst, src, 100.0, true)?;
    }
    ensure_col(
        conn,
        "orders",
        "aggregator_commission_bps",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "orders",
        "aggregator_commission_bps",
        "aggregator_commission_rate",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "order_items",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 1000000",
    )?;
    if table_exists(conn, "order_items")? && column_exists(conn, "order_items", "quantity")? {
        conn.execute_batch(
            "UPDATE order_items SET quantity_micro = CAST(ROUND(COALESCE(quantity, 1.0) * 1000000.0) AS INTEGER)
             WHERE quantity IS NOT NULL AND quantity_micro = 1000000 AND ABS(quantity - 1.0) > 1e-9",
        )?;
    }
    for (dst, src) in [
        ("unit_price_minor", "unit_price"),
        ("discount_amount_minor", "discount_amount"),
        ("tax_amount_minor", "tax_amount"),
        ("subtotal_minor", "subtotal"),
        ("total_minor", "total"),
    ] {
        ensure_col(conn, "order_items", dst, "INTEGER NOT NULL DEFAULT 0")?;
        backfill_scaled_col(conn, "order_items", dst, src, 100.0, true)?;
    }

    for (dst, src) in [
        ("subtotal_minor", "subtotal"),
        ("discount_amount_minor", "discount_amount"),
        ("tax_amount_minor", "tax_amount"),
        ("total_minor", "total"),
        ("paid_amount_minor", "paid_amount"),
        ("tendered_amount_minor", "tendered_amount"),
        ("change_amount_minor", "change_amount"),
        ("balance_minor", "balance"),
    ] {
        ensure_col(conn, "bills", dst, "INTEGER NOT NULL DEFAULT 0")?;
        backfill_scaled_col(conn, "bills", dst, src, 100.0, true)?;
    }

    ensure_col(
        conn,
        "refunds",
        "amount_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(conn, "refunds", "amount_minor", "amount", 100.0, true)?;
    backfill_scaled_col(conn, "refunds", "amount_minor", "amount_cents", 1.0, true)?;

    ensure_col(
        conn,
        "pos_anomaly_logs",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "pos_anomaly_logs",
        "amount_impact_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "pos_anomaly_logs",
        "quantity_micro",
        "quantity",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "pos_anomaly_logs",
        "amount_impact_minor",
        "amount_impact",
        100.0,
        true,
    )?;

    // 9. customers, winback, haccp, expenses, hr_*
    ensure_col(
        conn,
        "customers",
        "wallet_balance_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "customers",
        "wallet_balance_minor",
        "wallet_balance",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "customer_winback_vouchers",
        "discount_bps",
        "INTEGER NOT NULL DEFAULT 1000",
    )?;
    ensure_col(
        conn,
        "customer_winback_vouchers",
        "min_order_total_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    if table_exists(conn, "customer_winback_vouchers")? {
        if column_exists(conn, "customer_winback_vouchers", "discount_value")? {
            conn.execute_batch(
                "UPDATE customer_winback_vouchers SET discount_bps = CAST(ROUND(COALESCE(discount_value, 10.0) * 100.0) AS INTEGER)
                 WHERE discount_value IS NOT NULL AND discount_bps = 1000 AND ABS(discount_value - 10.0) > 1e-9",
            )?;
        } else if column_exists(conn, "customer_winback_vouchers", "discount_pct")? {
            conn.execute_batch(
                "UPDATE customer_winback_vouchers SET discount_bps = CAST(ROUND(COALESCE(discount_pct, 10.0) * 100.0) AS INTEGER)
                 WHERE discount_pct IS NOT NULL AND discount_bps = 1000 AND ABS(discount_pct - 10.0) > 1e-9",
            )?;
        }
    }
    backfill_scaled_col(
        conn,
        "customer_winback_vouchers",
        "min_order_total_minor",
        "min_order_total",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "haccp_batches",
        "quantity_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "haccp_batches",
        "quantity_micro",
        "quantity",
        1000000.0,
        true,
    )?;

    ensure_col(
        conn,
        "operating_expenses",
        "amount_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "operating_expenses",
        "amount_minor",
        "amount",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "hr_employee_profiles",
        "hourly_rate_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "hr_employee_profiles",
        "monthly_salary_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "hr_employee_profiles",
        "tax_rate_bps",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_profiles",
        "hourly_rate_minor",
        "hourly_rate",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_profiles",
        "monthly_salary_minor",
        "monthly_salary",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_profiles",
        "monthly_salary_minor",
        "base_monthly_salary",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_profiles",
        "tax_rate_bps",
        "tax_rate_pct",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "hr_attendance_summaries",
        "hours_worked_micro",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "hr_attendance_summaries",
        "hours_worked_micro",
        "hours_worked",
        1000000.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_attendance_summaries",
        "hours_worked_micro",
        "overtime_hours",
        1000000.0,
        true,
    )?;

    ensure_col(
        conn,
        "hr_employee_loans",
        "amount_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "hr_employee_loans",
        "remaining_balance_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "hr_employee_loans",
        "monthly_installment_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_loans",
        "amount_minor",
        "amount",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_loans",
        "amount_minor",
        "principal_amount",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_loans",
        "remaining_balance_minor",
        "remaining_balance",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_employee_loans",
        "monthly_installment_minor",
        "monthly_installment",
        100.0,
        true,
    )?;

    ensure_col(
        conn,
        "hr_payroll_runs",
        "gross_pay_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "hr_payroll_runs",
        "loan_deduction_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_col(
        conn,
        "hr_payroll_runs",
        "net_payable_minor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    backfill_scaled_col(
        conn,
        "hr_payroll_runs",
        "gross_pay_minor",
        "gross_pay",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_payroll_runs",
        "gross_pay_minor",
        "base_salary",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_payroll_runs",
        "loan_deduction_minor",
        "loan_deduction",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_payroll_runs",
        "loan_deduction_minor",
        "loan_installment_deducted",
        100.0,
        true,
    )?;
    backfill_scaled_col(
        conn,
        "hr_payroll_runs",
        "net_payable_minor",
        "net_payable",
        100.0,
        true,
    )?;

    Ok(())
}

fn apply_w1_auth_migration(conn: &Connection) -> DbResult<()> {
    if table_exists(conn, "users")? {
        ensure_col(conn, "users", "password_hash", "TEXT")?;
        ensure_col(conn, "users", "pin_hash", "TEXT")?;
        ensure_col(conn, "users", "tokens_valid_after", "TEXT")?;
        ensure_col(conn, "users", "category_ids", "TEXT")?;
        ensure_col(conn, "users", "is_active", "INTEGER NOT NULL DEFAULT 1")?;
        ensure_col(conn, "users", "role", "TEXT NOT NULL DEFAULT 'cashier'")?;
        if column_exists(conn, "users", "password")? {
            conn.execute_batch(
                "UPDATE users SET password_hash = password WHERE (password_hash IS NULL OR password_hash = '') AND password IS NOT NULL AND password != ''",
            )?;
        }
    }
    ensure_col(conn, "revoked_tokens", "expires_at_ms", "INTEGER")?;
    Ok(())
}

pub fn ensure_legacy_upgrade_columns(conn: &Connection) -> DbResult<()> {
    if table_exists(conn, "cash_closures")? {
        if !column_exists(conn, "cash_closures", "scope")? {
            conn.execute_batch(
                "ALTER TABLE cash_closures ADD COLUMN scope TEXT NOT NULL DEFAULT 'day';",
            )?;
        }
        // Self-heal 3-column Z-report unique index (business_date, scope, closure_type)
        let col_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_index_info('idx_cash_closures_bdate_scope')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if col_count != 3 {
            conn.execute_batch(
                "DROP INDEX IF EXISTS idx_cash_closures_bdate_scope;
                 CREATE UNIQUE INDEX IF NOT EXISTS idx_cash_closures_bdate_scope
                     ON cash_closures(business_date, scope, closure_type);",
            )?;
        }
    }
    if table_exists(conn, "supplies")? && !column_exists(conn, "supplies", "stock_micro")? {
        conn.execute_batch(
            "ALTER TABLE supplies ADD COLUMN stock_micro INTEGER NOT NULL DEFAULT 0;",
        )?;
        if column_exists(conn, "supplies", "stock_quantity")? {
            conn.execute_batch(
                "UPDATE supplies SET stock_micro = CAST(ROUND(COALESCE(stock_quantity, 0.0) * 1000000.0) AS INTEGER);",
            )?;
        } else if column_exists(conn, "supplies", "quantity_micro")? {
            conn.execute_batch("UPDATE supplies SET stock_micro = COALESCE(quantity_micro, 0);")?;
        }
    }
    if table_exists(conn, "recipe_ingredients")?
        && !column_exists(conn, "recipe_ingredients", "quantity_micro")?
    {
        conn.execute_batch(
            "ALTER TABLE recipe_ingredients ADD COLUMN quantity_micro INTEGER NOT NULL DEFAULT 0;
             UPDATE recipe_ingredients SET quantity_micro = CAST(ROUND(COALESCE(quantity, 0.0) * 1000000.0) AS INTEGER);",
        )?;
    }
    // Pre-605 delivery_channels lacks commission_bps; the 605 seed INSERT
    // names it explicitly and would abort the whole boot on old DBs.
    ensure_column_if_missing(
        conn,
        "delivery_channels",
        "commission_bps",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Older shapes of several 605 tables lack newer columns that 605 indexes
    // or inserts into (whatsapp_messages.created_at etc.). Heal every gap so
    // the idempotent 605 batch can run unchanged on any legacy DB.
    for (table, col, def) in [
        (
            "price_override_logs",
            "original_unit_price_minor",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "price_override_logs",
            "override_unit_price_minor",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "price_override_logs",
            "quantity_micro",
            "INTEGER NOT NULL DEFAULT 1000000",
        ),
        (
            "price_override_logs",
            "price_delta_total_minor",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "loyalty_ledger",
            "amount_minor",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        ("whatsapp_messages", "actor_user_id", "TEXT"),
        ("whatsapp_messages", "external_id", "TEXT"),
        ("whatsapp_messages", "error_message", "TEXT"),
        (
            "whatsapp_messages",
            "created_at",
            "TEXT NOT NULL DEFAULT (datetime('now'))",
        ),
        ("whatsapp_blocklist", "created_by", "TEXT"),
        (
            "whatsapp_blocklist",
            "created_at",
            "TEXT NOT NULL DEFAULT (datetime('now'))",
        ),
        (
            "support_ticket_outbox",
            "subject",
            "TEXT NOT NULL DEFAULT ''",
        ),
        (
            "support_ticket_outbox",
            "message",
            "TEXT NOT NULL DEFAULT ''",
        ),
        (
            "support_ticket_outbox",
            "category",
            "TEXT NOT NULL DEFAULT 'general'",
        ),
        (
            "support_ticket_outbox",
            "severity",
            "TEXT NOT NULL DEFAULT 'normal'",
        ),
        ("support_ticket_outbox", "event_code", "TEXT"),
        ("support_ticket_outbox", "correlation_id", "TEXT"),
        ("support_ticket_outbox", "contact_name", "TEXT"),
        ("support_ticket_outbox", "contact_email", "TEXT"),
        ("support_ticket_outbox", "contact_phone", "TEXT"),
        ("support_ticket_outbox", "diagnostics_json", "TEXT"),
        ("support_ticket_outbox", "log_tail", "TEXT"),
        // 607 backfill reads/writes these float columns; legacy bills predate them.
        ("bills", "tendered_amount", "REAL NOT NULL DEFAULT 0"),
        (
            "bills",
            "tendered_amount_minor",
            "INTEGER NOT NULL DEFAULT 0",
        ),
    ] {
        ensure_column_if_missing(conn, table, col, def)?;
    }
    Ok(())
}

fn ensure_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    col_def: &str,
) -> DbResult<()> {
    if table_exists(conn, table)? && !column_exists(conn, table, column)? {
        let sql = format!("ALTER TABLE \"{table}\" ADD COLUMN {column} {col_def};");
        conn.execute_batch(&sql)?;
    }
    Ok(())
}

fn ensure_w2a_upgrade_columns(conn: &Connection) -> DbResult<()> {
    // Catalog: products, categories, addon_groups, addons
    for (col, def) in [
        ("description", "TEXT"),
        ("sale_unit", "TEXT NOT NULL DEFAULT 'each'"),
        ("allow_fractional_quantity", "INTEGER NOT NULL DEFAULT 0"),
        ("weight_precision", "INTEGER NOT NULL DEFAULT 3"),
        ("inventory_product_id", "TEXT"),
        ("inventory_deduction_quantity", "REAL"),
        ("inventory_deduction_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("tax_behavior", "TEXT DEFAULT 'country_default'"),
        ("tax_rate_bps", "INTEGER NOT NULL DEFAULT 0"),
        ("low_stock_threshold", "REAL NOT NULL DEFAULT 0"),
        ("low_stock_threshold_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("skip_kitchen", "INTEGER NOT NULL DEFAULT 0"),
        ("image_url", "TEXT"),
        ("cb_percent", "REAL"),
        ("cb_bps", "INTEGER"),
        ("tags", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "products", col, def)?;
    }

    for (col, def) in [
        ("slug", "TEXT"),
        ("description", "TEXT"),
        ("color", "TEXT"),
        ("icon", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "categories", col, def)?;
    }

    for (col, def) in [
        ("description", "TEXT"),
        ("is_required", "INTEGER NOT NULL DEFAULT 0"),
        ("allow_multiple_quantities", "INTEGER NOT NULL DEFAULT 0"),
        ("updated_at", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "addon_groups", col, def)?;
    }

    let had_addon_price_minor =
        table_exists(conn, "addons")? && column_exists(conn, "addons", "price_minor")?;
    for (col, def) in [
        ("price_minor", "INTEGER NOT NULL DEFAULT 0"),
        ("tax_category_id", "TEXT"),
        ("tax_behavior", "TEXT DEFAULT 'country_default'"),
        ("inherit_parent_tax_category", "INTEGER NOT NULL DEFAULT 1"),
        ("sort_order", "INTEGER NOT NULL DEFAULT 0"),
        ("updated_at", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "addons", col, def)?;
    }
    if table_exists(conn, "addons")?
        && !had_addon_price_minor
        && column_exists(conn, "addons", "price")?
    {
        conn.execute_batch(
            "UPDATE addons SET price_minor = CAST(ROUND(COALESCE(price, 0.0) * 100.0) AS INTEGER) WHERE price_minor = 0 AND COALESCE(price, 0.0) != 0.0;",
        )?;
    }

    // Inventory & supplies
    for (col, def) in [
        ("last_counted_micro", "INTEGER"),
        ("last_counted_at", "TEXT"),
        ("min_par_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("max_par_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("reorder_level_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("critical_level_micro", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "inventory_items", col, def)?;
    }
    if table_exists(conn, "inventory_items")?
        && column_exists(conn, "inventory_items", "last_counted_qty")?
    {
        conn.execute_batch(
            "UPDATE inventory_items SET last_counted_micro = CAST(ROUND(last_counted_qty * 1000000.0) AS INTEGER) WHERE last_counted_micro IS NULL AND last_counted_qty IS NOT NULL;",
        )?;
    }

    for (col, def) in [
        ("last_counted_micro", "INTEGER"),
        ("last_counted_at", "TEXT"),
        ("low_stock_threshold_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("min_par_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("max_par_micro", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "supplies", col, def)?;
    }
    if table_exists(conn, "supplies")? && column_exists(conn, "supplies", "low_stock_threshold")? {
        conn.execute_batch(
            "UPDATE supplies SET low_stock_threshold_micro = CAST(ROUND(COALESCE(low_stock_threshold, 0.0) * 1000000.0) AS INTEGER) WHERE low_stock_threshold_micro = 0 AND COALESCE(low_stock_threshold, 0.0) > 0.0;",
        )?;
    }

    for (col, def) in [
        ("net_quantity_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("gross_quantity_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("waste_bps", "INTEGER NOT NULL DEFAULT 0"),
        (
            "portion_multiplier_micro",
            "INTEGER NOT NULL DEFAULT 1000000",
        ),
        ("custom_unit_cost_minor", "INTEGER"),
        ("created_at", "TEXT"),
        ("updated_at", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "bom_components", col, def)?;
    }
    if table_exists(conn, "bom_components")?
        && column_exists(conn, "bom_components", "net_quantity")?
    {
        conn.execute_batch(
            "UPDATE bom_components
             SET net_quantity_micro = CAST(ROUND(COALESCE(net_quantity, 0.0) * 1000000.0) AS INTEGER),
                 gross_quantity_micro = CAST(ROUND(COALESCE(gross_quantity, 0.0) * 1000000.0) AS INTEGER),
                 waste_bps = CAST(ROUND(COALESCE(waste_pct, 0.0) * 100.0) AS INTEGER)
             WHERE net_quantity_micro = 0 AND COALESCE(net_quantity, 0.0) != 0.0;",
        )?;
    }

    for (col, def) in [
        ("quantity_delta", "REAL"),
        ("stock_after", "REAL"),
        ("unit", "TEXT"),
        ("reference_type", "TEXT"),
        ("delta_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("prev_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("new_micro", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "stock_logs", col, def)?;
    }

    // Purchasing
    for (col, def) in [
        ("credit_terms", "TEXT NOT NULL DEFAULT 'COD'"),
        ("expected_date", "TEXT"),
        ("received_by", "TEXT"),
        ("subtotal_minor", "INTEGER NOT NULL DEFAULT 0"),
        ("tax_amount_minor", "INTEGER NOT NULL DEFAULT 0"),
        ("shipping_cost_minor", "INTEGER NOT NULL DEFAULT 0"),
        ("total_amount_minor", "INTEGER NOT NULL DEFAULT 0"),
        ("paid_amount_minor", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "purchase_orders", col, def)?;
    }
    for (col, def) in [
        ("batch_lot_number", "TEXT"),
        ("expiry_date", "TEXT"),
        ("ordered_qty_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("received_qty_micro", "INTEGER NOT NULL DEFAULT 0"),
        ("unit_cost_minor", "INTEGER NOT NULL DEFAULT 0"),
        ("line_total_minor", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "purchase_order_items", col, def)?;
    }

    // HACCP
    for (col, def) in [
        ("target_min_c", "REAL NOT NULL DEFAULT 0"),
        ("target_max_c", "REAL NOT NULL DEFAULT 4"),
        ("location", "TEXT DEFAULT 'Kitchen'"),
    ] {
        ensure_column_if_missing(conn, "haccp_equipment", col, def)?;
    }
    for (col, def) in [
        ("station_name", "TEXT"),
        ("ccp_category", "TEXT"),
        ("target_min", "REAL"),
        ("target_max", "REAL"),
        ("recorded_value", "REAL"),
        ("unit", "TEXT NOT NULL DEFAULT 'C'"),
        ("corrective_action", "TEXT"),
        ("recorded_by", "TEXT"),
        ("supplier_id", "TEXT"),
        ("po_id", "TEXT"),
        ("rejected_amount", "REAL DEFAULT 0"),
        ("rejected_amount_minor", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "haccp_ccp_logs", col, def)?;
    }
    for (col, def) in [
        ("item_name", "TEXT"),
        ("lot_number", "TEXT"),
        ("storage_area", "TEXT"),
        ("prepared_at", "TEXT"),
        ("expires_at", "TEXT"),
        ("created_by", "TEXT"),
        ("discard_reason", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "haccp_batches", col, def)?;
    }
    for (col, def) in [
        ("shift_type", "TEXT NOT NULL DEFAULT 'opening'"),
        ("task_title", "TEXT"),
        ("area", "TEXT NOT NULL DEFAULT 'Kitchen'"),
        ("verified_by", "TEXT"),
        ("notes", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "haccp_checklists", col, def)?;
    }

    // Printers
    for (col, def) in [
        ("connection_type", "TEXT NOT NULL DEFAULT 'network'"),
        ("ip_address", "TEXT"),
        ("port", "INTEGER NOT NULL DEFAULT 9100"),
        ("is_default", "INTEGER NOT NULL DEFAULT 0"),
        ("cash_drawer_pulse_enabled", "INTEGER NOT NULL DEFAULT 0"),
        ("paper_width", "TEXT NOT NULL DEFAULT 'cols-42'"),
        ("branded_raster_transport", "TEXT NOT NULL DEFAULT 'gs_v_0'"),
        ("updated_at", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "printers", col, def)?;
    }

    // Operating expenses (waste logs write direct operating expenses)
    for (col, def) in [
        ("title", "TEXT"),
        ("allocation_method", "TEXT"),
        ("billing_cycle", "TEXT"),
        ("paid_from_session_id", "TEXT"),
        ("created_by", "TEXT"),
        ("updated_at", "TEXT"),
        ("amount_minor", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column_if_missing(conn, "operating_expenses", col, def)?;
    }

    Ok(())
}

/// Creates a self-contained VACUUM INTO snapshot, verifies PRAGMA integrity_check, and returns (path, sha256).
pub fn create_pre_upgrade_snapshot(
    conn: &Connection,
    backup_dir: &Path,
) -> DbResult<(PathBuf, String)> {
    std::fs::create_dir_all(backup_dir)?;
    let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let snap_path = backup_dir.join(format!("pre_v6_0_0_{ts}.db"));
    if snap_path.exists() {
        std::fs::remove_file(&snap_path)?;
    }
    let escaped = snap_path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped}';"))?;

    let snap_conn = Connection::open(&snap_path)?;
    let integrity: String = snap_conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(OrderixDbError::IntegrityCheckFailed(integrity));
    }
    let bytes = std::fs::read(&snap_path)?;
    let hash = sha256_hex(&bytes);
    let manifest_path = backup_dir.join(format!("pre_v6_0_0_{ts}.sha256"));
    std::fs::write(manifest_path, format!("{hash}  {}\n", snap_path.display()))?;
    Ok((snap_path, hash))
}

/// Restores a target SQLite database from a pre-upgrade VACUUM INTO snapshot (1-click rollback).
pub fn rollback_from_snapshot(snapshot_path: &Path, target_db_path: &Path) -> DbResult<String> {
    if !snapshot_path.exists() {
        return Err(OrderixDbError::SnapshotNotFound(
            snapshot_path.display().to_string(),
        ));
    }
    let snap_conn = Connection::open(snapshot_path)?;
    let integrity: String = snap_conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(OrderixDbError::IntegrityCheckFailed(integrity));
    }
    drop(snap_conn);

    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{}", target_db_path.display(), suffix));
        if sidecar.exists() {
            std::fs::remove_file(sidecar)?;
        }
    }
    std::fs::copy(snapshot_path, target_db_path)?;
    let restored = Connection::open(target_db_path)?;
    let check: String = restored.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(OrderixDbError::IntegrityCheckFailed(check));
    }
    Ok(check)
}

/// Migrates a database cleanly to schema version 600 with checksummed migrations and pre-upgrade snapshot.
pub fn migrate_to_v6(conn: &mut Connection, backup_dir: Option<&Path>) -> DbResult<UpgradeReport> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            checksum TEXT NOT NULL,
            applied_at INTEGER NOT NULL
        );",
    )?;

    let current_ver: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current_ver > LATEST_SCHEMA_VERSION {
        return Err(OrderixDbError::VersionTooNew {
            found: current_ver,
            supported: LATEST_SCHEMA_VERSION,
        });
    }

    let mut snapshot_path = None;
    let mut snapshot_sha256 = None;
    if current_ver < LATEST_SCHEMA_VERSION
        && let Some(dir) = backup_dir
    {
        let (p, h) = create_pre_upgrade_snapshot(conn, dir)?;
        snapshot_path = Some(p);
        snapshot_sha256 = Some(h);
    }

    ensure_legacy_upgrade_columns(conn)?;
    ensure_revoked_tokens_shape(conn)?;

    let mut applied_versions = Vec::new();
    for m in MIGRATIONS {
        let checksum = sha256_hex(m.sql.as_bytes());
        let existing: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = ?1",
                [m.version],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(prev) = existing {
            if prev != checksum {
                return Err(OrderixDbError::ChecksumMismatch {
                    version: m.version,
                    name: m.name.to_string(),
                    expected: checksum,
                    actual: prev,
                });
            }
            continue;
        }

        let tx = conn.transaction()?;
        if m.version == 602 {
            apply_o4_integer_migration(&tx)?;
        }
        // 607 backfills rows in orders/order_items/bills, which only exist
        // after init_schema. Bare migrate_to_v6 callers on an empty file
        // have no rows to heal; record the version without running its SQL.
        let skip_backfill_sql = m.version == 607 && !table_exists(&tx, "orders")?;
        if !skip_backfill_sql {
            tx.execute_batch(m.sql)?;
        }
        if m.version == 603 {
            apply_w1_auth_migration(&tx)?;
        }
        tx.execute(
            "INSERT INTO schema_migrations (version, name, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![m.version, m.name, checksum, now_ms()],
        )?;
        tx.pragma_update(None, "user_version", m.version)?;
        tx.commit()?;
        applied_versions.push(m.version);
    }

    ensure_w2a_upgrade_columns(conn)?;
    // Post-migration: migration 502 itself creates payment_reversals with a
    // broken FK (REFERENCES payments(payment_id); PK is `id`), so the repair
    // must run after the migration loop, not before it.
    ensure_payment_reversals_fk(conn)?;

    let integrity_check: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    if integrity_check != "ok" {
        return Err(OrderixDbError::IntegrityCheckFailed(integrity_check));
    }

    Ok(UpgradeReport {
        from_version: current_ver,
        to_version: LATEST_SCHEMA_VERSION,
        snapshot_path,
        snapshot_sha256,
        integrity_check,
        applied_versions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cash_closures_3col_index_self_healing() {
        let mut conn = Connection::open_in_memory().unwrap();
        // Simulate legacy cash_closures without `scope` and with a 2-column unique index
        conn.execute_batch(
            "CREATE TABLE cash_closures (
                id TEXT PRIMARY KEY,
                closure_type TEXT NOT NULL DEFAULT 'full_z',
                business_date TEXT NOT NULL,
                period_start TEXT NOT NULL,
                period_end TEXT NOT NULL
            );
            CREATE UNIQUE INDEX idx_cash_closures_bdate_scope
                ON cash_closures(business_date, closure_type);",
        )
        .unwrap();

        ensure_legacy_upgrade_columns(&conn).unwrap();
        assert!(column_exists(&conn, "cash_closures", "scope").unwrap());

        let cols: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_index_info('idx_cash_closures_bdate_scope') ORDER BY seqno")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(cols, vec!["business_date", "scope", "closure_type"]);

        // Also verify full migrate_to_v6 succeeds cleanly on this DB
        let report = migrate_to_v6(&mut conn, None).unwrap();
        assert_eq!(report.integrity_check, "ok");
    }
}
