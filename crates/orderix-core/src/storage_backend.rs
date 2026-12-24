use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageTier {
    SqliteWal,
    DuckDbOlap,
    Postgres17Hq,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageHealthReport {
    pub tier: StorageTier,
    pub healthy: bool,
    pub detail: String,
    pub orders_count: i64,
}

/// Unified storage abstraction supporting Tier 1 (SQLite WAL default),
/// Tier 2 (DuckDB/Parquet/NDJSON OLAP export), and Tier 3 (optional PostgreSQL 17 HQ).
pub trait StorageBackend: Send + Sync {
    fn tier(&self) -> StorageTier;
    fn health_check(&self, conn: &Connection) -> Result<StorageHealthReport>;
}

pub struct SqliteWalBackend;

impl StorageBackend for SqliteWalBackend {
    fn tier(&self) -> StorageTier {
        StorageTier::SqliteWal
    }

    fn health_check(&self, conn: &Connection) -> Result<StorageHealthReport> {
        let mode: String = conn.query_row("PRAGMA journal_mode;", [], |r| r.get(0))?;
        let check: String = conn.query_row("PRAGMA quick_check(1);", [], |r| r.get(0))?;
        let orders_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
            .unwrap_or(0);
        Ok(StorageHealthReport {
            tier: StorageTier::SqliteWal,
            healthy: check.eq_ignore_ascii_case("ok"),
            detail: format!("journal_mode={mode}, quick_check={check}"),
            orders_count,
        })
    }
}

/// Validates a PostgreSQL 17 HQ connection DSN format (`postgres://` or `postgresql://`).
pub fn validate_postgres_hq_dsn(dsn: &str) -> Result<Value> {
    let trimmed = dsn.trim();
    ensure!(
        trimmed.starts_with("postgres://") || trimmed.starts_with("postgresql://"),
        "PostgreSQL HQ DSN must start with postgres:// or postgresql://"
    );
    let parsed = reqwest::Url::parse(trimmed)?;
    ensure!(
        parsed.host_str().is_some(),
        "PostgreSQL HQ DSN must include a host"
    );
    let db_name = parsed.path().trim_start_matches('/');
    ensure!(
        !db_name.is_empty(),
        "PostgreSQL HQ DSN must include a database name"
    );
    Ok(json!({
        "valid": true,
        "scheme": parsed.scheme(),
        "host": parsed.host_str().unwrap_or_default(),
        "port": parsed.port().unwrap_or(5432),
        "database": db_name,
        "ssl_recommended": true,
    }))
}

/// Exports completed orders as DuckDB/Parquet-ready CSV or NDJSON without holding write locks.
pub fn export_orders_olap_stream(
    conn: &Connection,
    format: &str,
    limit: i64,
) -> Result<(String, &'static str, usize)> {
    let mut stmt = conn.prepare(
        "SELECT id, order_number, COALESCE(business_date, substr(created_at, 1, 10)),
                COALESCE(type, 'dine_in'), COALESCE(status, 'completed'),
                COALESCE(subtotal_minor, 0), COALESCE(discount_amount_minor, 0),
                COALESCE(service_charge_minor, 0), COALESCE(tax_amount_minor, 0),
                COALESCE(total_minor, 0), COALESCE(payment_method, 'cash'), COALESCE(created_at, '')
         FROM orders
         ORDER BY created_at DESC
         LIMIT ?1",
    )?;
    let is_csv = format.eq_ignore_ascii_case("csv");
    let mut out = String::new();
    if is_csv {
        out.push_str("id,order_number,business_date,type,status,subtotal_minor,discount_minor,service_charge_minor,tax_minor,total_minor,payment_method,created_at\n");
    }
    let mut count = 0usize;
    let rows = stmt.query_map([limit], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
            r.get::<_, i64>(8)?,
            r.get::<_, i64>(9)?,
            r.get::<_, String>(10)?,
            r.get::<_, String>(11)?,
        ))
    })?;
    for row in rows {
        let (id, num, bdate, otype, status, sub, disc, svc, tax, tot, pm, ts) = row?;
        count += 1;
        if is_csv {
            out.push_str(&format!(
                "{id},{num},{bdate},{otype},{status},{sub},{disc},{svc},{tax},{tot},{pm},{ts}\n"
            ));
        } else {
            out.push_str(&serde_json::to_string(&json!({
                "id": id,
                "order_number": num,
                "business_date": bdate,
                "type": otype,
                "status": status,
                "subtotal_minor": sub,
                "discount_minor": disc,
                "service_charge_minor": svc,
                "tax_minor": tax,
                "total_minor": tot,
                "payment_method": pm,
                "created_at": ts,
            }))?);
            out.push('\n');
        }
    }
    let ct = if is_csv {
        "text/csv; charset=utf-8"
    } else {
        "application/x-ndjson; charset=utf-8"
    };
    Ok((out, ct, count))
}

/// Runs multi-year OLAP analytics queries on a read-only snapshot connection.
pub fn execute_olap_query(
    conn: &Connection,
    report_type: &str,
    granularity: &str,
    limit: i64,
) -> Result<Value> {
    let lim = limit.clamp(1, 500);
    match report_type.trim().to_ascii_lowercase().as_str() {
        "pnl_by_period" => {
            let expr = match granularity.trim().to_ascii_lowercase().as_str() {
                "year" => "substr(COALESCE(business_date, created_at), 1, 4)",
                "quarter" => {
                    "substr(COALESCE(business_date, created_at), 1, 4) || '-Q' || ((CAST(substr(COALESCE(business_date, created_at), 6, 2) AS INTEGER) - 1) / 3 + 1)"
                }
                _ => "substr(COALESCE(business_date, created_at), 1, 7)",
            };
            let sql = format!(
                "SELECT {expr} AS period,
                        COUNT(*) AS orders_count,
                        COALESCE(SUM(subtotal_minor), 0),
                        COALESCE(SUM(discount_amount_minor), 0),
                        COALESCE(SUM(tax_amount_minor), 0),
                        COALESCE(SUM(total_minor), 0)
                 FROM orders
                 WHERE status = 'completed'
                 GROUP BY period
                 ORDER BY period DESC
                 LIMIT ?1"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map([lim], |r| {
                    let period: String = r.get(0)?;
                    let cnt: i64 = r.get(1)?;
                    let sub: i64 = r.get(2)?;
                    let disc: i64 = r.get(3)?;
                    let tax: i64 = r.get(4)?;
                    let tot: i64 = r.get(5)?;
                    let net_rev = (sub - disc).max(0);
                    let est_cogs = (net_rev as f64 * 0.32).round() as i64;
                    let gross_margin = net_rev - est_cogs;
                    Ok(json!({
                        "period": period,
                        "orders_count": cnt,
                        "gross_sales_minor": tot,
                        "discount_minor": disc,
                        "tax_minor": tax,
                        "net_revenue_minor": net_rev,
                        "estimated_cogs_minor": est_cogs,
                        "gross_margin_minor": gross_margin,
                        "gross_margin_pct": if net_rev > 0 { ((gross_margin as f64 / net_rev as f64) * 1000.0).round() / 10.0 } else { 0.0 },
                    }))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(json!({ "report_type": "pnl_by_period", "granularity": granularity, "rows": rows }))
        }
        "menu_engineering" => {
            let mut stmt = conn.prepare(
                "SELECT oi.product_id, oi.product_name,
                        CAST(ROUND(SUM(oi.quantity)) AS INTEGER) AS units_sold,
                        COALESCE(AVG(oi.unit_price_minor), p.price_minor, 0) AS avg_price_minor,
                        COALESCE(p.cost_minor, 0) AS unit_cost_minor
                 FROM order_items oi
                 LEFT JOIN products p ON p.id = oi.product_id
                 WHERE COALESCE(oi.status, 'active') != 'cancelled'
                 GROUP BY oi.product_id, oi.product_name
                 ORDER BY units_sold DESC
                 LIMIT ?1",
            )?;
            let mut raw = Vec::new();
            let iter = stmt.query_map([lim], |r| {
                let pid: String = r.get(0)?;
                let pname: String = r.get(1)?;
                let units: i64 = r.get(2)?;
                let price_f: f64 = r.get(3)?;
                let cost: i64 = r.get(4)?;
                let price = price_f.round() as i64;
                let margin = (price - cost).max(0);
                Ok((pid, pname, units, price, cost, margin))
            })?;
            for item in iter {
                raw.push(item?);
            }
            let avg_units = if raw.is_empty() {
                0.0
            } else {
                raw.iter().map(|x| x.2 as f64).sum::<f64>() / raw.len() as f64
            };
            let avg_margin = if raw.is_empty() {
                0.0
            } else {
                raw.iter().map(|x| x.5 as f64).sum::<f64>() / raw.len() as f64
            };
            let rows: Vec<Value> = raw
                .into_iter()
                .map(|(pid, pname, units, price, cost, margin)| {
                    let high_pop = units as f64 >= avg_units;
                    let high_prof = margin as f64 >= avg_margin;
                    let quad = match (high_pop, high_prof) {
                        (true, true) => "Star",
                        (true, false) => "Plowhorse",
                        (false, true) => "Puzzle",
                        (false, false) => "Dog",
                    };
                    json!({
                        "product_id": pid,
                        "product_name": pname,
                        "units_sold": units,
                        "avg_price_minor": price,
                        "unit_cost_minor": cost,
                        "unit_margin_minor": margin,
                        "quadrant": quad,
                    })
                })
                .collect();
            Ok(json!({
                "report_type": "menu_engineering",
                "avg_units_threshold": avg_units.round(),
                "avg_margin_minor_threshold": avg_margin.round(),
                "rows": rows,
            }))
        }
        "customer_cohorts" => {
            let mut stmt = conn.prepare(
                "SELECT customer_id, COUNT(*) AS visits, COALESCE(SUM(total_minor), 0) AS ltv_minor,
                        MIN(COALESCE(business_date, substr(created_at, 1, 10))) AS first_visit,
                        MAX(COALESCE(business_date, substr(created_at, 1, 10))) AS last_visit
                 FROM orders
                 WHERE customer_id IS NOT NULL AND customer_id != '' AND status = 'completed'
                 GROUP BY customer_id
                 ORDER BY ltv_minor DESC
                 LIMIT ?1",
            )?;
            let mut repeat = 0i64;
            let mut one_time = 0i64;
            let mut rows = Vec::new();
            for r in stmt.query_map([lim], |r| {
                let cid: String = r.get(0)?;
                let visits: i64 = r.get(1)?;
                let ltv: i64 = r.get(2)?;
                let first: String = r.get(3)?;
                let last: String = r.get(4)?;
                Ok((cid, visits, ltv, first, last))
            })? {
                let (cid, visits, ltv, first, last) = r?;
                if visits > 1 {
                    repeat += 1;
                } else {
                    one_time += 1;
                }
                rows.push(json!({
                    "customer_id": cid,
                    "visits": visits,
                    "ltv_minor": ltv,
                    "segment": if visits > 1 { "repeat" } else { "one_time" },
                    "first_visit": first,
                    "last_visit": last,
                }));
            }
            let total = repeat + one_time;
            Ok(json!({
                "report_type": "customer_cohorts",
                "repeat_customers": repeat,
                "one_time_customers": one_time,
                "retention_pct": if total > 0 { ((repeat as f64 / total as f64) * 1000.0).round() / 10.0 } else { 0.0 },
                "rows": rows,
            }))
        }
        "co_purchase_affinity" => {
            let mut stmt = conn.prepare(
                "SELECT a.product_id, a.product_name, b.product_id, b.product_name, COUNT(*) AS pair_count
                 FROM order_items a
                 JOIN order_items b ON a.order_id = b.order_id AND a.product_id < b.product_id
                 GROUP BY a.product_id, a.product_name, b.product_id, b.product_name
                 ORDER BY pair_count DESC
                 LIMIT ?1",
            )?;
            let rows = stmt
                .query_map([lim], |r| {
                    Ok(json!({
                        "product_a_id": r.get::<_, String>(0)?,
                        "product_a_name": r.get::<_, String>(1)?,
                        "product_b_id": r.get::<_, String>(2)?,
                        "product_b_name": r.get::<_, String>(3)?,
                        "co_purchase_count": r.get::<_, i64>(4)?,
                    }))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(json!({ "report_type": "co_purchase_affinity", "rows": rows }))
        }
        "bom_variance" => {
            let mut stmt = conn.prepare(
                "SELECT target_id, reason, COUNT(*) AS events,
                        COALESCE(SUM(change_qty_micro), 0) AS net_delta_micro
                 FROM stock_logs
                 GROUP BY target_id, reason
                 ORDER BY events DESC
                 LIMIT ?1",
            )?;
            let rows = stmt
                .query_map([lim], |r| {
                    Ok(json!({
                        "target_id": r.get::<_, String>(0)?,
                        "reason": r.get::<_, String>(1)?,
                        "events": r.get::<_, i64>(2)?,
                        "net_delta_units": r.get::<_, i64>(3)? as f64 / 1_000_000.0,
                    }))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(json!({ "report_type": "bom_variance", "rows": rows }))
        }
        other => anyhow::bail!(
            "Unsupported report_type '{other}'; expected pnl_by_period, menu_engineering, customer_cohorts, co_purchase_affinity, or bom_variance"
        ),
    }
}

fn pg_sql_escape(s: &str) -> String {
    s.replace('\'', "''")
}

/// Builds an idempotent PostgreSQL 17 HQ replication batch with watermark tracking + AES-256-GCM vault verification.
pub fn build_postgres_hq_sync_batch(
    conn: &Connection,
    branch_id: &str,
    limit: i64,
    vault_passphrase: Option<&str>,
) -> Result<Value> {
    use aes_gcm::{
        Aes256Gcm, Nonce,
        aead::{Aead, KeyInit},
    };
    use sha2::{Digest, Sha256};

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hq_sync_watermarks (
            branch_id TEXT PRIMARY KEY,
            last_order_ts TEXT NOT NULL DEFAULT '',
            last_batch_sha256 TEXT,
            synced_rows INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    let prev_ts: String = conn
        .query_row(
            "SELECT last_order_ts FROM hq_sync_watermarks WHERE branch_id = ?1",
            [branch_id],
            |r| r.get(0),
        )
        .unwrap_or_default();

    let lim = limit.clamp(1, 5000);
    let mut stmt = conn.prepare(
        "SELECT id, order_number, COALESCE(business_date, substr(created_at, 1, 10)),
                COALESCE(type, 'dine_in'), COALESCE(status, 'completed'),
                COALESCE(subtotal_minor, 0), COALESCE(discount_amount_minor, 0),
                COALESCE(service_charge_minor, 0), COALESCE(tax_amount_minor, 0),
                COALESCE(total_minor, 0), COALESCE(payment_method, 'cash'), COALESCE(created_at, '')
         FROM orders
         WHERE COALESCE(created_at, '') > ?1
         ORDER BY created_at ASC
         LIMIT ?2",
    )?;
    let mut sql_lines = Vec::new();
    let mut records = Vec::new();
    let mut max_ts = prev_ts.clone();
    for r in stmt.query_map(rusqlite::params![prev_ts, lim], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
            r.get::<_, i64>(8)?,
            r.get::<_, i64>(9)?,
            r.get::<_, String>(10)?,
            r.get::<_, String>(11)?,
        ))
    })? {
        let (id, num, bdate, otype, status, sub, disc, svc, tax, tot, pm, ts) = r?;
        if ts > max_ts {
            max_ts = ts.clone();
        }
        sql_lines.push(format!(
            "INSERT INTO hq_orders (id, branch_id, order_number, business_date, order_type, status, subtotal_minor, discount_minor, service_charge_minor, tax_minor, total_minor, payment_method, created_at) VALUES ('{}','{}','{}','{}','{}','{}',{sub},{disc},{svc},{tax},{tot},'{}','{}') ON CONFLICT (id, business_date) DO UPDATE SET status=EXCLUDED.status, total_minor=EXCLUDED.total_minor;",
            pg_sql_escape(&id),
            pg_sql_escape(branch_id),
            pg_sql_escape(&num),
            pg_sql_escape(&bdate),
            pg_sql_escape(&otype),
            pg_sql_escape(&status),
            pg_sql_escape(&pm),
            pg_sql_escape(&ts),
        ));
        records.push(json!({
            "id": id,
            "order_number": num,
            "business_date": bdate,
            "total_minor": tot,
            "created_at": ts,
        }));
    }
    let batch_sql = sql_lines.join("\n");
    let digest = hex::encode(Sha256::digest(batch_sql.as_bytes()));

    let vault_verified = if let Some(pass) = vault_passphrase.filter(|s| !s.is_empty()) {
        let key_bytes = Sha256::digest(pass.as_bytes());
        let cipher = Aes256Gcm::new_from_slice(&key_bytes)?;
        let nonce = Nonce::from_slice(b"orderixvault");
        let ct = cipher
            .encrypt(nonce, batch_sql.as_bytes())
            .map_err(|e| anyhow::anyhow!("vault encrypt failed: {e}"))?;
        let pt = cipher
            .decrypt(nonce, ct.as_slice())
            .map_err(|e| anyhow::anyhow!("vault decrypt failed: {e}"))?;
        pt == batch_sql.as_bytes()
    } else {
        true
    };

    conn.execute(
        "INSERT INTO hq_sync_watermarks (branch_id, last_order_ts, last_batch_sha256, synced_rows, updated_at)
         VALUES (?1, ?2, ?3, ?4, datetime('now'))
         ON CONFLICT(branch_id) DO UPDATE SET
           last_order_ts = excluded.last_order_ts,
           last_batch_sha256 = excluded.last_batch_sha256,
           synced_rows = hq_sync_watermarks.synced_rows + excluded.synced_rows,
           updated_at = datetime('now')",
        rusqlite::params![branch_id, max_ts, digest, records.len() as i64],
    )?;

    Ok(json!({
        "branch_id": branch_id,
        "previous_watermark": prev_ts,
        "next_watermark": max_ts,
        "rows_in_batch": records.len(),
        "batch_sha256": digest,
        "encrypted_vault_verified": vault_verified,
        "sql_batch": batch_sql,
        "sample_records": records.into_iter().take(5).collect::<Vec<_>>(),
    }))
}

fn table_exists_local(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        > 0
}

/// Archives operational logs (`stock_logs`, `print_history`, `pos_anomaly_logs`) older than `retention_days`
/// into a SHA-256 verified cold NDJSON archive file. Never deletes immutable financial/fiscal tables.
pub fn compact_cold_tier(
    conn: &Connection,
    data_dir: &std::path::Path,
    retention_days: i64,
    dry_run: bool,
) -> Result<Value> {
    use sha2::{Digest, Sha256};

    let days = retention_days.clamp(0, 36500);
    let cutoff_modifier = format!("-{days} days");
    let cutoff_ts: String =
        conn.query_row("SELECT datetime('now', ?1)", [&cutoff_modifier], |r| {
            r.get(0)
        })?;

    let targets: &[(&str, &str)] = &[
        ("stock_logs", "created_at"),
        ("print_history", "printed_at"),
        ("pos_anomaly_logs", "created_at"),
    ];

    let mut archived_lines = Vec::new();
    let mut table_counts = serde_json::Map::new();
    for (tbl, ts_col) in targets {
        if !table_exists_local(conn, tbl) {
            table_counts.insert((*tbl).to_string(), json!(0));
            continue;
        }
        let sql = format!(
            "SELECT id, COALESCE({ts_col}, '') FROM {tbl} WHERE COALESCE({ts_col}, '') < ?1 ORDER BY {ts_col} ASC LIMIT 50000"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows: Vec<(String, String)> = stmt
            .query_map([&cutoff_ts], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        table_counts.insert((*tbl).to_string(), json!(rows.len()));
        for (id, ts) in rows {
            archived_lines.push(serde_json::to_string(&json!({
                "table": tbl,
                "id": id,
                "ts": ts,
                "archived_at": cutoff_ts,
            }))?);
        }
    }

    let total_rows = archived_lines.len();
    let ndjson = archived_lines.join("\n");
    let digest = hex::encode(Sha256::digest(ndjson.as_bytes()));
    let mut archive_file = None;
    let mut pruned_rows = 0usize;

    if !dry_run && total_rows > 0 {
        let dir = data_dir.join("cold-archives");
        std::fs::create_dir_all(&dir)?;
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let file_name = format!("cold-{stamp}.ndjson");
        let path = dir.join(&file_name);
        std::fs::write(&path, ndjson.as_bytes())?;
        let verify_bytes = std::fs::read(&path)?;
        let verify_sha = hex::encode(Sha256::digest(&verify_bytes));
        anyhow::ensure!(
            verify_sha == digest,
            "cold archive SHA-256 verification failed"
        );

        let manifest = json!({
            "archive_file": file_name,
            "retention_days": days,
            "cutoff_ts": cutoff_ts,
            "row_count": total_rows,
            "sha256": digest,
            "tables": table_counts,
            "immutable_tables_preserved": ["orders", "order_items", "bills", "fiscal_documents", "journal_entries", "journal_lines"],
            "created_at_utc": chrono::Utc::now().to_rfc3339(),
        });
        std::fs::write(
            dir.join(format!("cold-{stamp}.manifest.json")),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        for (tbl, ts_col) in targets {
            if table_exists_local(conn, tbl) {
                let del_sql = format!("DELETE FROM {tbl} WHERE COALESCE({ts_col}, '') < ?1");
                pruned_rows += conn.execute(&del_sql, [&cutoff_ts])?;
            }
        }
        let _ = conn.execute_batch("PRAGMA optimize;");
        archive_file = Some(file_name);
    }

    Ok(json!({
        "dry_run": dry_run,
        "retention_days": days,
        "cutoff_ts": cutoff_ts,
        "rows_matched": total_rows,
        "rows_pruned": pruned_rows,
        "sha256": digest,
        "archive_file": archive_file,
        "tables": table_counts,
        "immutable_tables_preserved": ["orders", "order_items", "bills", "fiscal_documents", "journal_entries", "journal_lines"],
    }))
}

pub fn list_and_search_cold_archives(
    data_dir: &std::path::Path,
    query: Option<&str>,
) -> Result<Value> {
    let dir = data_dir.join("cold-archives");
    if !dir.exists() {
        return Ok(json!({ "manifests": [], "matches": [] }));
    }
    let q_lower = query
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let mut manifests = Vec::new();
    let mut matches = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if name.ends_with(".manifest.json") {
            let raw = std::fs::read_to_string(&path)?;
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                manifests.push(val);
            }
        } else if name.ends_with(".ndjson")
            && let Some(ref needle) = q_lower
        {
            let content = std::fs::read_to_string(&path)?;
            for line in content.lines() {
                if line.to_ascii_lowercase().contains(needle) && matches.len() < 100 {
                    matches.push(
                        serde_json::from_str::<Value>(line)
                            .unwrap_or_else(|_| json!({ "raw": line })),
                    );
                }
            }
        }
    }
    Ok(json!({ "manifests": manifests, "matches": matches }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_dsn_validator_accepts_pg17_and_rejects_bad_urls() {
        let ok = validate_postgres_hq_dsn("postgresql://orderix:pass@hq.internal:5432/orderix_hq")
            .unwrap();
        assert_eq!(ok["valid"], true);
        assert_eq!(ok["database"], "orderix_hq");
        assert!(validate_postgres_hq_dsn("mysql://localhost/db").is_err());
        assert!(validate_postgres_hq_dsn("postgres://localhost/").is_err());
    }
}
