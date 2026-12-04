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
