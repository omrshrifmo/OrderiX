use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PrintError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub type PrintResult<T> = std::result::Result<T, PrintError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintJob {
    pub job_id: i64,
    pub printer_id: String,
    pub job_type: String,
    pub payload_bytes: Vec<u8>,
    pub status: String,
    pub attempts: i64,
    pub next_retry_ms: i64,
    pub last_error: Option<String>,
}

pub fn enqueue_print_job(
    conn: &Connection,
    printer_id: &str,
    job_type: &str,
    payload_bytes: &[u8],
) -> PrintResult<i64> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO print_jobs (printer_id, job_type, payload_bytes, status, attempts, next_retry_ms, created_at_ms)
         VALUES (?1, ?2, ?3, 'QUEUED', 0, ?4, ?4)",
        rusqlite::params![printer_id, job_type, payload_bytes, now_ms],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list_due_print_jobs(
    conn: &Connection,
    now_ms: i64,
    limit: usize,
) -> PrintResult<Vec<PrintJob>> {
    let mut stmt = conn.prepare(
        "SELECT job_id, printer_id, job_type, payload_bytes, status, attempts, next_retry_ms, last_error
         FROM print_jobs
         WHERE status IN ('QUEUED', 'FAILED') AND next_retry_ms <= ?1 AND attempts < 10
         ORDER BY job_id ASC LIMIT ?2",
    )?;
    let rows = stmt.query_map(rusqlite::params![now_ms, limit as i64], |r| {
        Ok(PrintJob {
            job_id: r.get(0)?,
            printer_id: r.get(1)?,
            job_type: r.get(2)?,
            payload_bytes: r.get(3)?,
            status: r.get(4)?,
            attempts: r.get(5)?,
            next_retry_ms: r.get(6)?,
            last_error: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CashDrawerBrand {
    Epson,
    Star,
    Bixolon,
    Xprinter,
    Rongta,
}

/// Returns brand-specific ESC/POS RJ11 cash drawer pulse command bytes.
pub fn cash_drawer_kick_bytes(brand: CashDrawerBrand) -> &'static [u8] {
    match brand {
        CashDrawerBrand::Epson | CashDrawerBrand::Bixolon => &[0x1B, 0x70, 0x00, 0x19, 0xFA],
        CashDrawerBrand::Star => &[0x07],
        CashDrawerBrand::Xprinter | CashDrawerBrand::Rongta => &[0x1B, 0x70, 0x00, 0x3C, 0xFF],
    }
}

pub fn apply_training_watermark(receipt_text: &str, training_mode: bool) -> String {
    if !training_mode {
        return receipt_text.to_string();
    }
    format!("*** TRAINING — NOT FISCAL ***\n{receipt_text}\n*** TRAINING — NOT FISCAL ***\n")
}
