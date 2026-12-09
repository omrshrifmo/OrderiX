use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{DbResult, OrderixDbError};

pub const LATEST_SCHEMA_VERSION: i64 = 604;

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
        version: 604,
        name: "604_w2a_catalog_inventory_tax_packs",
        sql: include_str!("../migrations/604_w2a_catalog_inventory_tax_packs.sql"),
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

fn ensure_legacy_upgrade_columns(conn: &Connection) -> DbResult<()> {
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

    let had_addon_price_minor = table_exists(conn, "addons")?
        && column_exists(conn, "addons", "price_minor")?;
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
    if table_exists(conn, "addons")? && !had_addon_price_minor && column_exists(conn, "addons", "price")? {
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
    if table_exists(conn, "inventory_items")? && column_exists(conn, "inventory_items", "last_counted_qty")? {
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
        ("portion_multiplier_micro", "INTEGER NOT NULL DEFAULT 1000000"),
        ("custom_unit_cost_minor", "INTEGER"),
        ("created_at", "TEXT"),
        ("updated_at", "TEXT"),
    ] {
        ensure_column_if_missing(conn, "bom_components", col, def)?;
    }
    if table_exists(conn, "bom_components")? && column_exists(conn, "bom_components", "net_quantity")? {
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
        tx.execute_batch(m.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![m.version, m.name, checksum, now_ms()],
        )?;
        tx.pragma_update(None, "user_version", m.version)?;
        tx.commit()?;
        applied_versions.push(m.version);
    }

    ensure_w2a_upgrade_columns(conn)?;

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
