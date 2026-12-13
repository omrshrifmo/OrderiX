use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod arabic;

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
    #[serde(alias = "SPOOLER", alias = "CUPS", alias = "WINSPOOL")]
    OsSpooler,
    BluetoothSpp,
    LoopbackDryRun,
}

impl PrinterTransportKind {
    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tcp" | "network" | "tcp9100" | "tcp_9100" | "raw9100" => Some(Self::Tcp9100),
            "usb" | "usb_device" | "usbdevice" => Some(Self::UsbDevice),
            "spooler" | "os_spooler" | "osspooler" | "cups" | "winspool" | "lp" => {
                Some(Self::OsSpooler)
            }
            "bluetooth" | "bluetooth_spp" | "bluetoothspp" => Some(Self::BluetoothSpp),
            "loopback" | "loopback_dry_run" | "loopbackdryrun" => Some(Self::LoopbackDryRun),
            _ => None,
        }
    }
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

fn resolve_tcp_endpoint(endpoint: &str) -> PrintResult<SocketAddr> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Err(PrintError::Transport("empty tcp printer endpoint".into()));
    }
    let normalized = if trimmed.starts_with('[') {
        if trimmed.contains("]:") {
            trimmed.to_string()
        } else {
            format!("{trimmed}:9100")
        }
    } else if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:9100")
    };
    if let Ok(addr) = normalized.parse::<SocketAddr>() {
        return Ok(addr);
    }
    normalized
        .to_socket_addrs()
        .map_err(|e| PrintError::Transport(format!("invalid tcp endpoint {endpoint}: {e}")))?
        .next()
        .ok_or_else(|| {
            PrintError::Transport(format!("tcp endpoint {endpoint} resolved to no addresses"))
        })
}

impl EscPosTransport for TcpEscPosTransport {
    fn send_bytes(&self, endpoint: &str, bytes: &[u8]) -> PrintResult<()> {
        let addr = resolve_tcp_endpoint(endpoint)?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(self.timeout_ms))
            .map_err(|e| PrintError::Transport(format!("connect {endpoint}: {e}")))?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(self.timeout_ms)));
        stream
            .write_all(bytes)
            .map_err(|e| PrintError::Transport(format!("write {endpoint}: {e}")))?;
        stream
            .flush()
            .map_err(|e| PrintError::Transport(format!("flush {endpoint}: {e}")))?;
        // Drain socket cleanly before closing so the printer never clips the final cut.
        let _ = stream.shutdown(Shutdown::Write);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(80)));
        let mut drain_buf = [0u8; 64];
        while matches!(stream.read(&mut drain_buf), Ok(n) if n > 0) {}
        Ok(())
    }
}

/// Raw USB / device-node ESC/POS transport (`/dev/usb/lp0`, `\\.\USB001`, UNC share, or file path).
pub struct UsbEscPosTransport;

impl EscPosTransport for UsbEscPosTransport {
    fn send_bytes(&self, endpoint: &str, bytes: &[u8]) -> PrintResult<()> {
        let trimmed = endpoint.trim();
        if trimmed.is_empty() {
            return Err(PrintError::Transport("empty USB device endpoint".into()));
        }
        let path = std::path::Path::new(trimmed);
        // On Unix, reject non-existent device nodes explicitly instead of creating a regular file.
        if !trimmed.starts_with(r"\\.\") && !trimmed.starts_with(r"\\?\") && !path.exists() {
            return Err(PrintError::Transport(format!(
                "USB printer device {trimmed} not found"
            )));
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| PrintError::Transport(format!("open USB device {trimmed}: {e}")))?;
        file.write_all(bytes)
            .map_err(|e| PrintError::Transport(format!("write USB device {trimmed}: {e}")))?;
        file.flush()
            .map_err(|e| PrintError::Transport(format!("flush USB device {trimmed}: {e}")))?;
        Ok(())
    }
}

/// OS Print Spooler transport: CUPS `lp -o raw` on Unix, Win32 `winspool` RAW job on Windows.
#[derive(Debug, Clone, Default)]
pub struct OsSpoolerTransport {
    pub command_override: Option<String>,
}

impl EscPosTransport for OsSpoolerTransport {
    fn send_bytes(&self, endpoint: &str, bytes: &[u8]) -> PrintResult<()> {
        let queue = endpoint.trim();
        if self.command_override.is_some() || cfg!(not(target_os = "windows")) {
            let bin = self.command_override.as_deref().unwrap_or("lp");
            let mut cmd = Command::new(bin);
            if !queue.is_empty()
                && !queue.eq_ignore_ascii_case("default")
                && !queue.eq_ignore_ascii_case("spooler")
                && !queue.eq_ignore_ascii_case("cups")
            {
                cmd.arg("-d").arg(queue);
            }
            cmd.arg("-o")
                .arg("raw")
                .arg("-")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().map_err(|e| {
                PrintError::Transport(format!("failed launching OS spooler `{bin}`: {e}"))
            })?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(bytes).map_err(|e| {
                    PrintError::Transport(format!("spooler stdin write failed: {e}"))
                })?;
            }
            let output = child
                .wait_with_output()
                .map_err(|e| PrintError::Transport(format!("spooler wait failed: {e}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let detail = if stderr.is_empty() {
                    format!("exit status {}", output.status)
                } else {
                    stderr
                };
                return Err(PrintError::Transport(format!(
                    "OS spooler rejected print job for `{queue}`: {detail}"
                )));
            }
            return Ok(());
        }

        #[cfg(target_os = "windows")]
        {
            return send_winspool_raw(queue, bytes);
        }

        #[cfg(not(target_os = "windows"))]
        {
            Err(PrintError::Transport(
                "OS spooler unsupported on this platform".into(),
            ))
        }
    }
}

#[cfg(target_os = "windows")]
fn send_winspool_raw(printer_name: &str, bytes: &[u8]) -> PrintResult<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    if printer_name.trim().is_empty() {
        return Err(PrintError::Transport(
            "Windows spooler requires a printer queue name".into(),
        ));
    }

    #[repr(C)]
    struct DocInfo1W {
        p_doc_name: *const u16,
        p_output_file: *const u16,
        p_datatype: *const u16,
    }

    #[link(name = "winspool")]
    unsafe extern "system" {
        fn OpenPrinterW(
            pPrinterName: *const u16,
            phPrinter: *mut *mut c_void,
            pDefault: *mut c_void,
        ) -> i32;
        fn ClosePrinter(hPrinter: *mut c_void) -> i32;
        fn StartDocPrinterW(hPrinter: *mut c_void, Level: u32, pDocInfo: *const DocInfo1W) -> u32;
        fn EndDocPrinter(hPrinter: *mut c_void) -> i32;
        fn StartPagePrinter(hPrinter: *mut c_void) -> i32;
        fn EndPagePrinter(hPrinter: *mut c_void) -> i32;
        fn WritePrinter(
            hPrinter: *mut c_void,
            pBuf: *const u8,
            cbBuf: u32,
            pcWritten: *mut u32,
        ) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let wide_name = to_wide(printer_name);
    let wide_doc = to_wide("OrderiX ESC/POS Receipt");
    let wide_raw = to_wide("RAW");
    let mut handle: *mut c_void = std::ptr::null_mut();

    // SAFETY: Valid null-terminated UTF-16 printer name and output handle pointer.
    let opened = unsafe { OpenPrinterW(wide_name.as_ptr(), &mut handle, std::ptr::null_mut()) };
    if opened == 0 || handle.is_null() {
        return Err(PrintError::Transport(format!(
            "OpenPrinterW failed for `{printer_name}`: {}",
            std::io::Error::last_os_error()
        )));
    }

    let doc_info = DocInfo1W {
        p_doc_name: wide_doc.as_ptr(),
        p_output_file: std::ptr::null(),
        p_datatype: wide_raw.as_ptr(),
    };

    let result = (|| -> PrintResult<()> {
        // SAFETY: `handle` is open and `doc_info` points to valid UTF-16 buffers for this call.
        let job_id = unsafe { StartDocPrinterW(handle, 1, &doc_info) };
        if job_id == 0 {
            return Err(PrintError::Transport(format!(
                "StartDocPrinterW failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: Active print document on `handle`.
        if unsafe { StartPagePrinter(handle) } == 0 {
            let err = std::io::Error::last_os_error();
            unsafe {
                EndDocPrinter(handle);
            }
            return Err(PrintError::Transport(format!(
                "StartPagePrinter failed: {err}"
            )));
        }

        let mut written_total = 0usize;
        while written_total < bytes.len() {
            let chunk = &bytes[written_total..];
            let len = u32::try_from(chunk.len()).unwrap_or(u32::MAX);
            let mut written: u32 = 0;
            // SAFETY: `handle` has an active page and `chunk` is readable for `len` bytes.
            let ok = unsafe { WritePrinter(handle, chunk.as_ptr(), len, &mut written) };
            if ok == 0 || written == 0 {
                let err = std::io::Error::last_os_error();
                unsafe {
                    EndPagePrinter(handle);
                    EndDocPrinter(handle);
                }
                return Err(PrintError::Transport(format!("WritePrinter failed: {err}")));
            }
            written_total += written as usize;
        }

        // SAFETY: End active page and doc on valid handle.
        unsafe {
            EndPagePrinter(handle);
            EndDocPrinter(handle);
        }
        Ok(())
    })();

    // SAFETY: `handle` was successfully opened via `OpenPrinterW`.
    unsafe {
        ClosePrinter(handle);
    }
    result
}

/// Dispatches raw ESC/POS bytes to the configured printer transport.
pub fn dispatch_escpos_bytes(
    transport: PrinterTransportKind,
    endpoint: &str,
    bytes: &[u8],
    timeout_ms: u64,
) -> PrintResult<()> {
    match transport {
        PrinterTransportKind::Tcp9100 => {
            TcpEscPosTransport { timeout_ms }.send_bytes(endpoint, bytes)
        }
        PrinterTransportKind::UsbDevice => {
            let trimmed = endpoint.trim();
            let looks_like_path = trimmed.starts_with('/')
                || trimmed.starts_with(r"\\")
                || trimmed.contains(':')
                || std::path::Path::new(trimmed).exists();
            if looks_like_path {
                UsbEscPosTransport.send_bytes(trimmed, bytes)
            } else if !trimmed.is_empty() {
                OsSpoolerTransport::default().send_bytes(trimmed, bytes)
            } else {
                Err(PrintError::Transport(
                    "USB printer requires a device path or OS queue name".into(),
                ))
            }
        }
        PrinterTransportKind::OsSpooler => {
            OsSpoolerTransport::default().send_bytes(endpoint, bytes)
        }
        PrinterTransportKind::BluetoothSpp => UsbEscPosTransport.send_bytes(endpoint, bytes),
        PrinterTransportKind::LoopbackDryRun => Ok(()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPrinter {
    pub instance_name: String,
    pub host: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub service_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterProbeStatus {
    pub endpoint: String,
    pub online: bool,
    pub status_byte: Option<u8>,
    pub paper_ok: bool,
    pub drawer_open: bool,
    pub error: Option<String>,
}

/// Discovers LAN ESC/POS / IPP printers via mDNS (`_pdl-datastream._tcp.local.` & `_printer._tcp.local.`).
pub fn discover_mdns_printers(timeout: Duration) -> PrintResult<Vec<DiscoveredPrinter>> {
    let mdns = mdns_sd::ServiceDaemon::new()
        .map_err(|e| PrintError::Transport(format!("mdns init failed: {e}")))?;
    let mut found = Vec::new();
    for service_type in ["_pdl-datastream._tcp.local.", "_printer._tcp.local."] {
        let Ok(rx) = mdns.browse(service_type) else {
            continue;
        };
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(mdns_sd::ServiceEvent::ServiceResolved(info)) => {
                    found.push(DiscoveredPrinter {
                        instance_name: info.get_fullname().to_string(),
                        host: info.get_hostname().to_string(),
                        port: info.get_port(),
                        addresses: info.get_addresses().iter().map(|a| a.to_string()).collect(),
                        service_type: service_type.to_string(),
                    });
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    let _ = mdns.shutdown();
    Ok(found)
}

/// Probes a TCP :9100 printer using ESC/POS real-time status request (`DLE EOT 1`).
pub fn probe_tcp_printer_status(endpoint: &str, timeout_ms: u64) -> PrinterProbeStatus {
    let addr: SocketAddr = match endpoint.parse() {
        Ok(a) => a,
        Err(e) => {
            return PrinterProbeStatus {
                endpoint: endpoint.to_string(),
                online: false,
                status_byte: None,
                paper_ok: false,
                drawer_open: false,
                error: Some(format!("invalid endpoint: {e}")),
            };
        }
    };
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)) {
        Ok(s) => s,
        Err(e) => {
            return PrinterProbeStatus {
                endpoint: endpoint.to_string(),
                online: false,
                status_byte: None,
                paper_ok: false,
                drawer_open: false,
                error: Some(e.to_string()),
            };
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(timeout_ms)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(timeout_ms)));
    // DLE EOT 1 (Real-time printer status)
    if let Err(e) = stream.write_all(&[0x10, 0x04, 0x01]) {
        return PrinterProbeStatus {
            endpoint: endpoint.to_string(),
            online: false,
            status_byte: None,
            paper_ok: false,
            drawer_open: false,
            error: Some(e.to_string()),
        };
    }
    let _ = stream.flush();
    let mut buf = [0u8; 1];
    match stream.read(&mut buf) {
        Ok(1) => {
            let b = buf[0];
            // Bit 3 (0x08) = offline; Bit 2 (0x04) = drawer kick-out pin high
            let online = (b & 0x08) == 0;
            let drawer_open = (b & 0x04) != 0;
            PrinterProbeStatus {
                endpoint: endpoint.to_string(),
                online,
                status_byte: Some(b),
                paper_ok: online,
                drawer_open,
                error: None,
            }
        }
        _ => PrinterProbeStatus {
            endpoint: endpoint.to_string(),
            online: true,
            status_byte: None,
            paper_ok: true,
            drawer_open: false,
            error: None,
        },
    }
}

/// Probes a Windows USB printer device path or UNC spooler share (safe cross-platform check).
pub fn probe_windows_usb_printer(device_path_or_share: &str) -> PrinterProbeStatus {
    let trimmed = device_path_or_share.trim();
    if trimmed.is_empty() {
        return PrinterProbeStatus {
            endpoint: trimmed.to_string(),
            online: false,
            status_byte: None,
            paper_ok: false,
            drawer_open: false,
            error: Some("empty USB printer path".to_string()),
        };
    }
    let exists = std::path::Path::new(trimmed).exists();
    if !exists {
        return PrinterProbeStatus {
            endpoint: trimmed.to_string(),
            online: false,
            status_byte: None,
            paper_ok: false,
            drawer_open: false,
            error: Some("USB printer device or spooler share not reachable".to_string()),
        };
    }
    PrinterProbeStatus {
        endpoint: trimmed.to_string(),
        online: true,
        status_byte: None,
        paper_ok: true,
        drawer_open: false,
        error: None,
    }
}

pub const IMPACT_76MM_COLUMNS: usize = 42;

/// Formats 76mm dot-matrix / impact printer ESC/POS text (42 columns, `ESC @`, `ESC M 0`, optional cut).
pub fn format_impact_76mm_escpos(lines: &[&str], cut: bool) -> Vec<u8> {
    let mut out = vec![0x1B, 0x40, 0x1B, 0x4D, 0x00]; // ESC @ + ESC M 0 (42-col impact Font A)
    for line in lines {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(b'\n');
            continue;
        }
        for chunk in chars.chunks(IMPACT_76MM_COLUMNS) {
            let segment: String = chunk.iter().collect();
            out.extend_from_slice(segment.as_bytes());
            out.push(b'\n');
        }
    }
    if cut {
        out.extend_from_slice(&[0x1D, 0x56, 0x42, 0x00]); // GS V 66 0
    }
    out
}

/// Guards Auto-Print Bill: prepaid orders only auto-print after payment is settled.
pub fn should_auto_print_bill(
    billing_type: &str,
    payment_status: &str,
    auto_print_bill: bool,
) -> bool {
    if !auto_print_bill {
        return false;
    }
    if billing_type.eq_ignore_ascii_case("prepaid") {
        return payment_status.eq_ignore_ascii_case("paid")
            || payment_status.eq_ignore_ascii_case("settled");
    }
    true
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

/// Processes due `print_jobs` once using each route's configured transport (`TCP_9100`, `USB_DEVICE`, `OS_SPOOLER`, etc.).
pub fn process_print_jobs_routed_once(
    conn: &Connection,
    now_ms: i64,
    limit: usize,
    timeout_ms: u64,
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
        let route: Option<(String, String, Option<String>)> = conn
            .query_row(
                "SELECT transport, endpoint, failover_printer_id FROM printer_routes WHERE printer_id = ?1",
                [&job.printer_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let (transport_kind, endpoint, failover_id) = match route {
            Some((t, ep, fb)) => (
                PrinterTransportKind::from_str_loose(&t).unwrap_or(PrinterTransportKind::Tcp9100),
                ep,
                fb,
            ),
            None => (PrinterTransportKind::Tcp9100, job.printer_id.clone(), None),
        };

        match dispatch_escpos_bytes(transport_kind, &endpoint, &job.payload_bytes, timeout_ms) {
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
                let conn = Connection::open(path)?;
                let _ = conn.busy_timeout(Duration::from_millis(2000));
                let now_ms = chrono::Utc::now().timestamp_millis();
                process_print_jobs_routed_once(&conn, now_ms, 20, 1500)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn test_tcp_escpos_socket_buffer_drain() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            sock.read_to_end(&mut buf).unwrap();
            buf
        });

        let transport = TcpEscPosTransport { timeout_ms: 1000 };
        let payload = b"\x1B@OrderiX Cut\x1DV\x42\x00";
        transport.send_bytes(&addr.to_string(), payload).unwrap();

        let received = handle.join().unwrap();
        assert_eq!(received, payload);
    }

    #[test]
    fn test_tcp_unreachable_printer_returns_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let res = dispatch_escpos_bytes(
            PrinterTransportKind::Tcp9100,
            &addr.to_string(),
            b"\x1B@Test",
            250,
        );
        assert!(res.is_err());
    }

    #[test]
    fn test_usb_transport_writes_real_bytes_and_rejects_missing_device() {
        let tmp = std::env::temp_dir().join(format!(
            "orderix-usb-write-{}-{}.bin",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::write(&tmp, b"").unwrap();
        let payload = b"\x1B@USB Receipt\n\x1DV\x41\x03";
        dispatch_escpos_bytes(
            PrinterTransportKind::UsbDevice,
            tmp.to_str().unwrap(),
            payload,
            500,
        )
        .unwrap();
        assert_eq!(std::fs::read(&tmp).unwrap(), payload);
        let _ = std::fs::remove_file(&tmp);

        let err = dispatch_escpos_bytes(
            PrinterTransportKind::UsbDevice,
            "/dev/usb/orderix-nonexistent-lp99",
            payload,
            500,
        )
        .unwrap_err();
        assert!(err.to_string().contains("not found"));
    }

    #[cfg(unix)]
    #[test]
    fn test_os_spooler_transport_pipes_raw_bytes_and_propagates_failure() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "orderix-spooler-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("mock-lp.sh");
        let args_out = dir.join("args.txt");
        let bytes_out = dir.join("stdin.bin");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"{}\"\ncat > \"{}\"\n",
                args_out.display(),
                bytes_out.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let ok_transport = OsSpoolerTransport {
            command_override: Some(script.to_string_lossy().to_string()),
        };
        let payload = b"\x1B@Spooler Receipt\n\x1DV\x41\x03";
        ok_transport.send_bytes("KitchenQueue", payload).unwrap();
        assert_eq!(std::fs::read(&bytes_out).unwrap(), payload);
        let recorded_args = std::fs::read_to_string(&args_out).unwrap();
        assert!(recorded_args.contains("-d KitchenQueue -o raw -"));

        let _ = std::fs::remove_dir_all(&dir);

        let fail_transport = OsSpoolerTransport {
            command_override: Some("false".to_string()),
        };
        let err = fail_transport
            .send_bytes("KitchenQueue", b"\x1B@FAIL")
            .unwrap_err();
        assert!(
            err.to_string().contains("rejected print job")
                || err.to_string().contains("stdin write failed")
        );

        let missing_bin = OsSpoolerTransport {
            command_override: Some("/nonexistent/orderix-lp-binary".to_string()),
        };
        assert!(missing_bin.send_bytes("KitchenQueue", b"\x1B@ERR").is_err());
    }

    #[test]
    fn test_transport_kind_from_str_loose() {
        assert_eq!(
            PrinterTransportKind::from_str_loose("network"),
            Some(PrinterTransportKind::Tcp9100)
        );
        assert_eq!(
            PrinterTransportKind::from_str_loose("usb"),
            Some(PrinterTransportKind::UsbDevice)
        );
        assert_eq!(
            PrinterTransportKind::from_str_loose("spooler"),
            Some(PrinterTransportKind::OsSpooler)
        );
        assert_eq!(
            PrinterTransportKind::from_str_loose("winspool"),
            Some(PrinterTransportKind::OsSpooler)
        );
    }

    #[test]
    fn test_probe_tcp_printer_status_live() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req = [0u8; 3];
            sock.read_exact(&mut req).unwrap();
            assert_eq!(req, [0x10, 0x04, 0x01]);
            sock.write_all(&[0x12]).unwrap();
            let _ = sock.flush();
        });

        let status = probe_tcp_printer_status(&addr.to_string(), 1000);
        handle.join().unwrap();
        assert!(status.online);
        assert!(status.paper_ok);
        assert_eq!(status.status_byte, Some(0x12));
    }

    #[test]
    fn test_windows_usb_status_probe() {
        let tmp = std::env::temp_dir().join(format!("orderix-usb-mock-{}", std::process::id()));
        std::fs::write(&tmp, b"ok").unwrap();
        let ok_status = probe_windows_usb_printer(tmp.to_str().unwrap());
        assert!(ok_status.online);
        let _ = std::fs::remove_file(&tmp);

        let missing_status = probe_windows_usb_printer("/nonexistent/usb/lp99");
        assert!(!missing_status.online);
    }

    #[test]
    fn test_76mm_impact_mode_formatting() {
        let bytes =
            format_impact_76mm_escpos(&["123456789012345678901234567890123456789012345"], true);
        assert!(bytes.starts_with(&[0x1B, 0x40, 0x1B, 0x4D, 0x00]));
        assert!(bytes.ends_with(&[0x1D, 0x56, 0x42, 0x00]));
        let text = String::from_utf8_lossy(&bytes[5..bytes.len() - 4]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 42);
        assert_eq!(lines[1], "345");
    }

    #[test]
    fn test_auto_print_bill_prepaid_guard() {
        assert!(!should_auto_print_bill("prepaid", "unpaid", true));
        assert!(!should_auto_print_bill("prepaid", "pending", true));
        assert!(should_auto_print_bill("prepaid", "paid", true));
        assert!(should_auto_print_bill("prepaid", "SETTLED", true));
        assert!(should_auto_print_bill("postpaid", "unpaid", true));
        assert!(!should_auto_print_bill("prepaid", "paid", false));
    }

    #[test]
    fn test_mdns_printer_discovery_smoke() {
        let res = discover_mdns_printers(Duration::from_millis(50));
        assert!(res.is_ok());
    }
}
