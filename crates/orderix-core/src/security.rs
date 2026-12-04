use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::process::{Child, Command};

#[derive(Clone)]
pub struct IpRateLimiter {
    window: Duration,
    max_requests: usize,
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl IpRateLimiter {
    pub fn new(window: Duration, max_requests: usize) -> Self {
        Self {
            window,
            max_requests,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn allow(&self, ip: &str) -> bool {
        let now = Instant::now();
        let Ok(mut guard) = self.buckets.lock() else {
            return false;
        };
        let q = guard.entry(ip.to_string()).or_default();
        while let Some(&front) = q.front() {
            if now.duration_since(front) > self.window {
                q.pop_front();
            } else {
                break;
            }
        }
        if q.len() >= self.max_requests {
            return false;
        }
        q.push_back(now);
        true
    }
}

/// Validates outbound webhook/relay URLs against SSRF (blocks loopback/metadata/link-local unless explicit LAN allowlist).
pub fn validate_outbound_url(raw_url: &str, offline_mode: bool) -> Result<reqwest::Url> {
    anyhow::ensure!(
        !offline_mode,
        "outbound connections blocked by Offline Mode"
    );
    let parsed = reqwest::Url::parse(raw_url.trim()).context("invalid URL")?;
    let scheme = parsed.scheme();
    anyhow::ensure!(
        scheme == "https" || scheme == "http",
        "unsupported URL scheme: {scheme}"
    );
    let host = parsed.host_str().context("URL missing host")?;
    if host.eq_ignore_ascii_case("localhost") || host == "169.254.169.254" {
        anyhow::bail!("blocked SSRF host: {host}");
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let blocked = match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_link_local() || v4.is_unspecified(),
            IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
        };
        anyhow::ensure!(!blocked, "blocked SSRF IP target: {ip}");
    }
    Ok(parsed)
}

/// Strict magic-byte MIME validation for uploaded receipt logos & product images (PNG/JPEG/WebP only).
pub fn validate_image_magic(bytes: &[u8]) -> Result<&'static str> {
    if bytes.len() < 12 {
        anyhow::bail!("file too small to be a valid image");
    }
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Ok("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok("image/jpeg");
    }
    if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Ok("image/webp");
    }
    anyhow::bail!("unsupported or mismatched image magic bytes; only PNG, JPEG, and WebP allowed")
}

/// Spawns `cloudflared` Protected Quick Tunnel using parameterized args (never shell interpolation, no SSE).
pub fn spawn_protected_quick_tunnel(local_port: u16, allowed_mail: &str) -> Result<Child> {
    let local_url = format!("http://127.0.0.1:{local_port}");
    let mut args = vec![
        "tunnel".to_string(),
        "--no-autoupdate".to_string(),
        "--protocol".to_string(),
        "http2".to_string(),
        "--url".to_string(),
        local_url,
    ];
    if !allowed_mail.trim().is_empty() {
        args.push("--allowed-mail".to_string());
        args.push(allowed_mail.trim().to_string());
    }
    let child = Command::new("cloudflared")
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed spawning cloudflared quick tunnel")?;
    Ok(child)
}

/// Dispatches the active Cloudflare Quick Tunnel URL to the configured Owner WhatsApp number via local API.
pub async fn notify_owner_tunnel_link(
    api_port: u16,
    owner_whatsapp: &str,
    public_url: &str,
) -> Result<()> {
    let phone = owner_whatsapp.trim();
    if phone.is_empty() || public_url.trim().is_empty() {
        return Ok(());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let body = serde_json::json!({
        "phone": phone,
        "message": format!("OrderiX Protected Remote Access is online: {}/customer-app", public_url.trim_end_matches('/')),
    });
    let _ = client
        .post(format!("http://127.0.0.1:{api_port}/api/whatsapp/send"))
        .json(&body)
        .send()
        .await;
    Ok(())
}

/// Spawns `cloudflared` Protected Quick Tunnel and automatically dispatches detected `trycloudflare.com`
/// URLs to the configured Owner WhatsApp number on start and reconnect.
pub fn spawn_protected_quick_tunnel_with_owner_notify(
    local_port: u16,
    allowed_mail: &str,
    owner_whatsapp: Option<String>,
    api_port: u16,
) -> Result<Child> {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let mut child = spawn_protected_quick_tunnel(local_port, allowed_mail)?;
    if let Some(phone) = owner_whatsapp.filter(|p| !p.trim().is_empty())
        && let Some(stderr) = child.stderr.take()
    {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(start) = line.find("https://") {
                    let candidate: String = line[start..]
                        .chars()
                        .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
                        .collect();
                    if candidate.contains(".trycloudflare.com") {
                        let _ = notify_owner_tunnel_link(api_port, &phone, &candidate).await;
                        break;
                    }
                }
            }
        });
    }
    Ok(child)
}

/// Lazy-loads the isolated WhatsApp Baileys sidecar ONLY when WhatsApp is enabled (0 MB idle RAM when disabled).
pub fn spawn_whatsapp_sidecar(sidecar_bin: &str, api_port: u16, data_dir: &str) -> Result<Child> {
    let child = Command::new(sidecar_bin)
        .args([
            "--api-url",
            &format!("http://127.0.0.1:{api_port}"),
            "--auth-dir",
            data_dir,
            "--connect",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("failed spawning WhatsApp sidecar {sidecar_bin}"))?;
    Ok(child)
}

/// Resolves the Tauri-bundled `orderix-api-worker` sidecar binary next to the current executable,
/// falling back to `orderix-api-worker` on `PATH`.
pub fn resolve_api_worker_bin() -> String {
    let bin_name = if cfg!(windows) {
        "orderix-api-worker.exe"
    } else {
        "orderix-api-worker"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(bin_name);
        if candidate.exists() {
            return candidate.to_string_lossy().into_owned();
        }
    }
    bin_name.to_string()
}

fn api_worker_slot() -> &'static std::sync::Mutex<Option<Child>> {
    use std::sync::{Mutex, OnceLock};
    static SLOT: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn api_worker_shutdown() -> &'static std::sync::atomic::AtomicBool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SHUTDOWN: AtomicBool = AtomicBool::new(false);
    let _ = Ordering::SeqCst;
    &SHUTDOWN
}

/// Starts the isolated `orderix-api-worker` sidecar with `ORDERIX_DB_PATH` and auto-restarts on unexpected exit.
pub fn start_api_worker_supervisor(db_path: &std::path::Path) {
    use std::sync::atomic::Ordering;
    api_worker_shutdown().store(false, Ordering::SeqCst);
    let db_str = db_path.to_string_lossy().into_owned();
    let port = std::env::var("ORDERIX_INTERNAL_API_PORT").unwrap_or_else(|_| "3011".to_string());

    tokio::spawn(async move {
        let bin = resolve_api_worker_bin();
        loop {
            if api_worker_shutdown().load(Ordering::SeqCst) {
                break;
            }
            let spawned = Command::new(&bin)
                .env("ORDERIX_DB_PATH", &db_str)
                .env("ORDERIX_INTERNAL_API_PORT", &port)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn();

            match spawned {
                Ok(child) => {
                    if let Ok(mut guard) = api_worker_slot().lock() {
                        *guard = Some(child);
                    }
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        if api_worker_shutdown().load(Ordering::SeqCst) {
                            stop_api_worker();
                            return;
                        }
                        let exited = api_worker_slot()
                            .lock()
                            .ok()
                            .and_then(|mut g| {
                                g.as_mut()
                                    .and_then(|c| c.try_wait().ok().flatten())
                                    .map(|_| true)
                            })
                            .unwrap_or(false);
                        if exited {
                            if let Ok(mut guard) = api_worker_slot().lock() {
                                *guard = None;
                            }
                            break;
                        }
                    }
                }
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}

/// Stops the `orderix-api-worker` sidecar cleanly on application exit.
pub fn stop_api_worker() {
    use std::sync::atomic::Ordering;
    api_worker_shutdown().store(true, Ordering::SeqCst);
    if let Ok(mut guard) = api_worker_slot().lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.start_kill();
    }
}

/// Resolves the Tauri-bundled `orderix-wa-worker` sidecar binary next to the current executable,
/// falling back to `orderix-wa-worker` on `PATH`.
pub fn resolve_whatsapp_sidecar_bin() -> String {
    let bin_name = if cfg!(windows) {
        "orderix-wa-worker.exe"
    } else {
        "orderix-wa-worker"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(bin_name);
        if candidate.exists() {
            return candidate.to_string_lossy().into_owned();
        }
    }
    bin_name.to_string()
}

/// Manages lazy-start and isolated auto-restart for the WhatsApp sidecar.
/// Consumes 0 MB RAM when disabled; spawns and supervises only when enabled.
pub fn sync_whatsapp_sidecar(
    enabled: bool,
    wa_enabled_flag: std::sync::Arc<tokio::sync::RwLock<bool>>,
    api_port: u16,
    data_dir: String,
) {
    use std::sync::{Mutex, OnceLock};
    static CHILD: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
    let slot = CHILD.get_or_init(|| Mutex::new(None));

    if !enabled {
        if let Ok(mut guard) = slot.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.start_kill();
        }
        return;
    }

    if let Ok(guard) = slot.lock()
        && guard.is_some()
    {
        return;
    }

    tokio::spawn(async move {
        let bin = resolve_whatsapp_sidecar_bin();
        loop {
            if !*wa_enabled_flag.read().await {
                break;
            }
            match spawn_whatsapp_sidecar(&bin, api_port, &data_dir) {
                Ok(child) => {
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(child);
                    }
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        if !*wa_enabled_flag.read().await {
                            if let Ok(mut guard) = slot.lock()
                                && let Some(mut c) = guard.take()
                            {
                                let _ = c.start_kill();
                            }
                            return;
                        }
                        let exited = slot
                            .lock()
                            .ok()
                            .and_then(|mut g| {
                                g.as_mut()
                                    .and_then(|c| c.try_wait().ok().flatten())
                                    .map(|_| true)
                            })
                            .unwrap_or(false);
                        if exited {
                            if let Ok(mut guard) = slot.lock() {
                                *guard = None;
                            }
                            break;
                        }
                    }
                }
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    });
}
