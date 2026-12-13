use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Registers a trusted LAN device (POS, KDS, Owner, Kiosk) with revocable token hash.
pub fn register_trusted_device(
    conn: &Connection,
    device_id: &str,
    device_name: &str,
    role_scope: &str,
    raw_token: &str,
) -> Result<()> {
    let token_hash = hex::encode(Sha256::digest(raw_token.as_bytes()));
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO device_registry (device_id, device_name, role_scope, token_hash, last_seen_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(device_id) DO UPDATE SET
           device_name = excluded.device_name,
           role_scope = excluded.role_scope,
           token_hash = excluded.token_hash,
           revoked_at_ms = NULL,
           last_seen_ms = excluded.last_seen_ms",
        rusqlite::params![device_id, device_name, role_scope, token_hash, now_ms],
    )?;
    Ok(())
}

/// Audited Break-Glass Emergency Access with mandatory reason and time-bound expiry.
pub fn grant_break_glass_access(
    conn: &Connection,
    actor_id: &str,
    reason: &str,
    duration_minutes: i64,
) -> Result<i64> {
    anyhow::ensure!(!reason.trim().is_empty(), "break-glass reason is required");
    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at_ms = now_ms + duration_minutes.clamp(5, 120) * 60 * 1000;
    conn.execute(
        "INSERT INTO emergency_access_log (actor_id, reason, granted_at_ms, expires_at_ms)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![actor_id, reason, now_ms, expires_at_ms],
    )?;
    Ok(expires_at_ms)
}

/// PDPL / GDPR Customer Erasure: scrubs PII while preserving immutable balanced GL & fiscal records.
pub fn anonymize_customer_pii(conn: &Connection, customer_id: &str) -> Result<usize> {
    let anon_phone = format!("ANON-{}", &customer_id[..customer_id.len().min(8)]);
    let updated = conn.execute(
        "UPDATE customers SET name = 'Anonymized Customer', phone = ?1, phone_digits = NULL, email = NULL WHERE id = ?2",
        rusqlite::params![anon_phone, customer_id],
    )?;
    Ok(updated)
}

/// UPS Low-Battery WAL checkpoint hook: flushes WAL cleanly before sudden power loss.
pub fn trigger_ups_wal_checkpoint(conn: &Connection) -> Result<(i64, i64)> {
    let (log, checkpointed): (i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((r.get(1)?, r.get(2)?))
        })?;
    Ok((log, checkpointed))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrubbedDiagnosticBundle {
    pub app_version: String,
    pub schema_version: i64,
    pub integrity_check: String,
    pub pending_print_jobs: i64,
    pub queued_fiscal_docs: i64,
    pub pii_stripped: bool,
}

/// 1-click Scrubbed Diagnostic Bundle (zero PII, zero API keys, zero raw tokens).
pub fn build_scrubbed_diagnostic_bundle(conn: &Connection) -> Result<ScrubbedDiagnosticBundle> {
    let schema_version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let integrity_check: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    let pending_print_jobs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM print_jobs WHERE status IN ('QUEUED', 'FAILED')",
        [],
        |r| r.get(0),
    )?;
    let queued_fiscal_docs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM fiscal_documents WHERE submit_status = 'QUEUED'",
        [],
        |r| r.get(0),
    )?;
    Ok(ScrubbedDiagnosticBundle {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        schema_version,
        integrity_check,
        pending_print_jobs,
        queued_fiscal_docs,
        pii_stripped: true,
    })
}

/// One real-probe line of the Store Doctor pre-service checkup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreDoctorCheck {
    /// Stable machine key (e.g. `database`, `printers`, `license`).
    pub key: String,
    /// `ok` | `warn` | `fail`.
    pub status: String,
    /// Human-readable detail (never contains secrets or PII).
    pub detail: String,
}

/// Store Doctor: pre-service checkup over real probes (DB integrity/WAL,
/// pending print jobs, fiscal queue, license presence). Pure reads only,
/// safe inside a read-only connection.
pub fn build_store_doctor_report(conn: &Connection) -> Result<Vec<StoreDoctorCheck>> {
    let mut checks = Vec::new();

    let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    let journal_mode: String = conn.query_row("PRAGMA journal_mode;", [], |r| r.get(0))?;
    let (db_status, db_detail) = if integrity == "ok" {
        (
            "ok",
            format!("integrity ok, journal_mode={journal_mode}"),
        )
    } else {
        ("fail", format!("integrity: {integrity}"))
    };
    checks.push(StoreDoctorCheck {
        key: "database".to_string(),
        status: db_status.to_string(),
        detail: db_detail,
    });

    let table_exists = |name: &str| -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            > 0
    };

    let pending_print: i64 = if table_exists("print_jobs") {
        conn.query_row(
            "SELECT COUNT(*) FROM print_jobs WHERE status IN ('QUEUED', 'FAILED')",
            [],
            |r| r.get(0),
        )?
    } else {
        0
    };
    checks.push(StoreDoctorCheck {
        key: "printers".to_string(),
        status: if pending_print == 0 { "ok" } else { "warn" }.to_string(),
        detail: format!("{pending_print} pending/failed print jobs"),
    });

    let queued_fiscal: i64 = if table_exists("fiscal_documents") {
        conn.query_row(
            "SELECT COUNT(*) FROM fiscal_documents WHERE submit_status = 'QUEUED'",
            [],
            |r| r.get(0),
        )?
    } else {
        0
    };
    checks.push(StoreDoctorCheck {
        key: "fiscal".to_string(),
        status: if queued_fiscal == 0 { "ok" } else { "warn" }.to_string(),
        detail: format!("{queued_fiscal} fiscal documents queued"),
    });

    let license_present: i64 = if table_exists("license_records") {
        conn.query_row("SELECT COUNT(*) FROM license_records", [], |r| r.get(0))?
    } else {
        0
    };
    checks.push(StoreDoctorCheck {
        key: "license".to_string(),
        status: if license_present > 0 { "ok" } else { "warn" }.to_string(),
        detail: if license_present > 0 {
            "license record present".to_string()
        } else {
            "no license record; trial/grace mode".to_string()
        },
    });

    Ok(checks)
}
