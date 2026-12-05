use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PrintError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("transport error: {0}")]
    Transport(String),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PrinterTransportKind {
    Tcp9100,
    UsbDevice,
    BluetoothSpp,
    LoopbackDryRun,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterRoute {
    pub printer_id: String,
    pub transport: PrinterTransportKind,
    pub endpoint: String,
    pub failover_printer_id: Option<String>,
    pub health_status: String,
}

pub trait EscPosTransport: Send + Sync {
    fn send_bytes(&self, endpoint: &str, bytes: &[u8]) -> PrintResult<()>;
}

pub trait PoleDisplayTransport: Send + Sync {
    fn render_2x20(&self, line1: &str, line2: &str) -> Vec<u8>;
}

pub trait ScaleParser: Send + Sync {
    fn parse_weight_micro(&self, frame: &str) -> Option<i64>;
}

pub struct TcpEscPosTransport {
    pub timeout_ms: u64,
}

impl EscPosTransport for TcpEscPosTransport {
    fn send_bytes(&self, endpoint: &str, bytes: &[u8]) -> PrintResult<()> {
        let addr: SocketAddr = endpoint
            .parse()
            .map_err(|e| PrintError::Transport(format!("invalid tcp endpoint {endpoint}: {e}")))?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(self.timeout_ms))
            .map_err(|e| PrintError::Transport(format!("connect {endpoint}: {e}")))?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(self.timeout_ms)));
        stream
            .write_all(bytes)
            .map_err(|e| PrintError::Transport(format!("write {endpoint}: {e}")))?;
        stream
            .flush()
            .map_err(|e| PrintError::Transport(format!("flush {endpoint}: {e}")))?;
        Ok(())
    }
}

/// Formats 2x20 VFD/LCD customer pole display ESC/POS bytes (CLR + line1 + line2).
pub fn format_pole_display_2x20(line1: &str, line2: &str) -> Vec<u8> {
    let pad = |s: &str| -> Vec<u8> {
        let mut b = s.chars().take(20).collect::<String>().into_bytes();
        while b.len() < 20 {
            b.push(b' ');
        }
        b
    };
    let mut out = vec![0x0C]; // CLR
    out.extend_from_slice(&pad(line1));
    out.extend_from_slice(&pad(line2));
    out
}

/// Parses RS-232 Toledo / CAS / Mettler scale frames (e.g. `ST,GS,+  1.250 kg` -> `1_250_000` micro-units).
pub fn parse_rs232_scale_reading(frame: &str) -> Option<i64> {
    let cleaned: String = frame
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    let val: f64 = cleaned.parse().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let lower = frame.to_lowercase();
    let kg = if lower.contains("kg") {
        val
    } else if lower.contains("g") {
        val / 1000.0
    } else if lower.contains("lb") {
        val * 0.45359237
    } else {
        val
    };
    Some((kg * 1_000_000.0).round() as i64)
}

/// Normalizes RFID/NFC tap-login UID strings (strips colons/spaces, uppercases hex).
pub fn normalize_rfid_tap_uid(raw: &str) -> Option<String> {
    let hex_only: String = raw
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if hex_only.len() < 8 {
        return None;
    }
    Some(hex_only)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintBatchStats {
    pub processed: usize,
    pub printed: usize,
    pub failed_requeued: usize,
    pub dead_printer_alerts: usize,
    pub failovers_triggered: usize,
}

fn compute_backoff_ms(attempts: i64) -> i64 {
    let exp = (attempts.clamp(0, 8)) as u32;
    1000i64.saturating_mul(1i64 << exp).min(300_000)
}

/// Processes due `print_jobs` once: dispatches via `transport`, applies exponential backoff on failure,
/// triggers automatic failover printer routing, and flags dead printers after 10 attempts.
pub fn process_print_jobs_once(
    conn: &Connection,
    transport: &dyn EscPosTransport,
    now_ms: i64,
    limit: usize,
) -> PrintResult<PrintBatchStats> {
    let due = list_due_print_jobs(conn, now_ms, limit)?;
    let mut stats = PrintBatchStats {
        processed: due.len(),
        printed: 0,
        failed_requeued: 0,
        dead_printer_alerts: 0,
        failovers_triggered: 0,
    };

    for job in due {
        let route: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT endpoint, failover_printer_id FROM printer_routes WHERE printer_id = ?1",
                [&job.printer_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        let endpoint = route
            .as_ref()
            .map(|r| r.0.clone())
            .unwrap_or_else(|| job.printer_id.clone());

        match transport.send_bytes(&endpoint, &job.payload_bytes) {
            Ok(()) => {
                conn.execute(
                    "UPDATE print_jobs SET status = 'PRINTED', last_error = NULL WHERE job_id = ?1",
                    [job.job_id],
                )?;
                let _ = conn.execute(
                    "UPDATE printer_routes SET health_status = 'ONLINE', last_error = NULL WHERE printer_id = ?1",
                    [&job.printer_id],
                );
                stats.printed += 1;
            }
            Err(err) => {
                let next_attempts = job.attempts + 1;
                let err_msg = err.to_string();
                let failover_id = route.and_then(|r| r.1);

                // Automatic failover routing if configured and not yet exhausted
                if let Some(ref fb) = failover_id
                    && next_attempts == 2
                {
                    conn.execute(
                        "UPDATE print_jobs SET printer_id = ?1, attempts = ?2, next_retry_ms = ?3, status = 'QUEUED', last_error = ?4 WHERE job_id = ?5",
                        rusqlite::params![fb, next_attempts, now_ms + 500, err_msg, job.job_id],
                    )?;
                    stats.failovers_triggered += 1;
                    continue;
                }

                if next_attempts >= 10 {
                    conn.execute(
                        "UPDATE print_jobs SET status = 'DEAD_LETTER', attempts = ?1, last_error = ?2 WHERE job_id = ?3",
                        rusqlite::params![next_attempts, err_msg, job.job_id],
                    )?;
                    let _ = conn.execute(
                        "UPDATE printer_routes SET health_status = 'DEAD', last_error = ?1 WHERE printer_id = ?2",
                        rusqlite::params![err_msg, job.printer_id],
                    );
                    stats.dead_printer_alerts += 1;
                } else {
                    let retry_at = now_ms + compute_backoff_ms(next_attempts);
                    conn.execute(
                        "UPDATE print_jobs SET status = 'FAILED', attempts = ?1, next_retry_ms = ?2, last_error = ?3 WHERE job_id = ?4",
                        rusqlite::params![next_attempts, retry_at, err_msg, job.job_id],
                    )?;
                    stats.failed_requeued += 1;
                }
            }
        }
    }
    Ok(stats)
}

/// Spawns the live background Tokio `print_jobs` retry & failover worker.
pub fn spawn_print_jobs_worker(db_path: PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(3));
        loop {
            ticker.tick().await;
            let path = db_path.clone();
            let res = tokio::task::spawn_blocking(move || -> PrintResult<PrintBatchStats> {
                let transport = TcpEscPosTransport { timeout_ms: 1500 };
                let conn = Connection::open(path)?;
                let _ = conn.busy_timeout(Duration::from_millis(2000));
                let now_ms = chrono::Utc::now().timestamp_millis();
                process_print_jobs_once(&conn, &transport, now_ms, 20)
            })
            .await;
            if let Ok(Ok(stats)) = res
                && stats.dead_printer_alerts > 0
            {
                tracing::warn!(
                    dead = stats.dead_printer_alerts,
                    failovers = stats.failovers_triggered,
                    "print_jobs worker detected dead printer(s)"
                );
            }
        }
    })
}
