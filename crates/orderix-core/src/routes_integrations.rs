use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{delete, get, post};
use chrono::Utc;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounting_statutory::ensure_statutory_config_tables;
use crate::backup::{create_sqlite_snapshot, write_encrypted_usb_mirror};
use crate::db::OrderixDb;
use crate::schema_health::{detect_duplicates_readonly, run_safe_schema_health};
use crate::security::validate_outbound_url;
use crate::server::AppState;

pub const W2B_MIGRATION_SQL: &str =
    include_str!("../../orderix-db/migrations/605_w2b_finance_hr_integrations.sql");

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.1)
    }
}

impl std::error::Error for ApiError {}

pub(crate) fn map_write_err(err: anyhow::Error) -> (StatusCode, Json<Value>) {
    if let Some(api) = err.downcast_ref::<ApiError>() {
        return (api.0, Json(json!({ "error": api.1 })));
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": err.to_string() })),
    )
}

pub(crate) async fn db_read<T, F>(db: &OrderixDb, f: F) -> anyhow::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Connection) -> anyhow::Result<T> + Send + 'static,
{
    let db = db.clone();
    tokio::task::spawn_blocking(move || db.read(f)).await?
}

pub fn ensure_w2b_tables(conn: &Connection) -> anyhow::Result<()> {
    let already: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='support_ticket_outbox'",
        [],
        |r| r.get(0),
    )?;
    if already == 0 {
        conn.execute_batch(W2B_MIGRATION_SQL)?;
    }
    ensure_statutory_config_tables(conn)?;
    Ok(())
}

pub fn ensure_w2b_ready(db: &OrderixDb) -> anyhow::Result<()> {
    let has_all = db.read(|conn| {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type='table' AND name IN ('support_ticket_outbox', 'statutory_payroll_configs', 'finance_movements')",
            [],
            |r| r.get(0),
        )?;
        Ok(count == 3)
    })?;
    if !has_all {
        let rt_handle = tokio::runtime::Handle::try_current();
        if let Ok(handle) = rt_handle {
            // AppState::new may run on a Tokio runtime or blocking context; execute synchronously if not inside async block
            let db_clone = db.clone();
            let _ = std::thread::spawn(move || {
                handle.block_on(async move {
                    let _ = db_clone
                        .write(|conn| {
                            ensure_w2b_tables(conn)?;
                            Ok(json!({ "ok": true }))
                        })
                        .await;
                });
            })
            .join();
        } else if let Some(path) = Some(db.db_path().to_path_buf()) {
            let conn = Connection::open(path)?;
            ensure_w2b_tables(&conn)?;
        }
    }
    Ok(())
}

pub fn hash_secret(secret: &str) -> String {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let salt_hex = hex::encode(salt);
    let digest = derive_secret_digest(&salt_hex, secret);
    format!("sha256${salt_hex}${digest}")
}

fn derive_secret_digest(salt_hex: &str, secret: &str) -> String {
    let mut state: [u8; 32] = {
        let mut h = Sha256::new();
        h.update(b"orderix-auth-v6|");
        h.update(salt_hex.as_bytes());
        h.update(b"|");
        h.update(secret.as_bytes());
        h.finalize().into()
    };
    for _ in 0..4_096 {
        let mut round = Sha256::new();
        round.update(state);
        round.update(salt_hex.as_bytes());
        state = round.finalize().into();
    }
    hex::encode(state)
}

pub fn hash_matches(stored: &str, candidate: &str) -> bool {
    let stored = stored.trim();
    if stored.is_empty() || candidate.is_empty() {
        return false;
    }
    if let Some(rest) = stored.strip_prefix("sha256$")
        && let Some((salt, expected)) = rest.split_once('$')
    {
        return constant_time_eq(
            derive_secret_digest(salt, candidate).as_bytes(),
            expected.as_bytes(),
        );
    }
    let plain_hex = hex::encode(Sha256::digest(candidate.as_bytes()));
    constant_time_eq(plain_hex.as_bytes(), stored.as_bytes())
        || constant_time_eq(candidate.as_bytes(), stored.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn router() -> Router<AppState> {
    Router::new()
        // Customers & CRM & Loyalty
        .route(
            "/api/customers",
            get(list_customers_handler).post(create_customer_handler),
        )
        .route("/api/customers/alerts", get(customer_alerts_handler))
        .route(
            "/api/customers/{id}",
            get(get_customer_handler)
                .put(update_customer_handler)
                .delete(delete_customer_handler),
        )
        .route(
            "/api/customers/{id}/favorites",
            get(customer_favorites_handler),
        )
        .route(
            "/api/customers/{id}/wallet",
            get(get_customer_wallet_handler).post(customer_wallet_handler),
        )
        .route("/api/customers-search", get(search_customers_handler))
        .route("/api/crm/lookup", get(crm_lookup_handler))
        // Settings & App Info
        .route(
            "/api/settings",
            get(get_all_settings_handler)
                .post(upsert_settings_handler)
                .put(upsert_settings_handler),
        )
        .route(
            "/api/settings/business",
            get(get_business_settings_handler).put(put_business_settings_handler),
        )
        .route(
            "/api/settings/tax",
            get(get_tax_settings_handler).put(put_tax_settings_handler),
        )
        .route(
            "/api/settings/loyalty",
            get(get_loyalty_settings_handler).put(put_loyalty_settings_handler),
        )
        .route(
            "/api/settings/discount",
            get(get_discount_settings_handler).put(put_discount_settings_handler),
        )
        .route(
            "/api/settings/kds",
            get(get_kds_settings_handler).put(put_kds_settings_handler),
        )
        .route(
            "/api/settings/order-numbering",
            get(get_order_numbering_settings_handler).put(put_order_numbering_settings_handler),
        )
        .route(
            "/api/settings/bill-templates",
            get(get_bill_templates_settings_handler).put(put_bill_templates_settings_handler),
        )
        .route(
            "/api/settings/printing",
            get(get_printing_settings_handler).put(put_printing_settings_handler),
        )
        .route(
            "/api/settings/google-drive",
            get(get_google_drive_handler).put(put_google_drive_handler),
        )
        .route(
            "/api/settings/google-drive/auth-url",
            post(google_drive_auth_url_handler),
        )
        .route(
            "/api/settings/google-drive/exchange-code",
            post(google_drive_exchange_code_handler),
        )
        .route(
            "/api/settings/google-drive/backup-now",
            post(google_drive_backup_now_handler),
        )
        .route(
            "/api/settings/google-drive/backups",
            get(google_drive_backups_handler),
        )
        .route(
            "/api/settings/google-drive/jobs/{jobId}",
            get(google_drive_job_status_handler),
        )
        .route(
            "/api/settings/google-drive/disconnect",
            post(google_drive_disconnect_handler),
        )
        .route(
            "/api/settings/google-drive/connect",
            post(google_drive_auth_url_handler),
        )
        .route(
            "/api/settings/google-drive/destinations",
            get(google_drive_destinations_handler)
                .post(put_google_drive_handler)
                .put(put_google_drive_handler),
        )
        .route(
            "/api/settings/google-drive/restore",
            post(google_drive_restore_handler),
        )
        .route(
            "/api/settings/cloud",
            get(get_cloud_handler).put(put_cloud_handler),
        )
        .route("/api/settings/cloud/test", post(cloud_test_handler))
        .route("/api/settings/cloud/sync-now", post(cloud_sync_now_handler))
        .route("/api/settings/cloud/status", get(cloud_status_handler))
        .route(
            "/api/settings/cloud/account",
            get(cloud_account_get_handler).put(cloud_account_put_handler),
        )
        .route(
            "/api/settings/cloud/account/preferences",
            get(cloud_account_prefs_get_handler).put(cloud_account_prefs_put_handler),
        )
        .route(
            "/api/settings/cloud/account/verification",
            post(cloud_account_verify_handler),
        )
        .route(
            "/api/settings/cloud/delete-data",
            post(cloud_delete_data_handler),
        )
        .route(
            "/api/settings/cloud/delete-data/cancel",
            post(cloud_delete_data_cancel_handler),
        )
        .route(
            "/api/settings/cloud/delete-data/status",
            get(cloud_delete_data_status_handler),
        )
        .route("/api/settings/cloud/register", post(cloud_register_handler))
        .route("/api/settings/cloud/stop-all", post(cloud_stop_all_handler))
        .route(
            "/api/settings/{key}",
            get(get_setting_key_handler).put(put_setting_key_handler),
        )
        .route("/api/pos-info", get(pos_info_handler))
        // DB & DB Tools & Clear Orders
        .route("/api/db/backup", post(db_backup_handler))
        .route("/api/db/export", get(db_export_handler))
        .route("/api/db/import", post(db_import_handler))
        .route("/api/db/tables", get(db_tables_handler))
        .route(
            "/api/db-tools/health-check",
            get(db_tools_health_check_handler),
        )
        .route(
            "/api/db-tools/apply-safe-fixes",
            post(db_tools_apply_safe_fixes_handler),
        )
        .route("/api/db-tools/backups", get(db_tools_list_backups_handler))
        .route(
            "/api/db-tools/backups/{fileName}/delete",
            delete(db_tools_delete_backup_handler).post(db_tools_delete_backup_handler),
        )
        .route(
            "/api/db-tools/master-pin/status",
            get(db_tools_master_pin_status_handler),
        )
        .route(
            "/api/db-tools/master-pin/reset",
            post(db_tools_master_pin_reset_handler),
        )
        .route(
            "/api/db-tools/currency-reset-impact",
            get(db_tools_currency_reset_impact_handler),
        )
        .route(
            "/api/db-tools/currency-reset",
            post(db_tools_currency_reset_handler),
        )
        .route(
            "/api/db-tools/initialize",
            post(db_tools_initialize_handler),
        )
        .route(
            "/api/database/clear-orders",
            post(database_clear_orders_handler),
        )
        // WhatsApp (17 routes)
        .route("/api/whatsapp/status", get(whatsapp_status_handler))
        .route(
            "/api/whatsapp/settings",
            get(whatsapp_get_settings_handler)
                .post(whatsapp_put_settings_handler)
                .put(whatsapp_put_settings_handler),
        )
        .route("/api/whatsapp/qr", get(whatsapp_qr_handler))
        .route(
            "/api/whatsapp/pairing-code",
            get(whatsapp_pairing_code_handler),
        )
        .route("/api/whatsapp/enable", post(whatsapp_enable_handler))
        .route("/api/whatsapp/disable", post(whatsapp_disable_handler))
        .route("/api/whatsapp/connect", post(whatsapp_connect_handler))
        .route(
            "/api/whatsapp/disconnect",
            post(whatsapp_disconnect_handler),
        )
        .route("/api/whatsapp/send", post(whatsapp_send_handler))
        .route("/api/whatsapp/messages", get(whatsapp_messages_handler))
        .route("/api/whatsapp/inbox", get(whatsapp_inbox_handler))
        .route(
            "/api/whatsapp/inbox/{messageId}/reply",
            post(whatsapp_inbox_reply_handler),
        )
        .route(
            "/api/whatsapp/blocklist",
            get(whatsapp_list_blocklist_handler).post(whatsapp_add_blocklist_handler),
        )
        .route(
            "/api/whatsapp/blocklist/{phone}",
            delete(whatsapp_delete_blocklist_handler),
        )
        .route(
            "/api/whatsapp/winback/candidates",
            get(whatsapp_winback_candidates_handler),
        )
        .route(
            "/api/whatsapp/winback/vouchers",
            get(whatsapp_winback_vouchers_handler),
        )
        .route(
            "/api/whatsapp/winback/run",
            post(whatsapp_winback_run_handler),
        )
        .route(
            "/api/whatsapp/winback/settings",
            get(whatsapp_winback_get_settings_handler).put(whatsapp_winback_put_settings_handler),
        )
        .route(
            "/api/whatsapp/winback/redeem",
            post(whatsapp_winback_redeem_handler),
        )
        // Mobile
        .route(
            "/api/mobile/devices",
            get(list_mobile_devices_handler).post(register_mobile_device_handler),
        )
        .route(
            "/api/mobile/pairing-code",
            get(get_mobile_pairing_code_handler),
        )
        .route(
            "/api/mobile/rotate-code",
            post(rotate_mobile_pairing_code_handler),
        )
        // Support Tickets
        .route(
            "/api/support-ticket/profile",
            get(support_ticket_profile_handler),
        )
        .route(
            "/api/support-ticket/diagnostics-preview",
            get(support_ticket_diagnostics_preview_handler),
        )
        .route(
            "/api/support-ticket/{clientTicketId}/status",
            get(support_ticket_status_handler),
        )
        .route(
            "/api/support-ticket",
            get(list_support_tickets_handler).post(submit_support_ticket_handler),
        )
        .route(
            "/api/support-ticket/pre-login/profile",
            get(support_ticket_pre_login_profile_handler),
        )
        .route(
            "/api/support-ticket/pre-login/{clientTicketId}/status",
            get(support_ticket_status_handler),
        )
        .route(
            "/api/support-ticket/pre-login",
            post(submit_support_ticket_pre_login_handler),
        )
        // Diagnostics & Owner Assist
        .route(
            "/api/diagnostics/event",
            get(list_diagnostic_events_handler).post(record_diagnostic_event_handler),
        )
        .route(
            "/api/owner-assist/diagnostics",
            get(owner_assist_diagnostics_handler),
        )
        .method_not_allowed_fallback(method_not_allowed_json)
}

async fn method_not_allowed_json() -> (StatusCode, Json<Value>) {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({ "error": "Method not allowed" })),
    )
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

fn ok_resp(val: Value) -> (StatusCode, Json<Value>) {
    (StatusCode::OK, Json(val))
}

fn created_resp(val: Value) -> (StatusCode, Json<Value>) {
    (StatusCode::CREATED, Json(val))
}

fn normalize_phone_digits(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn load_settings_map(conn: &Connection) -> anyhow::Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, COALESCE(value, '') FROM settings")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().collect())
}

fn is_sensitive_setting_key(k: &str) -> bool {
    let lower = k.to_ascii_lowercase();
    lower.contains("secret")
        || lower.contains("token")
        || lower.contains("password")
        || lower.contains("pin_hash")
        || lower == "master_pin"
        || lower == "backup_passphrase"
}

// ---------------------------------------------------------------------------
// Customers, CRM, Loyalty
// ---------------------------------------------------------------------------

async fn list_customers_handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let q = params
        .get("q")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    match db_read(&state.db, move |conn| {
        let like = format!("%{q}%");
        let digits = normalize_phone_digits(&q);
        let digits_like = format!("%{digits}%");
        let mut stmt = conn.prepare(
            "SELECT id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier, last_visit_at, is_active, created_at
             FROM customers
             WHERE is_active = 1
               AND (?1 = '' OR name LIKE ?2 OR phone LIKE ?2 OR (?3 != '' AND phone_digits LIKE ?4))
             ORDER BY created_at DESC LIMIT 250",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![q, like, digits, digits_like], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "phone": r.get::<_, Option<String>>(2)?,
                    "phone_digits": r.get::<_, Option<String>>(3)?,
                    "email": r.get::<_, Option<String>>(4)?,
                    "loyalty_points": r.get::<_, i64>(5)?,
                    "wallet_balance": r.get::<_, f64>(6)?,
                    "tier": r.get::<_, String>(7)?,
                    "last_visit_at": r.get::<_, Option<String>>(8)?,
                    "is_active": r.get::<_, i64>(9)? != 0,
                    "created_at": r.get::<_, Option<String>>(10)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(customers) => ok_resp(json!({ "customers": customers })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn customer_alerts_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, phone, loyalty_points, wallet_balance, last_visit_at
             FROM customers
             WHERE is_active = 1
               AND (last_visit_at IS NULL OR last_visit_at <= datetime('now', '-30 days'))
             ORDER BY wallet_balance DESC, loyalty_points DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "customer_id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "phone": r.get::<_, Option<String>>(2)?,
                    "loyalty_points": r.get::<_, i64>(3)?,
                    "wallet_balance": r.get::<_, f64>(4)?,
                    "last_visit_at": r.get::<_, Option<String>>(5)?,
                    "reason": "inactive_30d",
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(alerts) => ok_resp(json!({ "alerts": alerts })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn create_customer_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Customer name is required");
    }
    let phone = body
        .get("phone")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let phone_digits = phone
        .as_deref()
        .map(normalize_phone_digits)
        .filter(|s| !s.is_empty());
    let email = body
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let tier = body
        .get("tier")
        .and_then(|v| v.as_str())
        .unwrap_or("bronze")
        .to_string();
    let id = format!("CUST-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let id_ret = id.clone();

    match state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO customers (id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6, 1)",
                rusqlite::params![id, name, phone, phone_digits, email, tier],
            )?;
            Ok(json!({
                "id": id_ret,
                "customer": {
                    "id": id_ret,
                    "name": name,
                    "phone": phone,
                    "phone_digits": phone_digits,
                    "email": email,
                    "loyalty_points": 0,
                    "wallet_balance": 0.0,
                    "tier": tier,
                    "is_active": true,
                }
            }))
        })
        .await
    {
        Ok(res) => created_resp(res),
        Err(e) => map_write_err(e),
    }
}

async fn get_customer_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        let cust: Option<Value> = conn
            .query_row(
                "SELECT id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier, last_visit_at, is_active, created_at
                 FROM customers WHERE id = ?1",
                [&id],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "phone": r.get::<_, Option<String>>(2)?,
                        "phone_digits": r.get::<_, Option<String>>(3)?,
                        "email": r.get::<_, Option<String>>(4)?,
                        "loyalty_points": r.get::<_, i64>(5)?,
                        "wallet_balance": r.get::<_, f64>(6)?,
                        "tier": r.get::<_, String>(7)?,
                        "last_visit_at": r.get::<_, Option<String>>(8)?,
                        "is_active": r.get::<_, i64>(9)? != 0,
                        "created_at": r.get::<_, Option<String>>(10)?,
                    }))
                },
            )
            .optional()?;
        let Some(customer) = cust else {
            return Ok(None);
        };
        let mut stmt = conn.prepare(
            "SELECT id, bill_id, type, amount_minor, amount, description, created_at
             FROM loyalty_ledger WHERE customer_id = ?1 ORDER BY id DESC LIMIT 50",
        )?;
        let ledger = stmt
            .query_map([&id], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "bill_id": r.get::<_, Option<String>>(1)?,
                    "type": r.get::<_, String>(2)?,
                    "amount_minor": r.get::<_, i64>(3)?,
                    "amount": r.get::<_, f64>(4)?,
                    "description": r.get::<_, Option<String>>(5)?,
                    "created_at": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some(json!({ "customer": customer, "ledger": ledger })))
    })
    .await
    {
        Ok(Some(val)) => ok_resp(val),
        Ok(None) => err_resp(StatusCode::NOT_FOUND, "Customer not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn update_customer_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(move |conn| {
            let exists: Option<String> = conn
                .query_row("SELECT name FROM customers WHERE id = ?1", [&id], |r| {
                    r.get(0)
                })
                .optional()?;
            if exists.is_none() {
                return Err(
                    ApiError(StatusCode::NOT_FOUND, "Customer not found".to_string()).into(),
                );
            }
            let name = body.get("name").and_then(|v| v.as_str()).map(str::trim);
            let phone = body.get("phone").and_then(|v| v.as_str()).map(str::trim);
            let phone_digits = phone.map(normalize_phone_digits);
            let email = body.get("email").and_then(|v| v.as_str()).map(str::trim);
            let tier = body.get("tier").and_then(|v| v.as_str()).map(str::trim);
            conn.execute(
                "UPDATE customers
                 SET name = COALESCE(?1, name),
                     phone = COALESCE(?2, phone),
                     phone_digits = COALESCE(?3, phone_digits),
                     email = COALESCE(?4, email),
                     tier = COALESCE(?5, tier),
                     updated_at = datetime('now')
                 WHERE id = ?6",
                rusqlite::params![name, phone, phone_digits, email, tier, id],
            )?;
            Ok(json!({ "updated": true, "id": id }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn delete_customer_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(move |conn| {
            let changed = conn.execute(
                "UPDATE customers SET is_active = 0, updated_at = datetime('now') WHERE id = ?1",
                [&id],
            )?;
            if changed == 0 {
                return Err(
                    ApiError(StatusCode::NOT_FOUND, "Customer not found".to_string()).into(),
                );
            }
            Ok(json!({ "deleted": true, "id": id }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn customer_favorites_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT oi.product_id, oi.product_name, SUM(oi.quantity) AS total_qty, COUNT(*) AS order_count
             FROM order_items oi
             JOIN orders o ON o.id = oi.order_id
             WHERE o.customer_id = ?1 AND o.status != 'cancelled'
             GROUP BY oi.product_id, oi.product_name
             ORDER BY total_qty DESC LIMIT 10",
        )?;
        let rows = stmt
            .query_map([&id], |r| {
                Ok(json!({
                    "product_id": r.get::<_, String>(0)?,
                    "product_name": r.get::<_, String>(1)?,
                    "total_quantity": r.get::<_, f64>(2)?,
                    "order_count": r.get::<_, i64>(3)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(favorites) => ok_resp(json!({ "favorites": favorites })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_customer_wallet_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match state.db.read(|conn| {
        let balance_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(wallet_balance_minor, 0) FROM customers WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        Ok(json!({
            "customer_id": id,
            "wallet_balance_minor": balance_minor,
            "balance": (balance_minor as f64) / 100.0,
            "transactions": [],
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn customer_wallet_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let tx_type = body
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("credit")
        .to_ascii_lowercase();
    if tx_type != "credit" && tx_type != "debit" {
        return err_resp(StatusCode::BAD_REQUEST, "type must be credit or debit");
    }
    let amount_minor = if let Some(m) = body.get("amount_minor").and_then(|v| v.as_i64()) {
        m
    } else if let Some(a) = body.get("amount").and_then(|v| v.as_f64()) {
        (a * 100.0).round() as i64
    } else {
        0
    };
    if amount_minor <= 0 {
        return err_resp(StatusCode::BAD_REQUEST, "amount must be > 0");
    }
    let description = body
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("Wallet adjustment")
        .to_string();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let tx = conn.transaction()?;
            let current_opt: Option<f64> = tx
                .query_row(
                    "SELECT wallet_balance FROM customers WHERE id = ?1 AND is_active = 1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(current) = current_opt else {
                return Err(ApiError(StatusCode::NOT_FOUND, "Customer not found".to_string()).into());
            };
            let current_minor = (current * 100.0).round() as i64;
            let next_minor = if tx_type == "credit" {
                current_minor + amount_minor
            } else {
                if current_minor < amount_minor {
                    return Err(ApiError(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Insufficient customer wallet balance".to_string(),
                    )
                    .into());
                }
                current_minor - amount_minor
            };
            let next_bal = next_minor as f64 / 100.0;
            tx.execute(
                "UPDATE customers SET wallet_balance = ?1, updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![next_bal, id],
            )?;
            tx.execute(
                "INSERT INTO loyalty_ledger (customer_id, type, amount_minor, amount, description)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![id, tx_type, amount_minor, amount_minor as f64 / 100.0, description],
            )?;
            tx.commit()?;
            Ok(json!({
                "customer_id": id,
                "wallet_balance": next_bal,
                "wallet_balance_minor": next_minor,
            }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn search_customers_handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let q = params
        .get("q")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let digits = normalize_phone_digits(&q);
    match db_read(&state.db, move |conn| {
        let like = format!("%{q}%");
        let digits_like = format!("%{digits}%");
        let mut stmt = conn.prepare(
            "SELECT id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier
             FROM customers
             WHERE is_active = 1
               AND (?1 = '' OR name LIKE ?2 OR phone LIKE ?2 OR (?3 != '' AND phone_digits LIKE ?4))
             ORDER BY name ASC LIMIT 50",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![q, like, digits, digits_like], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "phone": r.get::<_, Option<String>>(2)?,
                    "phone_digits": r.get::<_, Option<String>>(3)?,
                    "email": r.get::<_, Option<String>>(4)?,
                    "loyalty_points": r.get::<_, i64>(5)?,
                    "wallet_balance": r.get::<_, f64>(6)?,
                    "tier": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(customers) => ok_resp(json!({ "customers": customers })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn crm_lookup_handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let raw_phone = params.get("phone").map(String::as_str).unwrap_or("");
    let digits = normalize_phone_digits(raw_phone);
    if digits.is_empty() {
        return ok_resp(json!({ "found": false, "customer": null }));
    }
    let tail9 = if digits.len() > 9 {
        digits[digits.len() - 9..].to_string()
    } else {
        digits.clone()
    };
    let tail_like = format!("%{tail9}");

    match db_read(&state.db, move |conn| {
        let customer = conn
            .query_row(
                "SELECT id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier, last_visit_at
                 FROM customers
                 WHERE is_active = 1 AND (phone_digits = ?1 OR phone_digits LIKE ?2)
                 ORDER BY CASE WHEN phone_digits = ?1 THEN 0 ELSE 1 END, updated_at DESC
                 LIMIT 1",
                rusqlite::params![digits, tail_like],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "phone": r.get::<_, Option<String>>(2)?,
                        "phone_digits": r.get::<_, Option<String>>(3)?,
                        "email": r.get::<_, Option<String>>(4)?,
                        "loyalty_points": r.get::<_, i64>(5)?,
                        "wallet_balance": r.get::<_, f64>(6)?,
                        "tier": r.get::<_, String>(7)?,
                        "last_visit_at": r.get::<_, Option<String>>(8)?,
                    }))
                },
            )
            .optional()?;
        Ok(customer)
    })
    .await
    {
        Ok(Some(c)) => ok_resp(json!({ "found": true, "customer": c })),
        Ok(None) => ok_resp(json!({ "found": false, "customer": null })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn apply_global_loyalty_rate_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let rate = body
        .get("rate")
        .or_else(|| body.get("points_per_currency"))
        .and_then(|v| v.as_f64())
        .unwrap_or(-1.0);
    if !rate.is_finite() || rate < 0.0 || rate > 100.0 {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "rate must be a finite number between 0 and 100",
        );
    }

    match state
        .db
        .write(move |conn| {
            let val = rate.to_string();
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('loyalty_points_per_currency', ?1, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                [&val],
            )?;
            let updated_products: i64 = conn.query_row(
                "SELECT COUNT(*) FROM products WHERE is_active = 1 AND deleted_at IS NULL",
                [],
                |r| r.get(0),
            )?;
            Ok(json!({
                "applied": true,
                "rate": rate,
                "affected_products": updated_products,
            }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Settings + KDS / Server-App / POS Info
// ---------------------------------------------------------------------------

async fn get_all_settings_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let mut map = load_settings_map(conn)?;
        map.retain(|k, _| !is_sensitive_setting_key(k));
        Ok(map)
    })
    .await
    {
        Ok(settings) => ok_resp(json!({ "settings": settings })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn upsert_settings_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let Some(obj) = body.as_object() else {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Settings payload must be a JSON object",
        );
    };
    let entries: Vec<(String, String)> = obj
        .iter()
        .filter(|(k, _)| !is_sensitive_setting_key(k))
        .map(|(k, v)| {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            (k.clone(), s)
        })
        .collect();

    if let Some((_, country)) = entries
        .iter()
        .find(|(k, _)| k == "country" || k == "country_code")
    {
        let up = country.trim().to_ascii_uppercase();
        if !up.is_empty() && up.len() != 2 && up != "KSA" && up != "EGYPT" {
            return err_resp(StatusCode::BAD_REQUEST, "Invalid country code");
        }
    }

    match state
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            for (k, v) in &entries {
                tx.execute(
                    "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                    rusqlite::params![k, v],
                )?;
            }
            tx.commit()?;
            Ok(json!({ "updated": entries.len() }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn get_setting_key_handler(
    State(state): State<AppState>,
    AxumPath(key): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    if is_sensitive_setting_key(&key) {
        return err_resp(StatusCode::FORBIDDEN, "Protected setting key");
    }
    match db_read(&state.db, move |conn| {
        let val: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok((key, val))
    })
    .await
    {
        Ok((k, Some(v))) => ok_resp(json!({ "key": k, "value": v })),
        Ok((k, None)) => ok_resp(json!({ "key": k, "value": null })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn put_setting_key_handler(
    State(state): State<AppState>,
    AxumPath(key): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if key.trim().is_empty() || is_sensitive_setting_key(&key) {
        return err_resp(StatusCode::BAD_REQUEST, "Invalid or protected setting key");
    }
    let val = match body.get("value") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let k_ret = key.clone();
    let v_ret = val.clone();
    match state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                rusqlite::params![key, val],
            )?;
            Ok(json!({ "key": k_ret, "value": v_ret }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn get_settings_subset(state: &AppState, keys: &[&str]) -> (StatusCode, Json<Value>) {
    let owned_keys: Vec<String> = keys.iter().map(|s| (*s).to_string()).collect();
    match db_read(&state.db, move |conn| {
        let map = load_settings_map(conn)?;
        let mut out = serde_json::Map::new();
        for k in owned_keys {
            if let Some(v) = map.get(&k) {
                out.insert(k, Value::String(v.clone()));
            }
        }
        Ok(Value::Object(out))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn put_settings_subset(
    state: &AppState,
    body: Value,
    allowed_keys: &[&str],
) -> (StatusCode, Json<Value>) {
    let Some(obj) = body.as_object() else {
        return err_resp(StatusCode::BAD_REQUEST, "Payload must be a JSON object");
    };
    let mut pairs = Vec::new();
    for (k, v) in obj {
        if allowed_keys.is_empty() || allowed_keys.iter().any(|a| a == k) {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            pairs.push((k.clone(), s));
        }
    }
    match state
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            for (k, v) in &pairs {
                tx.execute(
                    "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                    rusqlite::params![k, v],
                )?;
            }
            tx.commit()?;
            Ok(json!({ "updated": pairs.len(), "saved": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn get_business_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "store_name",
            "business_name",
            "country",
            "currency",
            "language",
            "timezone",
            "address",
            "phone",
            "tax_id",
            "tax_registration_number",
        ],
    )
    .await
}

async fn put_business_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "store_name",
            "business_name",
            "country",
            "currency",
            "language",
            "timezone",
            "address",
            "phone",
            "tax_id",
            "tax_registration_number",
        ],
    )
    .await
}

async fn get_tax_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "tax_enabled",
            "tax_rate",
            "tax_inclusive",
            "vat_rate",
            "service_charge_rate",
        ],
    )
    .await
}

async fn put_tax_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if let Some(rate) = body.get("tax_rate").and_then(|v| v.as_f64())
        && (!rate.is_finite() || rate < 0.0 || rate > 100.0)
    {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "tax_rate must be between 0 and 100",
        );
    }
    put_settings_subset(
        &s,
        body,
        &[
            "tax_enabled",
            "tax_rate",
            "tax_inclusive",
            "vat_rate",
            "service_charge_rate",
        ],
    )
    .await
}

async fn get_loyalty_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "loyalty_enabled",
            "loyalty_points_per_currency",
            "loyalty_redemption_rate",
            "loyalty_expiry_days",
        ],
    )
    .await
}

async fn put_loyalty_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "loyalty_enabled",
            "loyalty_points_per_currency",
            "loyalty_redemption_rate",
            "loyalty_expiry_days",
        ],
    )
    .await
}

async fn get_discount_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "max_cashier_discount_pct",
            "require_manager_pin_for_discount",
            "allow_item_discounts",
        ],
    )
    .await
}

async fn put_discount_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if let Some(pct) = body
        .get("max_cashier_discount_pct")
        .and_then(|v| v.as_f64())
        && (!pct.is_finite() || pct < 0.0 || pct > 100.0)
    {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "max_cashier_discount_pct must be between 0 and 100",
        );
    }
    put_settings_subset(
        &s,
        body,
        &[
            "max_cashier_discount_pct",
            "require_manager_pin_for_discount",
            "allow_item_discounts",
        ],
    )
    .await
}

async fn get_kds_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "kds_enabled",
            "kds_port",
            "kds_sound_enabled",
            "kds_auto_bump_minutes",
        ],
    )
    .await
}

async fn put_kds_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "kds_enabled",
            "kds_port",
            "kds_sound_enabled",
            "kds_auto_bump_minutes",
        ],
    )
    .await
}

async fn get_order_numbering_settings_handler(
    State(s): State<AppState>,
) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "order_number_prefix",
            "order_number_reset_daily",
            "bill_number_prefix",
        ],
    )
    .await
}

async fn put_order_numbering_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "order_number_prefix",
            "order_number_reset_daily",
            "bill_number_prefix",
        ],
    )
    .await
}

async fn get_bill_templates_settings_handler(
    State(s): State<AppState>,
) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "receipt_header",
            "receipt_footer",
            "receipt_show_qr",
            "receipt_paper_width_mm",
        ],
    )
    .await
}

async fn put_bill_templates_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "receipt_header",
            "receipt_footer",
            "receipt_show_qr",
            "receipt_paper_width_mm",
        ],
    )
    .await
}

async fn get_printing_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "auto_print_receipt",
            "auto_print_kitchen",
            "receipt_copies",
            "kot_copies",
        ],
    )
    .await
}

async fn put_printing_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "auto_print_receipt",
            "auto_print_kitchen",
            "receipt_copies",
            "kot_copies",
        ],
    )
    .await
}

async fn get_receipt_logo_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(&s, &["receipt_logo_path", "receipt_logo_enabled"]).await
}

async fn put_receipt_logo_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(&s, body, &["receipt_logo_path", "receipt_logo_enabled"]).await
}

async fn delete_receipt_logo_settings_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            conn.execute(
                "DELETE FROM settings WHERE key IN ('receipt_logo_path', 'receipt_logo_enabled')",
                [],
            )?;
            Ok(json!({ "deleted": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn receipt_preview_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        Ok(json!({
            "store_name": map.get("store_name").or_else(|| map.get("business_name")).cloned().unwrap_or_else(|| "OrderiX Store".to_string()),
            "header": map.get("receipt_header").cloned().unwrap_or_default(),
            "footer": map.get("receipt_footer").cloned().unwrap_or_else(|| "Thank you!".to_string()),
            "currency": map.get("currency").cloned().unwrap_or_else(|| "EGP".to_string()),
            "paper_width_mm": map.get("receipt_paper_width_mm").and_then(|s| s.parse::<i64>().ok()).unwrap_or(80),
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn kds_info_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    read_surface_info(&state, "kds", 3002).await
}

async fn server_app_info_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    read_surface_info(&state, "server-app", 3003).await
}

async fn pos_info_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    read_surface_info(&state, "pos", 3001).await
}

async fn read_surface_info(
    state: &AppState,
    surface: &str,
    default_port: u16,
) -> (StatusCode, Json<Value>) {
    let surface_owned = surface.to_string();
    match db_read(&state.db, move |conn| {
        let map = load_settings_map(conn)?;
        let port = match surface_owned.as_str() {
            "kds" => map
                .get("kds_port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_port),
            "server-app" => map
                .get("server_app_port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_port),
            _ => default_port,
        };
        Ok(json!({
            "surface": surface_owned,
            "port": port,
            "store_name": map.get("store_name").or_else(|| map.get("business_name")).cloned().unwrap_or_else(|| "OrderiX".to_string()),
            "language": map.get("language").cloned().unwrap_or_else(|| "en".to_string()),
            "country": map.get("country").or_else(|| map.get("country_code")).cloned().unwrap_or_else(|| "EG".to_string()),
            "currency": map.get("currency").cloned().unwrap_or_else(|| "EGP".to_string()),
            "timezone": map.get("timezone").cloned().unwrap_or_else(|| "Africa/Cairo".to_string()),
            "app_version": env!("CARGO_PKG_VERSION"),
            "url": format!("http://127.0.0.1:{port}"),
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// ---------------------------------------------------------------------------
// DB & DB Tools & Guarded Clear Orders
// ---------------------------------------------------------------------------

fn backup_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

async fn db_backup_handler(
    State(state): State<AppState>,
    body: Option<Json<Value>>,
) -> (StatusCode, Json<Value>) {
    let body_val = body.map(|b| b.0).unwrap_or_else(|| json!({}));
    let passphrase = body_val
        .get("passphrase")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let encrypt = passphrase.is_some()
        || body_val
            .get("encrypt")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    let src_db = state.db.db_path().to_path_buf();
    let dir = backup_dir(&state.data_dir);

    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        std::fs::create_dir_all(&dir)?;
        if encrypt {
            let pass = passphrase.unwrap_or_else(|| "orderix-local-vault".to_string());
            let (enc_path, manifest) = write_encrypted_usb_mirror(&src_db, &dir, &pass)?;
            Ok(json!({
                "ok": true,
                "encrypted": true,
                "file_name": manifest.file_name,
                "path": enc_path.display().to_string(),
                "sha256": manifest.encrypted_sha256,
                "size_bytes": manifest.size_bytes,
            }))
        } else {
            let stamp = Utc::now().format("%Y%m%d-%H%M%S-%3f").to_string();
            let file_name = format!("orderix-backup-{stamp}.db");
            let dst = dir.join(&file_name);
            let sha256 = create_sqlite_snapshot(&src_db, &dst)?;
            let size_bytes = std::fs::metadata(&dst)?.len();
            Ok(json!({
                "ok": true,
                "encrypted": false,
                "file_name": file_name,
                "path": dst.display().to_string(),
                "sha256": sha256,
                "size_bytes": size_bytes,
            }))
        }
    })
    .await;

    match res {
        Ok(Ok(info)) => {
            let info_clone = info.clone();
            let _ = state
                .db
                .write(move |conn| {
                    let id = format!("BAK-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
                    let btype = if info_clone["encrypted"].as_bool().unwrap_or(false) {
                        "encrypted_orxbak"
                    } else {
                        "sqlite_snapshot"
                    };
                    conn.execute(
                        "INSERT INTO backup_manifests (id, backup_type, file_path, sha256, encrypted, size_bytes)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        rusqlite::params![
                            id,
                            btype,
                            info_clone["path"].as_str().unwrap_or(""),
                            info_clone["sha256"].as_str().unwrap_or(""),
                            if info_clone["encrypted"].as_bool().unwrap_or(false) { 1 } else { 0 },
                            info_clone["size_bytes"].as_i64().unwrap_or(0),
                        ],
                    )?;
                    Ok(json!({ "logged": true }))
                })
                .await;
            created_resp(info)
        }
        Ok(Err(e)) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_export_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let mut settings_map = load_settings_map(conn)?;
        settings_map.retain(|k, _| !is_sensitive_setting_key(k));

        let mut cat_stmt =
            conn.prepare("SELECT id, name, name_ar, sort_order, is_active FROM categories")?;
        let categories = cat_stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "name_ar": r.get::<_, Option<String>>(2)?,
                    "sort_order": r.get::<_, i64>(3)?,
                    "is_active": r.get::<_, i64>(4)? != 0,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut prod_stmt = conn.prepare(
            "SELECT id, category_id, name, name_ar, price_minor, cost_minor, is_active FROM products",
        )?;
        let products = prod_stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "category_id": r.get::<_, Option<String>>(1)?,
                    "name": r.get::<_, String>(2)?,
                    "name_ar": r.get::<_, Option<String>>(3)?,
                    "price_minor": r.get::<_, i64>(4)?,
                    "cost_minor": r.get::<_, i64>(5)?,
                    "is_active": r.get::<_, i64>(6)? != 0,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut cust_stmt =
            conn.prepare("SELECT id, name, phone, email, loyalty_points, wallet_balance, tier FROM customers")?;
        let customers = cust_stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "phone": r.get::<_, Option<String>>(2)?,
                    "email": r.get::<_, Option<String>>(3)?,
                    "loyalty_points": r.get::<_, i64>(4)?,
                    "wallet_balance": r.get::<_, f64>(5)?,
                    "tier": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok(json!({
            "exported_at": Utc::now().to_rfc3339(),
            "schema_version": crate::schema::LATEST_SCHEMA_VERSION,
            "redacted_fields": ["users.password_hash", "users.pin_hash", "settings.*secret*"],
            "settings": settings_map,
            "categories": categories,
            "products": products,
            "customers": customers,
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_import_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let has_data = body.get("settings").is_some()
        || body.get("categories").is_some()
        || body.get("products").is_some()
        || body.get("customers").is_some();
    if !has_data {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Import payload must contain at least one of settings, categories, products, customers",
        );
    }

    // Mandatory pre-import safety snapshot
    let src_db = state.db.db_path().to_path_buf();
    let pre_dir = backup_dir(&state.data_dir);
    let snap_res = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S-%3f").to_string();
        let dst = pre_dir.join(format!("pre-import-{stamp}.db"));
        let _ = create_sqlite_snapshot(&src_db, &dst)?;
        Ok(dst.display().to_string())
    })
    .await;
    let pre_backup_path = match snap_res {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    match state
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            let mut imported_settings = 0_i64;
            let mut imported_categories = 0_i64;
            let mut imported_customers = 0_i64;

            if let Some(obj) = body.get("settings").and_then(|v| v.as_object()) {
                for (k, v) in obj {
                    if !is_sensitive_setting_key(k) {
                        let s = v.as_str().map(ToString::to_string).unwrap_or_else(|| v.to_string());
                        tx.execute(
                            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                            rusqlite::params![k, s],
                        )?;
                        imported_settings += 1;
                    }
                }
            }
            if let Some(cats) = body.get("categories").and_then(|v| v.as_array()) {
                for c in cats {
                    if let (Some(id), Some(name)) = (
                        c.get("id").and_then(|v| v.as_str()),
                        c.get("name").and_then(|v| v.as_str()),
                    ) {
                        tx.execute(
                            "INSERT INTO categories (id, name, name_ar, sort_order, is_active)
                             VALUES (?1, ?2, ?3, ?4, 1)
                             ON CONFLICT(id) DO UPDATE SET name = excluded.name, name_ar = excluded.name_ar",
                            rusqlite::params![
                                id,
                                name,
                                c.get("name_ar").and_then(|v| v.as_str()),
                                c.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0)
                            ],
                        )?;
                        imported_categories += 1;
                    }
                }
            }
            if let Some(custs) = body.get("customers").and_then(|v| v.as_array()) {
                for c in custs {
                    if let (Some(id), Some(name)) = (
                        c.get("id").and_then(|v| v.as_str()),
                        c.get("name").and_then(|v| v.as_str()),
                    ) {
                        let phone = c.get("phone").and_then(|v| v.as_str());
                        let digits = phone.map(normalize_phone_digits);
                        tx.execute(
                            "INSERT INTO customers (id, name, phone, phone_digits, email, loyalty_points, wallet_balance, tier, is_active)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)
                             ON CONFLICT(id) DO UPDATE SET name = excluded.name, phone = excluded.phone, phone_digits = excluded.phone_digits",
                            rusqlite::params![
                                id,
                                name,
                                phone,
                                digits,
                                c.get("email").and_then(|v| v.as_str()),
                                c.get("loyalty_points").and_then(|v| v.as_i64()).unwrap_or(0),
                                c.get("wallet_balance").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                c.get("tier").and_then(|v| v.as_str()).unwrap_or("bronze"),
                            ],
                        )?;
                        imported_customers += 1;
                    }
                }
            }
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "pre_import_backup": pre_backup_path,
                "imported": {
                    "settings": imported_settings,
                    "categories": imported_categories,
                    "customers": imported_customers,
                }
            }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn db_tables_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name ASC",
        )?;
        let names = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut tables = Vec::with_capacity(names.len());
        for name in names {
            let escaped = name.replace('"', "\"\"");
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM \"{escaped}\""), [], |r| r.get(0))
                .unwrap_or(0);
            tables.push(json!({ "name": name, "row_count": count }));
        }
        Ok(tables)
    })
    .await
    {
        Ok(tables) => ok_resp(json!({ "tables": tables })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_tools_health_check_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
        let collisions = detect_duplicates_readonly(conn)?;
        let journal_mode: String = conn.query_row("PRAGMA journal_mode;", [], |r| r.get(0))?;
        let schema_version: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
        let healthy = integrity.eq_ignore_ascii_case("ok") && collisions.is_empty();
        Ok(json!({
            "healthy": healthy,
            "integrity_check": integrity,
            "journal_mode": journal_mode,
            "schema_version": schema_version,
            "duplicate_collisions": collisions,
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_tools_apply_safe_fixes_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            let report = run_safe_schema_health(conn)?;
            Ok(serde_json::to_value(report)?)
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn db_tools_list_backups_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let dir = backup_dir(&state.data_dir);
    let files_res = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".db") || name.ends_with(".orxbak") {
                let meta = entry.metadata()?;
                let modified: chrono::DateTime<Utc> = meta
                    .modified()
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                    .into();
                out.push(json!({
                    "file_name": name,
                    "size_bytes": meta.len(),
                    "encrypted": name.ends_with(".orxbak"),
                    "modified_at": modified.to_rfc3339(),
                }));
            }
        }
        out.sort_by(|a, b| {
            b["modified_at"]
                .as_str()
                .unwrap_or("")
                .cmp(a["modified_at"].as_str().unwrap_or(""))
        });
        Ok(out)
    })
    .await;

    match files_res {
        Ok(Ok(backups)) => ok_resp(json!({ "backups": backups })),
        Ok(Err(e)) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_tools_delete_backup_handler(
    State(state): State<AppState>,
    AxumPath(file_name): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    if file_name.contains('/') || file_name.contains('\\') || file_name.contains("..") {
        return err_resp(StatusCode::BAD_REQUEST, "Invalid backup filename");
    }
    let dir = backup_dir(&state.data_dir);
    let target = dir.join(&file_name);
    let manifest_target = dir.join(format!("{file_name}.manifest.json"));
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        if !target.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&target)?;
        if manifest_target.exists() {
            let _ = std::fs::remove_file(&manifest_target);
        }
        Ok(true)
    })
    .await;

    match res {
        Ok(Ok(true)) => ok_resp(json!({ "deleted": true, "file_name": file_name })),
        Ok(Ok(false)) => err_resp(StatusCode::NOT_FOUND, "Backup file not found"),
        Ok(Err(e)) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_tools_master_pin_status_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let configured: i64 = conn.query_row(
            "SELECT COUNT(*) FROM settings WHERE key IN ('master_pin_hash', 'master_pin') AND COALESCE(value, '') != ''",
            [],
            |r| r.get(0),
        )?;
        Ok(json!({ "configured": configured > 0 }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_tools_master_pin_reset_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let new_pin = body
        .get("new_pin")
        .or_else(|| body.get("pin"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if new_pin.len() < 4 || new_pin.len() > 12 || !new_pin.chars().all(|c| c.is_ascii_digit()) {
        return err_resp(StatusCode::BAD_REQUEST, "Master PIN must be 4-12 digits");
    }
    let current_pin = body
        .get("current_pin")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .map(ToString::to_string);

    match state
        .db
        .write(move |conn| {
            let existing: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'master_pin_hash'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(ref stored) = existing
                && !stored.is_empty() {
                    let cand = current_pin.as_deref().unwrap_or("");
                    if !hash_matches(stored, cand) {
                        return Err(ApiError(
                            StatusCode::FORBIDDEN,
                            "Valid current_pin is required to rotate master PIN".to_string(),
                        )
                        .into());
                    }
                }
            let hashed = hash_secret(&new_pin);
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('master_pin_hash', ?1, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                [&hashed],
            )?;
            Ok(json!({ "ok": true, "configured": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn db_tools_currency_reset_impact_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let products: i64 = conn.query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))?;
        let orders: i64 = conn.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))?;
        let expenses: i64 =
            conn.query_row("SELECT COUNT(*) FROM operating_expenses", [], |r| r.get(0))?;
        let currency: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'currency'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "EGP".to_string());
        Ok(json!({
            "current_currency": currency,
            "products_count": products,
            "orders_count": orders,
            "expenses_count": expenses,
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn db_tools_currency_reset_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let currency = body
        .get("currency")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_alphabetic()));
    let Some(currency) = currency else {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "currency must be a 3-letter ISO code",
        );
    };
    let confirm = body
        .get("confirm")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !confirm {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "confirm: true is required to change store currency",
        );
    }

    match state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('currency', ?1, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                [&currency],
            )?;
            Ok(json!({ "ok": true, "currency": currency }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn db_tools_initialize_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            ensure_w2b_tables(conn)?;
            Ok(json!({ "ok": true, "initialized": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn database_clear_orders_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let confirm = body
        .get("confirm")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !confirm {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Guarded operation rejected: confirm: true is required",
        );
    }
    let pin = body
        .get("pin")
        .or_else(|| body.get("master_pin"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if pin.is_empty() {
        return err_resp(
            StatusCode::FORBIDDEN,
            "Guarded operation rejected: owner/master PIN is required",
        );
    }

    let pin_check = pin.clone();
    let auth_ok = db_read(&state.db, move |conn| {
        let master: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'master_pin_hash'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(m) = master
            && hash_matches(&m, &pin_check) {
                return Ok(true);
            }
        let mut stmt = conn.prepare(
            "SELECT pin_hash FROM users WHERE role IN ('owner', 'manager') AND is_active = 1 AND pin_hash IS NOT NULL",
        )?;
        let hashes = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(hashes.iter().any(|h| hash_matches(h, &pin_check)))
    })
    .await;

    match auth_ok {
        Ok(true) => {}
        Ok(false) => {
            return err_resp(
                StatusCode::FORBIDDEN,
                "Invalid owner/master PIN for clearing orders",
            );
        }
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }

    // Create mandatory pre-wipe snapshot before mutating tables
    let src_db = state.db.db_path().to_path_buf();
    let dir = backup_dir(&state.data_dir);
    let snap = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S-%3f").to_string();
        let dst = dir.join(format!("pre-clear-orders-{stamp}.db"));
        let _ = create_sqlite_snapshot(&src_db, &dst)?;
        Ok(dst.display().to_string())
    })
    .await;
    let pre_backup = match snap {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    match state
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            let mut cleared = 0_usize;
            for table in [
                "order_items",
                "bills",
                "refunds",
                "orders",
                "cash_movements",
                "cash_closures",
                "cash_sessions",
                "finance_movements",
                "pos_anomaly_logs",
            ] {
                let exists: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )?;
                if exists > 0 {
                    cleared += tx.execute(&format!("DELETE FROM \"{table}\""), [])?;
                }
            }
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "cleared_rows": cleared,
                "pre_clear_backup": pre_backup,
            }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// WhatsApp (17 routes) — real wa-worker sidecar HTTP bridge or explicit unconfigured
// ---------------------------------------------------------------------------

async fn resolve_wa_worker_url(state: &AppState) -> anyhow::Result<Option<String>> {
    if let Ok(env_url) = std::env::var("ORDERIX_WA_WORKER_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return Ok(Some(trimmed.trim_end_matches('/').to_string()));
        }
    }
    db_read(&state.db, |conn| {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'wa_worker_url'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty()))
    })
    .await
}

fn build_http_client() -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(anyhow::Error::from)
}

async fn whatsapp_status_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let worker_url = match resolve_wa_worker_url(&state).await {
        Ok(u) => u,
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let enabled_in_db = db_read(&state.db, |conn| {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'wa_enabled'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.map(|v| v == "true" || v == "1").unwrap_or(false))
    })
    .await
    .unwrap_or(false);

    let Some(base_url) = worker_url else {
        return ok_resp(json!({
            "configured": false,
            "connected": false,
            "enabled": enabled_in_db,
            "status": "not_configured",
            "message": "WhatsApp worker sidecar URL is not configured (set wa_worker_url or ORDERIX_WA_WORKER_URL)",
        }));
    };

    if *state.offline_mode.read().await {
        return ok_resp(json!({
            "configured": true,
            "connected": false,
            "enabled": enabled_in_db,
            "status": "offline",
            "worker_url": base_url,
        }));
    }

    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    match client.get(format!("{base_url}/status")).send().await {
        Ok(resp) if resp.status().is_success() => {
            let body = resp.json::<Value>().await.unwrap_or_else(|_| json!({}));
            ok_resp(json!({
                "configured": true,
                "enabled": enabled_in_db,
                "connected": body.get("connected").and_then(|v| v.as_bool()).unwrap_or(false),
                "status": body.get("status").and_then(|v| v.as_str()).unwrap_or("ready"),
                "worker": body,
            }))
        }
        Ok(resp) => err_resp(
            StatusCode::BAD_GATEWAY,
            format!("wa-worker returned HTTP {}", resp.status()),
        ),
        Err(e) => ok_resp(json!({
            "configured": true,
            "enabled": enabled_in_db,
            "connected": false,
            "status": "unreachable",
            "error": e.to_string(),
        })),
    }
}

async fn whatsapp_get_settings_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(
        &s,
        &[
            "wa_enabled",
            "wa_worker_url",
            "wa_auto_send_receipts",
            "wa_notify_order_ready",
            "wa_phone_number",
        ],
    )
    .await
}

async fn whatsapp_put_settings_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "wa_enabled",
            "wa_worker_url",
            "wa_auto_send_receipts",
            "wa_notify_order_ready",
            "wa_phone_number",
        ],
    )
    .await
}

async fn whatsapp_proxy_get(state: &AppState, path: &str) -> (StatusCode, Json<Value>) {
    let worker_url = match resolve_wa_worker_url(state).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "WhatsApp sidecar is not configured",
                    "configured": false,
                    "status": "not_configured",
                })),
            );
        }
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    if *state.offline_mode.read().await {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "WhatsApp bridge unavailable while Offline Mode is enabled",
                "offline": true,
                "status": "offline",
            })),
        );
    }
    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    match client.get(format!("{worker_url}{path}")).send().await {
        Ok(resp) => {
            let st =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let val = resp.json::<Value>().await.unwrap_or_else(|_| json!({}));
            (st, Json(val))
        }
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": format!("wa-worker unreachable: {e}"),
                "status": "unreachable",
            })),
        ),
    }
}

async fn whatsapp_qr_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    whatsapp_proxy_get(&state, "/qr").await
}

async fn whatsapp_pairing_code_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    whatsapp_proxy_get(&state, "/pairing-code").await
}

async fn whatsapp_enable_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    *state.wa_enabled.write().await = true;
    match state
        .db
        .write(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('wa_enabled', 'true', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = 'true', updated_at = datetime('now')",
                [],
            )?;
            Ok(json!({ "enabled": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn whatsapp_disable_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    *state.wa_enabled.write().await = false;
    match state
        .db
        .write(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('wa_enabled', 'false', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = 'false', updated_at = datetime('now')",
                [],
            )?;
            Ok(json!({ "enabled": false }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn whatsapp_connect_handler(
    State(state): State<AppState>,
    body: Option<Json<Value>>,
) -> (StatusCode, Json<Value>) {
    let worker_url = match resolve_wa_worker_url(&state).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "WhatsApp sidecar is not configured",
                    "configured": false,
                    "status": "not_configured",
                })),
            );
        }
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    if *state.offline_mode.read().await {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Cannot connect WhatsApp while Offline Mode is enabled",
        );
    }
    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    let payload = body.map(|b| b.0).unwrap_or_else(|| json!({}));
    match client
        .post(format!("{worker_url}/connect"))
        .json(&payload)
        .send()
        .await
    {
        Ok(resp) => {
            let st =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let val = resp.json::<Value>().await.unwrap_or_else(|_| json!({}));
            (st, Json(val))
        }
        Err(e) => err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("wa-worker unreachable: {e}"),
        ),
    }
}

async fn whatsapp_disconnect_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    if let Ok(Some(worker_url)) = resolve_wa_worker_url(&state).await
        && let Ok(client) = build_http_client()
    {
        let _ = client.post(format!("{worker_url}/disconnect")).send().await;
    }
    ok_resp(json!({ "connected": false, "status": "disconnected" }))
}

async fn whatsapp_send_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let phone = body
        .get("phone")
        .or_else(|| body.get("to"))
        .and_then(|v| v.as_str())
        .map(normalize_phone_digits)
        .unwrap_or_default();
    let message = body
        .get("message")
        .or_else(|| body.get("body"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if phone.is_empty() || message.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "phone and message are required");
    }

    let is_blocked = db_read(&state.db, {
        let phone_c = phone.clone();
        move |conn| {
            ensure_w2b_tables(conn)?;
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM whatsapp_blocklist WHERE phone = ?1",
                [&phone_c],
                |r| r.get(0),
            )?;
            Ok(count > 0)
        }
    })
    .await
    .unwrap_or(false);
    if is_blocked {
        return err_resp(
            StatusCode::FORBIDDEN,
            "Recipient is on the WhatsApp blocklist",
        );
    }

    let worker_url = match resolve_wa_worker_url(&state).await {
        Ok(u) => u,
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let Some(base_url) = worker_url else {
        let id = format!("WA-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
        let p_c = phone.clone();
        let m_c = message.clone();
        let _ = state
            .db
            .write(move |conn| {
                ensure_w2b_tables(conn)?;
                conn.execute(
                    "INSERT INTO whatsapp_messages (id, phone, direction, message_type, body, status, error_message)
                     VALUES (?1, ?2, 'outbound', 'text', ?3, 'not_configured', 'wa-worker URL not configured')",
                    rusqlite::params![id, p_c, m_c],
                )?;
                Ok(json!({}))
            })
            .await;
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "WhatsApp sidecar is not configured",
                "configured": false,
                "status": "not_configured",
            })),
        );
    };

    if *state.offline_mode.read().await {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Cannot send WhatsApp message while Offline Mode is enabled",
        );
    }

    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    let send_res = client
        .post(format!("{base_url}/send"))
        .json(&json!({ "phone": phone, "message": message }))
        .send()
        .await;
    let id = format!("WA-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let id_ret = id.clone();

    match send_res {
        Ok(resp) if resp.status().is_success() => {
            let _ = state
                .db
                .write(move |conn| {
                    ensure_w2b_tables(conn)?;
                    conn.execute(
                        "INSERT INTO whatsapp_messages (id, phone, direction, message_type, body, status)
                         VALUES (?1, ?2, 'outbound', 'text', ?3, 'sent')",
                        rusqlite::params![id, phone, message],
                    )?;
                    Ok(json!({}))
                })
                .await;
            ok_resp(json!({ "ok": true, "id": id_ret, "status": "sent" }))
        }
        Ok(resp) => {
            let st_code = resp.status();
            let err_txt = format!("wa-worker HTTP {st_code}");
            let err_clone = err_txt.clone();
            let _ = state
                .db
                .write(move |conn| {
                    ensure_w2b_tables(conn)?;
                    conn.execute(
                        "INSERT INTO whatsapp_messages (id, phone, direction, message_type, body, status, error_message)
                         VALUES (?1, ?2, 'outbound', 'text', ?3, 'failed', ?4)",
                        rusqlite::params![id, phone, message, err_clone],
                    )?;
                    Ok(json!({}))
                })
                .await;
            err_resp(StatusCode::BAD_GATEWAY, err_txt)
        }
        Err(e) => {
            let err_txt = format!("wa-worker unreachable: {e}");
            let err_clone = err_txt.clone();
            let _ = state
                .db
                .write(move |conn| {
                    ensure_w2b_tables(conn)?;
                    conn.execute(
                        "INSERT INTO whatsapp_messages (id, phone, direction, message_type, body, status, error_message)
                         VALUES (?1, ?2, 'outbound', 'text', ?3, 'failed', ?4)",
                        rusqlite::params![id, phone, message, err_clone],
                    )?;
                    Ok(json!({}))
                })
                .await;
            err_resp(StatusCode::SERVICE_UNAVAILABLE, err_txt)
        }
    }
}

async fn whatsapp_messages_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    list_wa_messages(state, None).await
}

async fn whatsapp_inbox_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    list_wa_messages(state, Some("inbound")).await
}

async fn list_wa_messages(
    state: AppState,
    direction: Option<&'static str>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, phone, direction, message_type, body, status, error_message, created_at
             FROM whatsapp_messages
             WHERE (?1 IS NULL OR direction = ?1)
             ORDER BY created_at DESC LIMIT 200",
        )?;
        let rows = stmt
            .query_map([direction], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "phone": r.get::<_, String>(1)?,
                    "direction": r.get::<_, String>(2)?,
                    "message_type": r.get::<_, String>(3)?,
                    "body": r.get::<_, String>(4)?,
                    "status": r.get::<_, String>(5)?,
                    "error_message": r.get::<_, Option<String>>(6)?,
                    "created_at": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(messages) => ok_resp(json!({ "messages": messages })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn whatsapp_inbox_reply_handler(
    State(state): State<AppState>,
    AxumPath(message_id): AxumPath<String>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let reply_text = body
        .get("message")
        .or_else(|| body.get("reply"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if reply_text.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Reply message is required");
    }
    let phone_res = db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        conn.query_row(
            "SELECT phone FROM whatsapp_messages WHERE id = ?1",
            [&message_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(anyhow::Error::from)
    })
    .await;
    match phone_res {
        Ok(Some(phone)) => {
            whatsapp_send_handler(
                State(state),
                Json(json!({ "phone": phone, "message": reply_text })),
            )
            .await
        }
        Ok(None) => err_resp(StatusCode::NOT_FOUND, "Inbound message not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn whatsapp_list_blocklist_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT phone, reason, created_at FROM whatsapp_blocklist ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "phone": r.get::<_, String>(0)?,
                    "reason": r.get::<_, Option<String>>(1)?,
                    "created_at": r.get::<_, String>(2)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(list) => ok_resp(json!({ "blocklist": list })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn whatsapp_add_blocklist_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let phone = body
        .get("phone")
        .and_then(|v| v.as_str())
        .map(normalize_phone_digits)
        .unwrap_or_default();
    if phone.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Valid phone number is required");
    }
    let reason = body
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("Opted out")
        .to_string();
    let p_ret = phone.clone();
    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            conn.execute(
                "INSERT INTO whatsapp_blocklist (phone, reason) VALUES (?1, ?2)
                 ON CONFLICT(phone) DO UPDATE SET reason = excluded.reason",
                rusqlite::params![phone, reason],
            )?;
            Ok(json!({ "ok": true, "phone": p_ret }))
        })
        .await
    {
        Ok(v) => created_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn whatsapp_delete_blocklist_handler(
    State(state): State<AppState>,
    AxumPath(phone): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    let digits = normalize_phone_digits(&phone);
    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let deleted = conn.execute(
                "DELETE FROM whatsapp_blocklist WHERE phone = ?1 OR phone = ?2",
                rusqlite::params![phone, digits],
            )?;
            Ok(json!({ "deleted": deleted > 0 }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn whatsapp_winback_candidates_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let inactive_days: i64 = conn
            .query_row(
                "SELECT inactive_days_threshold FROM whatsapp_winback_settings WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(30);
        let cutoff = format!("-{inactive_days} days");
        let mut stmt = conn.prepare(
            "SELECT c.id, c.name, c.phone, c.loyalty_points, c.last_visit_at
             FROM customers c
             LEFT JOIN whatsapp_blocklist b ON b.phone = c.phone_digits
             WHERE c.is_active = 1 AND b.phone IS NULL
               AND c.phone IS NOT NULL AND c.phone != ''
               AND (c.last_visit_at IS NULL OR c.last_visit_at <= datetime('now', ?1))
             ORDER BY c.loyalty_points DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map([&cutoff], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "phone": r.get::<_, String>(2)?,
                    "loyalty_points": r.get::<_, i64>(3)?,
                    "last_visit_at": r.get::<_, Option<String>>(4)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(candidates) => ok_resp(json!({ "candidates": candidates })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn whatsapp_winback_vouchers_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT v.id, v.customer_id, COALESCE(c.name, ''), v.code, v.discount_type, v.discount_value,
                    v.min_order_total, v.expires_at, v.redeemed_at, v.created_at
             FROM customer_winback_vouchers v
             LEFT JOIN customers c ON c.id = v.customer_id
             ORDER BY v.created_at DESC LIMIT 200",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "customer_id": r.get::<_, Option<String>>(1)?,
                    "customer_name": r.get::<_, String>(2)?,
                    "code": r.get::<_, String>(3)?,
                    "discount_type": r.get::<_, String>(4)?,
                    "discount_value": r.get::<_, f64>(5)?,
                    "min_order_total": r.get::<_, f64>(6)?,
                    "expires_at": r.get::<_, String>(7)?,
                    "redeemed_at": r.get::<_, Option<String>>(8)?,
                    "created_at": r.get::<_, String>(9)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(vouchers) => ok_resp(json!({ "vouchers": vouchers })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn whatsapp_winback_run_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            ensure_w2b_tables(conn)?;
            let (inactive_days, discount_type, discount_value, min_order, expiry_days): (
                i64,
                String,
                f64,
                f64,
                i64,
            ) = conn.query_row(
                "SELECT inactive_days_threshold, discount_type, discount_value, min_order_total, voucher_expiry_days
                 FROM whatsapp_winback_settings WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            let cutoff = format!("-{inactive_days} days");
            let mut stmt = conn.prepare(
                "SELECT c.id FROM customers c
                 LEFT JOIN whatsapp_blocklist b ON b.phone = c.phone_digits
                 WHERE c.is_active = 1 AND b.phone IS NULL
                   AND (c.last_visit_at IS NULL OR c.last_visit_at <= datetime('now', ?1))
                 LIMIT 50",
            )?;
            let ids = stmt
                .query_map([&cutoff], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);

            let expires_at = (Utc::now() + chrono::Duration::days(expiry_days)).to_rfc3339();
            let mut generated = 0_i64;
            for cid in ids {
                let id = format!("WB-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
                let code = format!("WB{}", Uuid::new_v4().to_string()[..6].to_ascii_uppercase());
                let sig = hex::encode(Sha256::digest(format!("{id}|{cid}|{code}").as_bytes()));
                conn.execute(
                    "INSERT INTO customer_winback_vouchers
                        (id, customer_id, code, discount_type, discount_value, min_order_total, signature_hex, expires_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![id, cid, code, discount_type, discount_value, min_order, sig, expires_at],
                )?;
                generated += 1;
            }
            Ok(json!({ "ok": true, "vouchers_generated": generated }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn whatsapp_winback_get_settings_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        conn.query_row(
            "SELECT enabled, inactive_days_threshold, discount_type, discount_value, min_order_total, voucher_expiry_days, message_template
             FROM whatsapp_winback_settings WHERE id = 1",
            [],
            |r| {
                Ok(json!({
                    "enabled": r.get::<_, i64>(0)? != 0,
                    "inactive_days_threshold": r.get::<_, i64>(1)?,
                    "discount_type": r.get::<_, String>(2)?,
                    "discount_value": r.get::<_, f64>(3)?,
                    "min_order_total": r.get::<_, f64>(4)?,
                    "voucher_expiry_days": r.get::<_, i64>(5)?,
                    "message_template": r.get::<_, String>(6)?,
                }))
            },
        )
        .map_err(anyhow::Error::from)
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn whatsapp_winback_put_settings_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let enabled = body
                .get("enabled")
                .and_then(|v| v.as_bool())
                .map(|b| if b { 1 } else { 0 });
            let days = body.get("inactive_days_threshold").and_then(|v| v.as_i64());
            let dtype = body
                .get("discount_type")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let dval = body.get("discount_value").and_then(|v| v.as_f64());
            let min_ord = body.get("min_order_total").and_then(|v| v.as_f64());
            let exp_days = body.get("voucher_expiry_days").and_then(|v| v.as_i64());
            let tmpl = body
                .get("message_template")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            conn.execute(
                "UPDATE whatsapp_winback_settings
                 SET enabled = COALESCE(?1, enabled),
                     inactive_days_threshold = COALESCE(?2, inactive_days_threshold),
                     discount_type = COALESCE(?3, discount_type),
                     discount_value = COALESCE(?4, discount_value),
                     min_order_total = COALESCE(?5, min_order_total),
                     voucher_expiry_days = COALESCE(?6, voucher_expiry_days),
                     message_template = COALESCE(?7, message_template),
                     updated_at = datetime('now')
                 WHERE id = 1",
                rusqlite::params![enabled, days, dtype, dval, min_ord, exp_days, tmpl],
            )?;
            Ok(json!({ "ok": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn whatsapp_winback_redeem_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let code = body
        .get("code")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if code.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Voucher code is required");
    }
    let order_id = body
        .get("order_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    match state
        .db
        .write(move |conn| {
            let row: Option<(String, Option<String>, String)> = conn
                .query_row(
                    "SELECT id, redeemed_at, expires_at FROM customer_winback_vouchers WHERE code = ?1",
                    [&code],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((id, redeemed_at, expires_at)) = row else {
                return Err(ApiError(StatusCode::NOT_FOUND, "Voucher not found".to_string()).into());
            };
            if redeemed_at.is_some() {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "Voucher has already been redeemed".to_string(),
                )
                .into());
            }
            if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires_at)
                && exp.with_timezone(&Utc) < Utc::now() {
                    return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, "Voucher expired".to_string()).into());
                }
            conn.execute(
                "UPDATE customer_winback_vouchers SET redeemed_at = datetime('now'), redeemed_order_id = ?1 WHERE id = ?2",
                rusqlite::params![order_id, id],
            )?;
            Ok(json!({ "ok": true, "redeemed": true, "code": code }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Google Drive & Cloud Sync
// ---------------------------------------------------------------------------

async fn get_google_drive_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        let client_id = map.get("google_drive_client_id").cloned().unwrap_or_default();
        let connected = map
            .get("google_drive_refresh_token")
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        Ok(json!({
            "configured": !client_id.is_empty(),
            "connected": connected,
            "folder_name": map.get("google_drive_folder_name").cloned().unwrap_or_else(|| "OrderiX Backups".to_string()),
            "auto_backup_enabled": map.get("google_drive_auto_backup").map(|v| v == "true" || v == "1").unwrap_or(false),
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn put_google_drive_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(
        &s,
        body,
        &[
            "google_drive_client_id",
            "google_drive_client_secret",
            "google_drive_folder_name",
            "google_drive_auto_backup",
        ],
    )
    .await
}

async fn google_drive_auth_url_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let redirect_uri = body
        .get("redirect_uri")
        .and_then(|v| v.as_str())
        .unwrap_or("http://127.0.0.1:3001/api/settings/google-drive/callback");
    let client_id = db_read(&state.db, |conn| {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'google_drive_client_id'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.unwrap_or_default())
    })
    .await
    .unwrap_or_default();

    if client_id.trim().is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "Google Drive OAuth client_id is not configured",
                "configured": false,
            })),
        );
    }
    let encode_uri = |s: &str| -> String {
        let mut out = String::with_capacity(s.len());
        for b in s.as_bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(*b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out
    };
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=https://www.googleapis.com/auth/drive.file&access_type=offline&prompt=consent",
        encode_uri(client_id.trim()),
        encode_uri(redirect_uri),
    );
    ok_resp(json!({ "auth_url": url, "configured": true }))
}

async fn google_drive_exchange_code_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let code = body
        .get("code")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if code.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Authorization code is required");
    }
    if *state.offline_mode.read().await {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive token exchange unavailable in Offline Mode",
        );
    }
    let creds = db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        Ok((
            map.get("google_drive_client_id")
                .cloned()
                .unwrap_or_default(),
            map.get("google_drive_client_secret")
                .cloned()
                .unwrap_or_default(),
        ))
    })
    .await
    .unwrap_or_default();
    if creds.0.is_empty() || creds.1.is_empty() {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive OAuth credentials are not configured",
        );
    }
    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    let redirect_uri = body
        .get("redirect_uri")
        .and_then(|v| v.as_str())
        .unwrap_or("http://127.0.0.1:3001/api/settings/google-drive/callback");
    let resp = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code.as_str()),
            ("client_id", creds.0.as_str()),
            ("client_secret", creds.1.as_str()),
            ("redirect_uri", redirect_uri),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await;
    match resp {
        Ok(r) if r.status().is_success() => {
            let tok = r.json::<Value>().await.unwrap_or_else(|_| json!({}));
            if let Some(rt) = tok
                .get("refresh_token")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
            {
                let _ = state
                    .db
                    .write(move |conn| {
                        conn.execute(
                            "INSERT INTO settings (key, value, updated_at) VALUES ('google_drive_refresh_token', ?1, datetime('now'))
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                            [&rt],
                        )?;
                        Ok(json!({}))
                    })
                    .await;
            }
            ok_resp(json!({ "connected": true }))
        }
        Ok(r) => err_resp(
            StatusCode::BAD_GATEWAY,
            format!(
                "Google OAuth token exchange failed with HTTP {}",
                r.status()
            ),
        ),
        Err(e) => err_resp(StatusCode::SERVICE_UNAVAILABLE, e.to_string()),
    }
}

async fn google_drive_backup_now_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    let has_token = db_read(&state.db, |conn| {
        let rt: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'google_drive_refresh_token'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(rt.map(|s| !s.trim().is_empty()).unwrap_or(false))
    })
    .await
    .unwrap_or(false);

    if !has_token {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "Google Drive is not connected/configured",
                "configured": false,
                "status": "not_configured",
            })),
        );
    }
    if *state.offline_mode.read().await {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive upload blocked while Offline Mode is enabled",
        );
    }

    let job_id = format!("DRV-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let j_ret = job_id.clone();
    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            conn.execute(
                "INSERT INTO drive_backup_jobs (id, status, file_name, error_message)
                 VALUES (?1, 'queued', NULL, NULL)",
                [&job_id],
            )?;
            Ok(json!({ "job_id": j_ret, "status": "queued" }))
        })
        .await
    {
        Ok(v) => created_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn google_drive_backups_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, status, file_name, size_bytes, error_message, created_at, completed_at
             FROM drive_backup_jobs ORDER BY created_at DESC LIMIT 50",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "status": r.get::<_, String>(1)?,
                    "file_name": r.get::<_, Option<String>>(2)?,
                    "size_bytes": r.get::<_, i64>(3)?,
                    "error_message": r.get::<_, Option<String>>(4)?,
                    "created_at": r.get::<_, String>(5)?,
                    "completed_at": r.get::<_, Option<String>>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(jobs) => ok_resp(json!({ "backups": jobs, "jobs": jobs })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn google_drive_job_status_handler(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        conn.query_row(
            "SELECT id, status, file_name, size_bytes, error_message, created_at, completed_at
             FROM drive_backup_jobs WHERE id = ?1",
            [&job_id],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "status": r.get::<_, String>(1)?,
                    "file_name": r.get::<_, Option<String>>(2)?,
                    "size_bytes": r.get::<_, i64>(3)?,
                    "error_message": r.get::<_, Option<String>>(4)?,
                    "created_at": r.get::<_, String>(5)?,
                    "completed_at": r.get::<_, Option<String>>(6)?,
                }))
            },
        )
        .optional()
        .map_err(anyhow::Error::from)
    })
    .await
    {
        Ok(Some(job)) => ok_resp(json!({ "found": true, "job": job })),
        Ok(None) => ok_resp(json!({ "found": false, "job": null })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn google_drive_disconnect_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            conn.execute(
                "DELETE FROM settings WHERE key IN ('google_drive_refresh_token', 'google_drive_access_token')",
                [],
            )?;
            Ok(json!({ "connected": false }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn get_cloud_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        let url = map.get("cloud_sync_url").cloned().unwrap_or_default();
        let enabled = map
            .get("cloud_sync_enabled")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        Ok(json!({
            "configured": !url.trim().is_empty(),
            "enabled": enabled,
            "cloud_sync_url": url,
            "last_sync_at": map.get("cloud_last_sync_at").cloned(),
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn put_cloud_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if let Some(url) = body.get("cloud_sync_url").and_then(|v| v.as_str())
        && !url.trim().is_empty()
        && let Err(e) = validate_outbound_url(url, false)
    {
        return err_resp(StatusCode::BAD_REQUEST, e.to_string());
    }
    put_settings_subset(
        &s,
        body,
        &["cloud_sync_url", "cloud_sync_enabled", "cloud_branch_id"],
    )
    .await
}

async fn cloud_test_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let offline = *state.offline_mode.read().await;
    let url = db_read(&state.db, |conn| {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'cloud_sync_url'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.unwrap_or_default())
    })
    .await
    .unwrap_or_default();
    if url.trim().is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(
                json!({ "ok": false, "configured": false, "error": "Cloud sync URL is not configured" }),
            ),
        );
    }
    let parsed = match validate_outbound_url(&url, offline) {
        Ok(u) => u,
        Err(e) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "ok": false, "offline": offline, "error": e.to_string() })),
            );
        }
    };
    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    match client.get(parsed).send().await {
        Ok(resp) => ok_resp(
            json!({ "ok": resp.status().is_success(), "http_status": resp.status().as_u16() }),
        ),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn cloud_sync_now_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let offline = *state.offline_mode.read().await;
    if offline {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Cloud sync unavailable while Offline Mode is enabled",
        );
    }
    let url = db_read(&state.db, |conn| {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'cloud_sync_url'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.unwrap_or_default())
    })
    .await
    .unwrap_or_default();
    if url.trim().is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(
                json!({ "ok": false, "configured": false, "error": "Cloud sync URL is not configured" }),
            ),
        );
    }
    let parsed = match validate_outbound_url(&url, offline) {
        Ok(u) => u,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let Ok(client) = build_http_client() else {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed");
    };
    match client
        .post(parsed)
        .json(&json!({ "ping": true }))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let now = Utc::now().to_rfc3339();
            let now_ret = now.clone();
            let _ = state
                .db
                .write(move |conn| {
                    conn.execute(
                        "INSERT INTO settings (key, value, updated_at) VALUES ('cloud_last_sync_at', ?1, datetime('now'))
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                        [&now],
                    )?;
                    Ok(json!({}))
                })
                .await;
            ok_resp(json!({ "ok": true, "synced_at": now_ret }))
        }
        Ok(resp) => err_resp(
            StatusCode::BAD_GATEWAY,
            format!("Cloud relay returned HTTP {}", resp.status()),
        ),
        Err(e) => err_resp(StatusCode::SERVICE_UNAVAILABLE, e.to_string()),
    }
}

async fn cloud_status_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    get_cloud_handler(State(state)).await
}

async fn google_drive_destinations_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        Ok(json!({
            "folder_name": map.get("google_drive_folder_name").cloned().unwrap_or_else(|| "OrderiX Backups".to_string()),
            "destinations": [{
                "id": "default",
                "name": map.get("google_drive_folder_name").cloned().unwrap_or_else(|| "OrderiX Backups".to_string()),
            }],
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn google_drive_restore_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    if *state.offline_mode.read().await {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google Drive restore unavailable while Offline Mode is enabled",
        );
    }
    let has_token = db_read(&state.db, |conn| {
        let rt: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'google_drive_refresh_token'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(rt.map(|s| !s.trim().is_empty()).unwrap_or(false))
    })
    .await
    .unwrap_or(false);
    if !has_token {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "Google Drive is not connected/configured",
                "configured": false,
            })),
        );
    }
    err_resp(
        StatusCode::BAD_REQUEST,
        "file_id is required to restore from Google Drive",
    )
}

async fn cloud_account_get_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        let email = map.get("cloud_account_email").cloned();
        Ok(json!({
            "configured": email.as_ref().map(|s| !s.is_empty()).unwrap_or(false),
            "email": email,
            "branch_id": map.get("cloud_branch_id").cloned(),
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn cloud_account_put_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(&s, body, &["cloud_account_email", "cloud_branch_id"]).await
}

async fn cloud_account_prefs_get_handler(State(s): State<AppState>) -> (StatusCode, Json<Value>) {
    get_settings_subset(&s, &["cloud_sync_enabled", "cloud_sync_interval_min"]).await
}

async fn cloud_account_prefs_put_handler(
    State(s): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    put_settings_subset(&s, body, &["cloud_sync_enabled", "cloud_sync_interval_min"]).await
}

async fn cloud_account_verify_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    cloud_test_handler(State(state)).await
}

async fn cloud_delete_data_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('cloud_delete_status', 'requested', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = 'requested', updated_at = datetime('now')",
                [],
            )?;
            Ok(json!({ "status": "requested" }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn cloud_delete_data_cancel_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('cloud_delete_status', 'cancelled', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = 'cancelled', updated_at = datetime('now')",
                [],
            )?;
            Ok(json!({ "status": "cancelled" }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn cloud_delete_data_status_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let status: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'cloud_delete_status'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "idle".to_string());
        Ok(json!({ "status": status }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn cloud_register_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if *state.offline_mode.read().await {
        return err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "Cannot register cloud relay while Offline Mode is enabled",
        );
    }
    let url = db_read(&state.db, |conn| {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'cloud_sync_url'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val.unwrap_or_default())
    })
    .await
    .unwrap_or_default();
    if url.trim().is_empty()
        && body
            .get("cloud_sync_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .is_empty()
    {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "configured": false,
                "error": "Cloud sync URL is not configured",
            })),
        );
    }
    put_cloud_handler(State(state), Json(body)).await
}

async fn cloud_stop_all_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('cloud_sync_enabled', 'false', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = 'false', updated_at = datetime('now')",
                [],
            )?;
            Ok(json!({ "stopped": true, "enabled": false }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Mobile Devices & Pairing Codes
// ---------------------------------------------------------------------------

async fn list_mobile_devices_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, device_name, device_role, last_seen_at, is_active, created_at
             FROM mobile_paired_devices WHERE is_active = 1 ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "device_name": r.get::<_, String>(1)?,
                    "device_role": r.get::<_, String>(2)?,
                    "last_seen_at": r.get::<_, Option<String>>(3)?,
                    "is_active": r.get::<_, i64>(4)? != 0,
                    "created_at": r.get::<_, String>(5)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(devices) => ok_resp(json!({ "devices": devices })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn register_mobile_device_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let device_name = body
        .get("device_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("OrderiX Mobile")
        .to_string();
    let device_role = body
        .get("device_role")
        .and_then(|v| v.as_str())
        .unwrap_or("waiter")
        .to_string();
    let code = body
        .get("pairing_code")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let id = format!("MOB-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let id_ret = id.clone();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let stored_code: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'mobile_pairing_code'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(ref sc) = stored_code
                && !sc.is_empty() && !code.is_empty() && sc != &code {
                    return Err(ApiError(StatusCode::FORBIDDEN, "Invalid pairing code".to_string()).into());
                }
            let token_hash = hash_secret(&Uuid::new_v4().to_string());
            conn.execute(
                "INSERT INTO mobile_paired_devices (id, device_name, device_role, token_hash, last_seen_at, is_active)
                 VALUES (?1, ?2, ?3, ?4, datetime('now'), 1)",
                rusqlite::params![id, device_name, device_role, token_hash],
            )?;
            Ok(json!({ "id": id_ret, "device_name": device_name, "device_role": device_role }))
        })
        .await
    {
        Ok(v) => created_resp(v),
        Err(e) => map_write_err(e),
    }
}

fn generate_6digit_code() -> String {
    let mut bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut bytes);
    let num = u32::from_le_bytes(bytes) % 900_000 + 100_000;
    num.to_string()
}

async fn get_mobile_pairing_code_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match state
        .db
        .write(|conn| {
            let existing: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'mobile_pairing_code'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let code = match existing {
                Some(c) if !c.trim().is_empty() => c,
                _ => {
                    let c = generate_6digit_code();
                    conn.execute(
                        "INSERT INTO settings (key, value, updated_at) VALUES ('mobile_pairing_code', ?1, datetime('now'))
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                        [&c],
                    )?;
                    c
                }
            };
            Ok(json!({ "pairing_code": code }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn rotate_mobile_pairing_code_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    let new_code = generate_6digit_code();
    let code_ret = new_code.clone();
    match state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('mobile_pairing_code', ?1, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                [&new_code],
            )?;
            Ok(json!({ "pairing_code": code_ret, "rotated": true }))
        })
        .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Support Tickets (Auth & Pre-Login, backed by support_ticket_outbox)
// ---------------------------------------------------------------------------

async fn support_ticket_profile_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        Ok(json!({
            "store_name": map.get("store_name").or_else(|| map.get("business_name")).cloned().unwrap_or_else(|| "OrderiX Store".to_string()),
            "email": map.get("store_email").cloned(),
            "phone": map.get("phone").cloned(),
            "country": map.get("country").cloned().unwrap_or_else(|| "EG".to_string()),
            "app_version": env!("CARGO_PKG_VERSION"),
            "runtime": "rust",
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn support_ticket_pre_login_profile_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        let map = load_settings_map(conn)?;
        // Intentionally omit PII (email/phone/staff names) before authentication
        Ok(json!({
            "country": map.get("country").cloned().unwrap_or_else(|| "EG".to_string()),
            "app_version": env!("CARGO_PKG_VERSION"),
            "runtime": "rust",
            "pre_login": true,
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn support_ticket_diagnostics_preview_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
        let schema_version: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
        let orders_count: i64 = conn.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))?;
        let outbox_pending: i64 = conn.query_row(
            "SELECT COUNT(*) FROM support_ticket_outbox WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )?;
        Ok(json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "schema_version": schema_version,
            "db_integrity": integrity,
            "orders_count": orders_count,
            "pending_tickets": outbox_pending,
            "platform": std::env::consts::OS,
        }))
    })
    .await
    {
        Ok(v) => ok_resp(v),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn support_ticket_status_handler(
    State(state): State<AppState>,
    AxumPath(client_ticket_id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, move |conn| {
        ensure_w2b_tables(conn)?;
        conn.query_row(
            "SELECT client_ticket_id, status, subject, category, severity, remote_ticket_id, last_error, created_at, updated_at
             FROM support_ticket_outbox WHERE client_ticket_id = ?1",
            [&client_ticket_id],
            |r| {
                Ok(json!({
                    "client_ticket_id": r.get::<_, String>(0)?,
                    "status": r.get::<_, String>(1)?,
                    "subject": r.get::<_, String>(2)?,
                    "category": r.get::<_, String>(3)?,
                    "severity": r.get::<_, String>(4)?,
                    "remote_ticket_id": r.get::<_, Option<String>>(5)?,
                    "last_error": r.get::<_, Option<String>>(6)?,
                    "created_at": r.get::<_, String>(7)?,
                    "updated_at": r.get::<_, String>(8)?,
                }))
            },
        )
        .optional()
        .map_err(anyhow::Error::from)
    })
    .await
    {
        Ok(Some(ticket)) => ok_resp(json!({ "found": true, "ticket": ticket })),
        Ok(None) => err_resp(StatusCode::NOT_FOUND, "Support ticket not found"),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn list_support_tickets_handler(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT client_ticket_id, status, subject, category, severity, pre_login, created_at, updated_at
             FROM support_ticket_outbox ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "client_ticket_id": r.get::<_, String>(0)?,
                    "status": r.get::<_, String>(1)?,
                    "subject": r.get::<_, String>(2)?,
                    "category": r.get::<_, String>(3)?,
                    "severity": r.get::<_, String>(4)?,
                    "pre_login": r.get::<_, i64>(5)? != 0,
                    "created_at": r.get::<_, String>(6)?,
                    "updated_at": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(tickets) => ok_resp(json!({ "tickets": tickets })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn submit_support_ticket_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    insert_support_ticket(&state, body, false).await
}

async fn submit_support_ticket_pre_login_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    insert_support_ticket(&state, body, true).await
}

async fn insert_support_ticket(
    state: &AppState,
    body: Value,
    pre_login: bool,
) -> (StatusCode, Json<Value>) {
    let subject = body
        .get("subject")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let description = body
        .get("description")
        .or_else(|| body.get("message"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if subject.is_empty() || description.is_empty() {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "subject and description are required",
        );
    }
    let category = body
        .get("category")
        .and_then(|v| v.as_str())
        .unwrap_or("general")
        .to_string();
    let severity = body
        .get("severity")
        .and_then(|v| v.as_str())
        .unwrap_or("normal")
        .to_string();
    let contact_email = body
        .get("contact_email")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let client_ticket_id = body
        .get("client_ticket_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("TKT-{}", Uuid::new_v4().to_string()[..10].to_uppercase()));
    let cid_ret = client_ticket_id.clone();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            conn.execute(
                "INSERT INTO support_ticket_outbox
                    (client_ticket_id, subject, category, severity, description, contact_email, pre_login, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'queued')
                 ON CONFLICT(client_ticket_id) DO NOTHING",
                rusqlite::params![
                    client_ticket_id,
                    subject,
                    category,
                    severity,
                    description,
                    contact_email,
                    if pre_login { 1 } else { 0 }
                ],
            )?;
            Ok(json!({
                "ok": true,
                "client_ticket_id": cid_ret,
                "status": "queued",
                "pre_login": pre_login,
            }))
        })
        .await
    {
        Ok(v) => created_resp(v),
        Err(e) => map_write_err(e),
    }
}

// ---------------------------------------------------------------------------
// Diagnostics & Owner Assist
// ---------------------------------------------------------------------------

async fn list_diagnostic_events_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, event_type, severity, component, message, context_json, created_at
             FROM diagnostic_events_log ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "event_type": r.get::<_, String>(1)?,
                    "severity": r.get::<_, String>(2)?,
                    "component": r.get::<_, String>(3)?,
                    "message": r.get::<_, String>(4)?,
                    "context_json": r.get::<_, Option<String>>(5)?,
                    "created_at": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
    {
        Ok(events) => ok_resp(json!({ "events": events })),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn record_diagnostic_event_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let event_type = body
        .get("event_type")
        .and_then(|v| v.as_str())
        .unwrap_or("runtime")
        .to_string();
    let severity = body
        .get("severity")
        .and_then(|v| v.as_str())
        .unwrap_or("info")
        .to_string();
    let component = body
        .get("component")
        .and_then(|v| v.as_str())
        .unwrap_or("pos")
        .to_string();
    let message = body
        .get("message")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if message.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Diagnostic message is required");
    }
    let ctx_json = body.get("context").map(|v| v.to_string());
    let id = format!("DIAG-{}", Uuid::new_v4().to_string()[..8].to_uppercase());
    let id_ret = id.clone();

    match state
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            conn.execute(
                "INSERT INTO diagnostic_events_log (id, event_type, severity, component, message, context_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![id, event_type, severity, component, message, ctx_json],
            )?;
            Ok(json!({ "ok": true, "id": id_ret }))
        })
        .await
    {
        Ok(v) => created_resp(v),
        Err(e) => map_write_err(e),
    }
}

async fn owner_assist_diagnostics_handler(
    State(state): State<AppState>,
) -> (StatusCode, Json<Value>) {
    match db_read(&state.db, |conn| {
        ensure_w2b_tables(conn)?;
        let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
        let collisions = detect_duplicates_readonly(conn)?;
        let open_shifts: i64 = conn.query_row(
            "SELECT COUNT(*) FROM cash_sessions WHERE status = 'open'",
            [],
            |r| r.get(0),
        )?;
        let recent_errors: i64 = conn.query_row(
            "SELECT COUNT(*) FROM diagnostic_events_log WHERE severity IN ('error', 'critical')",
            [],
            |r| r.get(0),
        )?;
        let high_anomalies: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pos_anomaly_logs WHERE severity IN ('high', 'critical')",
            [],
            |r| r.get(0),
        )?;
        Ok(json!({
            "healthy": integrity.eq_ignore_ascii_case("ok") && collisions.is_empty(),
            "db_integrity": integrity,
            "duplicate_collisions_count": collisions.len(),
            "open_cash_sessions": open_shifts,
            "recent_error_events": recent_errors,
            "high_severity_anomalies": high_anomalies,
            "offline_mode": false,
        }))
    })
    .await
    {
        Ok(mut v) => {
            if let Some(obj) = v.as_object_mut() {
                obj.insert(
                    "offline_mode".to_string(),
                    Value::Bool(*state.offline_mode.read().await),
                );
            }
            ok_resp(v)
        }
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}
