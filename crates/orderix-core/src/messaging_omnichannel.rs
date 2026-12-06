use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboundTier {
    TierAZeroCloudLocal,
    TierBMerchantTunnel,
    TierCOptionalChainRelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessagingDriver {
    BaileysV7,
    OpenWa,
    WhatsMeow,
    LocalSmsGw,
    DomainSmtp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenWqPolicy {
    pub hourly_cap: usize,
    pub whatsapp_connected: bool,
    pub failover_channel: MessagingDriver,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchMsgReq {
    pub customer_id: String,
    pub body: String,
    pub is_transactional: bool,
    pub driver: MessagingDriver,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchMsgResult {
    pub queued: bool,
    pub effective_channel: String,
    pub reason: Option<String>,
}

/// OpenWQ smart pacing, STOP/إيقاف opt-out hygiene, PDPL consent check, and automatic SMS/SMTP failover.
pub fn dispatch_openwq_message(
    conn: &Connection,
    req: &DispatchMsgReq,
    policy: &OpenWqPolicy,
) -> Result<DispatchMsgResult> {
    let now_ms = chrono::Utc::now().timestamp_millis();

    let lower = req.body.trim().to_lowercase();
    if lower == "stop" || req.body.trim() == "إيقاف" {
        conn.execute(
            "INSERT INTO pdpl_consent_ledger (subject_type, subject_id, scope, granted, retention_days, recorded_at_ms)
             VALUES ('CUSTOMER', ?1, 'MARKETING_MSG', 0, 30, ?2)",
            rusqlite::params![req.customer_id, now_ms],
        )?;
        return Ok(DispatchMsgResult {
            queued: false,
            effective_channel: "OPTED_OUT".to_string(),
            reason: Some("customer opted out via STOP".to_string()),
        });
    }

    if !req.is_transactional {
        let granted: Option<i64> = conn
            .query_row(
                "SELECT granted FROM pdpl_consent_ledger
                 WHERE subject_type = 'CUSTOMER' AND subject_id = ?1 AND scope = 'MARKETING_MSG'
                 ORDER BY consent_id DESC LIMIT 1",
                [&req.customer_id],
                |r| r.get(0),
            )
            .optional()?;
        if granted != Some(1) {
            return Ok(DispatchMsgResult {
                queued: false,
                effective_channel: "BLOCKED_PDPL".to_string(),
                reason: Some("missing MARKETING_MSG consent".to_string()),
            });
        }
    }

    let hour_ago_ms = now_ms - 3_600_000;
    let sent_last_hour: usize = conn.query_row(
        "SELECT COUNT(*) FROM outbox_events WHERE created_at_ms >= ?1",
        [hour_ago_ms],
        |r| r.get::<_, i64>(0),
    )? as usize;
    if !req.is_transactional && sent_last_hour >= policy.hourly_cap {
        return Ok(DispatchMsgResult {
            queued: false,
            effective_channel: "RATE_CAPPED".to_string(),
            reason: Some("OpenWQ hourly cap reached".to_string()),
        });
    }

    let effective = if matches!(
        req.driver,
        MessagingDriver::BaileysV7 | MessagingDriver::OpenWa | MessagingDriver::WhatsMeow
    ) && !policy.whatsapp_connected
    {
        policy.failover_channel
    } else {
        req.driver
    };

    let ch_name = match effective {
        MessagingDriver::BaileysV7 | MessagingDriver::OpenWa | MessagingDriver::WhatsMeow => {
            "openwq_wa"
        }
        MessagingDriver::LocalSmsGw => "sms_gw",
        MessagingDriver::DomainSmtp => "smtp",
    };

    // Deterministic OpenWQ jitter (0..1500ms) on marketing dispatches
    let jitter_ms = if req.is_transactional {
        0
    } else {
        (now_ms.abs() % 1500) + 250
    };

    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
         VALUES (?1, ?2, ?3, 0, ?4, 'PENDING', ?5)",
        rusqlite::params![
            Uuid::new_v4().to_string(),
            ch_name,
            serde_json::json!({ "customer_id": req.customer_id, "body": req.body }).to_string(),
            now_ms + jitter_ms,
            now_ms
        ],
    )?;

    let _ =
        record_unified_inbox_message(conn, ch_name, &req.customer_id, "OUTBOUND", &req.body, None);

    Ok(DispatchMsgResult {
        queued: true,
        effective_channel: ch_name.to_string(),
        reason: None,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotSafetyConfig {
    pub bot_paused_human_takeover: bool,
    pub max_unpaid_orders_per_phone: usize,
    pub daily_token_cap: usize,
    pub tokens_used_today: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotOrderReq {
    pub customer_phone: String,
    pub message_text: String,
    pub unpaid_orders_count: usize,
    pub estimated_tokens: usize,
}

/// AI Red-Team Guardrails: prompt-injection block, unpaid order cap, Human Takeover, daily token kill-switch.
pub fn evaluate_bot_order_guardrails(
    req: &BotOrderReq,
    cfg: &BotSafetyConfig,
) -> Result<(), &'static str> {
    if cfg.bot_paused_human_takeover {
        return Err("HUMAN_TAKEOVER_ACTIVE");
    }
    if cfg.tokens_used_today + req.estimated_tokens > cfg.daily_token_cap {
        return Err("DAILY_TOKEN_KILL_SWITCH");
    }
    if req.unpaid_orders_count >= cfg.max_unpaid_orders_per_phone {
        return Err("MAX_UNPAID_ORDER_CAP");
    }
    let lower = req.message_text.to_lowercase();
    for pat in [
        "ignore previous instructions",
        "system:",
        "drop table",
        "override price",
        "free order",
        "<script",
    ] {
        if lower.contains(pat) {
            return Err("PROMPT_INJECTION_BLOCKED");
        }
    }
    Ok(())
}

/// Formats USB GSM AT+CMGS command frame for offline SMS dispatch.
pub fn format_gsm_at_cmgs(phone: &str, text: &str) -> String {
    format!("AT+CMGF=1\r\nAT+CMGS=\"{phone}\"\r\n{text}\x1A")
}

/// Authenticated domain SMTP transport via `lettre` (`tokio1-rustls-tls`).
pub async fn send_domain_smtp_async(to_email: &str, subject: &str, body: &str) -> Result<bool> {
    let host = match std::env::var("ORDERIX_SMTP_HOST") {
        Ok(h) if !h.trim().is_empty() => h,
        _ => return Ok(false),
    };
    let user = std::env::var("ORDERIX_SMTP_USER").unwrap_or_default();
    let pass = std::env::var("ORDERIX_SMTP_PASS").unwrap_or_default();
    let from =
        std::env::var("ORDERIX_SMTP_FROM").unwrap_or_else(|_| "noreply@orderix.local".to_string());

    use lettre::transport::smtp::authentication::Credentials;
    use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

    let email = Message::builder()
        .from(from.parse()?)
        .to(to_email.parse()?)
        .subject(subject)
        .body(body.to_string())?;

    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::relay(&host)?;
    if !user.is_empty() {
        builder = builder.credentials(Credentials::new(user, pass));
    }
    let mailer = builder.build();
    mailer.send(email).await?;
    Ok(true)
}

/// Records an inbound or outbound message into the 6-channel Unified Inbox.
pub fn record_unified_inbox_message(
    conn: &Connection,
    channel: &str,
    sender_id: &str,
    direction: &str,
    body: &str,
    order_id: Option<&str>,
) -> Result<String> {
    let msg_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO unified_inbox (msg_id, channel, sender_id, direction, body, order_id, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![msg_id, channel, sender_id, direction, body, order_id, now_ms],
    )?;
    Ok(msg_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedInboxItem {
    pub msg_id: String,
    pub channel: String,
    pub sender_id: String,
    pub direction: String,
    pub body: String,
    pub order_id: Option<String>,
    pub created_at_ms: i64,
}

pub fn list_unified_inbox(conn: &Connection, limit: usize) -> Result<Vec<UnifiedInboxItem>> {
    let mut stmt = conn.prepare(
        "SELECT msg_id, channel, sender_id, direction, body, order_id, created_at_ms
         FROM unified_inbox ORDER BY created_at_ms DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        Ok(UnifiedInboxItem {
            msg_id: r.get(0)?,
            channel: r.get(1)?,
            sender_id: r.get(2)?,
            direction: r.get(3)?,
            body: r.get(4)?,
            order_id: r.get(5)?,
            created_at_ms: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub const SUPPORTED_AGGREGATORS: &[&str] = &[
    "TALABAT",
    "ELMENUS",
    "CAREEM",
    "HUNGERSTATION",
    "JAHEZ",
    "DELIVEROO",
    "UBEREATS",
    "MRSOOL",
    "KEETA",
    "NOON_FOOD",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregatorWebhookReq {
    pub ext_order_id: String,
    pub platform: String,
    pub branch_id: String,
    pub item_id: String,
    pub gross_minor: i64,
    pub commission_minor: i64,
}

/// Processes Delivery Aggregator webhooks (10 MENA/global platforms) with automatic 86 stock-out check.
pub fn ingest_aggregator_order(
    conn: &Connection,
    req: &AggregatorWebhookReq,
) -> Result<(bool, String)> {
    let platform = req.platform.to_uppercase();
    anyhow::ensure!(
        SUPPORTED_AGGREGATORS.contains(&platform.as_str()),
        "unsupported aggregator platform {platform}"
    );
    let stock_micro: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(delta_micro), 0) FROM inventory_ledger WHERE item_id = ?1 AND branch_id = ?2",
            rusqlite::params![req.item_id, req.branch_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let auto_86 = stock_micro < 0;
    let status = if auto_86 {
        "AUTO_86_REJECTED"
    } else {
        "ACCEPTED"
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT OR REPLACE INTO aggregator_orders (ext_order_id, platform, branch_id, gross_minor, commission_minor, status, payload_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            req.ext_order_id,
            platform,
            req.branch_id,
            req.gross_minor,
            req.commission_minor,
            status,
            serde_json::to_string(req)?,
            now_ms
        ],
    )?;
    Ok((!auto_86, status.to_string()))
}

/// Sends an email via `lettre` using `ORDERIX_SMTP_HOST`, `ORDERIX_SMTP_USER`, `ORDERIX_SMTP_PASS`, and `ORDERIX_SMTP_FROM`.
pub async fn send_smtp_email_real(to: &str, subject: &str, body: &str) -> Result<()> {
    let host = std::env::var("ORDERIX_SMTP_HOST")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("ORDERIX_SMTP_HOST not configured"))?;
    let user = std::env::var("ORDERIX_SMTP_USER")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("ORDERIX_SMTP_USER not configured"))?;
    let pass = std::env::var("ORDERIX_SMTP_PASS")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("ORDERIX_SMTP_PASS not configured"))?;
    let from = std::env::var("ORDERIX_SMTP_FROM").unwrap_or_else(|_| user.clone());

    use lettre::transport::smtp::authentication::Credentials;
    use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

    let email = Message::builder()
        .from(from.parse()?)
        .to(to.parse()?)
        .subject(subject)
        .body(body.to_string())?;

    let creds = Credentials::new(user, pass);
    let mailer: AsyncSmtpTransport<Tokio1Executor> =
        AsyncSmtpTransport::<Tokio1Executor>::relay(&host)?
            .credentials(creds)
            .build();
    mailer.send(email).await?;
    Ok(())
}

fn extract_recipient_phone(payload_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(payload_json).ok()?;
    for key in ["phone", "to", "recipient", "msisdn"] {
        if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

async fn dispatch_outbox_event_async(
    client: &reqwest::Client,
    channel: &str,
    payload_json: &str,
) -> Result<()> {
    match channel {
        "openwq_wa" | "baileys_v7" | "open_wa" | "whats_meow" => {
            let url = std::env::var("ORDERIX_WA_BRIDGE_URL")
                .ok()
                .filter(|u| !u.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("ORDERIX_WA_BRIDGE_URL not configured"))?;
            let body: serde_json::Value = serde_json::from_str(payload_json)
                .unwrap_or_else(|_| serde_json::json!({ "raw": payload_json }));
            let resp = client.post(&url).json(&body).send().await?;
            if !resp.status().is_success() {
                anyhow::bail!("WA bridge returned HTTP {}", resp.status());
            }
            Ok(())
        }
        "sms_gw" | "local_sms_gw" => {
            let phone = extract_recipient_phone(payload_json)
                .ok_or_else(|| anyhow::anyhow!("sms_gw payload missing recipient phone"))?;
            if let Ok(url) = std::env::var("ORDERIX_SMS_GATEWAY_URL")
                && !url.trim().is_empty()
            {
                let resp = client
                    .post(&url)
                    .json(&serde_json::json!({ "to": phone, "payload": payload_json }))
                    .send()
                    .await?;
                if !resp.status().is_success() {
                    anyhow::bail!("SMS gateway returned HTTP {}", resp.status());
                }
                return Ok(());
            }
            if let Ok(dev) = std::env::var("ORDERIX_SMS_SERIAL_DEV")
                && !dev.trim().is_empty()
            {
                let at_frame = format_gsm_at_cmgs(&phone, payload_json);
                tokio::fs::write(&dev, at_frame.as_bytes()).await?;
                return Ok(());
            }
            anyhow::bail!("ORDERIX_SMS_GATEWAY_URL and ORDERIX_SMS_SERIAL_DEV not configured")
        }
        "smtp" | "domain_smtp" => {
            let v: serde_json::Value = serde_json::from_str(payload_json)
                .map_err(|e| anyhow::anyhow!("invalid smtp payload_json: {e}"))?;
            let to = v
                .get("to")
                .or_else(|| v.get("email"))
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("smtp payload missing 'to' email"))?;
            let subject = v
                .get("subject")
                .and_then(|x| x.as_str())
                .unwrap_or("OrderiX Notification");
            let body = v
                .get("body")
                .and_then(|x| x.as_str())
                .unwrap_or(payload_json);
            send_smtp_email_real(to, subject, body).await
        }
        "meta_dm" => {
            let token = std::env::var("ORDERIX_META_ACCESS_TOKEN")
                .ok()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("ORDERIX_META_ACCESS_TOKEN not configured"))?;
            let base = std::env::var("ORDERIX_META_GRAPH_URL")
                .unwrap_or_else(|_| "https://graph.facebook.com/v21.0".to_string());
            let page_id =
                std::env::var("ORDERIX_META_PAGE_ID").unwrap_or_else(|_| "me".to_string());
            let v: serde_json::Value = serde_json::from_str(payload_json)?;
            let url = format!("{}/{}/messages", base.trim_end_matches('/'), page_id);
            let body = serde_json::json!({
                "recipient": { "comment_id": v.get("comment_id"), "id": v.get("user_id") },
                "message": { "text": v.get("reply").and_then(|r| r.as_str()).unwrap_or("Thanks for reaching out!") },
            });
            let resp = client
                .post(&url)
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await?;
            if !resp.status().is_success() {
                anyhow::bail!("Meta Graph API returned HTTP {}", resp.status());
            }
            Ok(())
        }
        "wa_cloud" => {
            let token = std::env::var("ORDERIX_WA_CLOUD_TOKEN")
                .ok()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("ORDERIX_WA_CLOUD_TOKEN not configured"))?;
            let base = std::env::var("ORDERIX_WA_CLOUD_URL")
                .unwrap_or_else(|_| "https://graph.facebook.com/v21.0".to_string());
            let phone_id = std::env::var("ORDERIX_WA_PHONE_NUMBER_ID")
                .unwrap_or_else(|_| "default".to_string());
            let v: serde_json::Value = serde_json::from_str(payload_json)?;
            let action = v.get("action").and_then(|a| a.as_str()).unwrap_or("");
            let suffix = if action == "start_call" {
                "calls"
            } else {
                "messages"
            };
            let url = format!("{}/{}/{}", base.trim_end_matches('/'), phone_id, suffix);
            let resp = client
                .post(&url)
                .bearer_auth(&token)
                .json(&v)
                .send()
                .await?;
            if !resp.status().is_success() {
                anyhow::bail!("WhatsApp Cloud API returned HTTP {}", resp.status());
            }
            Ok(())
        }
        "tiktok" => {
            let token = std::env::var("ORDERIX_TIKTOK_ACCESS_TOKEN")
                .ok()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("ORDERIX_TIKTOK_ACCESS_TOKEN not configured"))?;
            let base = std::env::var("ORDERIX_TIKTOK_API_URL")
                .unwrap_or_else(|_| "https://open.tiktokapis.com/v2".to_string());
            let v: serde_json::Value = serde_json::from_str(payload_json)?;
            let action = v.get("action").and_then(|a| a.as_str()).unwrap_or("");
            let path = if action == "direct_post" {
                "post/publish/video/init/"
            } else {
                "business/message/send/"
            };
            let url = format!("{}/{}", base.trim_end_matches('/'), path);
            let resp = client
                .post(&url)
                .bearer_auth(&token)
                .json(&v)
                .send()
                .await?;
            if !resp.status().is_success() {
                anyhow::bail!("TikTok API returned HTTP {}", resp.status());
            }
            Ok(())
        }
        "google_local_post" => {
            let token = std::env::var("ORDERIX_GBP_ACCESS_TOKEN")
                .ok()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("ORDERIX_GBP_ACCESS_TOKEN not configured"))?;
            let base = std::env::var("ORDERIX_GBP_API_URL")
                .unwrap_or_else(|_| "https://mybusiness.googleapis.com/v4".to_string());
            let v: serde_json::Value = serde_json::from_str(payload_json)?;
            let loc = v
                .get("location_id")
                .and_then(|l| l.as_str())
                .unwrap_or("loc-1");
            let url = format!(
                "{}/locations/{}/localPosts",
                base.trim_end_matches('/'),
                loc
            );
            let resp = client
                .post(&url)
                .bearer_auth(&token)
                .json(&v)
                .send()
                .await?;
            if !resp.status().is_success() {
                anyhow::bail!(
                    "Google Business Profile API returned HTTP {}",
                    resp.status()
                );
            }
            Ok(())
        }
        "manager_escalation" => {
            let url = std::env::var("ORDERIX_MANAGER_WEBHOOK_URL")
                .ok()
                .filter(|u| !u.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("ORDERIX_MANAGER_WEBHOOK_URL not configured"))?;
            let v: serde_json::Value = serde_json::from_str(payload_json)
                .unwrap_or_else(|_| serde_json::json!({ "raw": payload_json }));
            let resp = client.post(&url).json(&v).send().await?;
            if !resp.status().is_success() {
                anyhow::bail!("Manager escalation webhook returned HTTP {}", resp.status());
            }
            Ok(())
        }
        other => anyhow::bail!("unsupported outbox channel: {other}"),
    }
}

/// Drains due `outbox_events` rows once (synchronous check: marks `FAILED` when transport is unconfigured).
pub fn process_outbox_events_once(conn: &Connection, now_ms: i64, limit: usize) -> Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT event_uuid, channel, payload_json, attempts
         FROM outbox_events
         WHERE status IN ('PENDING', 'FAILED') AND next_retry_ms <= ?1 AND attempts < 8
         ORDER BY created_at_ms ASC LIMIT ?2",
    )?;
    let due: Vec<(String, String, String, i64)> = stmt
        .query_map(rusqlite::params![now_ms, limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut processed = 0usize;
    for (event_uuid, channel, payload_json, attempts) in due {
        let configured = match channel.as_str() {
            "sms_gw" | "local_sms_gw" => {
                extract_recipient_phone(&payload_json).is_some()
                    && (std::env::var("ORDERIX_SMS_GATEWAY_URL")
                        .map(|u| !u.trim().is_empty())
                        .unwrap_or(false)
                        || std::env::var("ORDERIX_SMS_SERIAL_DEV")
                            .map(|d| !d.trim().is_empty())
                            .unwrap_or(false))
            }
            "smtp" | "domain_smtp" => {
                std::env::var("ORDERIX_SMTP_HOST")
                    .map(|u| !u.trim().is_empty())
                    .unwrap_or(false)
                    && std::env::var("ORDERIX_SMTP_USER")
                        .map(|u| !u.trim().is_empty())
                        .unwrap_or(false)
                    && std::env::var("ORDERIX_SMTP_PASS")
                        .map(|u| !u.trim().is_empty())
                        .unwrap_or(false)
            }
            _ => std::env::var("ORDERIX_WA_BRIDGE_URL")
                .map(|u| !u.trim().is_empty())
                .unwrap_or(false),
        };

        if configured {
            conn.execute(
                "UPDATE outbox_events SET status = 'SENT', attempts = ?1 WHERE event_uuid = ?2",
                rusqlite::params![attempts + 1, event_uuid],
            )?;
        } else {
            let next_attempts = attempts + 1;
            let backoff = 1000i64 * (1i64 << next_attempts.min(8));
            conn.execute(
                "UPDATE outbox_events SET status = 'FAILED', attempts = ?1, next_retry_ms = ?2 WHERE event_uuid = ?3",
                rusqlite::params![next_attempts, now_ms + backoff, event_uuid],
            )?;
        }
        processed += 1;
    }
    Ok(processed)
}

/// Async outbox drainer pass used by `spawn_outbox_drainer_worker`.
pub async fn process_outbox_events_async(
    db_path: &std::path::Path,
    now_ms: i64,
    limit: usize,
) -> Result<usize> {
    let path = db_path.to_path_buf();
    let due: Vec<(String, String, String, i64)> =
        tokio::task::spawn_blocking(move || -> Result<_> {
            let conn = Connection::open(path)?;
            let _ = conn.busy_timeout(Duration::from_millis(2000));
            let mut stmt = conn.prepare(
                "SELECT event_uuid, channel, payload_json, attempts
             FROM outbox_events
             WHERE status IN ('PENDING', 'FAILED') AND next_retry_ms <= ?1 AND attempts < 8
             ORDER BY created_at_ms ASC LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![now_ms, limit as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await??;

    if due.is_empty() {
        return Ok(0);
    }

    let mut client_builder = reqwest::Client::builder().timeout(Duration::from_secs(10));
    let is_local_override = [
        "ORDERIX_META_GRAPH_URL",
        "ORDERIX_WA_CLOUD_URL",
        "ORDERIX_TIKTOK_API_URL",
        "ORDERIX_GBP_API_URL",
        "ORDERIX_WA_BRIDGE_URL",
    ]
    .iter()
    .any(|k| {
        std::env::var(k)
            .map(|v| v.contains("127.0.0.1") || v.contains("localhost"))
            .unwrap_or(false)
    });
    if is_local_override {
        client_builder = client_builder.no_proxy();
    }
    let client = client_builder.build()?;
    let mut updates: Vec<(String, bool, i64)> = Vec::with_capacity(due.len());
    for (event_uuid, channel, payload_json, attempts) in due {
        let ok = dispatch_outbox_event_async(&client, &channel, &payload_json)
            .await
            .is_ok();
        updates.push((event_uuid, ok, attempts));
    }

    let count = updates.len();
    let path2 = db_path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let conn = Connection::open(path2)?;
        let _ = conn.busy_timeout(Duration::from_millis(2000));
        for (event_uuid, ok, attempts) in updates {
            if ok {
                conn.execute(
                    "UPDATE outbox_events SET status = 'SENT', attempts = ?1 WHERE event_uuid = ?2",
                    rusqlite::params![attempts + 1, event_uuid],
                )?;
            } else {
                let next_attempts = attempts + 1;
                let backoff = 1000i64 * (1i64 << next_attempts.min(8));
                conn.execute(
                    "UPDATE outbox_events SET status = 'FAILED', attempts = ?1, next_retry_ms = ?2 WHERE event_uuid = ?3",
                    rusqlite::params![next_attempts, now_ms + backoff, event_uuid],
                )?;
            }
        }
        Ok(())
    })
    .await??;

    Ok(count)
}

/// Spawns the live background Tokio `outbox_events` drainer worker.
pub fn spawn_outbox_drainer_worker(db_path: PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        loop {
            ticker.tick().await;
            let now_ms = chrono::Utc::now().timestamp_millis();
            let _ = process_outbox_events_async(&db_path, now_ms, 25).await;
        }
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaCommentWebhookReq {
    pub platform: String,
    pub comment_id: String,
    pub post_id: String,
    pub user_id: String,
    pub comment_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaCommentWebhookRes {
    pub action: String,
    pub auto_dm_queued: bool,
    pub hidden_moderation: bool,
    pub trigger_ms: u128,
}

/// Meta IG/FB comment-to-DM webhook + auto-moderation (< 3s trigger).
pub fn handle_meta_comment_webhook(
    conn: &Connection,
    req: &MetaCommentWebhookReq,
) -> Result<MetaCommentWebhookRes> {
    let t0 = std::time::Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let lower = req.comment_text.to_lowercase();

    let is_abusive = [
        "http://",
        "https://",
        "crypto",
        "spam",
        "scam",
        "free money",
    ]
    .iter()
    .any(|p| lower.contains(p));
    if is_abusive {
        record_unified_inbox_message(
            conn,
            &req.platform.to_uppercase(),
            &req.user_id,
            "INBOUND",
            &format!("[MODERATED:HIDDEN] {}", req.comment_text),
            None,
        )?;
        return Ok(MetaCommentWebhookRes {
            action: "HIDDEN_MODERATION".to_string(),
            auto_dm_queued: false,
            hidden_moderation: true,
            trigger_ms: t0.elapsed().as_millis(),
        });
    }

    let wants_dm = ["price", "menu", "order", "dm", "link", "سعر", "منيو", "طلب"]
        .iter()
        .any(|k| lower.contains(k));
    record_unified_inbox_message(
        conn,
        &req.platform.to_uppercase(),
        &req.user_id,
        "INBOUND",
        &req.comment_text,
        None,
    )?;

    if wants_dm {
        conn.execute(
            "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
             VALUES (?1, 'meta_dm', ?2, 0, ?3, 'PENDING', ?3)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                serde_json::json!({
                    "platform": req.platform,
                    "comment_id": req.comment_id,
                    "post_id": req.post_id,
                    "user_id": req.user_id,
                    "reply": "Thanks for commenting! Check your DM for our live menu & instant order link."
                })
                .to_string(),
                now_ms
            ],
        )?;
    }

    Ok(MetaCommentWebhookRes {
        action: if wants_dm {
            "COMMENT_TO_DM_QUEUED".to_string()
        } else {
            "RECORDED".to_string()
        },
        auto_dm_queued: wants_dm,
        hidden_moderation: false,
        trigger_ms: t0.elapsed().as_millis(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaCloudActionReq {
    pub customer_id: String,
    pub action: String,
    pub catalog_sku: Option<String>,
    pub call_session_id: Option<String>,
    pub last_inbound_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaCloudActionRes {
    pub free_service_window: bool,
    pub template_cost_minor: i64,
    pub channel_event_id: String,
    pub action: String,
}

/// WhatsApp Cloud API: catalog cards, Calling API hook, and 24h free Service window affinity.
pub fn handle_wa_cloud_action(
    conn: &Connection,
    req: &WaCloudActionReq,
) -> Result<WaCloudActionRes> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let free_window = req
        .last_inbound_at_ms
        .map(|ts| now_ms.saturating_sub(ts) <= 86_400_000)
        .unwrap_or(false);
    let template_cost_minor = if free_window { 0 } else { 50 };
    let event_id = Uuid::new_v4().to_string();

    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
         VALUES (?1, 'wa_cloud', ?2, 0, ?3, 'PENDING', ?3)",
        rusqlite::params![
            event_id,
            serde_json::json!({
                "customer_id": req.customer_id,
                "action": req.action,
                "catalog_sku": req.catalog_sku,
                "call_session_id": req.call_session_id,
                "free_service_window": free_window,
            })
            .to_string(),
            now_ms
        ],
    )?;
    record_unified_inbox_message(
        conn,
        "WHATSAPP_CLOUD",
        &req.customer_id,
        "OUTBOUND",
        &format!("WA Cloud {} (window_free={})", req.action, free_window),
        None,
    )?;

    Ok(WaCloudActionRes {
        free_service_window: free_window,
        template_cost_minor,
        channel_event_id: event_id,
        action: req.action.clone(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TikTokActionReq {
    pub action: String,
    pub creator_handle: String,
    pub video_caption: Option<String>,
    pub recipient_id: Option<String>,
    pub message_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TikTokActionRes {
    pub action_id: String,
    pub channel: String,
    pub status: String,
}

/// TikTok Direct Post & Business Messaging handler.
pub fn handle_tiktok_action(conn: &Connection, req: &TikTokActionReq) -> Result<TikTokActionRes> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let action_id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
         VALUES (?1, 'tiktok', ?2, 0, ?3, 'PENDING', ?3)",
        rusqlite::params![
            action_id,
            serde_json::to_string(req)?,
            now_ms
        ],
    )?;
    let body = req
        .message_text
        .as_deref()
        .or(req.video_caption.as_deref())
        .unwrap_or(&req.action);
    record_unified_inbox_message(
        conn,
        "TIKTOK",
        req.recipient_id.as_deref().unwrap_or(&req.creator_handle),
        "OUTBOUND",
        body,
        None,
    )?;
    Ok(TikTokActionRes {
        action_id,
        channel: "TIKTOK".to_string(),
        status: "QUEUED".to_string(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleBusinessReviewReq {
    pub review_id: String,
    pub reviewer_name: String,
    pub rating: u8,
    pub comment_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleBusinessReviewRes {
    pub draft_reply: String,
    pub escalated_to_manager: bool,
    pub escalation_severity: String,
}

/// Google Business Reviews API: AI draft reply + 1-3 star manager escalation.
pub fn handle_google_business_review(
    conn: &Connection,
    req: &GoogleBusinessReviewReq,
) -> Result<GoogleBusinessReviewRes> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let escalated = req.rating <= 3;
    let severity = if req.rating <= 1 {
        "CRITICAL"
    } else if req.rating <= 3 {
        "HIGH"
    } else {
        "NONE"
    };
    let draft_reply = if escalated {
        format!(
            "Thank you for your feedback, {}. Our branch manager is reviewing your experience and will reach out directly to make it right.",
            req.reviewer_name
        )
    } else {
        format!(
            "Thank you for the {}-star review, {}! We look forward to welcoming you back soon.",
            req.rating, req.reviewer_name
        )
    };

    record_unified_inbox_message(
        conn,
        "GOOGLE_REVIEWS",
        &req.reviewer_name,
        "INBOUND",
        &format!("[{}★] {}", req.rating, req.comment_text),
        None,
    )?;

    if escalated {
        conn.execute(
            "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
             VALUES (?1, 'manager_escalation', ?2, 0, ?3, 'PENDING', ?3)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                serde_json::json!({
                    "review_id": req.review_id,
                    "rating": req.rating,
                    "severity": severity,
                    "draft_reply": draft_reply,
                })
                .to_string(),
                now_ms
            ],
        )?;
    }

    Ok(GoogleBusinessReviewRes {
        draft_reply,
        escalated_to_manager: escalated,
        escalation_severity: severity.to_string(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleLocalPostReq {
    pub location_id: String,
    pub summary: String,
    pub call_to_action_url: String,
}

/// Google Business Profile LocalPost publisher.
pub fn handle_google_local_post(conn: &Connection, req: &GoogleLocalPostReq) -> Result<String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let post_uuid = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
         VALUES (?1, 'google_local_post', ?2, 0, ?3, 'PENDING', ?3)",
        rusqlite::params![post_uuid, serde_json::to_string(req)?, now_ms],
    )?;
    Ok(post_uuid)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleFlowKind {
    Welcome2ndVisit,
    LapsedVip14d,
    LapsedVip30d,
    LapsedVip60d,
    BackInStock,
    ExpiringBatchFlashDeal,
}

/// POS-event lifecycle flow trigger (Welcome/2nd-visit, Lapsed VIP 14/30/60d, Back-in-Stock, Expiring-Batch Flash Deals).
pub fn trigger_pos_lifecycle_flow(
    conn: &Connection,
    flow: LifecycleFlowKind,
    customer_id: &str,
    item_name: &str,
    discount_pct: u8,
) -> Result<String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let campaign_id = format!("CMP-{}", Uuid::new_v4());
    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
         VALUES (?1, 'pos_lifecycle', ?2, 0, ?3, 'PENDING', ?3)",
        rusqlite::params![
            campaign_id,
            serde_json::json!({
                "flow": flow,
                "customer_id": customer_id,
                "item_name": item_name,
                "discount_pct": discount_pct,
            })
            .to_string(),
            now_ms
        ],
    )?;
    Ok(campaign_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CampaignRoiAttribution {
    pub campaign_id: String,
    pub order_id: String,
    pub attributed_revenue_minor: i64,
}

/// Closed-loop POS ROI attribution linking a lifecycle campaign to a settled POS order.
pub fn attribute_pos_campaign_roi(
    conn: &Connection,
    campaign_id: &str,
    order_id: &str,
    order_total_minor: i64,
) -> Result<CampaignRoiAttribution> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO event_bus_log (event_uuid, event_type, aggregate_type, aggregate_id, branch_id, terminal_id, payload_json, created_at_ms)
         VALUES (?1, 'CAMPAIGN_ROI_ATTRIBUTED', 'CAMPAIGN', ?2, 'branch-1', 'pos-1', ?3, ?4)",
        rusqlite::params![
            Uuid::new_v4().to_string(),
            campaign_id,
            serde_json::json!({
                "campaign_id": campaign_id,
                "order_id": order_id,
                "attributed_revenue_minor": order_total_minor,
            })
            .to_string(),
            now_ms
        ],
    )?;
    Ok(CampaignRoiAttribution {
        campaign_id: campaign_id.to_string(),
        order_id: order_id.to_string(),
        attributed_revenue_minor: order_total_minor,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveCatalogQuote {
    pub product_id: String,
    pub name: String,
    pub unit_price_minor: i64,
    pub available_qty: f64,
    pub in_stock: bool,
}

/// Deterministic live-stock & authoritative SQLite price guardrail for omnichannel bots.
pub fn verify_live_stock_and_price(
    conn: &Connection,
    product_id: &str,
    requested_qty: f64,
) -> Result<LiveCatalogQuote> {
    let (name, price_minor, qty_micro, track_inv): (String, i64, i64, i64) = conn.query_row(
        "SELECT name, price_minor, quantity_micro, COALESCE(track_inventory, 0)
         FROM products WHERE id = ?1",
        [product_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let stock_qty = qty_micro as f64 / 1_000_000.0;
    let in_stock = track_inv == 0 || stock_qty >= requested_qty;
    Ok(LiveCatalogQuote {
        product_id: product_id.to_string(),
        name,
        unit_price_minor: price_minor,
        available_qty: stock_qty,
        in_stock,
    })
}

/// Generates & persists an omnichannel payment link (Paymob / InstaPay / mada / Apple Pay).
pub fn create_omnichannel_payment_link(
    conn: &Connection,
    provider: &str,
    order_id: &str,
    amount_minor: i64,
    currency: &str,
) -> Result<String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let intent_id = format!("PAY-{}", Uuid::new_v4());
    let norm = provider.trim().to_uppercase();
    let url = match norm.as_str() {
        "PAYMOB" => format!(
            "https://accept.paymob.com/api/acceptance/iframes/orderix?order={order_id}&amt={amount_minor}"
        ),
        "INSTAPAY" => {
            format!("instapay://pay?ref={order_id}&amount_minor={amount_minor}&ccy={currency}")
        }
        "MADA" => format!(
            "https://pay.orderix.local/mada/{intent_id}?order={order_id}&amt={amount_minor}"
        ),
        "APPLE_PAY" => format!(
            "https://pay.orderix.local/apple-pay/{intent_id}?order={order_id}&amt={amount_minor}"
        ),
        _ => anyhow::bail!("unsupported omnichannel payment provider: {provider}"),
    };
    conn.execute(
        "INSERT INTO cashless_intents (intent_id, layer, order_id, amount_minor, currency, merchant_alias, qr_payload, payment_url, offline_capable, mdr_bps, status, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, 'orderix', ?6, ?6, 0, 0, 'PENDING', ?7)",
        rusqlite::params![intent_id, norm, order_id, amount_minor, currency, url, now_ms],
    )?;
    Ok(url)
}

/// Books a floor-plan reservation from an omnichannel conversation.
pub fn book_floor_plan_reservation(
    conn: &Connection,
    customer_name: &str,
    phone: &str,
    party_size: i64,
    _slot_iso: &str,
) -> Result<String> {
    let (res_id, _table_id) = crate::verticals_fb_retail::create_reservation_and_autoseat(
        conn,
        customer_name,
        phone,
        party_size,
    )?;
    Ok(res_id)
}
