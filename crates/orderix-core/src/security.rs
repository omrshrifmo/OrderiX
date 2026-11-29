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
    anyhow::ensure!(!offline_mode, "outbound connections blocked by Offline Mode");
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

/// Lazy-loads the isolated WhatsApp Baileys sidecar ONLY when WhatsApp is enabled (0 MB idle RAM when disabled).
pub fn spawn_whatsapp_sidecar(sidecar_bin: &str, api_port: u16, data_dir: &str) -> Result<Child> {
    let child = Command::new(sidecar_bin)
        .args([
            "--api-url",
            &format!("http://127.0.0.1:{api_port}"),
            "--auth-dir",
            data_dir,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("failed spawning WhatsApp sidecar {sidecar_bin}"))?;
    Ok(child)
}
