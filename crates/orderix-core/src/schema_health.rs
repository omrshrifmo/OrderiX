use anyhow::Result;
use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateCollision {
    pub table: String,
    pub column: String,
    pub duplicate_value: String,
    pub row_count: i64,
    pub row_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaHealthReport {
    pub healthy: bool,
    pub integrity_check: String,
    pub duplicate_collisions: Vec<DuplicateCollision>,
    pub repaired_indexes: Vec<String>,
    pub rolled_back: bool,
    pub message: String,
}

const UNIQUE_CONSTRAINTS: &[(&str, &str, &str)] = &[
    ("users", "email", "idx_users_email_unique"),
    (
        "bom_headers",
        "product_id",
        "idx_bom_headers_product_unique",
    ),
    ("purchase_orders", "po_number", "idx_po_number_unique"),
    (
        "customer_winback_vouchers",
        "code",
        "idx_winback_code_unique",
    ),
];

pub fn detect_duplicates_readonly(conn: &Connection) -> Result<Vec<DuplicateCollision>> {
    let mut collisions = Vec::new();
    for &(table, col, _) in UNIQUE_CONSTRAINTS {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )?;
        if exists == 0 {
            continue;
        }
        let sql = format!(
            "SELECT CAST(\"{col}\" AS TEXT), COUNT(*), GROUP_CONCAT(CAST(id AS TEXT), ',')
             FROM \"{table}\"
             WHERE \"{col}\" IS NOT NULL AND TRIM(CAST(\"{col}\" AS TEXT)) != ''
             GROUP BY \"{col}\"
             HAVING COUNT(*) > 1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            let val: String = r.get(0)?;
            let count: i64 = r.get(1)?;
            let ids_csv: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let row_ids = ids_csv
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            Ok(DuplicateCollision {
                table: table.to_string(),
                column: col.to_string(),
                duplicate_value: val,
                row_count: count,
                row_ids,
            })
        })?;
        for row in rows {
            collisions.push(row?);
        }
    }
    Ok(collisions)
}

pub fn run_safe_schema_health(conn: &mut Connection) -> Result<SchemaHealthReport> {
    let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    // 1. Read-only pre-check before touching any UNIQUE index
    let collisions = detect_duplicates_readonly(conn)?;
    if !collisions.is_empty() {
        return Ok(SchemaHealthReport {
            healthy: false,
            integrity_check: integrity,
            duplicate_collisions: collisions,
            repaired_indexes: Vec::new(),
            rolled_back: true,
            message: "Duplicate live rows detected before UNIQUE index verification; schema repair aborted without mutating data.".to_string(),
        });
    }

    // 2. Transactional index verification / recreation with automatic rollback on failure
    let tx: Transaction<'_> = conn.transaction()?;
    let mut repaired = Vec::new();
    for &(table, col, idx_name) in UNIQUE_CONSTRAINTS {
        let exists: i64 = tx.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )?;
        if exists == 0 {
            continue;
        }
        let drop_sql = format!("DROP INDEX IF EXISTS \"{idx_name}\"");
        let create_sql = format!(
            "CREATE UNIQUE INDEX IF NOT EXISTS \"{idx_name}\" ON \"{table}\"(\"{col}\") WHERE \"{col}\" IS NOT NULL"
        );
        if let Err(err) = tx.execute_batch(&format!("{drop_sql}; {create_sql};")) {
            let _ = tx.rollback();
            return Ok(SchemaHealthReport {
                healthy: false,
                integrity_check: integrity,
                duplicate_collisions: Vec::new(),
                repaired_indexes: Vec::new(),
                rolled_back: true,
                message: format!("Schema repair rolled back on {table}.{col}: {err}"),
            });
        }
        repaired.push(idx_name.to_string());
    }
    tx.commit()?;

    Ok(SchemaHealthReport {
        healthy: integrity == "ok",
        integrity_check: integrity,
        duplicate_collisions: Vec::new(),
        repaired_indexes: repaired,
        rolled_back: false,
        message: "Schema health verified with zero warnings.".to_string(),
    })
}
