use axum::Router;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::currencies_catalog::GLOBAL_CURRENCIES;
use crate::eta::{
    ETA_API_BASE_PREPROD, ETA_ID_SERVER_PREPROD, EtaReceiptV12Input, serialize_eta_v12_receipt,
};
use crate::payroll_exports::{
    SalaryDisbursementRow, compute_egypt_nosi_minor, generate_iso20022_pain001_xml,
    generate_wps_sif,
};
use crate::psp_registry::{find_psp, list_psps_for_country, verify_psp_webhook_hmac_hex};
use crate::security::AuthenticatedUser;
use crate::server::AppState;

pub fn build_global_ops_router() -> Router<AppState> {
    Router::new()
        .route("/api/payments/psps", get(list_psps_handler))
        .route(
            "/api/payments/psps/{provider}/verify-webhook",
            post(verify_psp_webhook_handler),
        )
        .route(
            "/api/payments/psps/{provider}/charge",
            post(psp_charge_handler),
        )
        .route(
            "/api/payments/psps/{provider}/refund",
            post(psp_refund_handler),
        )
        .route(
            "/api/payments/psps/transactions",
            get(list_psp_transactions_handler),
        )
        .route("/api/fiscal/eta/v12/preview", post(eta_v12_preview_handler))
        .route("/api/fiscal/eta/v12/submit", post(eta_v12_submit_handler))
        .route("/api/fiscal/eta/v12/queue", get(eta_v12_queue_handler))
        .route("/api/currency/catalog", get(currency_catalog_handler))
        .route("/api/hr/payroll/egypt-nosi", post(egypt_nosi_handler))
        .route(
            "/api/hr/payroll/export/pain001",
            post(export_pain001_handler),
        )
        .route(
            "/api/hr/payroll/export/wps-sif",
            post(export_wps_sif_handler),
        )
        .route("/api/payments/fx/convert", post(fx_convert_handler))
        .route(
            "/api/catalog/search-fuzzy",
            get(arabic_fuzzy_search_handler),
        )
        .route("/api/hr/payroll/tip-pool", post(tip_pool_handler))
        .route("/api/inventory/uom/convert", post(uom_convert_handler))
        .route("/api/audit/verify-chain", get(verify_bill_chain_handler))
        .route(
            "/api/catalog/price-books",
            get(list_price_books_handler).post(upsert_price_book_handler),
        )
        .route("/api/catalog/bulk-reprice", post(bulk_reprice_handler))
        .route(
            "/api/catalog/products/{id}/auto-86",
            post(product_auto_86_handler),
        )
        .route(
            "/api/loyalty/gift-cards/issue",
            post(gift_card_issue_handler),
        )
        .route(
            "/api/loyalty/gift-cards/{account_id}",
            get(gift_card_get_handler),
        )
        .route(
            "/api/loyalty/gift-cards/redeem",
            post(gift_card_redeem_handler),
        )
        .route("/api/crm/nps", post(crm_nps_submit_handler))
        .route("/api/crm/nps/summary", get(crm_nps_summary_handler))
}

fn require_payroll_role(
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> Result<(), (StatusCode, Json<Value>)> {
    if let Some(Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "accountant" | "hr" | "auditor"
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions for payroll export" })),
        ));
    }
    Ok(())
}

async fn list_psps_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let explicit_country = q.get("country").cloned();
    let country = match explicit_country {
        Some(c) if !c.trim().is_empty() => c,
        _ => st
            .db
            .read(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT value FROM settings WHERE key = 'country'",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap_or_default())
            })
            .unwrap_or_default(),
    };
    let providers = if country.trim().is_empty() {
        crate::psp_registry::PSP_REGISTRY.iter().collect::<Vec<_>>()
    } else {
        list_psps_for_country(&country)
    };
    (
        StatusCode::OK,
        Json(json!({ "country": country.to_ascii_uppercase(), "providers": providers })),
    )
}

#[derive(Deserialize)]
struct VerifyWebhookReq {
    secret: String,
    payload: String,
    signature_hex: String,
}

async fn verify_psp_webhook_handler(
    AxumPath(provider): AxumPath<String>,
    Json(req): Json<VerifyWebhookReq>,
) -> impl IntoResponse {
    let Some(spec) = find_psp(&provider) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Unknown PSP provider: {provider}") })),
        );
    };
    if !spec.supports_hmac_webhook {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("PSP {} does not support HMAC webhooks", spec.id) })),
        );
    }
    let valid =
        verify_psp_webhook_hmac_hex(&req.secret, req.payload.as_bytes(), &req.signature_hex);
    (
        StatusCode::OK,
        Json(json!({ "provider": spec.id, "valid": valid })),
    )
}

async fn eta_v12_preview_handler(Json(req): Json<EtaReceiptV12Input>) -> impl IntoResponse {
    match serialize_eta_v12_receipt(&req) {
        Ok(out) => (StatusCode::OK, Json(json!(out))).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct EtaV12SubmitReq {
    receipt: EtaReceiptV12Input,
    id_server_url: Option<String>,
    api_base_url: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
}

fn ensure_global_ops_tables(conn: &rusqlite::Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS eta_submission_queue (
            receipt_uuid TEXT PRIMARY KEY,
            receipt_number TEXT NOT NULL,
            receipt_type TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            qr_url TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'queued',
            attempts INTEGER NOT NULL DEFAULT 0,
            eta_submission_uuid TEXT,
            last_error TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            submitted_at TEXT
        );
        CREATE TABLE IF NOT EXISTS psp_transactions (
            id TEXT PRIMARY KEY,
            idempotency_key TEXT NOT NULL UNIQUE,
            provider TEXT NOT NULL,
            order_id TEXT,
            amount_minor INTEGER NOT NULL,
            currency TEXT NOT NULL,
            status TEXT NOT NULL,
            provider_ref TEXT,
            checkout_url TEXT,
            refund_minor INTEGER NOT NULL DEFAULT 0,
            raw_response TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS price_books (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            channel TEXT NOT NULL,
            multiplier_bps INTEGER NOT NULL DEFAULT 10000,
            schedule_window TEXT,
            is_active INTEGER NOT NULL DEFAULT 1,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS guest_nps_feedback (
            id TEXT PRIMARY KEY,
            order_id TEXT,
            customer_id TEXT,
            rating INTEGER NOT NULL,
            comment TEXT,
            route_action TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

async fn eta_v12_submit_handler(
    State(st): State<AppState>,
    Json(req): Json<EtaV12SubmitReq>,
) -> impl IntoResponse {
    let serialized = match serialize_eta_v12_receipt(&req.receipt) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let uuid = serialized.receipt_uuid.clone();
    let rnum = req.receipt.receipt_number.clone();
    let rtype = req.receipt.receipt_type.clone();
    let payload_str = serde_json::to_string(&serialized.payload).unwrap_or_default();
    let qr_url = serialized.qr_verification_url.clone();

    if let Err(e) = st
        .db
        .write({
            let uuid = uuid.clone();
            let payload_str = payload_str.clone();
            let qr_url = qr_url.clone();
            move |conn| {
                ensure_global_ops_tables(conn)?;
                conn.execute(
                    "INSERT OR REPLACE INTO eta_submission_queue
                     (receipt_uuid, receipt_number, receipt_type, payload_json, qr_url, status, attempts)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'queued', 0)",
                    rusqlite::params![uuid, rnum, rtype, payload_str, qr_url],
                )?;
                Ok(json!({}))
            }
        })
        .await
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response();
    }

    let client_id = req
        .client_id
        .or_else(|| std::env::var("ORDERIX_ETA_CLIENT_ID").ok())
        .filter(|s| !s.trim().is_empty());
    let client_secret = req
        .client_secret
        .or_else(|| std::env::var("ORDERIX_ETA_CLIENT_SECRET").ok())
        .filter(|s| !s.trim().is_empty());

    let Some((cid, csec)) = client_id.zip(client_secret) else {
        return (
            StatusCode::ACCEPTED,
            Json(json!({
                "status": "queued_offline",
                "receipt_uuid": uuid,
                "qr_verification_url": qr_url,
                "message": "Receipt durably queued; configure ETA client_id/client_secret to submit live"
            })),
        )
            .into_response();
    };

    let id_url = req
        .id_server_url
        .unwrap_or_else(|| ETA_ID_SERVER_PREPROD.to_string());
    let api_base = req
        .api_base_url
        .unwrap_or_else(|| ETA_API_BASE_PREPROD.to_string());
    let http = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };

    let submit_outcome: Result<String, String> = async {
        let tok_res = http
            .post(&id_url)
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", cid.as_str()),
                ("client_secret", csec.as_str()),
                ("scope", "InvoicingAPI"),
            ])
            .send()
            .await
            .map_err(|e| format!("ETA OAuth transport error: {e}"))?;
        if !tok_res.status().is_success() {
            return Err(format!("ETA OAuth rejected: HTTP {}", tok_res.status()));
        }
        let tok_json: Value = tok_res
            .json()
            .await
            .map_err(|e| format!("ETA OAuth JSON parse error: {e}"))?;
        let access_token = tok_json
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| "ETA OAuth missing access_token".to_string())?;

        let sub_url = format!(
            "{}/api/v1.0/receiptsubmissions",
            api_base.trim_end_matches('/')
        );
        let sub_res = http
            .post(&sub_url)
            .bearer_auth(access_token)
            .json(&json!({ "receipts": [serialized.payload] }))
            .send()
            .await
            .map_err(|e| format!("ETA submission transport error: {e}"))?;
        if !sub_res.status().is_success() {
            return Err(format!(
                "ETA submission rejected: HTTP {}",
                sub_res.status()
            ));
        }
        let sub_json: Value = sub_res.json().await.unwrap_or_else(|_| json!({}));
        let sub_uuid = sub_json
            .get("submissionUUID")
            .or_else(|| sub_json.get("submissionId"))
            .and_then(Value::as_str)
            .unwrap_or("accepted")
            .to_string();
        Ok(sub_uuid)
    }
    .await;

    let (final_status, sub_uuid_opt, err_opt, http_code) = match submit_outcome {
        Ok(sub_id) => ("submitted".to_string(), Some(sub_id), None, StatusCode::OK),
        Err(err) => (
            "retry_pending".to_string(),
            None,
            Some(err),
            StatusCode::ACCEPTED,
        ),
    };

    let _ = st
        .db
        .write({
            let uuid = uuid.clone();
            let final_status = final_status.clone();
            let sub_uuid_opt = sub_uuid_opt.clone();
            let err_opt = err_opt.clone();
            move |conn| {
                conn.execute(
                    "UPDATE eta_submission_queue
                     SET status = ?1, attempts = attempts + 1, eta_submission_uuid = ?2, last_error = ?3,
                         submitted_at = CASE WHEN ?1 = 'submitted' THEN datetime('now') ELSE submitted_at END
                     WHERE receipt_uuid = ?4",
                    rusqlite::params![final_status, sub_uuid_opt, err_opt, uuid],
                )?;
                Ok(json!({}))
            }
        })
        .await;

    (
        http_code,
        Json(json!({
            "status": final_status,
            "receipt_uuid": uuid,
            "eta_submission_uuid": sub_uuid_opt,
            "qr_verification_url": qr_url,
            "error": err_opt,
        })),
    )
        .into_response()
}

async fn eta_v12_queue_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let _ = ensure_global_ops_tables(conn);
        let mut stmt = conn.prepare(
            "SELECT receipt_uuid, receipt_number, receipt_type, status, attempts, eta_submission_uuid, last_error, qr_url, created_at, submitted_at
             FROM eta_submission_queue ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                Ok(json!({
                    "receipt_uuid": r.get::<_, String>(0)?,
                    "receipt_number": r.get::<_, String>(1)?,
                    "receipt_type": r.get::<_, String>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "attempts": r.get::<_, i64>(4)?,
                    "eta_submission_uuid": r.get::<_, Option<String>>(5)?,
                    "last_error": r.get::<_, Option<String>>(6)?,
                    "qr_url": r.get::<_, String>(7)?,
                    "created_at": r.get::<_, String>(8)?,
                    "submitted_at": r.get::<_, Option<String>>(9)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "count": rows.len(), "queue": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct PspChargeReq {
    idempotency_key: String,
    order_id: Option<String>,
    amount_minor: i64,
    currency: String,
    api_url: Option<String>,
    api_key: Option<String>,
    customer_email: Option<String>,
}

async fn psp_charge_handler(
    State(st): State<AppState>,
    AxumPath(provider): AxumPath<String>,
    Json(req): Json<PspChargeReq>,
) -> impl IntoResponse {
    let Some(spec) = find_psp(&provider) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Unknown PSP provider: {provider}") })),
        )
            .into_response();
    };
    if req.amount_minor <= 0 || req.idempotency_key.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "amount_minor > 0 and idempotency_key are required" })),
        )
            .into_response();
    }
    let idem = req.idempotency_key.trim().to_string();
    let existing = st
        .db
        .read({
            let idem = idem.clone();
            move |conn| {
                let _ = ensure_global_ops_tables(conn);
                type PspTxRow = (String, String, i64, String, Option<String>, Option<String>);
                let row: Option<PspTxRow> = conn
                    .query_row(
                        "SELECT id, status, amount_minor, currency, provider_ref, checkout_url
                         FROM psp_transactions WHERE idempotency_key = ?1 LIMIT 1",
                        [&idem],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .ok();
                Ok(row)
            }
        })
        .ok()
        .flatten();
    if let Some((tx_id, status, amt, cur, pref, curl)) = existing {
        return (
            StatusCode::OK,
            Json(json!({
                "idempotent_replay": true,
                "transaction_id": tx_id,
                "provider": spec.id,
                "status": status,
                "amount_minor": amt,
                "currency": cur,
                "provider_ref": pref,
                "checkout_url": curl,
            })),
        )
            .into_response();
    }

    let tx_id = uuid::Uuid::new_v4().to_string();
    let cur = req.currency.trim().to_ascii_uppercase();
    let (status, provider_ref, checkout_url, raw_resp) = if let Some(url) =
        req.api_url.as_deref().filter(|s| !s.trim().is_empty())
    {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build();
        match http {
            Ok(client) => {
                let mut builder = client
                    .post(url)
                    .header("Idempotency-Key", &idem)
                    .json(&json!({
                        "provider": spec.id,
                        "transaction_id": tx_id,
                        "order_id": req.order_id,
                        "amount_minor": req.amount_minor,
                        "currency": cur,
                        "customer_email": req.customer_email,
                    }));
                if let Some(ref k) = req.api_key {
                    builder = builder.bearer_auth(k);
                }
                match builder.send().await {
                    Ok(res) if res.status().is_success() => {
                        let body: Value = res.json().await.unwrap_or_else(|_| json!({}));
                        let pref = body
                            .get("provider_ref")
                            .or_else(|| body.get("id"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or_else(|| Some(format!("{}-{}", spec.id, &tx_id[..8])));
                        let curl = body
                            .get("checkout_url")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let st_str = body
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("captured")
                            .to_string();
                        (st_str, pref, curl, serde_json::to_string(&body).ok())
                    }
                    Ok(res) => (
                        "failed".to_string(),
                        None,
                        None,
                        Some(format!("HTTP {}", res.status())),
                    ),
                    Err(e) => (
                        "offline_queued".to_string(),
                        None,
                        None,
                        Some(e.to_string()),
                    ),
                }
            }
            Err(e) => ("failed".to_string(), None, None, Some(e.to_string())),
        }
    } else {
        (
            "staged_offline".to_string(),
            Some(format!("local-{}-{}", spec.id, &tx_id[..8])),
            None,
            None,
        )
    };

    let _ = st
        .db
        .write({
            let tx_id = tx_id.clone();
            let status = status.clone();
            let provider_ref = provider_ref.clone();
            let checkout_url = checkout_url.clone();
            let raw_resp = raw_resp.clone();
            let cur = cur.clone();
            let order_id = req.order_id.clone();
            let amount_minor = req.amount_minor;
            let pid = spec.id.to_string();
            move |conn| {
                ensure_global_ops_tables(conn)?;
                conn.execute(
                    "INSERT INTO psp_transactions
                     (id, idempotency_key, provider, order_id, amount_minor, currency, status, provider_ref, checkout_url, raw_response)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    rusqlite::params![tx_id, idem, pid, order_id, amount_minor, cur, status, provider_ref, checkout_url, raw_resp],
                )?;
                Ok(json!({}))
            }
        })
        .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "idempotent_replay": false,
            "transaction_id": tx_id,
            "provider": spec.id,
            "status": status,
            "amount_minor": req.amount_minor,
            "currency": cur,
            "provider_ref": provider_ref,
            "checkout_url": checkout_url,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct PspRefundReq {
    transaction_id: String,
    amount_minor: i64,
    api_url: Option<String>,
    api_key: Option<String>,
}

async fn psp_refund_handler(
    State(st): State<AppState>,
    AxumPath(provider): AxumPath<String>,
    Json(req): Json<PspRefundReq>,
) -> impl IntoResponse {
    let Some(spec) = find_psp(&provider) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Unknown PSP provider: {provider}") })),
        )
            .into_response();
    };
    if !spec.supports_refunds {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("PSP {} does not support programmatic refunds", spec.id) })),
        )
            .into_response();
    }
    if req.amount_minor <= 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "amount_minor must be positive" })),
        )
            .into_response();
    }
    if let Some(url) = req.api_url.as_deref().filter(|s| !s.trim().is_empty())
        && let Ok(client) = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
    {
        let mut b = client.post(url).json(&json!({
            "provider": spec.id,
            "transaction_id": req.transaction_id,
            "amount_minor": req.amount_minor,
        }));
        if let Some(ref k) = req.api_key {
            b = b.bearer_auth(k);
        }
        if let Ok(res) = b.send().await
            && !res.status().is_success()
        {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("PSP refund rejected: HTTP {}", res.status()) })),
            )
                .into_response();
        }
    }

    match st
        .db
        .write({
            let tid = req.transaction_id.clone();
            let amt = req.amount_minor;
            move |conn| {
                ensure_global_ops_tables(conn)?;
                let (orig_amt, prev_ref): (i64, i64) = conn.query_row(
                    "SELECT amount_minor, refund_minor FROM psp_transactions WHERE id = ?1",
                    [&tid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if prev_ref + amt > orig_amt {
                    anyhow::bail!("Refund exceeds original transaction amount");
                }
                let new_ref = prev_ref + amt;
                let new_status = if new_ref == orig_amt {
                    "refunded"
                } else {
                    "partially_refunded"
                };
                conn.execute(
                    "UPDATE psp_transactions SET refund_minor = ?1, status = ?2 WHERE id = ?3",
                    rusqlite::params![new_ref, new_status, tid],
                )?;
                Ok(json!({
                    "transaction_id": tid,
                    "status": new_status,
                    "refund_minor": new_ref,
                    "remaining_minor": orig_amt - new_ref,
                }))
            }
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn list_psp_transactions_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let _ = ensure_global_ops_tables(conn);
        let mut stmt = conn.prepare(
            "SELECT id, idempotency_key, provider, order_id, amount_minor, currency, status, provider_ref, refund_minor, created_at
             FROM psp_transactions ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "idempotency_key": r.get::<_, String>(1)?,
                    "provider": r.get::<_, String>(2)?,
                    "order_id": r.get::<_, Option<String>>(3)?,
                    "amount_minor": r.get::<_, i64>(4)?,
                    "currency": r.get::<_, String>(5)?,
                    "status": r.get::<_, String>(6)?,
                    "provider_ref": r.get::<_, Option<String>>(7)?,
                    "refund_minor": r.get::<_, i64>(8)?,
                    "created_at": r.get::<_, String>(9)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "count": rows.len(), "transactions": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn currency_catalog_handler(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    if let Some(code) = q.get("code") {
        let needle = code.trim().to_ascii_uppercase();
        let found = GLOBAL_CURRENCIES.iter().find(|c| c.code == needle);
        return match found {
            Some(c) => (StatusCode::OK, Json(json!({ "currency": c }))).into_response(),
            None => (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("Currency not found: {needle}") })),
            )
                .into_response(),
        };
    }
    (
        StatusCode::OK,
        Json(json!({ "count": GLOBAL_CURRENCIES.len(), "currencies": GLOBAL_CURRENCIES })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct NosiReq {
    insurable_salary_minor: i64,
}

async fn egypt_nosi_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<NosiReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    let (employee_share_minor, employer_share_minor) =
        compute_egypt_nosi_minor(req.insurable_salary_minor);
    (
        StatusCode::OK,
        Json(json!({
            "insurable_salary_minor": req.insurable_salary_minor,
            "employee_share_minor": employee_share_minor,
            "employer_share_minor": employer_share_minor,
            "total_contribution_minor": employee_share_minor + employer_share_minor
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Pain001Req {
    msg_id: String,
    company_name: String,
    company_iban: String,
    company_bic: String,
    currency: String,
    exec_date_ymd: String,
    rows: Vec<SalaryDisbursementRow>,
}

async fn export_pain001_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<Pain001Req>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    match generate_iso20022_pain001_xml(
        &req.msg_id,
        &req.company_name,
        &req.company_iban,
        &req.company_bic,
        &req.currency,
        &req.exec_date_ymd,
        &req.rows,
    ) {
        Ok(xml) => (
            StatusCode::OK,
            Json(json!({ "format": "iso20022_pain001_001_03", "content_type": "application/xml", "xml": xml })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct WpsSifReq {
    employer_mol_id: String,
    routing_code: String,
    pay_month_mmyyyy: String,
    rows: Vec<SalaryDisbursementRow>,
}

async fn export_wps_sif_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<WpsSifReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    match generate_wps_sif(
        &req.employer_mol_id,
        &req.routing_code,
        &req.pay_month_mmyyyy,
        &req.rows,
    ) {
        Ok(sif) => (
            StatusCode::OK,
            Json(json!({ "format": "wps_sif", "content_type": "text/csv", "sif": sif })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct FxConvertReq {
    amount_minor: i64,
    from_currency: String,
    to_currency: String,
    rate: f64,
    tendered_from_minor: Option<i64>,
}

fn currency_decimals(code: &str) -> Option<u8> {
    let needle = code.trim().to_ascii_uppercase();
    GLOBAL_CURRENCIES
        .iter()
        .find(|c| c.code == needle)
        .map(|c| c.decimals)
}

fn compute_fx_convert_minor(amount_minor: i64, from_dec: u8, to_dec: u8, rate: f64) -> Option<i64> {
    if amount_minor < 0 || !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    let from_major = amount_minor as f64 / 10_f64.powi(from_dec as i32);
    let to_minor = (from_major * rate * 10_f64.powi(to_dec as i32)).round();
    if !to_minor.is_finite() || to_minor > i64::MAX as f64 {
        return None;
    }
    Some(to_minor as i64)
}

async fn fx_convert_handler(Json(req): Json<FxConvertReq>) -> impl IntoResponse {
    let (Some(from_dec), Some(to_dec)) = (
        currency_decimals(&req.from_currency),
        currency_decimals(&req.to_currency),
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Unsupported currency code" })),
        );
    };
    let Some(converted_minor) =
        compute_fx_convert_minor(req.amount_minor, from_dec, to_dec, req.rate)
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid amount or FX rate" })),
        );
    };
    let change_to_minor = req.tendered_from_minor.and_then(|t| {
        if t < req.amount_minor {
            None
        } else {
            compute_fx_convert_minor(t - req.amount_minor, from_dec, to_dec, req.rate)
        }
    });
    (
        StatusCode::OK,
        Json(json!({
            "from_currency": req.from_currency.to_ascii_uppercase(),
            "to_currency": req.to_currency.to_ascii_uppercase(),
            "rate": req.rate,
            "amount_minor": req.amount_minor,
            "converted_minor": converted_minor,
            "from_decimals": from_dec,
            "to_decimals": to_dec,
            "change_in_to_currency_minor": change_to_minor,
        })),
    )
}

const ARABIZI_ALIASES: &[(&str, &str)] = &[
    ("ahwa", "قهوه"),
    ("qahwa", "قهوه"),
    ("turki", "تركي"),
    ("shai", "شاي"),
    ("shay", "شاي"),
    ("shisha", "شيشه"),
    ("karkadeh", "كركديه"),
    ("sahlab", "سحلب"),
    ("sobia", "سوبيا"),
    ("foul", "فول"),
    ("taameya", "طعميه"),
    ("falafel", "طعميه"),
    ("feteer", "فطير"),
    ("konafa", "كنافه"),
    ("om ali", "ام علي"),
    ("molten", "مولتن"),
    ("latte", "لاتيه"),
    ("espresso", "اسبريسو"),
    ("cappuccino", "كابتشينو"),
    ("kofta", "كفته"),
    ("tawook", "طاووق"),
];

pub fn expand_arabizi_query(raw: &str) -> Vec<String> {
    let norm = crate::search::normalize_arabic(raw);
    let mut terms = vec![norm.clone()];
    for (latin, ar) in ARABIZI_ALIASES {
        if norm.contains(latin) {
            terms.push(crate::search::normalize_arabic(ar));
        }
    }
    terms.sort();
    terms.dedup();
    terms
}

async fn arabic_fuzzy_search_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let raw = q
        .get("q")
        .map(String::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if raw.is_empty() {
        return (
            StatusCode::OK,
            Json(json!({ "query": "", "expanded_terms": [], "products": [] })),
        );
    }
    let terms = expand_arabizi_query(&raw);
    let terms_clone = terms.clone();
    match st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, category_id, name, name_ar, sku, barcode, price_minor
             FROM products
             WHERE COALESCE(is_active, 1) = 1 AND deleted_at IS NULL
             LIMIT 1000",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })?;
        let mut matches = Vec::new();
        for row in rows.flatten() {
            let (id, cat_id, name, name_ar, sku, barcode, price_minor) = row;
            let hay_en = crate::search::normalize_arabic(&name);
            let hay_ar = crate::search::normalize_arabic(name_ar.as_deref().unwrap_or(""));
            let hay_sku = sku.as_deref().unwrap_or("").to_ascii_lowercase();
            let hay_bc = barcode.as_deref().unwrap_or("").to_ascii_lowercase();
            if terms_clone.iter().any(|t| {
                !t.is_empty()
                    && (hay_en.contains(t)
                        || hay_ar.contains(t)
                        || hay_sku.contains(t)
                        || hay_bc.contains(t))
            }) {
                matches.push(json!({
                    "id": id,
                    "category_id": cat_id,
                    "name": name,
                    "name_ar": name_ar,
                    "sku": sku,
                    "barcode": barcode,
                    "price_minor": price_minor,
                    "price": price_minor as f64 / 100.0,
                }));
            }
        }
        Ok(json!({ "query": raw, "expanded_terms": terms_clone, "count": matches.len(), "products": matches }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub struct TipParticipant {
    employee_id: String,
    #[serde(default = "default_one")]
    weight: f64,
}
fn default_one() -> f64 {
    1.0
}

#[derive(Deserialize)]
struct TipPoolReq {
    total_tips_minor: i64,
    mode: Option<String>,
    participants: Vec<TipParticipant>,
}

/// Largest-remainder tip pool allocation ensuring allocated shares sum EXACTLY to total_tips_minor.
pub fn distribute_tip_pool(
    total_tips_minor: i64,
    mode: &str,
    participants: &[TipParticipant],
) -> Vec<(String, i64)> {
    if total_tips_minor <= 0 || participants.is_empty() {
        return Vec::new();
    }
    let weights: Vec<f64> = participants
        .iter()
        .map(|p| {
            if mode.eq_ignore_ascii_case("equal") {
                1.0
            } else {
                p.weight.max(0.0)
            }
        })
        .collect();
    let total_weight: f64 = weights.iter().sum();
    if total_weight <= 0.0 {
        return Vec::new();
    }
    let mut base: Vec<(usize, i64, f64)> = Vec::with_capacity(participants.len());
    let mut allocated: i64 = 0;
    for (i, w) in weights.iter().enumerate() {
        let exact = (total_tips_minor as f64) * (*w / total_weight);
        let floor_val = exact.floor() as i64;
        allocated += floor_val;
        base.push((i, floor_val, exact - floor_val as f64));
    }
    let mut remainder = (total_tips_minor - allocated).max(0) as usize;
    base.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    for item in base.iter_mut() {
        if remainder == 0 {
            break;
        }
        item.1 += 1;
        remainder -= 1;
    }
    base.sort_by_key(|a| a.0);
    base.into_iter()
        .map(|(i, amt, _)| (participants[i].employee_id.clone(), amt))
        .collect()
}

async fn tip_pool_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<TipPoolReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    let mode = req.mode.as_deref().unwrap_or("hours_weighted");
    let shares = distribute_tip_pool(req.total_tips_minor, mode, &req.participants);
    let distributed_sum: i64 = shares.iter().map(|(_, a)| *a).sum();
    (
        StatusCode::OK,
        Json(json!({
            "mode": mode,
            "total_tips_minor": req.total_tips_minor,
            "distributed_total_minor": distributed_sum,
            "allocations": shares.into_iter().map(|(employee_id, amount_minor)| {
                json!({ "employee_id": employee_id, "amount_minor": amount_minor, "amount": amount_minor as f64 / 100.0 })
            }).collect::<Vec<_>>()
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct UomConvertReq {
    quantity: f64,
    from_unit: String,
    to_unit: String,
    #[serde(default = "default_hundred")]
    yield_pct: f64,
}
fn default_hundred() -> f64 {
    100.0
}

fn uom_to_base(unit: &str) -> Option<(&'static str, f64)> {
    match unit.trim().to_ascii_lowercase().as_str() {
        "mg" => Some(("mass", 0.001)),
        "g" | "gm" => Some(("mass", 1.0)),
        "kg" => Some(("mass", 1000.0)),
        "oz" => Some(("mass", 28.349523125)),
        "lb" => Some(("mass", 453.59237)),
        "ml" => Some(("vol", 1.0)),
        "l" | "ltr" => Some(("vol", 1000.0)),
        "each" | "ea" | "pcs" => Some(("count", 1.0)),
        "dozen" => Some(("count", 12.0)),
        _ => None,
    }
}

async fn uom_convert_handler(Json(req): Json<UomConvertReq>) -> impl IntoResponse {
    if !req.quantity.is_finite()
        || req.quantity < 0.0
        || req.yield_pct <= 0.0
        || req.yield_pct > 100.0
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "Invalid quantity or yield_pct (must be 0 < yield_pct <= 100)" }),
            ),
        );
    }
    let (Some((fdim, ffac)), Some((tdim, tfac))) =
        (uom_to_base(&req.from_unit), uom_to_base(&req.to_unit))
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Unsupported unit" })),
        );
    };
    if fdim != tdim {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("Incompatible dimensions: {fdim} vs {tdim}") })),
        );
    }
    let gross_converted = req.quantity * ffac / tfac;
    let usable_converted = gross_converted * (req.yield_pct / 100.0);
    (
        StatusCode::OK,
        Json(json!({
            "from_unit": req.from_unit,
            "to_unit": req.to_unit,
            "yield_pct": req.yield_pct,
            "gross_converted": (gross_converted * 10000.0).round() / 10000.0,
            "usable_after_yield": (usable_converted * 10000.0).round() / 10000.0,
        })),
    )
}

async fn verify_bill_chain_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Some(Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "auditor" | "accountant"
        )
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions for audit chain verification" })),
        )
            .into_response();
    }
    let limit: i64 = q
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(500)
        .clamp(1, 5000);
    match st.db.read(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(receipt_uuid, ''), COALESCE(previous_uuid, '')
             FROM bills
             WHERE receipt_uuid IS NOT NULL AND receipt_uuid != ''
             ORDER BY rowid ASC
             LIMIT ?1",
        )?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut prev_expected: Option<String> = None;
        let mut broken_at: Option<Value> = None;
        for (idx, (bid, uuid, prev)) in rows.iter().enumerate() {
            if let Some(ref exp) = prev_expected
                && prev != exp
            {
                broken_at = Some(json!({
                    "index": idx,
                    "bill_id": bid,
                    "expected_previous_uuid": exp,
                    "actual_previous_uuid": prev,
                }));
                break;
            }
            prev_expected = Some(uuid.clone());
        }
        Ok(json!({
            "checked": rows.len(),
            "valid": broken_at.is_none(),
            "broken_at": broken_at,
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct PriceBookUpsertReq {
    id: Option<String>,
    name: String,
    channel: String,
    multiplier_bps: i64,
    schedule_window: Option<String>,
    is_active: Option<bool>,
}

async fn list_price_books_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let _ = ensure_global_ops_tables(conn);
        let mut stmt = conn.prepare(
            "SELECT id, name, channel, multiplier_bps, schedule_window, is_active, updated_at
             FROM price_books ORDER BY channel ASC, name ASC",
        )?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "channel": r.get::<_, String>(2)?,
                    "multiplier_bps": r.get::<_, i64>(3)?,
                    "schedule_window": r.get::<_, Option<String>>(4)?,
                    "is_active": r.get::<_, i64>(5)? != 0,
                    "updated_at": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "count": rows.len(), "price_books": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn upsert_price_book_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<PriceBookUpsertReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    if req.name.trim().is_empty()
        || req.channel.trim().is_empty()
        || req.multiplier_bps <= 0
        || req.multiplier_bps > 50_000
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "name, channel, and multiplier_bps (1..=50000) are required" })),
        )
            .into_response();
    }
    let id = req
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("pb-{}", uuid::Uuid::new_v4()));
    let active_int = if req.is_active.unwrap_or(true) { 1 } else { 0 };
    match st
        .db
        .write({
            let id = id.clone();
            move |conn| {
                ensure_global_ops_tables(conn)?;
                conn.execute(
                    "INSERT INTO price_books (id, name, channel, multiplier_bps, schedule_window, is_active, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'))
                     ON CONFLICT(id) DO UPDATE SET
                       name = excluded.name,
                       channel = excluded.channel,
                       multiplier_bps = excluded.multiplier_bps,
                       schedule_window = excluded.schedule_window,
                       is_active = excluded.is_active,
                       updated_at = datetime('now')",
                    rusqlite::params![
                        id,
                        req.name.trim(),
                        req.channel.trim().to_ascii_lowercase(),
                        req.multiplier_bps,
                        req.schedule_window,
                        active_int
                    ],
                )?;
                Ok(json!({
                    "ok": true,
                    "id": id,
                    "name": req.name.trim(),
                    "channel": req.channel.trim().to_ascii_lowercase(),
                    "multiplier_bps": req.multiplier_bps,
                    "is_active": active_int != 0,
                }))
            }
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct BulkRepriceReq {
    percent_delta: f64,
    category_id: Option<String>,
    round_to_minor: Option<i64>,
    #[serde(default = "default_true")]
    dry_run: bool,
}
fn default_true() -> bool {
    true
}

pub fn compute_repriced_minor(current_minor: i64, percent_delta: f64, round_to_minor: i64) -> i64 {
    let raw = (current_minor as f64) * (1.0 + percent_delta / 100.0);
    let rounded = if round_to_minor > 1 {
        ((raw / round_to_minor as f64).round() as i64) * round_to_minor
    } else {
        raw.round() as i64
    };
    rounded.max(0)
}

async fn bulk_reprice_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<BulkRepriceReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_payroll_role(user_ext) {
        return resp.into_response();
    }
    if !req.percent_delta.is_finite() || req.percent_delta < -50.0 || req.percent_delta > 200.0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "percent_delta must be between -50 and +200" })),
        )
            .into_response();
    }
    let round_to = req.round_to_minor.unwrap_or(100).clamp(1, 100_000);
    let pct = req.percent_delta;
    let cat_filter = req.category_id.filter(|s| !s.trim().is_empty());
    let dry_run = req.dry_run;
    match st
        .db
        .write(move |conn| {
            let mut rows: Vec<(String, String, i64)> = Vec::new();
            if let Some(ref cid) = cat_filter {
                let mut stmt = conn.prepare(
                    "SELECT id, name, price_minor FROM products
                     WHERE category_id = ?1 AND deleted_at IS NULL ORDER BY name ASC LIMIT 500",
                )?;
                for r in stmt.query_map([cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
                    rows.push(r?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, name, price_minor FROM products
                     WHERE deleted_at IS NULL ORDER BY name ASC LIMIT 500",
                )?;
                for r in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
                    rows.push(r?);
                }
            }
            let mut changes = Vec::with_capacity(rows.len());
            if !dry_run {
                let tx = conn.unchecked_transaction()?;
                for (id, name, old_minor) in &rows {
                    let new_minor = compute_repriced_minor(*old_minor, pct, round_to);
                    tx.execute(
                        "UPDATE products SET price_minor = ?1, updated_at = datetime('now') WHERE id = ?2",
                        rusqlite::params![new_minor, id],
                    )?;
                    changes.push(json!({
                        "id": id,
                        "name": name,
                        "old_minor": old_minor,
                        "new_minor": new_minor,
                    }));
                }
                tx.commit()?;
            } else {
                for (id, name, old_minor) in &rows {
                    let new_minor = compute_repriced_minor(*old_minor, pct, round_to);
                    changes.push(json!({
                        "id": id,
                        "name": name,
                        "old_minor": old_minor,
                        "new_minor": new_minor,
                    }));
                }
            }
            Ok(json!({
                "dry_run": dry_run,
                "percent_delta": pct,
                "round_to_minor": round_to,
                "affected_count": changes.len(),
                "preview": changes.into_iter().take(50).collect::<Vec<_>>(),
            }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct Auto86Req {
    sold_out: bool,
}

async fn product_auto_86_handler(
    State(st): State<AppState>,
    AxumPath(product_id): AxumPath<String>,
    Json(req): Json<Auto86Req>,
) -> impl IntoResponse {
    let is_active = if req.sold_out { 0 } else { 1 };
    match st
        .db
        .write(move |conn| {
            let updated = conn.execute(
                "UPDATE products SET is_active = ?1, updated_at = datetime('now') WHERE id = ?2 AND deleted_at IS NULL",
                rusqlite::params![is_active, product_id],
            )?;
            if updated == 0 {
                return Ok(Value::Null);
            }
            Ok(json!({
                "ok": true,
                "product_id": product_id,
                "sold_out": req.sold_out,
                "is_active": is_active != 0,
                "synced_channels": ["pos", "kiosk", "qr_menu"],
            }))
        })
        .await
    {
        Ok(v) if v.is_null() => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Product not found" })),
        )
            .into_response(),
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct GiftCardIssueReq {
    customer_id: Option<String>,
    initial_balance_minor: i64,
    account_kind: Option<String>,
}

async fn gift_card_issue_handler(
    State(st): State<AppState>,
    Json(req): Json<GiftCardIssueReq>,
) -> impl IntoResponse {
    if req.initial_balance_minor <= 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "initial_balance_minor must be > 0" })),
        )
            .into_response();
    }
    let account_id = format!(
        "GC-{}",
        uuid::Uuid::new_v4().to_string().replace('-', "")[..10].to_ascii_uppercase()
    );
    let kind = req
        .account_kind
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "GIFT_CARD".to_string());
    let customer_id = req.customer_id.unwrap_or_else(|| "walk-in".to_string());
    let now_ms = chrono::Utc::now().timestamp_millis();
    match st
        .db
        .write({
            let account_id = account_id.clone();
            let kind = kind.clone();
            let customer_id = customer_id.clone();
            move |conn| {
                let _ = crate::schema_v6_ext::ensure_v6_extended_tables(conn);
                conn.execute(
                    "INSERT INTO stored_value_accounts (account_id, account_kind, customer_id, balance_minor, credit_limit_minor, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                    rusqlite::params![account_id, kind, customer_id, req.initial_balance_minor, now_ms],
                )?;
                Ok(json!({
                    "account_id": account_id,
                    "account_kind": kind,
                    "customer_id": customer_id,
                    "balance_minor": req.initial_balance_minor,
                    "balance": req.initial_balance_minor as f64 / 100.0,
                }))
            }
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn gift_card_get_handler(
    State(st): State<AppState>,
    AxumPath(account_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(move |conn| {
        use rusqlite::OptionalExtension as _;
        let _ = crate::schema_v6_ext::ensure_v6_extended_tables(conn);
        let row = conn
            .query_row(
                "SELECT account_id, account_kind, customer_id, balance_minor, credit_limit_minor, updated_at_ms
                 FROM stored_value_accounts WHERE account_id = ?1",
                [&account_id],
                |r| {
                    let bal: i64 = r.get(3)?;
                    Ok(json!({
                        "account_id": r.get::<_, String>(0)?,
                        "account_kind": r.get::<_, String>(1)?,
                        "customer_id": r.get::<_, String>(2)?,
                        "balance_minor": bal,
                        "balance": bal as f64 / 100.0,
                        "credit_limit_minor": r.get::<_, i64>(4)?,
                        "updated_at_ms": r.get::<_, i64>(5)?,
                    }))
                },
            )
            .optional()?;
        Ok(row)
    }) {
        Ok(Some(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Gift card / stored-value account not found" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct GiftCardRedeemReq {
    account_id: String,
    amount_minor: i64,
}

async fn gift_card_redeem_handler(
    State(st): State<AppState>,
    Json(req): Json<GiftCardRedeemReq>,
) -> impl IntoResponse {
    if req.amount_minor <= 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "amount_minor must be > 0" })),
        )
            .into_response();
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    match st
        .db
        .write(move |conn| {
            let _ = crate::schema_v6_ext::ensure_v6_extended_tables(conn);
            let bal: i64 = conn.query_row(
                "SELECT balance_minor FROM stored_value_accounts WHERE account_id = ?1",
                [&req.account_id],
                |r| r.get(0),
            )?;
            if bal < req.amount_minor {
                anyhow::bail!("Insufficient gift card balance: available {bal}, requested {}", req.amount_minor);
            }
            let remaining = bal - req.amount_minor;
            conn.execute(
                "UPDATE stored_value_accounts SET balance_minor = ?1, updated_at_ms = ?2 WHERE account_id = ?3",
                rusqlite::params![remaining, now_ms, req.account_id],
            )?;
            Ok(json!({
                "redeemed": true,
                "account_id": req.account_id,
                "redeemed_minor": req.amount_minor,
                "remaining_minor": remaining,
                "remaining": remaining as f64 / 100.0,
            }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct CrmNpsSubmitReq {
    order_id: Option<String>,
    customer_id: Option<String>,
    rating: i64,
    comment: Option<String>,
}

async fn crm_nps_submit_handler(
    State(st): State<AppState>,
    Json(req): Json<CrmNpsSubmitReq>,
) -> impl IntoResponse {
    if !(1..=5).contains(&req.rating) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "rating must be between 1 and 5" })),
        )
            .into_response();
    }
    let route_action = if req.rating >= 4 {
        "google_maps_review"
    } else {
        "private_manager_recovery"
    };
    let id = uuid::Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    match st
        .db
        .write({
            let id = id.clone();
            move |conn| {
                ensure_global_ops_tables(conn)?;
                conn.execute(
                    "INSERT INTO guest_nps_feedback (id, order_id, customer_id, rating, comment, route_action)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![id, req.order_id, req.customer_id, req.rating, req.comment, route_action],
                )?;
                if req.rating <= 3 {
                    let _ = crate::schema_v6_ext::ensure_v6_extended_tables(conn);
                    let _ = conn.execute(
                        "INSERT INTO unified_inbox (msg_id, channel, sender_id, direction, body, order_id, created_at_ms)
                         VALUES (?1, 'nps_recovery', ?2, 'INBOUND', ?3, ?4, ?5)",
                        rusqlite::params![
                            format!("nps-{id}"),
                            req.customer_id.as_deref().unwrap_or("guest"),
                            format!("Low NPS ({}/5): {}", req.rating, req.comment.as_deref().unwrap_or("No comment")),
                            req.order_id,
                            now_ms
                        ],
                    );
                }
                Ok(json!({
                    "id": id,
                    "rating": req.rating,
                    "route_action": route_action,
                    "escalated_to_manager_inbox": req.rating <= 3,
                }))
            }
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn crm_nps_summary_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let _ = ensure_global_ops_tables(conn);
        let (total, promoters, passives, detractors, avg_rating): (i64, i64, i64, i64, f64) = conn
            .query_row(
                "SELECT COUNT(*),
                        SUM(CASE WHEN rating >= 4 THEN 1 ELSE 0 END),
                        SUM(CASE WHEN rating = 3 THEN 1 ELSE 0 END),
                        SUM(CASE WHEN rating <= 2 THEN 1 ELSE 0 END),
                        COALESCE(AVG(rating), 0.0)
                 FROM guest_nps_feedback",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                        r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        r.get(4)?,
                    ))
                },
            )?;
        let nps_score = if total > 0 {
            (((promoters - detractors) as f64 / total as f64) * 100.0).round() as i64
        } else {
            0
        };
        Ok(json!({
            "total_responses": total,
            "promoters": promoters,
            "passives": passives,
            "detractors": detractors,
            "avg_rating": (avg_rating * 100.0).round() / 100.0,
            "nps_score": nps_score,
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_reprice_rounds_to_nearest_5_egp() {
        // 95.00 EGP + 12% = 106.40 EGP -> rounds to 105.00 EGP (nearest 500 minor = 5 EGP)
        assert_eq!(compute_repriced_minor(9500, 12.0, 500), 10500);
        // 100.00 EGP + 10% = 110.00 EGP
        assert_eq!(compute_repriced_minor(10000, 10.0, 100), 11000);
    }

    #[test]
    fn currency_catalog_handles_0_2_and_3_decimals() {
        let egp = GLOBAL_CURRENCIES.iter().find(|c| c.code == "EGP").unwrap();
        let kwd = GLOBAL_CURRENCIES.iter().find(|c| c.code == "KWD").unwrap();
        let jpy = GLOBAL_CURRENCIES.iter().find(|c| c.code == "JPY").unwrap();
        assert_eq!((egp.decimals, egp.symbol_ar), (2, "ج.م"));
        assert_eq!((kwd.decimals, kwd.symbol_ar), (3, "د.ك"));
        assert_eq!((jpy.decimals, jpy.symbol), (0, "¥"));
    }

    #[test]
    fn fx_convert_handles_tourist_usd_and_kwd_to_egp() {
        assert_eq!(compute_fx_convert_minor(1000, 2, 2, 50.0), Some(50_000)); // $10 -> 500 EGP
        assert_eq!(compute_fx_convert_minor(1000, 3, 2, 160.0), Some(16_000)); // 1.000 KWD -> 160 EGP
        assert_eq!(compute_fx_convert_minor(1000, 0, 2, 0.33), Some(33_000)); // 1000 JPY -> 330 EGP
    }

    #[test]
    fn arabizi_expands_to_normalized_arabic() {
        let terms = expand_arabizi_query("ahwa");
        assert!(terms.iter().any(|t| t == "قهوه"));
    }

    #[test]
    fn tip_pool_exact_penny_reconciliation() {
        let parts = vec![
            TipParticipant {
                employee_id: "a".into(),
                weight: 1.0,
            },
            TipParticipant {
                employee_id: "b".into(),
                weight: 1.0,
            },
            TipParticipant {
                employee_id: "c".into(),
                weight: 1.0,
            },
        ];
        let out = distribute_tip_pool(100, "equal", &parts);
        let sum: i64 = out.iter().map(|(_, v)| *v).sum();
        assert_eq!(sum, 100);
        assert_eq!(out[0].1, 34);
    }

    #[test]
    fn uom_conversion_dimensions_work() {
        let (dim, fac) = uom_to_base("kg").unwrap();
        assert_eq!((dim, fac), ("mass", 1000.0));
        assert_ne!(uom_to_base("kg").unwrap().0, uom_to_base("l").unwrap().0);
    }
}
