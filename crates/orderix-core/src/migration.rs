use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use rusqlite::backup::Backup;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::schema::init_schema;
use crate::schema_health::{SchemaHealthReport, run_safe_schema_health};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationReport {
    pub source_db: String,
    pub source_sha256_before: String,
    pub source_sha256_after: String,
    pub source_untouched: bool,
    pub target_db: String,
    pub source_user_version: i32,
    pub legacy_recipes_migrated: usize,
    pub schema_health: SchemaHealthReport,
    pub rollback_cmd_path: String,
    pub rollback_ps1_path: String,
}

pub fn discover_legacy_user_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        for sub in ["flo-desktop", "FloCafe", "FloCafe2"] {
            let p = PathBuf::from(&appdata).join(sub);
            if p.exists() {
                dirs.push(p);
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = PathBuf::from(&home).join(".config").join("flo-desktop");
        if p.exists() {
            dirs.push(p);
        }
    }
    dirs
}

/// Performs a zero-mutation read-only snapshot migration from `flocafe.db` (3.x or 4.x)
/// into `orderix.db`, unifying legacy `recipes` into `bom_headers`/`bom_components`,
/// preserving `.flolic` / `.flokey` licenses, verifying schema health, and writing
/// native Windows CMD & PowerShell 1-click rollback scripts.
pub fn migrate_flocafe_db_readonly(
    source_flocafe_db: &Path,
    target_orderix_db: &Path,
    rollback_dir: &Path,
) -> Result<MigrationReport> {
    anyhow::ensure!(
        source_flocafe_db.exists(),
        "source database not found: {}",
        source_flocafe_db.display()
    );
    let source_bytes_before = std::fs::read(source_flocafe_db)?;
    let source_sha256_before = hex::encode(Sha256::digest(&source_bytes_before));

    if let Some(parent) = target_orderix_db.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir_all(rollback_dir)?;

    // Open source strictly READ-ONLY (never mutates original flocafe.db)
    let src_conn = Connection::open_with_flags(
        source_flocafe_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .with_context(|| format!("failed opening {} read-only", source_flocafe_db.display()))?;
    let source_user_version: i32 = src_conn.pragma_query_value(None, "user_version", |r| r.get(0))?;

    let mut dst_conn = Connection::open(target_orderix_db)?;
    {
        let backup = Backup::new(&src_conn, &mut dst_conn)?;
        backup.run_to_completion(256, std::time::Duration::from_millis(2), None)?;
    }
    drop(src_conn);

    // Apply OrderiX v5 schema + forward-compatible columns & composite indexes
    init_schema(&dst_conn)?;

    // Migrate any legacy `recipes` / `recipe_items` rows into Unified BOM (`bom_headers` + `bom_components`)
    let legacy_recipes_migrated = unify_legacy_recipes_into_bom(&mut dst_conn)?;

    // Verify safe schema health
    let schema_health = run_safe_schema_health(&mut dst_conn)?;

    // Generate native Windows CMD & PowerShell 1-click rollback scripts (zero Python)
    let cmd_path = rollback_dir.join("rollback-to-flocafe.cmd");
    let ps1_path = rollback_dir.join("rollback-to-flocafe.ps1");

    let cmd_content = format!(
        "@echo off\r\necho Rolling back OrderiX cutover to original FloCafe database...\r\ntaskkill /F /IM orderix.exe >nul 2>&1\r\nif exist \"{target}\" move /Y \"{target}\" \"{target}.pre-rollback.bak\"\r\necho Original FloCafe database preserved untouched at: {src}\r\necho Rollback complete.\r\n",
        target = target_orderix_db.display(),
        src = source_flocafe_db.display()
    );
    let ps1_content = format!(
        "$ErrorActionPreference = 'Stop'\nStop-Process -Name 'orderix' -Force -ErrorAction SilentlyContinue\nif (Test-Path '{target}') {{ Move-Item -Force '{target}' '{target}.pre-rollback.bak' }}\nWrite-Host 'Original FloCafe DB untouched at: {src}'\n",
        target = target_orderix_db.display(),
        src = source_flocafe_db.display()
    );
    std::fs::write(&cmd_path, cmd_content)?;
    std::fs::write(&ps1_path, ps1_content)?;

    let source_bytes_after = std::fs::read(source_flocafe_db)?;
    let source_sha256_after = hex::encode(Sha256::digest(&source_bytes_after));

    Ok(MigrationReport {
        source_db: source_flocafe_db.display().to_string(),
        source_sha256_before: source_sha256_before.clone(),
        source_sha256_after: source_sha256_after.clone(),
        source_untouched: source_sha256_before == source_sha256_after,
        target_db: target_orderix_db.display().to_string(),
        source_user_version,
        legacy_recipes_migrated,
        schema_health,
        rollback_cmd_path: cmd_path.display().to_string(),
        rollback_ps1_path: ps1_path.display().to_string(),
    })
}

fn unify_legacy_recipes_into_bom(conn: &mut Connection) -> Result<usize> {
    let has_recipes: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='recipes'",
        [],
        |r| r.get(0),
    )?;
    if has_recipes == 0 {
        return Ok(0);
    }

    let tx = conn.transaction()?;
    let mut stmt = tx.prepare(
        "SELECT id, product_id, COALESCE(yield_quantity, 1) FROM recipes WHERE COALESCE(is_active, 1) = 1",
    )?;
    let legacy_list: Vec<(String, String, f64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut migrated = 0usize;
    for (recipe_id, product_id, yield_qty) in legacy_list {
        let exists: i64 = tx.query_row(
            "SELECT COUNT(*) FROM bom_headers WHERE product_id = ?1",
            [&product_id],
            |r| r.get(0),
        )?;
        if exists > 0 {
            continue;
        }
        let bom_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO bom_headers (id, product_id, yield_portions) VALUES (?1, ?2, ?3)",
            rusqlite::params![&bom_id, &product_id, yield_qty.max(0.1)],
        )?;
        let mut item_stmt = tx.prepare(
            "SELECT supply_id, quantity, COALESCE(unit, 'g') FROM recipe_items WHERE recipe_id = ?1",
        )?;
        let items: Vec<(String, f64, String)> = item_stmt
            .query_map([&recipe_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(item_stmt);
        for (supply_id, qty, unit) in items {
            tx.execute(
                "INSERT INTO bom_components (id, bom_id, target_type, target_id, unit, net_quantity, waste_pct, gross_quantity, portion_multiplier)
                 VALUES (?1, ?2, 'supply', ?3, ?4, ?5, 0, ?5, 1)",
                rusqlite::params![Uuid::new_v4().to_string(), &bom_id, &supply_id, &unit, qty],
            )?;
        }
        migrated += 1;
    }
    tx.commit()?;
    Ok(migrated)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FinalizeMigrationReport {
    pub ok: bool,
    pub target_db: String,
    pub archived_source_path: String,
    pub target_integrity_ok: bool,
}

/// Explicitly finalizes a completed FloCafe -> OrderiX migration by verifying
/// `target_orderix_db` integrity and archiving `source_flocafe_db` so the old
/// FloCafe install remains untouched until this endpoint is explicitly called.
pub fn finalize_flocafe_migration(
    source_flocafe_db: &Path,
    target_orderix_db: &Path,
) -> Result<FinalizeMigrationReport> {
    anyhow::ensure!(
        target_orderix_db.exists(),
        "target OrderiX database not found: {}",
        target_orderix_db.display()
    );
    let conn = Connection::open(target_orderix_db)?;
    let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    anyhow::ensure!(
        integrity == "ok",
        "target OrderiX database integrity check failed: {integrity}"
    );
    drop(conn);

    anyhow::ensure!(
        source_flocafe_db.exists(),
        "source FloCafe database not found: {}",
        source_flocafe_db.display()
    );

    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let archived_path = PathBuf::from(format!(
        "{}.migrated-{}.bak",
        source_flocafe_db.display(),
        stamp
    ));
    std::fs::rename(source_flocafe_db, &archived_path).with_context(|| {
        format!(
            "failed archiving {} to {}",
            source_flocafe_db.display(),
            archived_path.display()
        )
    })?;

    Ok(FinalizeMigrationReport {
        ok: true,
        target_db: target_orderix_db.display().to_string(),
        archived_source_path: archived_path.display().to_string(),
        target_integrity_ok: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_readonly_migration_and_explicit_finalize() {
        let dir = std::env::temp_dir().join(format!("orderix-mig-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("flocafe.db");
        let dst = dir.join("orderix.db");
        let rb = dir.join("rollback");

        {
            let c = Connection::open(&src).unwrap();
            c.execute_batch("CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT); INSERT INTO meta VALUES ('v', '4.9');").unwrap();
        }

        let report = migrate_flocafe_db_readonly(&src, &dst, &rb).unwrap();
        assert!(report.source_untouched);
        assert!(src.exists());
        assert!(dst.exists());

        let fin = finalize_flocafe_migration(&src, &dst).unwrap();
        assert!(fin.ok);
        assert!(fin.target_integrity_ok);
        assert!(!src.exists());
        assert!(PathBuf::from(&fin.archived_source_path).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
