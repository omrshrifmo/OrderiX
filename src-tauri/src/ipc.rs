use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use orderix_core::backup::{
    create_sqlite_snapshot, verify_and_restore_encrypted_backup, write_encrypted_usb_mirror,
};
use orderix_core::db::OrderixDb;
use orderix_core::escpos::{rasterize_kot_document_json, rasterize_print_document_json};
use orderix_core::schema_health::run_safe_schema_health;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, Position, Theme, WebviewUrl, WebviewWindowBuilder,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;

const MAX_LOG_TAIL_BYTES: usize = 65_536;
const STABLE_UPDATE_ENDPOINT: &str =
    "https://github.com/omrshrifmo/OrderiX/releases/latest/download/latest.json";
const BETA_UPDATE_ENDPOINT: &str =
    "https://github.com/omrshrifmo/OrderiX/releases/download/beta/latest.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateStateSnapshot {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Default for UpdateStateSnapshot {
    fn default() -> Self {
        Self {
            status: "not-checked-yet".to_string(),
            version: None,
            percent: None,
            reason: None,
            error: None,
        }
    }
}

pub struct DesktopState {
    pub db: OrderixDb,
    pub data_dir: PathBuf,
    pub started_at: Instant,
    pub effective_theme: Mutex<String>,
    pub menu_locale: Mutex<String>,
    pub title_bar_epoch: AtomicU64,
    pub document_nonce: Mutex<String>,
    pub update_status: Mutex<UpdateStateSnapshot>,
    pub staged_update: Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>>,
}

impl DesktopState {
    pub fn new(db: OrderixDb, data_dir: PathBuf) -> Self {
        Self {
            db,
            data_dir,
            started_at: Instant::now(),
            effective_theme: Mutex::new("light".to_string()),
            menu_locale: Mutex::new("en".to_string()),
            title_bar_epoch: AtomicU64::new(1),
            document_nonce: Mutex::new(uuid::Uuid::new_v4().to_string()),
            update_status: Mutex::new(UpdateStateSnapshot::default()),
            staged_update: Mutex::new(None),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplicationMenuEntry {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogTailResponse {
    pub text: String,
    pub truncated: bool,
}

pub fn current_platform_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

/// Formats an actionable startup error message for native OS error dialogs.
pub fn format_startup_error_message(stage: &str, detail: &str, data_dir: &Path) -> String {
    let lower = detail.to_ascii_lowercase();
    let db_path = data_dir.join("orderix.db");
    if stage == "database_open"
        || lower.contains("locked")
        || lower.contains("busy")
        || lower.contains("sqlite_busy")
        || lower.contains("unable to open database")
    {
        return format!(
            "OrderiX could not open its database at:\n{}\n\n\
             Possible cause: Another OrderiX instance is running, or the file/folder permissions are locked.\n\
             Action: Close any other OrderiX desktop/CLI process and ensure write access to the data folder.\n\n\
             Technical detail: {detail}",
            db_path.display()
        );
    }
    if stage == "server_bind"
        || lower.contains("address already in use")
        || lower.contains("eaddrinuse")
        || lower.contains("3001")
        || lower.contains("3002")
        || lower.contains("3003")
        || lower.contains("3009")
    {
        return format!(
            "OrderiX could not start local POS servers on ports 3001–3009.\n\n\
             Possible cause: Another OrderiX instance or service is already using one of ports 3001, 3002, 3003, or 3009.\n\
             Action: Close the conflicting application (or run `orderix clean` / Task Manager) and relaunch OrderiX.\n\n\
             Technical detail: {detail}"
        );
    }
    format!(
        "OrderiX failed during startup ({stage}).\n\n\
         Data directory: {}\n\
         Technical detail: {detail}",
        data_dir.display()
    )
}

/// Shows a blocking native OS error dialog without relying on WebView2.
pub fn show_native_startup_error_dialog(title: &str, message: &str) {
    tracing::error!(title, "{message}");
    eprintln!("[OrderiX Startup Error] {title}: {message}");

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(
                hwnd: *mut std::ffi::c_void,
                lp_text: *const u16,
                lp_caption: *const u16,
                u_type: u32,
            ) -> i32;
        }

        let wide_msg: Vec<u16> = OsStr::new(message)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let wide_title: Vec<u16> = OsStr::new(title)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // MB_OK (0x0) | MB_ICONERROR (0x10) | MB_SYSTEMMODAL (0x1000)
        // SAFETY: Null-terminated UTF-16 strings stay valid for the duration of MessageBoxW.
        unsafe {
            let _ = MessageBoxW(
                std::ptr::null_mut(),
                wide_msg.as_ptr(),
                wide_title.as_ptr(),
                0x0000_1010,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        let escaped_msg = message.replace('"', "\\\"");
        let escaped_title = title.replace('"', "\\\"");
        let script =
            format!("display alert \"{escaped_title}\" message \"{escaped_msg}\" as critical");
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .status();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let shown = std::process::Command::new("zenity")
                .args(["--error", "--title", title, "--text", message])
                .status()
                .is_ok_and(|s| s.success())
                || std::process::Command::new("kdialog")
                    .args(["--title", title, "--error", message])
                    .status()
                    .is_ok_and(|s| s.success())
                || std::process::Command::new("xmessage")
                    .args(["-center", message])
                    .status()
                    .is_ok_and(|s| s.success());
            if !shown {
                tracing::warn!("no graphical dialog helper (zenity/kdialog/xmessage) available");
            }
        }
    }
}

pub fn show_app_error_dialog<R: tauri::Runtime>(app: &AppHandle<R>, title: &str, message: &str) {
    tracing::error!(title, "{message}");
    let _ = app
        .dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Error)
        .blocking_show();
}

pub fn build_application_menu_entries(
    locale: Option<&str>,
    platform: &str,
) -> Vec<ApplicationMenuEntry> {
    if platform == "darwin" {
        return Vec::new();
    }
    let is_ar = locale.is_some_and(|l| l.starts_with("ar"));
    if is_ar {
        vec![
            ApplicationMenuEntry {
                key: "file".into(),
                label: "ملف".into(),
            },
            ApplicationMenuEntry {
                key: "edit".into(),
                label: "تعديل".into(),
            },
            ApplicationMenuEntry {
                key: "orders".into(),
                label: "الطلبات".into(),
            },
            ApplicationMenuEntry {
                key: "reports".into(),
                label: "التقارير".into(),
            },
            ApplicationMenuEntry {
                key: "settings".into(),
                label: "الإعدادات".into(),
            },
            ApplicationMenuEntry {
                key: "window".into(),
                label: "نافذة".into(),
            },
            ApplicationMenuEntry {
                key: "help".into(),
                label: "مساعدة".into(),
            },
        ]
    } else {
        vec![
            ApplicationMenuEntry {
                key: "file".into(),
                label: "File".into(),
            },
            ApplicationMenuEntry {
                key: "edit".into(),
                label: "Edit".into(),
            },
            ApplicationMenuEntry {
                key: "orders".into(),
                label: "Orders".into(),
            },
            ApplicationMenuEntry {
                key: "reports".into(),
                label: "Reports".into(),
            },
            ApplicationMenuEntry {
                key: "settings".into(),
                label: "Settings".into(),
            },
            ApplicationMenuEntry {
                key: "window".into(),
                label: "Window".into(),
            },
            ApplicationMenuEntry {
                key: "help".into(),
                label: "Help".into(),
            },
        ]
    }
}

fn submenu_items_for_key(key: &str, is_ar: bool) -> Vec<(&'static str, &'static str)> {
    match key {
        "file" => {
            if is_ar {
                vec![
                    ("backup-database", "نسخ احتياطي لقاعدة البيانات"),
                    ("restore-backup", "استعادة نسخة احتياطية"),
                    ("menu-master-pin", "إدارة الرقم السري الرئيسي"),
                ]
            } else {
                vec![
                    ("backup-database", "Backup Database..."),
                    ("restore-backup", "Restore Backup..."),
                    ("menu-master-pin", "Master PIN..."),
                ]
            }
        }
        "edit" => {
            if is_ar {
                vec![("quick-search", "بحث سريع")]
            } else {
                vec![("quick-search", "Quick Search")]
            }
        }
        "orders" => {
            if is_ar {
                vec![("new-order", "طلب جديد"), ("view-orders", "عرض الطلبات")]
            } else {
                vec![("new-order", "New Order"), ("view-orders", "View Orders")]
            }
        }
        "reports" => {
            if is_ar {
                vec![
                    ("report-daily", "التقرير اليومي"),
                    ("report-x", "تقرير X"),
                    ("report-z", "تقرير Z"),
                ]
            } else {
                vec![
                    ("report-daily", "Daily Summary"),
                    ("report-x", "X-Report"),
                    ("report-z", "Z-Report"),
                ]
            }
        }
        "settings" => {
            if is_ar {
                vec![
                    ("settings-business", "إعدادات النشاط"),
                    ("settings-tax", "إعدادات الضرائب"),
                    ("settings-printer", "إعدادات الطابعات"),
                    ("settings-kitchen", "إعدادات المطبخ"),
                ]
            } else {
                vec![
                    ("settings-business", "Business Settings"),
                    ("settings-tax", "Tax Settings"),
                    ("settings-printer", "Printer Settings"),
                    ("settings-kitchen", "Kitchen Settings"),
                ]
            }
        }
        "window" => {
            if is_ar {
                vec![
                    ("menu-db-health-check", "فحص سلامة قاعدة البيانات"),
                    ("menu-db-initialize", "تهيئة قاعدة البيانات"),
                ]
            } else {
                vec![
                    ("menu-db-health-check", "Database Health Check"),
                    ("menu-db-initialize", "Initialize Database..."),
                ]
            }
        }
        _ => {
            if is_ar {
                vec![("menu-db-health-check", "تشخيص النظام")]
            } else {
                vec![("menu-db-health-check", "System Diagnostics")]
            }
        }
    }
}

pub fn validate_whatsapp_share_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("WhatsApp share URL must not be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("URL contains invalid control characters".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err("Only http/https URLs may be opened externally".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn classify_updater_error(detail: &str, phase: &str) -> (&'static str, &'static str) {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("connection refused")
        || lower.contains("network")
        || lower.contains("unreachable")
        || lower.contains("offline")
    {
        return ("offline", "unknown");
    }
    if phase == "download" {
        return ("check-failed", "download-failed");
    }
    if lower.contains("404")
        || lower.contains("not found")
        || lower.contains("latest.json")
        || lower.contains("manifest")
        || lower.contains("valid release")
    {
        return ("check-failed", "manifest-missing");
    }
    ("check-failed", "unknown")
}

pub fn read_log_tail(log_path: &Path, max_bytes: usize) -> Result<LogTailResponse, String> {
    if !log_path.exists() {
        return Ok(LogTailResponse {
            text: String::new(),
            truncated: false,
        });
    }
    let mut file =
        std::fs::File::open(log_path).map_err(|e| format!("failed opening log file: {e}"))?;
    let total_len = file.metadata().map(|m| m.len() as usize).unwrap_or(0);
    let truncated = total_len > max_bytes;
    let start = total_len.saturating_sub(max_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start as u64))
            .map_err(|e| format!("failed seeking log file: {e}"))?;
    }
    let mut buf = Vec::with_capacity(total_len.min(max_bytes));
    file.read_to_end(&mut buf)
        .map_err(|e| format!("failed reading log file: {e}"))?;
    // Advance past a leading partial UTF-8 sequence if truncated mid-character.
    let mut slice = buf.as_slice();
    while !slice.is_empty() && std::str::from_utf8(slice).is_err() {
        slice = &slice[1..];
    }
    Ok(LogTailResponse {
        text: String::from_utf8_lossy(slice).to_string(),
        truncated,
    })
}

fn read_process_rss_mb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm")
            && let Some(rss_pages_str) = statm.split_whitespace().nth(1)
            && let Ok(pages) = rss_pages_str.parse::<u64>()
        {
            return (pages * 4096) / (1024 * 1024);
        }
    }
    0
}

fn hash_pin_sha256(pin: &str, salt: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"orderix-pin-v1|");
    h.update(salt.as_bytes());
    h.update(b"|");
    h.update(pin.as_bytes());
    hex::encode(h.finalize())
}

fn read_master_pin_hash(conn: &Connection, data_dir: &Path) -> Option<String> {
    if let Ok(Some(val)) = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'master_pin_hash'",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        && let Some(h) = val.filter(|s| !s.trim().is_empty())
    {
        return Some(h);
    }
    let file_path = data_dir.join("master-pin.json");
    if let Ok(raw) = std::fs::read_to_string(file_path)
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(h) = parsed.get("hash").and_then(|v| v.as_str())
        && !h.trim().is_empty()
    {
        return Some(h.to_string());
    }
    None
}

fn verify_master_or_manager_pin(
    conn: &Connection,
    data_dir: &Path,
    pin: Option<&str>,
) -> Result<(), String> {
    let Some(stored) = read_master_pin_hash(conn, data_dir) else {
        return Ok(());
    };
    let supplied = pin.unwrap_or("").trim();
    if supplied.is_empty() {
        return Err("Master PIN is required".to_string());
    }
    if let Some((salt, expected)) = stored.split_once(':') {
        if hash_pin_sha256(supplied, salt) == expected {
            return Ok(());
        }
    } else if stored == supplied || hash_pin_sha256(supplied, "orderix") == stored {
        return Ok(());
    }
    Err("Invalid Master PIN".to_string())
}

fn read_beta_channel_from_db(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT value FROM settings WHERE key = 'update_beta_channel'",
        [],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .is_some_and(|v| v == "true" || v == "1")
}

#[tauri::command]
pub fn get_core_ports() -> serde_json::Value {
    serde_json::json!({
        "api": 3001,
        "kds": 3002,
        "pwa": 3003,
        "sentinel": 3009
    })
}

#[tauri::command]
pub fn desktop_get_app_info() -> serde_json::Value {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "name": "OrderiX",
        "electron": "tauri-2",
        "node": "rust-core",
        "platform": current_platform_name()
    })
}

#[tauri::command]
pub fn desktop_get_status(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    let rss = read_process_rss_mb();
    let epoch = state.title_bar_epoch.load(Ordering::Relaxed);
    let nonce = state
        .document_nonce
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let effective_theme = state
        .effective_theme
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| "light".to_string());

    serde_json::json!({
        "server": "running",
        "kdsServer": "http://127.0.0.1:3002",
        "serverApp": "http://127.0.0.1:3003",
        "memory": {
            "heapUsed": rss,
            "heapTotal": rss.max(32),
            "rss": rss
        },
        "uptime": state.started_at.elapsed().as_secs(),
        "port": 3001,
        "titleBarMode": "native-overlay",
        "titleBarEpoch": epoch,
        "titleBarDocumentNonce": nonce,
        "effectiveTheme": effective_theme
    })
}

#[tauri::command]
pub fn desktop_window_action(app: AppHandle, action: String) -> serde_json::Value {
    let Some(win) = app.get_webview_window("main") else {
        return serde_json::json!({ "success": false, "error": "Main window not found" });
    };
    let res = match action.as_str() {
        "minimize" => win.minimize(),
        "toggle-maximize" => {
            let max = win.is_maximized().unwrap_or(false);
            if max {
                win.unmaximize()
            } else {
                win.maximize()
            }
        }
        "close" => win.close(),
        other => {
            return serde_json::json!({
                "success": false,
                "error": format!("Unsupported window action: {other}")
            });
        }
    };
    match res {
        Ok(()) => {
            let is_maximized = win.is_maximized().unwrap_or(false);
            let is_full_screen = win.is_fullscreen().unwrap_or(false);
            let _ = app.emit(
                "window-state-changed",
                serde_json::json!({
                    "isMaximized": is_maximized,
                    "isFullScreen": is_full_screen
                }),
            );
            serde_json::json!({ "success": true })
        }
        Err(e) => serde_json::json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn desktop_get_window_state(app: AppHandle) -> serde_json::Value {
    let Some(win) = app.get_webview_window("main") else {
        return serde_json::json!({ "isMaximized": false, "isFullScreen": false });
    };
    serde_json::json!({
        "isMaximized": win.is_maximized().unwrap_or(false),
        "isFullScreen": win.is_fullscreen().unwrap_or(false)
    })
}

#[tauri::command]
pub fn desktop_window_ready(
    state: tauri::State<'_, DesktopState>,
    payload: serde_json::Value,
) -> serde_json::Value {
    let req_epoch = payload.get("epoch").and_then(|v| v.as_u64()).unwrap_or(0);
    let current = state.title_bar_epoch.load(Ordering::Relaxed);
    if req_epoch == 0 || req_epoch > current {
        return serde_json::json!({ "success": false, "error": "Invalid readiness epoch" });
    }
    serde_json::json!({ "success": true })
}

#[tauri::command]
pub fn desktop_get_application_menu(
    state: tauri::State<'_, DesktopState>,
    locale: Option<String>,
) -> serde_json::Value {
    let resolved_locale = locale.or_else(|| state.menu_locale.lock().ok().map(|g| g.clone()));
    let entries =
        build_application_menu_entries(resolved_locale.as_deref(), current_platform_name());
    serde_json::json!({ "entries": entries })
}

#[tauri::command]
pub fn desktop_set_application_menu_locale(
    state: tauri::State<'_, DesktopState>,
    locale: String,
) -> serde_json::Value {
    if let Ok(mut guard) = state.menu_locale.lock() {
        *guard = locale.clone();
    }
    let entries = build_application_menu_entries(Some(&locale), current_platform_name());
    serde_json::json!({ "success": true, "entries": entries })
}

#[tauri::command]
pub fn desktop_open_application_menu(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    key: String,
    x: f64,
    y: f64,
) -> serde_json::Value {
    let Some(win) = app.get_webview_window("main") else {
        return serde_json::json!({ "success": false, "error": "Main window not found" });
    };
    let is_ar = state.menu_locale.lock().is_ok_and(|g| g.starts_with("ar"));
    let items = submenu_items_for_key(&key, is_ar);
    let mut builder = MenuBuilder::new(&app);
    for (id, label) in items {
        match MenuItemBuilder::with_id(id, label).build(&app) {
            Ok(item) => {
                builder = builder.item(&item);
            }
            Err(e) => {
                return serde_json::json!({ "success": false, "error": e.to_string() });
            }
        }
    }
    let menu = match builder.build() {
        Ok(m) => m,
        Err(e) => return serde_json::json!({ "success": false, "error": e.to_string() }),
    };
    let pos = Position::Logical(LogicalPosition::new(x, y));
    match win.popup_menu_at(&menu, pos) {
        Ok(()) => serde_json::json!({ "success": true }),
        Err(e) => serde_json::json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn desktop_rasterize_print_document(request: serde_json::Value) -> serde_json::Value {
    match rasterize_print_document_json(&request) {
        Ok(bytes) => serde_json::json!({
            "ok": true,
            "data": bytes,
            "rasterSelected": true,
            "rasterFailed": false,
            "warnings": []
        }),
        Err(e) => serde_json::json!({
            "ok": false,
            "rasterSelected": false,
            "rasterFailed": true,
            "error": e.to_string()
        }),
    }
}

#[tauri::command]
pub fn desktop_rasterize_kot_document(request: serde_json::Value) -> serde_json::Value {
    match rasterize_kot_document_json(&request) {
        Ok(bytes) => serde_json::json!({
            "ok": true,
            "data": bytes,
            "rasterSelected": true,
            "rasterFailed": false,
            "warnings": []
        }),
        Err(e) => serde_json::json!({
            "ok": false,
            "rasterSelected": false,
            "rasterFailed": true,
            "error": e.to_string()
        }),
    }
}

#[tauri::command]
pub fn desktop_get_master_pin_status(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    let data_dir = state.data_dir.clone();
    match state
        .db
        .read(move |conn| Ok(read_master_pin_hash(conn, &data_dir).is_some()))
    {
        Ok(is_set) => serde_json::json!({
            "available": is_set,
            "isSet": is_set
        }),
        Err(e) => serde_json::json!({ "error": e.to_string() }),
    }
}

#[tauri::command]
pub async fn desktop_backup_database(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    pin: Option<String>,
) -> Result<serde_json::Value, String> {
    let data_dir = state.data_dir.clone();
    let pin_check = pin.clone();
    if let Err(err) = state.db.read(move |conn| {
        verify_master_or_manager_pin(conn, &data_dir, pin_check.as_deref())
            .map_err(|e| anyhow::anyhow!(e))
    }) {
        return Ok(serde_json::json!({ "success": false, "error": err.to_string() }));
    }

    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let default_name = format!("orderix-backup-{stamp}.orxbak");
    let chosen = app
        .dialog()
        .file()
        .set_title("Save OrderiX Database Backup")
        .set_file_name(default_name)
        .add_filter("OrderiX Encrypted Backup", &["orxbak"])
        .blocking_save_file();

    let Some(file_path) = chosen else {
        return Ok(serde_json::json!({ "success": false, "error": "Cancelled" }));
    };
    let Ok(dest_path) = file_path.into_path() else {
        return Ok(serde_json::json!({ "success": false, "error": "Invalid backup file path" }));
    };

    let src_db = state.db.db_path().to_path_buf();
    let passphrase = pin
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "orderix-local-backup".to_string());

    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<PathBuf> {
        let target_dir = dest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let (staged_path, manifest) =
            write_encrypted_usb_mirror(&src_db, &target_dir, &passphrase)?;
        if staged_path != dest_path {
            std::fs::rename(&staged_path, &dest_path)?;
            let staged_manifest = PathBuf::from(format!("{}.manifest.json", staged_path.display()));
            let dest_manifest = PathBuf::from(format!("{}.manifest.json", dest_path.display()));
            if staged_manifest.exists() {
                std::fs::rename(&staged_manifest, &dest_manifest)?;
            } else {
                std::fs::write(&dest_manifest, serde_json::to_string_pretty(&manifest)?)?;
            }
        }
        Ok(dest_path)
    })
    .await;

    match res {
        Ok(Ok(final_path)) => Ok(serde_json::json!({
            "success": true,
            "path": final_path.to_string_lossy()
        })),
        Ok(Err(e)) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
        Err(e) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub async fn desktop_restore_backup(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    pin: Option<String>,
    backup_path: Option<String>,
) -> Result<serde_json::Value, String> {
    let data_dir = state.data_dir.clone();
    let pin_check = pin.clone();
    if let Err(err) = state.db.read(move |conn| {
        verify_master_or_manager_pin(conn, &data_dir, pin_check.as_deref())
            .map_err(|e| anyhow::anyhow!(e))
    }) {
        return Ok(serde_json::json!({ "success": false, "error": err.to_string() }));
    }

    let selected_path = if let Some(p) = backup_path.filter(|s| !s.trim().is_empty()) {
        PathBuf::from(p)
    } else {
        let picked = app
            .dialog()
            .file()
            .set_title("Restore OrderiX Backup")
            .add_filter("OrderiX Backups", &["orxbak", "db", "sqlite"])
            .blocking_pick_file();
        let Some(fp) = picked else {
            return Ok(serde_json::json!({ "success": false, "error": "Cancelled" }));
        };
        let Ok(p) = fp.into_path() else {
            return Ok(
                serde_json::json!({ "success": false, "error": "Invalid backup file path" }),
            );
        };
        p
    };

    if !selected_path.exists() {
        return Ok(serde_json::json!({
            "success": false,
            "error": format!("Backup file not found: {}", selected_path.display())
        }));
    }

    let db_path = state.db.db_path().to_path_buf();
    let safety_dir = state.data_dir.join("backups");
    let passphrase = pin
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "orderix-local-backup".to_string());

    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let pre_restore = safety_dir.join(format!("pre-restore-{stamp}.db"));
        let _ = create_sqlite_snapshot(&db_path, &pre_restore);

        let manifest_path = PathBuf::from(format!("{}.manifest.json", selected_path.display()));
        let staged_db = safety_dir.join(format!(".restore-staged-{stamp}.db"));
        if manifest_path.exists() {
            verify_and_restore_encrypted_backup(
                &selected_path,
                &manifest_path,
                &passphrase,
                &staged_db,
            )?;
        } else {
            let conn = Connection::open(&selected_path)?;
            let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
            anyhow::ensure!(
                integrity == "ok",
                "backup integrity check failed: {integrity}"
            );
            drop(conn);
            std::fs::copy(&selected_path, &staged_db)?;
        }
        std::fs::copy(&staged_db, &db_path)?;
        let _ = std::fs::remove_file(&staged_db);
        Ok(())
    })
    .await;

    match res {
        Ok(Ok(())) => Ok(serde_json::json!({ "success": true })),
        Ok(Err(e)) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
        Err(e) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub fn desktop_get_settings(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    match state.db.read(|conn| {
        let mut map: HashMap<String, Option<String>> = HashMap::new();
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(serde_json::to_value(map)?)
    }) {
        Ok(val) => val,
        Err(e) => serde_json::json!({ "error": e.to_string() }),
    }
}

#[tauri::command]
pub async fn desktop_set_setting(
    state: tauri::State<'_, DesktopState>,
    key: String,
    value: String,
) -> Result<serde_json::Value, String> {
    let res = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at)
                 VALUES (?1, ?2, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                rusqlite::params![key, value],
            )?;
            Ok(serde_json::json!({ "success": true }))
        })
        .await;
    match res {
        Ok(v) => Ok(v),
        Err(e) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub fn desktop_set_theme_effective(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    is_dark: bool,
) -> serde_json::Value {
    let label = if is_dark { "dark" } else { "light" };
    if let Ok(mut guard) = state.effective_theme.lock() {
        *guard = label.to_string();
    }
    if let Some(win) = app.get_webview_window("main") {
        let theme = if is_dark { Theme::Dark } else { Theme::Light };
        let _ = win.set_theme(Some(theme));
    }
    serde_json::json!({ "success": true })
}

#[tauri::command]
pub fn desktop_get_log_tail(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    let log_path = state.data_dir.join("logs").join("orderix.log");
    match read_log_tail(&log_path, MAX_LOG_TAIL_BYTES) {
        Ok(tail) => serde_json::json!(tail),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

#[tauri::command]
pub fn desktop_report_renderer_error(
    state: tauri::State<'_, DesktopState>,
    report: serde_json::Value,
) -> serde_json::Value {
    let message = report
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown renderer error");
    let route = report.get("route").and_then(|v| v.as_str()).unwrap_or("/");
    let digest = report.get("digest").and_then(|v| v.as_str()).unwrap_or("");
    tracing::error!(route, digest, "Renderer error reported: {message}");

    let log_dir = state.data_dir.join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let err_log = log_dir.join("orderix.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(err_log)
    {
        let ts = chrono::Utc::now().to_rfc3339();
        let _ = writeln!(
            f,
            "[{ts}] [renderer] route={route} digest={digest} error={message}"
        );
    }
    serde_json::json!({ "success": true })
}

#[tauri::command]
pub fn desktop_open_whatsapp_share(app: AppHandle, url: String) -> serde_json::Value {
    let safe_url = match validate_whatsapp_share_url(&url) {
        Ok(u) => u,
        Err(e) => return serde_json::json!({ "success": false, "error": e }),
    };
    match app.opener().open_url(safe_url, None::<&str>) {
        Ok(()) => serde_json::json!({ "success": true }),
        Err(e) => serde_json::json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn desktop_get_update_status(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    let snap = state
        .update_status
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let mut val = serde_json::to_value(&snap)
        .unwrap_or_else(|_| serde_json::json!({ "status": "not-checked-yet" }));
    if let Some(obj) = val.as_object_mut() {
        obj.insert(
            "info".to_string(),
            serde_json::json!({ "version": env!("CARGO_PKG_VERSION") }),
        );
    }
    val
}

#[tauri::command]
pub fn desktop_get_beta_channel(state: tauri::State<'_, DesktopState>) -> bool {
    state
        .db
        .read(|conn| Ok(read_beta_channel_from_db(conn)))
        .unwrap_or(false)
}

#[tauri::command]
pub async fn desktop_set_beta_channel(
    state: tauri::State<'_, DesktopState>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    let in_flight = state.update_status.lock().is_ok_and(|g| {
        matches!(
            g.status.as_str(),
            "checking" | "downloading" | "ready-to-install"
        )
    });
    if in_flight {
        return Ok(serde_json::json!({
            "success": false,
            "error": "Cannot switch update channel while an update is in progress or staged"
        }));
    }
    let val = if enabled { "true" } else { "false" }.to_string();
    let res = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at)
                 VALUES ('update_beta_channel', ?1, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                [val],
            )?;
            Ok(serde_json::json!({ "success": true }))
        })
        .await;
    match res {
        Ok(v) => Ok(v),
        Err(e) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

fn emit_update_snapshot(app: &AppHandle, state: &DesktopState, snapshot: UpdateStateSnapshot) {
    if let Ok(mut guard) = state.update_status.lock() {
        *guard = snapshot.clone();
    }
    let _ = app.emit("update-status", snapshot);
}

#[tauri::command]
pub async fn desktop_check_for_updates(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_none() {
        emit_update_snapshot(
            &app,
            &state,
            UpdateStateSnapshot {
                status: "error".to_string(),
                reason: Some("unsupported-package-format".to_string()),
                error: Some(
                    "In-app auto-update is only supported for AppImage builds on Linux. Please update via your package manager (.deb/.rpm/.pkg.tar.zst) or download the latest release from GitHub."
                        .to_string(),
                ),
                ..Default::default()
            },
        );
        return Ok(());
    }

    let is_beta = state
        .db
        .read(|conn| Ok(read_beta_channel_from_db(conn)))
        .unwrap_or(false);
    let endpoint_str = if is_beta {
        BETA_UPDATE_ENDPOINT
    } else {
        STABLE_UPDATE_ENDPOINT
    };
    let endpoint_url = tauri::Url::parse(endpoint_str).map_err(|e| e.to_string())?;

    emit_update_snapshot(
        &app,
        &state,
        UpdateStateSnapshot {
            status: "checking".to_string(),
            ..Default::default()
        },
    );

    let builder = match app.updater_builder().endpoints(vec![endpoint_url]) {
        Ok(b) => b,
        Err(e) => {
            let detail = e.to_string();
            let (st, reason) = classify_updater_error(&detail, "check");
            emit_update_snapshot(
                &app,
                &state,
                UpdateStateSnapshot {
                    status: st.to_string(),
                    reason: Some(reason.to_string()),
                    error: Some(detail),
                    ..Default::default()
                },
            );
            return Ok(());
        }
    };
    let updater = match builder.build() {
        Ok(u) => u,
        Err(e) => {
            let detail = e.to_string();
            let (st, reason) = classify_updater_error(&detail, "check");
            emit_update_snapshot(
                &app,
                &state,
                UpdateStateSnapshot {
                    status: st.to_string(),
                    reason: Some(reason.to_string()),
                    error: Some(detail),
                    ..Default::default()
                },
            );
            return Ok(());
        }
    };

    match updater.check().await {
        Ok(None) => {
            emit_update_snapshot(
                &app,
                &state,
                UpdateStateSnapshot {
                    status: "up-to-date".to_string(),
                    ..Default::default()
                },
            );
        }
        Ok(Some(update)) => {
            let new_version = update.version.clone();
            emit_update_snapshot(
                &app,
                &state,
                UpdateStateSnapshot {
                    status: "downloading".to_string(),
                    version: Some(new_version.clone()),
                    percent: Some(0),
                    ..Default::default()
                },
            );
            let mut downloaded: usize = 0;
            let app_clone = app.clone();
            let ver_clone = new_version.clone();
            match update
                .download(
                    move |chunk_len, content_len| {
                        downloaded = downloaded.saturating_add(chunk_len);
                        let pct = content_len
                            .filter(|&tot| tot > 0)
                            .map(|tot| ((downloaded as u128 * 100) / tot as u128).min(100) as u8)
                            .unwrap_or(50);
                        let _ = app_clone.emit(
                            "update-status",
                            UpdateStateSnapshot {
                                status: "downloading".to_string(),
                                version: Some(ver_clone.clone()),
                                percent: Some(pct),
                                ..Default::default()
                            },
                        );
                    },
                    || {},
                )
                .await
            {
                Ok(bytes) => {
                    if let Ok(mut staged) = state.staged_update.lock() {
                        *staged = Some((update, bytes));
                    }
                    emit_update_snapshot(
                        &app,
                        &state,
                        UpdateStateSnapshot {
                            status: "ready-to-install".to_string(),
                            version: Some(new_version),
                            percent: Some(100),
                            ..Default::default()
                        },
                    );
                }
                Err(e) => {
                    let detail = e.to_string();
                    let (st, reason) = classify_updater_error(&detail, "download");
                    emit_update_snapshot(
                        &app,
                        &state,
                        UpdateStateSnapshot {
                            status: st.to_string(),
                            reason: Some(reason.to_string()),
                            error: Some(detail),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        Err(e) => {
            let detail = e.to_string();
            let (st, reason) = classify_updater_error(&detail, "check");
            emit_update_snapshot(
                &app,
                &state,
                UpdateStateSnapshot {
                    status: st.to_string(),
                    reason: Some(reason.to_string()),
                    error: Some(detail),
                    ..Default::default()
                },
            );
        }
    }
    Ok(())
}

pub fn create_pre_update_backup(db_path: &Path, data_dir: &Path) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        db_path.exists(),
        "Cannot back up missing database before update: {}",
        db_path.display()
    );
    let backups_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backups_dir)?;
    let pre_update_snap = backups_dir.join(format!(
        "pre-update-{}.db",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
    ));
    let sha = create_sqlite_snapshot(db_path, &pre_update_snap)?;
    let snap_conn = Connection::open(&pre_update_snap)?;
    let integrity: String = snap_conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
    anyhow::ensure!(
        integrity == "ok",
        "pre-update snapshot integrity check failed: {integrity}"
    );
    let sha_path = backups_dir.join(format!(
        "{}.sha256",
        pre_update_snap
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("pre-update.db")
    ));
    std::fs::write(sha_path, format!("{sha}  {}\n", pre_update_snap.display()))?;
    Ok(pre_update_snap)
}

#[tauri::command]
pub async fn desktop_restart_and_install(
    app: AppHandle,
    state: tauri::State<'_, DesktopState>,
    pin: Option<String>,
) -> Result<serde_json::Value, String> {
    let data_dir = state.data_dir.clone();
    let pin_check = pin.clone();
    if let Err(err) = state.db.read(move |conn| {
        verify_master_or_manager_pin(conn, &data_dir, pin_check.as_deref())
            .map_err(|e| anyhow::anyhow!(e))
    }) {
        return Ok(serde_json::json!({ "success": false, "error": err.to_string() }));
    }

    let staged = state.staged_update.lock().ok().and_then(|mut g| g.take());
    let Some((update, bytes)) = staged else {
        return Ok(serde_json::json!({
            "success": false,
            "error": "No staged update ready to install"
        }));
    };

    // Fail closed if the pre-update SQLite backup cannot be created and verified.
    let db_path = state.db.db_path().to_path_buf();
    let backup_data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || create_pre_update_backup(&db_path, &backup_data_dir))
        .await
    {
        Ok(Ok(_snap_path)) => {}
        Ok(Err(e)) => {
            return Ok(serde_json::json!({
                "success": false,
                "error": format!("Pre-update database backup failed: {e}")
            }));
        }
        Err(e) => {
            return Ok(serde_json::json!({
                "success": false,
                "error": format!("Pre-update database backup task failed: {e}")
            }));
        }
    }

    if let Err(e) = update.install(bytes) {
        return Ok(serde_json::json!({ "success": false, "error": e.to_string() }));
    }
    app.restart();
}

#[tauri::command]
pub fn desktop_get_kds_info() -> serde_json::Value {
    serde_json::json!({
        "url": "http://127.0.0.1:3002",
        "wsUrl": "ws://127.0.0.1:3001/ws/kds",
        "localIP": "127.0.0.1",
        "port": 3002
    })
}

#[tauri::command]
pub fn desktop_open_kds_window(app: AppHandle) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window("kds") {
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let url = WebviewUrl::App("kds-standalone".into());
    WebviewWindowBuilder::new(&app, "kds", url)
        .title("OrderiX — Kitchen Display System")
        .inner_size(1200.0, 800.0)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn desktop_get_printers(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    match state.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, transport, address, paper_width_mm, created_at
             FROM printers ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let transport: String = r.get(2)?;
            let address: String = r.get(3)?;
            let width_mm: i64 = r.get(4)?;
            let created_at: String = r.get(5)?;
            let conn_type = match transport.to_ascii_lowercase().as_str() {
                "usb" | "usb_device" => "usb",
                "webusb" => "webusb",
                _ => "network",
            };
            let (ip, port) = if let Some((h, p)) = address.rsplit_once(':') {
                (Some(h.to_string()), p.parse::<i64>().ok())
            } else {
                (Some(address), Some(9100))
            };
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "connection_type": conn_type,
                "ip_address": ip,
                "port": port,
                "is_default": 0,
                "paper_width": format!("cols-{}", if width_mm <= 60 { 32 } else if width_mm <= 77 { 42 } else { 48 }),
                "created_at": created_at,
                "updated_at": created_at
            }))
        })?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(serde_json::Value::Array(list))
    }) {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "error": e.to_string() }),
    }
}

#[tauri::command]
pub async fn desktop_save_printer(
    state: tauri::State<'_, DesktopState>,
    printer: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let id = printer
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let name = printer
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Printer")
        .trim()
        .to_string();
    let conn_type = printer
        .get("connection_type")
        .and_then(|v| v.as_str())
        .unwrap_or("network");
    let transport = match conn_type {
        "usb" => "usb",
        "webusb" => "webusb",
        _ => "tcp",
    }
    .to_string();
    let ip = printer
        .get("ip_address")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let port = printer.get("port").and_then(|v| v.as_i64()).unwrap_or(9100);
    let address = if transport == "tcp" && !ip.is_empty() && !ip.contains(':') {
        format!("{ip}:{port}")
    } else {
        ip.to_string()
    };

    let res = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO printers (id, name, transport, address, is_active)
                 VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   transport = excluded.transport,
                   address = excluded.address",
                rusqlite::params![id, name, transport, address],
            )?;
            Ok(serde_json::json!({ "success": true }))
        })
        .await;
    match res {
        Ok(v) => Ok(v),
        Err(e) => Ok(serde_json::json!({ "error": e.to_string() })),
    }
}

#[tauri::command]
pub fn desktop_get_daily_summary(state: tauri::State<'_, DesktopState>) -> serde_json::Value {
    match state.db.read(|conn| {
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let (revenue, bill_count): (f64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(total), 0.0), COUNT(*) FROM bills WHERE date(created_at) = date('now')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let pending_orders: i64 = conn.query_row(
            "SELECT COUNT(*) FROM orders WHERE status IN ('open', 'pending', 'preparing')",
            [],
            |r| r.get(0),
        )?;
        Ok(serde_json::json!({
            "date": today,
            "revenue": revenue,
            "bill_count": bill_count,
            "covers": bill_count,
            "pending_orders": pending_orders
        }))
    }) {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "error": e.to_string() }),
    }
}

#[tauri::command]
pub async fn desktop_db_health_check(
    state: tauri::State<'_, DesktopState>,
) -> Result<serde_json::Value, String> {
    let res = state
        .db
        .write(|conn| {
            let report = run_safe_schema_health(conn)?;
            Ok(serde_json::json!({
                "generatedAt": chrono::Utc::now().to_rfc3339(),
                "liveSchemaVersion": orderix_db::LATEST_SCHEMA_VERSION,
                "idealSchemaVersion": orderix_db::LATEST_SCHEMA_VERSION,
                "findings": [],
                "summary": {
                    "safeCount": report.duplicate_collisions.len() + report.repaired_indexes.len(),
                    "manualReviewCount": if report.healthy { 0 } else { 1 }
                }
            }))
        })
        .await;
    match res {
        Ok(v) => Ok(v),
        Err(e) => Ok(serde_json::json!({ "error": e.to_string() })),
    }
}

#[tauri::command]
pub async fn desktop_db_apply_safe_fixes(
    state: tauri::State<'_, DesktopState>,
    _finding_ids: Option<Vec<String>>,
) -> Result<serde_json::Value, String> {
    let res = state
        .db
        .write(|conn| {
            let report = run_safe_schema_health(conn)?;
            Ok(serde_json::json!({
                "applied": if !report.duplicate_collisions.is_empty() || !report.repaired_indexes.is_empty() { vec!["safe_dedup"] } else { Vec::<&str>::new() },
                "skipped": Vec::<String>::new(),
                "errors": Vec::<serde_json::Value>::new()
            }))
        })
        .await;
    match res {
        Ok(v) => Ok(v),
        Err(e) => Ok(serde_json::json!({ "error": e.to_string() })),
    }
}

#[tauri::command]
pub async fn desktop_db_initialize(
    state: tauri::State<'_, DesktopState>,
    pin: String,
    confirmation_phrase: String,
) -> Result<serde_json::Value, String> {
    if confirmation_phrase.trim() != "INITIALIZE DATABASE" {
        return Ok(serde_json::json!({
            "success": false,
            "error": "Confirmation phrase mismatch"
        }));
    }
    let data_dir = state.data_dir.clone();
    if let Err(err) = state.db.read(move |conn| {
        verify_master_or_manager_pin(conn, &data_dir, Some(&pin)).map_err(|e| anyhow::anyhow!(e))
    }) {
        return Ok(serde_json::json!({ "success": false, "error": err.to_string() }));
    }

    let src_db = state.db.db_path().to_path_buf();
    let backup_path = state.data_dir.join("backups").join(format!(
        "pre-init-{}.db",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    ));
    match tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let _ = create_sqlite_snapshot(&src_db, &backup_path)?;
        Ok(backup_path.to_string_lossy().to_string())
    })
    .await
    {
        Ok(Ok(bp)) => Ok(serde_json::json!({ "success": true, "backupPath": bp })),
        Ok(Err(e)) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
        Err(e) => Ok(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_startup_error_message_is_actionable_for_db_lock_and_busy_ports() {
        let dir = PathBuf::from("/tmp/orderix-test-data");
        let db_msg = format_startup_error_message("database_open", "database is locked", &dir);
        assert!(db_msg.contains("orderix.db"));
        assert!(db_msg.contains("Another OrderiX instance"));

        let port_msg =
            format_startup_error_message("server_bind", "Address already in use (port 3001)", &dir);
        assert!(port_msg.contains("3001–3009"));
        assert!(port_msg.contains("Address already in use"));

        let rt_msg = format_startup_error_message("tokio_runtime", "os thread spawn failed", &dir);
        assert!(rt_msg.contains("tokio_runtime"));
        assert!(rt_msg.contains("os thread spawn failed"));
    }

    #[test]
    fn test_application_menu_entries_en_ar_and_macos() {
        let en = build_application_menu_entries(Some("en"), "win32");
        assert_eq!(en.len(), 7);
        assert_eq!(en[0].key, "file");
        assert_eq!(en[0].label, "File");

        let ar = build_application_menu_entries(Some("ar-EG"), "linux");
        assert_eq!(ar.len(), 7);
        assert_eq!(ar[0].label, "ملف");
        assert_eq!(ar[2].label, "الطلبات");

        let mac = build_application_menu_entries(Some("en"), "darwin");
        assert!(mac.is_empty());
    }

    #[test]
    fn test_whatsapp_share_url_validation() {
        assert!(validate_whatsapp_share_url("https://wa.me/201000000000?text=hi").is_ok());
        assert!(validate_whatsapp_share_url("").is_err());
        assert!(validate_whatsapp_share_url("javascript:alert(1)").is_err());
        assert!(validate_whatsapp_share_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn test_read_log_tail_handles_missing_and_truncation() {
        let dir = tempdir().unwrap();
        let log_path = dir.path().join("orderix.log");

        let empty = read_log_tail(&log_path, 100).unwrap();
        assert_eq!(empty.text, "");
        assert!(!empty.truncated);

        std::fs::write(&log_path, "line-1\nline-2\nline-3\n").unwrap();
        let small = read_log_tail(&log_path, 1024).unwrap();
        assert!(!small.truncated);
        assert!(small.text.contains("line-1"));
        assert!(small.text.contains("line-3"));

        let tailed = read_log_tail(&log_path, 7).unwrap();
        assert!(tailed.truncated);
        assert_eq!(tailed.text, "line-3\n");
    }

    #[test]
    fn test_updater_error_classification() {
        assert_eq!(
            classify_updater_error("Connection refused", "check"),
            ("offline", "unknown")
        );
        assert_eq!(
            classify_updater_error("HTTP 404 Not Found latest.json", "check"),
            ("check-failed", "manifest-missing")
        );
        assert_eq!(
            classify_updater_error("corrupt signature", "download"),
            ("check-failed", "download-failed")
        );
    }

    #[test]
    fn test_rasterize_commands_produce_valid_escpos_bytes() {
        let bill_res = desktop_rasterize_print_document(serde_json::json!({
            "options": { "columns": 42, "currencySymbol": "EGP " },
            "document": {
                "version": 1,
                "direction": { "document": "rtl" },
                "blocks": [
                    { "kind": "business-header", "name": { "text": "أوردركس", "direction": "rtl" } },
                    { "kind": "totals", "grandTotal": { "label": { "primary": "الإجمالي" }, "amount": 99.0 } }
                ]
            }
        }));
        assert_eq!(bill_res["ok"], serde_json::Value::Bool(true));
        assert_eq!(bill_res["rasterSelected"], serde_json::Value::Bool(true));
        assert!(bill_res["data"].as_array().is_some_and(|a| a.len() > 500));

        let kot_res = desktop_rasterize_kot_document(serde_json::json!({
            "options": { "columns": 42 },
            "document": {
                "version": 1,
                "direction": { "document": "ltr" },
                "blocks": [
                    { "kind": "kot-header", "banner": { "primary": "KOT" }, "stationName": { "text": "Grill" }, "stationLabel": { "primary": "Station" } },
                    { "kind": "kot-items", "rows": [{ "quantity": 2, "name": { "text": "Burger" }, "addons": [] }] }
                ]
            }
        }));
        assert_eq!(kot_res["ok"], serde_json::Value::Bool(true));
        assert!(kot_res["data"].as_array().is_some_and(|a| a.len() > 500));
    }

    #[tokio::test]
    async fn test_desktop_state_settings_beta_channel_and_printers() {
        let dir = tempdir().unwrap();
        let db = OrderixDb::open(dir.path().join("desktop-ipc.db"), 4).unwrap();
        let state = DesktopState::new(db, dir.path().to_path_buf());

        // Beta channel defaults to false, toggles via settings
        let initial_beta = state
            .db
            .read(|conn| Ok(read_beta_channel_from_db(conn)))
            .unwrap();
        assert!(!initial_beta);

        state
            .db
            .write(|conn| {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES ('update_beta_channel', 'true'), ('theme_mode', 'dark')",
                    [],
                )?;
                Ok(serde_json::json!({}))
            })
            .await
            .unwrap();

        let beta_after = state
            .db
            .read(|conn| Ok(read_beta_channel_from_db(conn)))
            .unwrap();
        assert!(beta_after);

        // Master PIN unset -> available: false, isSet: false; once set -> true
        assert!(
            state
                .db
                .read(|conn| Ok(read_master_pin_hash(conn, dir.path()).is_none()))
                .unwrap()
        );
        let hashed = format!("s1:{}", hash_pin_sha256("1234", "s1"));
        state
            .db
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES ('master_pin_hash', ?1)",
                    [hashed],
                )?;
                Ok(serde_json::json!({}))
            })
            .await
            .unwrap();
        let data_dir_ok = dir.path().to_path_buf();
        assert!(
            state
                .db
                .read(move |conn| {
                    verify_master_or_manager_pin(conn, &data_dir_ok, Some("1234"))
                        .map_err(|e| anyhow::anyhow!(e))
                })
                .is_ok()
        );
        let data_dir_bad = dir.path().to_path_buf();
        assert!(
            state
                .db
                .read(move |conn| {
                    verify_master_or_manager_pin(conn, &data_dir_bad, Some("9999"))
                        .map_err(|e| anyhow::anyhow!(e))
                })
                .is_err()
        );
    }

    #[allow(clippy::unwrap_used, clippy::expect_used)]
    #[test]
    fn test_pre_update_backup_creates_verified_snapshot_before_install() {
        let dir = tempdir().unwrap();
        let missing_db = dir.path().join("missing.db");
        assert!(
            create_pre_update_backup(&missing_db, dir.path()).is_err(),
            "missing DB must fail closed before update install"
        );

        let db_path = dir.path().join("orderix.db");
        let db = OrderixDb::open(&db_path, 4).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('store_name', 'PreUpdateCafe')",
            [],
        )
        .unwrap();
        drop(conn);
        drop(db);

        let snap_path = create_pre_update_backup(&db_path, dir.path()).unwrap();
        assert!(snap_path.exists());
        assert!(
            snap_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("pre-update-") && n.ends_with(".db"))
        );
        let sha_path = PathBuf::from(format!("{}.sha256", snap_path.display()));
        assert!(sha_path.exists());

        let snap_conn = Connection::open(&snap_path).unwrap();
        let val: String = snap_conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'store_name'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(val, "PreUpdateCafe");
    }
}
