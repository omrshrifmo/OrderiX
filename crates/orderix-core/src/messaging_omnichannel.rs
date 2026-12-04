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

    // Handle STOP / إيقاف keyword opt-out immediately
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

    // Marketing messages require explicit PDPL consent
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

    // Enforce OpenWQ hourly cap (transactional alerts bypass marketing cap)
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

    // Automatic failover to local SMS or Domain SMTP when WhatsApp session disconnects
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

    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, attempts, next_retry_ms, status, created_at_ms)
         VALUES (?1, ?2, ?3, 0, ?4, 'PENDING', ?4)",
        rusqlite::params![
            Uuid::new_v4().to_string(),
            ch_name,
            serde_json::json!({ "customer_id": req.customer_id, "body": req.body }).to_string(),
            now_ms
        ],
    )?;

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
