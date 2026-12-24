use axum::Router;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::security::AuthenticatedUser;
use crate::server::AppState;

pub fn build_moats_ops_router() -> Router<AppState> {
    Router::new()
        .route("/api/security/fraud-event", post(fraud_event_handler))
        .route("/api/security/fraud-alerts", get(fraud_alerts_handler))
        .route(
            "/api/catalog/promo-rules",
            get(list_promo_rules_handler).post(create_promo_rule_handler),
        )
        .route(
            "/api/catalog/promo-rules/evaluate",
            post(evaluate_promo_rules_handler),
        )
        .route("/api/inventory/prep-sticker", post(prep_sticker_handler))
        .route(
            "/api/catalog/products/{id}/allergens",
            get(get_product_allergens_handler).post(set_product_allergens_handler),
        )
        .route(
            "/api/public/allergens-map",
            get(public_allergens_map_handler),
        )
        .route("/api/public/pickup-board", get(public_pickup_board_handler))
        .route("/api/public/menu-board", get(public_menu_board_handler))
        .route("/api/crm/caller-id", get(caller_id_lookup_handler))
        .route(
            "/api/crm/subscriptions",
            get(list_subscriptions_handler).post(create_subscription_handler),
        )
        .route(
            "/api/crm/subscriptions/{id}/action",
            post(subscription_action_handler),
        )
        .route("/api/catalog/upsell", get(smart_upsell_handler))
        .route("/api/inventory/auto-86-sweep", post(auto_86_sweep_handler))
        .route(
            "/api/supply/rfq/generate",
            post(supply_rfq_generate_handler),
        )
        .route(
            "/api/inventory/commissary-transfers",
            get(list_commissary_transfers_handler).post(create_commissary_transfer_handler),
        )
        .route(
            "/api/inventory/commissary-transfers/{id}/receive",
            post(receive_commissary_transfer_handler),
        )
        .route(
            "/api/finance/petty-cash/extract",
            post(petty_cash_extract_handler),
        )
        .route(
            "/api/finance/petty-cash/requests",
            get(list_petty_cash_requests_handler).post(create_petty_cash_request_handler),
        )
        .route(
            "/api/finance/petty-cash/requests/{id}/approve",
            post(approve_petty_cash_request_handler),
        )
        .route(
            "/api/operations/asset-maintenance",
            get(list_asset_maintenance_handler).post(create_asset_maintenance_handler),
        )
        .route(
            "/api/operations/compliance-expiries",
            get(list_compliance_expiries_handler).post(create_compliance_expiry_handler),
        )
        .route(
            "/api/haccp/iot-telemetry",
            post(haccp_iot_telemetry_handler),
        )
        .route(
            "/api/fleet/provision-bundle",
            post(fleet_provision_bundle_handler),
        )
        .route(
            "/api/fleet/pair-terminal",
            post(fleet_pair_terminal_handler),
        )
}

fn require_manager_or_owner(
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> Result<(), (StatusCode, Json<Value>)> {
    if let Some(Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "gm" | "shift_manager" | "accountant" | "auditor"
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions" })),
        ));
    }
    Ok(())
}

pub fn ensure_moats_tables(conn: &rusqlite::Connection) -> anyhow::Result<()> {
    if conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false) {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS promo_rules (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            name_ar TEXT,
            rule_type TEXT NOT NULL,
            start_hhmm TEXT NOT NULL,
            end_hhmm TEXT NOT NULL,
            buy_qty INTEGER NOT NULL DEFAULT 1,
            get_qty INTEGER NOT NULL DEFAULT 0,
            discount_bps INTEGER NOT NULL DEFAULT 0,
            product_ids_csv TEXT NOT NULL DEFAULT '',
            is_active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS product_allergens (
            product_id TEXT PRIMARY KEY,
            allergens_json TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS customer_subscriptions (
            id TEXT PRIMARY KEY,
            customer_id TEXT NOT NULL,
            plan_name TEXT NOT NULL,
            credits_total INTEGER NOT NULL,
            credits_remaining INTEGER NOT NULL,
            price_minor INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            paused_at TEXT,
            expires_at TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS commissary_transfers (
            id TEXT PRIMARY KEY,
            from_branch TEXT NOT NULL,
            to_branch TEXT NOT NULL,
            item_name TEXT NOT NULL,
            dispatched_qty_micro INTEGER NOT NULL,
            received_qty_micro INTEGER,
            variance_micro INTEGER,
            status TEXT NOT NULL DEFAULT 'dispatched',
            dispatched_at TEXT NOT NULL DEFAULT (datetime('now')),
            received_at TEXT
        );
        CREATE TABLE IF NOT EXISTS petty_cash_requests (
            id TEXT PRIMARY KEY,
            vendor TEXT NOT NULL,
            tax_rin TEXT,
            receipt_date TEXT NOT NULL,
            subtotal_minor INTEGER NOT NULL,
            vat_minor INTEGER NOT NULL,
            total_minor INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending_supervisor',
            approved_by TEXT,
            notes TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS asset_maintenance_tickets (
            id TEXT PRIMARY KEY,
            asset_code TEXT NOT NULL,
            asset_name TEXT NOT NULL,
            qr_payload TEXT NOT NULL,
            task_title TEXT NOT NULL,
            due_date TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'scheduled',
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS compliance_expiries (
            id TEXT PRIMARY KEY,
            category TEXT NOT NULL,
            title TEXT NOT NULL,
            expires_on TEXT NOT NULL,
            owner_note TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS fleet_paired_terminals (
            terminal_id TEXT PRIMARY KEY,
            pairing_code TEXT NOT NULL,
            role TEXT NOT NULL,
            primary_hub_url TEXT NOT NULL,
            paired_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS unified_inbox (
            msg_id TEXT PRIMARY KEY,
            channel TEXT NOT NULL,
            sender_id TEXT NOT NULL,
            direction TEXT NOT NULL,
            body TEXT NOT NULL,
            order_id TEXT,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS haccp_ccp_logs (
            id TEXT PRIMARY KEY,
            equipment_id TEXT,
            batch_id TEXT,
            measured_temp_c REAL,
            status TEXT NOT NULL DEFAULT 'ok',
            notes TEXT,
            actor_user_id TEXT,
            recorded_at TEXT DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

fn push_owner_alert(
    conn: &rusqlite::Connection,
    channel: &str,
    sender: &str,
    body: &str,
    order_id: Option<&str>,
) {
    let msg_id = format!("alert-{}", uuid::Uuid::new_v4());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let _ = conn.execute(
        "INSERT OR IGNORE INTO unified_inbox (msg_id, channel, sender_id, direction, body, order_id, created_at_ms)
         VALUES (?1, ?2, ?3, 'inbound', ?4, ?5, ?6)",
        rusqlite::params![msg_id, channel, sender, body, order_id, now_ms],
    );
}

#[derive(Deserialize)]
struct FraudEventReq {
    event_type: String,
    actor_user_id: Option<String>,
    actor_user_name: Option<String>,
    order_id: Option<String>,
    order_number: Option<String>,
    amount_impact_minor: Option<i64>,
    reason: Option<String>,
    cctv_camera: Option<String>,
}

async fn fraud_event_handler(
    State(st): State<AppState>,
    Json(req): Json<FraudEventReq>,
) -> impl IntoResponse {
    let et = req.event_type.trim().to_ascii_lowercase();
    let (severity, risk_points) = match et.as_str() {
        "void_after_print" => ("high", 35),
        "excessive_discount" => ("medium", 25),
        "repeated_no_sale_drawer" => ("high", 30),
        "post_close_refund" => ("critical", 50),
        "price_override" => ("medium", 20),
        _ => ("medium", 15),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let impact = req.amount_impact_minor.unwrap_or(0);
    let actor_id = req.actor_user_id.unwrap_or_else(|| "unknown".into());
    let actor_name = req.actor_user_name.unwrap_or_else(|| actor_id.clone());
    let cam = req.cctv_camera.unwrap_or_else(|| "CAM-POS-1".into());
    let bookmark_ts = chrono::Utc::now().to_rfc3339();
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        let details = json!({
            "cctv_camera": cam,
            "cctv_bookmark_utc": bookmark_ts,
            "manager_pin_required": true,
        });
        conn.execute(
            "INSERT INTO pos_anomaly_logs (id, event_type, severity, risk_points, order_id, order_number, actor_user_id, actor_user_name, amount_impact, amount_impact_minor, reason, details_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            rusqlite::params![id, et, severity, risk_points, req.order_id, req.order_number, actor_id, actor_name, impact as f64 / 100.0, impact, req.reason, details.to_string()],
        )?;
        let alert_body = format!(
            "[FRAUD:{severity}] {et} by {actor_name} (impact {:.2}) | CCTV {cam} @ {bookmark_ts}",
            impact as f64 / 100.0
        );
        push_owner_alert(conn, "fraud_shield", &actor_id, &alert_body, req.order_id.as_deref());
        let staff_risk_score: i64 = conn.query_row(
            "SELECT COALESCE(SUM(risk_points), 0) FROM pos_anomaly_logs WHERE actor_user_id = ?1",
            [&actor_id],
            |r| r.get(0),
        ).unwrap_or(risk_points);
        Ok(json!({
            "alert_id": id,
            "event_type": et,
            "severity": severity,
            "risk_points": risk_points,
            "staff_cumulative_risk_score": staff_risk_score,
            "cctv_bookmark": { "camera": cam, "timestamp_utc": bookmark_ts },
            "owner_inbox_alerted": true,
        }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn fraud_alerts_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_owner(user_ext) {
        return resp.into_response();
    }
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, event_type, severity, risk_points, actor_user_id, actor_user_name, amount_impact_minor, reason, details_json, created_at
             FROM pos_anomaly_logs ORDER BY created_at DESC LIMIT 50",
        )?;
        let alerts: Vec<Value> = stmt.query_map([], |r| {
            let det: String = r.get::<_, Option<String>>(8)?.unwrap_or_default();
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "event_type": r.get::<_, String>(1)?,
                "severity": r.get::<_, String>(2)?,
                "risk_points": r.get::<_, i64>(3)?,
                "actor_user_id": r.get::<_, Option<String>>(4)?,
                "actor_user_name": r.get::<_, Option<String>>(5)?,
                "amount_impact_minor": r.get::<_, i64>(6)?,
                "reason": r.get::<_, Option<String>>(7)?,
                "details": serde_json::from_str::<Value>(&det).unwrap_or(Value::Null),
                "created_at": r.get::<_, Option<String>>(9)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        let mut rstmt = conn.prepare(
            "SELECT COALESCE(actor_user_id, 'unknown'), COALESCE(actor_user_name, 'unknown'), SUM(risk_points), COUNT(*)
             FROM pos_anomaly_logs GROUP BY actor_user_id, actor_user_name ORDER BY SUM(risk_points) DESC LIMIT 20",
        )?;
        let staff_scores: Vec<Value> = rstmt.query_map([], |r| {
            Ok(json!({
                "actor_user_id": r.get::<_, String>(0)?,
                "actor_user_name": r.get::<_, String>(1)?,
                "risk_score": r.get::<_, i64>(2)?,
                "events_count": r.get::<_, i64>(3)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "alerts": alerts, "staff_risk_scores": staff_scores }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreatePromoRuleReq {
    name: String,
    name_ar: Option<String>,
    rule_type: String,
    start_hhmm: String,
    end_hhmm: String,
    buy_qty: Option<i64>,
    get_qty: Option<i64>,
    discount_bps: Option<i64>,
    product_ids: Option<Vec<String>>,
}

async fn list_promo_rules_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, name_ar, rule_type, start_hhmm, end_hhmm, buy_qty, get_qty, discount_bps, product_ids_csv, is_active
             FROM promo_rules ORDER BY created_at DESC",
        )?;
        let rules: Vec<Value> = stmt.query_map([], |r| {
            let csv: String = r.get(9)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "name_ar": r.get::<_, Option<String>>(2)?,
                "rule_type": r.get::<_, String>(3)?,
                "start_hhmm": r.get::<_, String>(4)?,
                "end_hhmm": r.get::<_, String>(5)?,
                "buy_qty": r.get::<_, i64>(6)?,
                "get_qty": r.get::<_, i64>(7)?,
                "discount_bps": r.get::<_, i64>(8)?,
                "product_ids": csv.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
                "is_active": r.get::<_, i64>(10)? != 0,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "rules": rules }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn create_promo_rule_handler(
    State(st): State<AppState>,
    Json(req): Json<CreatePromoRuleReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let csv = req.product_ids.unwrap_or_default().join(",");
    let buy = req.buy_qty.unwrap_or(1).max(1);
    let get_q = req.get_qty.unwrap_or(0).max(0);
    let disc = req.discount_bps.unwrap_or(0).clamp(0, 10_000);
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO promo_rules (id, name, name_ar, rule_type, start_hhmm, end_hhmm, buy_qty, get_qty, discount_bps, product_ids_csv)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![id, req.name, req.name_ar, req.rule_type, req.start_hhmm, req.end_hhmm, buy, get_q, disc, csv],
        )?;
        Ok(json!({ "id": id, "created": true }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct PromoEvalLine {
    product_id: String,
    quantity: i64,
    unit_price_minor: i64,
}

#[derive(Deserialize)]
struct PromoEvalReq {
    current_hhmm: Option<String>,
    items: Vec<PromoEvalLine>,
}

fn hhmm_in_window(cur: &str, start: &str, end: &str) -> bool {
    if start <= end {
        cur >= start && cur <= end
    } else {
        cur >= start || cur <= end
    }
}

async fn evaluate_promo_rules_handler(
    State(st): State<AppState>,
    Json(req): Json<PromoEvalReq>,
) -> impl IntoResponse {
    let cur = req
        .current_hhmm
        .unwrap_or_else(|| chrono::Utc::now().format("%H:%M").to_string());
    match st.db.read(move |conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, rule_type, start_hhmm, end_hhmm, buy_qty, get_qty, discount_bps, product_ids_csv
             FROM promo_rules WHERE is_active = 1",
        )?;
        let mut total_discount_minor = 0i64;
        let mut applied = Vec::new();
        for r in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, String>(8)?,
            ))
        })? {
            let (id, name, rtype, start, end, buy_q, get_q, disc_bps, csv) = r?;
            if !hhmm_in_window(&cur, &start, &end) {
                continue;
            }
            let targets: Vec<&str> = csv.split(',').filter(|s| !s.is_empty()).collect();
            let mut rule_disc = 0i64;
            for item in &req.items {
                if !targets.is_empty() && !targets.contains(&item.product_id.as_str()) {
                    continue;
                }
                if rtype == "bogo" && get_q > 0 && item.quantity >= buy_q + get_q {
                    let bundles = item.quantity / (buy_q + get_q);
                    rule_disc += bundles * get_q * item.unit_price_minor;
                } else if disc_bps > 0 {
                    rule_disc += (item.unit_price_minor * item.quantity) * disc_bps / 10_000;
                }
            }
            if rule_disc > 0 {
                total_discount_minor += rule_disc;
                applied.push(json!({ "rule_id": id, "name": name, "rule_type": rtype, "discount_minor": rule_disc }));
            }
        }
        Ok(json!({ "current_hhmm": cur, "total_discount_minor": total_discount_minor, "applied_rules": applied }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct PrepStickerReq {
    item_name: String,
    lot_code: String,
    shelf_life_hours: i64,
    staff_initials: String,
}

async fn prep_sticker_handler(Json(req): Json<PrepStickerReq>) -> impl IntoResponse {
    let prep = chrono::Utc::now();
    let expiry = prep + chrono::Duration::hours(req.shelf_life_hours.clamp(1, 8760));
    let barcode = format!(
        "PREP-{}-{}",
        req.lot_code.replace(' ', ""),
        expiry.format("%m%d%H")
    );
    let zpl = format!(
        "^XA^FO20,20^A0N,30,30^FD{}^FS^FO20,60^A0N,22,22^FDLOT: {} | BY: {}^FS^FO20,90^A0N,22,22^FDPREP: {}^FS^FO20,120^A0N,22,22^FDEXP:  {}^FS^FO20,155^BCN,60,Y,N,N^FD{barcode}^FS^XZ",
        req.item_name,
        req.lot_code,
        req.staff_initials,
        prep.format("%Y-%m-%d %H:%M"),
        expiry.format("%Y-%m-%d %H:%M"),
    );
    (
        StatusCode::OK,
        Json(json!({
            "item_name": req.item_name,
            "lot_code": req.lot_code,
            "barcode": barcode,
            "prep_at_utc": prep.to_rfc3339(),
            "expires_at_utc": expiry.to_rfc3339(),
            "staff_initials": req.staff_initials,
            "zpl": zpl,
        })),
    )
}

async fn get_product_allergens_handler(
    State(st): State<AppState>,
    AxumPath(product_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(move |conn| {
        ensure_moats_tables(conn)?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT allergens_json FROM product_allergens WHERE product_id = ?1",
                [&product_id],
                |r| r.get(0),
            )
            .ok();
        let list: Value = raw
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!([]));
        Ok(json!({ "product_id": product_id, "allergens": list }))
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
struct SetAllergensReq {
    allergens: Vec<String>,
}

async fn set_product_allergens_handler(
    State(st): State<AppState>,
    AxumPath(product_id): AxumPath<String>,
    Json(req): Json<SetAllergensReq>,
) -> impl IntoResponse {
    let serialized = serde_json::to_string(&req.allergens).unwrap_or_else(|_| "[]".into());
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO product_allergens (product_id, allergens_json, updated_at)
             VALUES (?1, ?2, datetime('now'))
             ON CONFLICT(product_id) DO UPDATE SET allergens_json = excluded.allergens_json, updated_at = datetime('now')",
            rusqlite::params![product_id, serialized],
        )?;
        Ok(json!({ "product_id": product_id, "allergens": req.allergens, "saved": true }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn public_allergens_map_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare("SELECT product_id, allergens_json FROM product_allergens")?;
        let mut map = serde_json::Map::new();
        for r in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (pid, raw) = r?;
            map.insert(
                pid,
                serde_json::from_str(&raw).unwrap_or_else(|_| json!([])),
            );
        }
        Ok(json!({ "allergens": map }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn public_pickup_board_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT order_number, status, type, created_at
             FROM orders
             WHERE status IN ('open', 'preparing', 'ready')
             ORDER BY created_at DESC LIMIT 40",
        )?;
        let mut preparing = Vec::new();
        let mut ready = Vec::new();
        for r in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })? {
            let (num, status, otype, ts) = r?;
            let card = json!({ "order_number": num, "status": status, "type": otype, "created_at": ts });
            if status == "ready" {
                ready.push(card);
            } else {
                preparing.push(card);
            }
        }
        let mut sold_stmt = conn.prepare(
            "SELECT id, name, name_ar FROM products WHERE is_active = 0 AND deleted_at IS NULL LIMIT 15",
        )?;
        let sold_out: Vec<Value> = sold_stmt.query_map([], |r| {
            Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "name_ar": r.get::<_, Option<String>>(2)? }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({
            "preparing": preparing,
            "ready": ready,
            "sold_out_items": sold_out,
            "updated_at_utc": chrono::Utc::now().to_rfc3339(),
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn public_menu_board_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, name_ar, price_minor, is_active FROM products WHERE deleted_at IS NULL ORDER BY sort_order ASC, name ASC LIMIT 120",
        )?;
        let items: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "name_ar": r.get::<_, Option<String>>(2)?,
                "price_minor": r.get::<_, i64>(3)?,
                "price": r.get::<_, i64>(3)? as f64 / 100.0,
                "sold_out": r.get::<_, i64>(4)? == 0,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "items": items, "count": items.len() }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

fn normalize_eg_phone(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if let Some(rest) = digits.strip_prefix("0020") {
        format!("20{rest}")
    } else if digits.starts_with("20") && digits.len() >= 11 {
        digits
    } else if digits.starts_with('0') && digits.len() == 11 {
        format!("20{}", &digits[1..])
    } else {
        digits
    }
}

async fn caller_id_lookup_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let raw = q.get("phone").cloned().unwrap_or_default();
    let norm = normalize_eg_phone(&raw);
    let tail = if norm.len() >= 10 {
        &norm[norm.len() - 10..]
    } else {
        norm.as_str()
    }
    .to_string();
    let pattern = format!("%{tail}");
    let delivery_zone_fee_minor = if tail.starts_with("10") {
        2500
    } else if tail.starts_with("11") {
        3000
    } else {
        3500
    };
    match st.db.read(move |conn| {
        use rusqlite::OptionalExtension as _;
        let cust: Option<(String, String, Option<String>, i64, String)> = conn.query_row(
            "SELECT id, name, phone, loyalty_points, tier FROM customers
             WHERE REPLACE(REPLACE(COALESCE(phone,''), '+', ''), '-', '') LIKE ?1 OR COALESCE(phone_digits,'') LIKE ?1 LIMIT 1",
            [&pattern],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional()?;
        if let Some((cid, name, phone, pts, tier)) = cust {
            let last_order: Option<Value> = conn.query_row(
                "SELECT id, order_number, total_minor, created_at FROM orders WHERE customer_id = ?1 ORDER BY created_at DESC LIMIT 1",
                [&cid],
                |r| Ok(json!({ "id": r.get::<_, String>(0)?, "order_number": r.get::<_, String>(1)?, "total_minor": r.get::<_, i64>(2)?, "created_at": r.get::<_, Option<String>>(3)? })),
            ).optional()?;
            return Ok(json!({
                "found": true,
                "normalized_phone": norm,
                "customer": { "id": cid, "name": name, "phone": phone, "loyalty_points": pts, "tier": tier },
                "last_order": last_order,
                "suggested_delivery_fee_minor": delivery_zone_fee_minor,
            }));
        }
        Ok(json!({ "found": false, "normalized_phone": norm, "suggested_delivery_fee_minor": delivery_zone_fee_minor }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn list_subscriptions_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, customer_id, plan_name, credits_total, credits_remaining, price_minor, status, paused_at, expires_at
             FROM customer_subscriptions ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "customer_id": r.get::<_, String>(1)?,
                "plan_name": r.get::<_, String>(2)?,
                "credits_total": r.get::<_, i64>(3)?,
                "credits_remaining": r.get::<_, i64>(4)?,
                "price_minor": r.get::<_, i64>(5)?,
                "status": r.get::<_, String>(6)?,
                "paused_at": r.get::<_, Option<String>>(7)?,
                "expires_at": r.get::<_, Option<String>>(8)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "subscriptions": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateSubscriptionReq {
    customer_id: String,
    plan_name: String,
    credits_total: i64,
    price_minor: i64,
    expires_at: Option<String>,
}

async fn create_subscription_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateSubscriptionReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO customer_subscriptions (id, customer_id, plan_name, credits_total, credits_remaining, price_minor, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6)",
            rusqlite::params![id, req.customer_id, req.plan_name, req.credits_total.max(1), req.price_minor.max(0), req.expires_at],
        )?;
        Ok(json!({ "id": id, "status": "active", "credits_remaining": req.credits_total.max(1) }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct SubActionReq {
    action: String,
}

async fn subscription_action_handler(
    State(st): State<AppState>,
    AxumPath(sub_id): AxumPath<String>,
    Json(req): Json<SubActionReq>,
) -> impl IntoResponse {
    let act = req.action.trim().to_ascii_lowercase();
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        match act.as_str() {
            "pause" => {
                conn.execute("UPDATE customer_subscriptions SET status = 'paused', paused_at = datetime('now') WHERE id = ?1", [&sub_id])?;
            }
            "resume" => {
                conn.execute("UPDATE customer_subscriptions SET status = 'active', paused_at = NULL WHERE id = ?1", [&sub_id])?;
            }
            "consume" => {
                let updated = conn.execute("UPDATE customer_subscriptions SET credits_remaining = credits_remaining - 1 WHERE id = ?1 AND status = 'active' AND credits_remaining > 0", [&sub_id])?;
                if updated == 0 {
                    return Ok(json!({ "ok": false, "error": "Subscription inactive or no remaining credits" }));
                }
            }
            _ => anyhow::bail!("action must be pause, resume, or consume"),
        }
        let row: (String, i64) = conn.query_row("SELECT status, credits_remaining FROM customer_subscriptions WHERE id = ?1", [&sub_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(json!({ "ok": true, "id": sub_id, "status": row.0, "credits_remaining": row.1 }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn smart_upsell_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let pid = q.get("product_id").cloned().unwrap_or_default();
    match st.db.read(move |conn| {
        let mut recs = Vec::new();
        if !pid.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT b.product_id, b.product_name, COALESCE(p.price_minor, 0), COALESCE(p.cost_minor, 0), COUNT(*) AS freq
                 FROM order_items a
                 JOIN order_items b ON a.order_id = b.order_id AND a.product_id != b.product_id
                 LEFT JOIN products p ON p.id = b.product_id
                 WHERE a.product_id = ?1 AND COALESCE(p.is_active, 1) = 1
                 GROUP BY b.product_id, b.product_name
                 ORDER BY freq DESC, (COALESCE(p.price_minor, 0) - COALESCE(p.cost_minor, 0)) DESC
                 LIMIT 5",
            )?;
            for r in stmt.query_map([&pid], |r| {
                let id: String = r.get(0)?;
                let name: String = r.get(1)?;
                let price: i64 = r.get(2)?;
                let cost: i64 = r.get(3)?;
                let freq: i64 = r.get(4)?;
                Ok(json!({ "product_id": id, "name": name, "price_minor": price, "unit_margin_minor": (price - cost).max(0), "co_purchase_freq": freq }))
            })? {
                recs.push(r?);
            }
        }
        if recs.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT id, name, price_minor, cost_minor FROM products
                 WHERE is_active = 1 AND deleted_at IS NULL
                 ORDER BY (price_minor - cost_minor) DESC LIMIT 5",
            )?;
            for r in stmt.query_map([], |r| {
                let price: i64 = r.get(2)?;
                let cost: i64 = r.get(3)?;
                Ok(json!({ "product_id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "price_minor": price, "unit_margin_minor": (price - cost).max(0), "co_purchase_freq": 0 }))
            })? {
                recs.push(r?);
            }
        }
        Ok(json!({ "for_product_id": pid, "recommendations": recs }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn auto_86_sweep_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.write(|conn| {
        let count = conn.execute(
            "UPDATE products SET is_active = 0, updated_at = datetime('now')
             WHERE track_inventory = 1 AND quantity_micro <= 0 AND is_active = 1 AND deleted_at IS NULL",
            [],
        )?;
        Ok(json!({ "auto_86_disabled_count": count, "synced_channels": ["pos", "kiosk", "qr_menu", "tv_menu_board"] }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct RfqGenReq {
    item_name: String,
    previous_unit_cost_minor: i64,
    new_unit_cost_minor: i64,
    order_qty: i64,
}

async fn supply_rfq_generate_handler(
    State(st): State<AppState>,
    Json(req): Json<RfqGenReq>,
) -> impl IntoResponse {
    let pct_hike = if req.previous_unit_cost_minor > 0 {
        ((req.new_unit_cost_minor - req.previous_unit_cost_minor) as f64
            / req.previous_unit_cost_minor as f64)
            * 100.0
    } else {
        0.0
    };
    let should_rfq = pct_hike > 5.0;
    match st.db.read(move |conn| {
        let mut stmt = conn.prepare("SELECT id, name, contact_person, phone FROM suppliers WHERE is_active = 1 LIMIT 5")?;
        let suppliers: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "contact_person": r.get::<_, Option<String>>(2)?,
                "phone": r.get::<_, Option<String>>(3)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({
            "item_name": req.item_name,
            "price_hike_pct": (pct_hike * 100.0).round() / 100.0,
            "rfq_triggered": should_rfq,
            "rfq_id": format!("RFQ-{}", &uuid::Uuid::new_v4().to_string()[..8].to_uppercase()),
            "target_unit_cost_minor": req.previous_unit_cost_minor,
            "requested_qty": req.order_qty,
            "candidate_suppliers": suppliers,
            "message_en": format!("Request for Quotation: {} x {} units (target <= {:.2})", req.item_name, req.order_qty, req.previous_unit_cost_minor as f64 / 100.0),
            "message_ar": format!("طلب عرض سعر: {} × {} وحدة (السعر المستهدف <= {:.2})", req.item_name, req.order_qty, req.previous_unit_cost_minor as f64 / 100.0),
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn list_commissary_transfers_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, from_branch, to_branch, item_name, dispatched_qty_micro, received_qty_micro, variance_micro, status, dispatched_at, received_at
             FROM commissary_transfers ORDER BY dispatched_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "from_branch": r.get::<_, String>(1)?,
                "to_branch": r.get::<_, String>(2)?,
                "item_name": r.get::<_, String>(3)?,
                "dispatched_qty": r.get::<_, i64>(4)? as f64 / 1_000_000.0,
                "received_qty": r.get::<_, Option<i64>>(5)?.map(|v| v as f64 / 1_000_000.0),
                "variance": r.get::<_, Option<i64>>(6)?.map(|v| v as f64 / 1_000_000.0),
                "status": r.get::<_, String>(7)?,
                "dispatched_at": r.get::<_, String>(8)?,
                "received_at": r.get::<_, Option<String>>(9)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "transfers": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateTransferReq {
    from_branch: String,
    to_branch: String,
    item_name: String,
    dispatched_qty: f64,
}

async fn create_commissary_transfer_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateTransferReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let micro = (req.dispatched_qty.max(0.0) * 1_000_000.0).round() as i64;
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO commissary_transfers (id, from_branch, to_branch, item_name, dispatched_qty_micro, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'in_transit')",
            rusqlite::params![id, req.from_branch, req.to_branch, req.item_name, micro],
        )?;
        Ok(json!({ "id": id, "status": "in_transit", "dispatched_qty": req.dispatched_qty }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ReceiveTransferReq {
    received_qty: f64,
}

async fn receive_commissary_transfer_handler(
    State(st): State<AppState>,
    AxumPath(tid): AxumPath<String>,
    Json(req): Json<ReceiveTransferReq>,
) -> impl IntoResponse {
    let recv_micro = (req.received_qty.max(0.0) * 1_000_000.0).round() as i64;
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        let disp: i64 = conn.query_row("SELECT dispatched_qty_micro FROM commissary_transfers WHERE id = ?1", [&tid], |r| r.get(0))?;
        let var = recv_micro - disp;
        let status = if var == 0 { "received" } else { "received_with_variance" };
        conn.execute(
            "UPDATE commissary_transfers SET received_qty_micro = ?1, variance_micro = ?2, status = ?3, received_at = datetime('now') WHERE id = ?4",
            rusqlite::params![recv_micro, var, status, tid],
        )?;
        Ok(json!({ "id": tid, "status": status, "variance": var as f64 / 1_000_000.0 }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ExtractReceiptReq {
    raw_text: String,
}

async fn petty_cash_extract_handler(Json(req): Json<ExtractReceiptReq>) -> impl IntoResponse {
    let lines: Vec<&str> = req
        .raw_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let vendor = lines
        .first()
        .copied()
        .unwrap_or("Unknown Vendor")
        .to_string();
    let mut tax_rin = None;
    let mut total_minor = 0i64;
    let mut receipt_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    for line in &lines {
        let low = line.to_ascii_lowercase();
        if low.contains("rin") || low.contains("tax") || low.contains("ضريب") {
            let digits: String = line.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() >= 9 {
                tax_rin = Some(digits);
            }
        }
        if low.contains("total") || low.contains("إجمالي") || low.contains("amount") {
            let num_str: String = line
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(v) = num_str.parse::<f64>() {
                total_minor = (v * 100.0).round() as i64;
            }
        }
        if let Some(tok) = line
            .split_whitespace()
            .find(|t| t.len() == 10 && t.as_bytes().get(4) == Some(&b'-'))
        {
            receipt_date = tok.to_string();
        }
    }
    let subtotal_minor = (total_minor as f64 / 1.14).round() as i64;
    let vat_minor = total_minor - subtotal_minor;
    (
        StatusCode::OK,
        Json(json!({
            "vendor": vendor,
            "tax_rin": tax_rin,
            "receipt_date": receipt_date,
            "subtotal_minor": subtotal_minor,
            "vat_14pct_minor": vat_minor,
            "total_minor": total_minor,
        })),
    )
}

async fn list_petty_cash_requests_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, vendor, tax_rin, receipt_date, subtotal_minor, vat_minor, total_minor, status, approved_by, notes, created_at
             FROM petty_cash_requests ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "vendor": r.get::<_, String>(1)?,
                "tax_rin": r.get::<_, Option<String>>(2)?,
                "receipt_date": r.get::<_, String>(3)?,
                "subtotal_minor": r.get::<_, i64>(4)?,
                "vat_minor": r.get::<_, i64>(5)?,
                "total_minor": r.get::<_, i64>(6)?,
                "status": r.get::<_, String>(7)?,
                "approved_by": r.get::<_, Option<String>>(8)?,
                "notes": r.get::<_, Option<String>>(9)?,
                "created_at": r.get::<_, String>(10)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "requests": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreatePettyCashReq {
    vendor: String,
    tax_rin: Option<String>,
    receipt_date: String,
    total_minor: i64,
    notes: Option<String>,
}

async fn create_petty_cash_request_handler(
    State(st): State<AppState>,
    Json(req): Json<CreatePettyCashReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let sub = (req.total_minor as f64 / 1.14).round() as i64;
    let vat = req.total_minor - sub;
    let tier_status = if req.total_minor >= 500_000 {
        "pending_owner"
    } else {
        "pending_supervisor"
    };
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO petty_cash_requests (id, vendor, tax_rin, receipt_date, subtotal_minor, vat_minor, total_minor, status, notes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![id, req.vendor, req.tax_rin, req.receipt_date, sub, vat, req.total_minor, tier_status, req.notes],
        )?;
        Ok(json!({ "id": id, "status": tier_status, "subtotal_minor": sub, "vat_minor": vat, "total_minor": req.total_minor }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn approve_petty_cash_request_handler(
    State(st): State<AppState>,
    user_ext: Option<Extension<AuthenticatedUser>>,
    AxumPath(req_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_owner(user_ext.clone()) {
        return resp.into_response();
    }
    let actor = user_ext
        .map(|Extension(u)| u.user_id)
        .unwrap_or_else(|| "owner".into());
    match st
        .db
        .write(move |conn| {
            ensure_moats_tables(conn)?;
            conn.execute(
            "UPDATE petty_cash_requests SET status = 'approved', approved_by = ?1 WHERE id = ?2",
            rusqlite::params![actor, req_id],
        )?;
            Ok(json!({ "id": req_id, "status": "approved", "approved_by": actor }))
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

async fn list_asset_maintenance_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let mut stmt = conn.prepare(
            "SELECT id, asset_code, asset_name, qr_payload, task_title, due_date, status FROM asset_maintenance_tickets ORDER BY due_date ASC LIMIT 100",
        )?;
        let rows: Vec<Value> = stmt.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "asset_code": r.get::<_, String>(1)?,
                "asset_name": r.get::<_, String>(2)?,
                "qr_payload": r.get::<_, String>(3)?,
                "task_title": r.get::<_, String>(4)?,
                "due_date": r.get::<_, String>(5)?,
                "status": r.get::<_, String>(6)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "tickets": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateAssetMaintReq {
    asset_code: String,
    asset_name: String,
    task_title: String,
    due_date: String,
}

async fn create_asset_maintenance_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateAssetMaintReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    let qr = format!("orderix://asset/{}", req.asset_code);
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO asset_maintenance_tickets (id, asset_code, asset_name, qr_payload, task_title, due_date)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![id, req.asset_code, req.asset_name, qr, req.task_title, req.due_date],
        )?;
        Ok(json!({ "id": id, "qr_payload": qr, "status": "scheduled" }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn list_compliance_expiries_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        ensure_moats_tables(conn)?;
        let today = crate::accounting::business_date_for_store(conn);
        let today_d = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d").unwrap_or_else(|_| chrono::Utc::now().date_naive());
        let mut stmt = conn.prepare("SELECT id, category, title, expires_on, owner_note FROM compliance_expiries ORDER BY expires_on ASC LIMIT 100")?;
        let rows: Vec<Value> = stmt.query_map([], |r| {
            let exp: String = r.get(3)?;
            let days_left = chrono::NaiveDate::parse_from_str(&exp, "%Y-%m-%d")
                .map(|d| (d - today_d).num_days())
                .unwrap_or(999);
            let bucket = if days_left <= 7 { "7d_critical" } else if days_left <= 30 { "30d_urgent" } else if days_left <= 60 { "60d_warn" } else if days_left <= 90 { "90d_notice" } else { "ok" };
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "category": r.get::<_, String>(1)?,
                "title": r.get::<_, String>(2)?,
                "expires_on": exp,
                "days_remaining": days_left,
                "alert_bucket": bucket,
                "owner_note": r.get::<_, Option<String>>(4)?,
            }))
        })?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "today": today, "expiries": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateExpiryReq {
    category: String,
    title: String,
    expires_on: String,
    owner_note: Option<String>,
}

async fn create_compliance_expiry_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateExpiryReq>,
) -> impl IntoResponse {
    let id = uuid::Uuid::new_v4().to_string();
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO compliance_expiries (id, category, title, expires_on, owner_note) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, req.category, req.title, req.expires_on, req.owner_note],
        )?;
        Ok(json!({ "id": id, "created": true }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct IotTelemetryReq {
    sensor_id: String,
    temp_celsius: f64,
    max_safe_c: Option<f64>,
    min_safe_c: Option<f64>,
}

async fn haccp_iot_telemetry_handler(
    State(st): State<AppState>,
    Json(req): Json<IotTelemetryReq>,
) -> impl IntoResponse {
    let max_c = req.max_safe_c.unwrap_or(4.0);
    let min_c = req.min_safe_c.unwrap_or(-22.0);
    let excursion = req.temp_celsius > max_c || req.temp_celsius < min_c;
    let status = if excursion {
        "excursion_critical"
    } else {
        "ok"
    };
    let id = uuid::Uuid::new_v4().to_string();
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        let note = format!("IoT sensor {} reading {:.2}C (safe {min_c:.1}..{max_c:.1}C)", req.sensor_id, req.temp_celsius);
        conn.execute(
            "INSERT INTO haccp_ccp_logs (id, equipment_id, measured_temp_c, status, notes, actor_user_id)
             VALUES (?1, ?2, ?3, ?4, ?5, 'iot-sensor')",
            rusqlite::params![id, req.sensor_id, req.temp_celsius, status, note],
        )?;
        if excursion {
            push_owner_alert(conn, "haccp_iot", &req.sensor_id, &format!("[CRITICAL TEMP] {note}"), None);
        }
        Ok(json!({
            "log_id": id,
            "sensor_id": req.sensor_id,
            "temp_celsius": req.temp_celsius,
            "status": status,
            "excursion": excursion,
            "owner_alerted": excursion,
        }))
    }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct FleetBundleReq {
    store_name: String,
    country: String,
    primary_hub_url: String,
    terminal_count: Option<usize>,
}

async fn fleet_provision_bundle_handler(
    user_ext: Option<Extension<AuthenticatedUser>>,
    Json(req): Json<FleetBundleReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_manager_or_owner(user_ext) {
        return resp.into_response();
    }
    let count = req.terminal_count.unwrap_or(5).clamp(1, 500);
    let pairing_tokens: Vec<Value> = (1..=count)
        .map(|i| {
            let code = format!(
                "PAIR-{:03}-{}",
                i,
                uuid::Uuid::new_v4().to_string()[..6].to_uppercase()
            );
            json!({
                "slot": i,
                "pairing_code": code,
                "qr_uri": format!("orderix://pair?hub={}&code={code}", req.primary_hub_url),
            })
        })
        .collect();
    let payload = json!({
        "bundle_version": "1.0",
        "store_name": req.store_name,
        "country": req.country,
        "primary_hub_url": req.primary_hub_url,
        "terminals": pairing_tokens,
        "generated_at_utc": chrono::Utc::now().to_rfc3339(),
    });
    let payload_str = payload.to_string();
    let sig =
        crate::psp_registry::hmac_sha256_hex("orderix-fleet-bundle-key", payload_str.as_bytes());
    (
        StatusCode::OK,
        Json(json!({ "bundle": payload, "signature_hmac_sha256": sig })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct PairTerminalReq {
    terminal_id: String,
    pairing_code: String,
    role: Option<String>,
    primary_hub_url: String,
}

async fn fleet_pair_terminal_handler(
    State(st): State<AppState>,
    Json(req): Json<PairTerminalReq>,
) -> impl IntoResponse {
    let role = req.role.unwrap_or_else(|| "cashier_thin_client".into());
    match st.db.write(move |conn| {
        ensure_moats_tables(conn)?;
        conn.execute(
            "INSERT INTO fleet_paired_terminals (terminal_id, pairing_code, role, primary_hub_url)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(terminal_id) DO UPDATE SET pairing_code = excluded.pairing_code, role = excluded.role, primary_hub_url = excluded.primary_hub_url, paired_at = datetime('now')",
            rusqlite::params![req.terminal_id, req.pairing_code, role, req.primary_hub_url],
        )?;
        Ok(json!({ "paired": true, "terminal_id": req.terminal_id, "role": role, "primary_hub_url": req.primary_hub_url }))
    }).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}
