use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    Canary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagerRefundPolicy {
    pub require_manager_pin: bool,
    pub max_cashier_refund_minor: i64,
    pub require_reason_code: bool,
    pub default_bom_disposition: String,
}

impl Default for ManagerRefundPolicy {
    fn default() -> Self {
        Self {
            require_manager_pin: true,
            max_cashier_refund_minor: 0,
            require_reason_code: true,
            default_bom_disposition: "RETURN_TO_STOCK".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrubbedTelemetryEvent {
    pub app_version: String,
    pub channel: UpdateChannel,
    pub event_kind: String,
    pub error_code: String,
    pub component: String,
    pub timestamp_ms: i64,
}

/// Scrubs any accidental PII (emails, phones, tokens) before opt-in crash/print-error telemetry emission.
pub fn build_scrubbed_telemetry(
    channel: UpdateChannel,
    event_kind: &str,
    error_code: &str,
    component: &str,
) -> ScrubbedTelemetryEvent {
    let sanitize = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
            .take(64)
            .collect()
    };
    ScrubbedTelemetryEvent {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        channel,
        event_kind: sanitize(event_kind),
        error_code: sanitize(error_code),
        component: sanitize(component),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelHealthSnapshot {
    pub version: String,
    pub ram_tier: String,
    pub wal_ok: bool,
    pub update_channel: UpdateChannel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsSearchEntry {
    pub key: &'static str,
    pub label_en: &'static str,
    pub label_ar: &'static str,
    pub route: &'static str,
}

pub const SETTINGS_SEARCH_INDEX: &[SettingsSearchEntry] = &[
    SettingsSearchEntry {
        key: "refund_policy",
        label_en: "Manager Refund Policy & PIN Threshold",
        label_ar: "سياسة المرتجعات ورقم المدير",
        route: "/settings/refund-policy",
    },
    SettingsSearchEntry {
        key: "printers",
        label_en: "Printers, Thermal Raster & Cash Drawer",
        label_ar: "الطابعات ودرج الكاشير",
        route: "/settings/printers",
    },
    SettingsSearchEntry {
        key: "fiscal_eta_zatca",
        label_en: "Egypt ETA / KSA ZATCA Fiscalization",
        label_ar: "الفاتورة والإيصال الإلكتروني",
        route: "/settings/fiscal",
    },
    SettingsSearchEntry {
        key: "license_orxlic",
        label_en: "Offline License (.orxlic) & Vertical Packs",
        label_ar: "الترخيص والباقات",
        route: "/settings/license",
    },
    SettingsSearchEntry {
        key: "backup_recovery",
        label_en: "AES-256-GCM Backup & Recovery QR",
        label_ar: "النسخ الاحتياطي المشفر",
        route: "/settings/backup",
    },
    SettingsSearchEntry {
        key: "update_channel",
        label_en: "Canary / Stable Auto-Update Channel",
        label_ar: "قناة التحديثات",
        route: "/settings/updates",
    },
];

pub fn search_settings(query: &str) -> Vec<&'static SettingsSearchEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return SETTINGS_SEARCH_INDEX.iter().collect();
    }
    SETTINGS_SEARCH_INDEX
        .iter()
        .filter(|e| {
            e.key.contains(&q) || e.label_en.to_lowercase().contains(&q) || e.label_ar.contains(&q)
        })
        .collect()
}
