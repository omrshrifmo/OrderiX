use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json};
use axum::routing::{any, delete, get, patch, post};
use chrono::Utc;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::bom::{BomDeductionLine, RefundBomAction, resolve_item_bom_lines};
use crate::server::AppState;
use crate::z_report::{
    build_blind_shift_z_report, build_shift_z_report, compute_cash_session_expected_cash_cents,
    compute_detailed_period_aggregates,
};

const MIGRATION_606_SQL: &str =
    include_str!("../../orderix-db/migrations/606_w3_orders_cash_kds_hospitality.sql");

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub(crate) fn val_to_json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(s) => Value::String(String::from_utf8_lossy(s).to_string()),
        ValueRef::Blob(b) => Value::String(hex::encode(b)),
    }
}

pub(crate) fn val_to_string(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        ValueRef::Text(s) => Some(String::from_utf8_lossy(s).to_string()),
        ValueRef::Blob(b) => Some(hex::encode(b)),
    }
}

pub(crate) fn query_rows_params(
    conn: &Connection,
    sql: &str,
    params: &[rusqlite::types::Value],
) -> anyhow::Result<Vec<Value>> {
    let mut stmt = conn.prepare(sql)?;
    let col_names: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
        let mut map = Map::new();
        for (idx, col) in col_names.iter().enumerate() {
            let val = row.get_ref(idx).map(val_to_json).unwrap_or(Value::Null);
            map.insert(col.clone(), val);
        }
        Ok(Value::Object(map))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn ensure_column(conn: &Connection, table: &str, col: &str, col_def: &str) -> anyhow::Result<()> {
    let table_exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
            [table],
            |_| Ok(()),
        )
        .is_ok();
    if !table_exists {
        return Ok(());
    }
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&pragma)?;
    let existing: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if !existing.iter().any(|c| c.eq_ignore_ascii_case(col)) {
        let alter = format!("ALTER TABLE {table} ADD COLUMN {col} {col_def}");
        conn.execute_batch(&alter)?;
    }
    Ok(())
}

/// Idempotently creates W3 tables (`606_w3_orders_cash_kds_hospitality.sql`) and
/// reconciles any missing columns between Node v116 and Rust v601 schemas.
pub fn ensure_w3_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(MIGRATION_606_SQL)?;

    // Reconcile columns on pre-existing tables
    ensure_column(conn, "orders", "discount_amount", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "orders", "discount_reason", "TEXT")?;
    ensure_column(conn, "orders", "delivery_fee", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "orders", "courier_name", "TEXT")?;
    ensure_column(conn, "orders", "courier_staff_id", "TEXT")?;
    ensure_column(
        conn,
        "orders",
        "courier_settled",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "orders", "settled_at", "TEXT")?;
    ensure_column(
        conn,
        "orders",
        "pre_bill_printed",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "orders", "notes", "TEXT DEFAULT ''")?;
    ensure_column(conn, "orders", "guest_count", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "orders", "updated_at", "TEXT")?;

    ensure_column(conn, "order_items", "special_instructions", "TEXT")?;
    ensure_column(conn, "order_items", "cancelled_at", "TEXT")?;
    ensure_column(conn, "order_items", "cancelled_by", "TEXT")?;
    ensure_column(conn, "order_items", "cancel_reason", "TEXT")?;
    ensure_column(conn, "order_items", "station_id", "TEXT")?;
    ensure_column(conn, "order_items", "seat_number", "INTEGER DEFAULT 1")?;
    ensure_column(conn, "order_items", "course", "TEXT DEFAULT 'main'")?;

    ensure_column(conn, "bills", "discount_amount", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "bills", "tip_amount", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "bills", "cash_received", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "bills", "change_amount", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "bills", "payment_details", "TEXT")?;
    ensure_column(conn, "bills", "round_off", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "bills", "split_type", "TEXT")?;
    ensure_column(conn, "bills", "split_group_id", "TEXT")?;
    ensure_column(conn, "bills", "created_at", "TEXT")?;

    ensure_column(conn, "refunds", "bill_id", "TEXT")?;
    ensure_column(conn, "refunds", "refund_number", "TEXT")?;
    ensure_column(conn, "refunds", "reason", "TEXT")?;
    ensure_column(conn, "refunds", "items_json", "TEXT")?;
    ensure_column(
        conn,
        "refunds",
        "bom_action",
        "TEXT DEFAULT 'return_to_stock'",
    )?;
    ensure_column(conn, "refunds", "processed_by", "TEXT")?;
    ensure_column(
        conn,
        "refunds",
        "manager_pin_verified",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    ensure_column(conn, "cash_sessions", "opened_by", "TEXT")?;
    ensure_column(conn, "cash_sessions", "user_id", "TEXT")?;
    ensure_column(conn, "cash_sessions", "user_name", "TEXT")?;
    ensure_column(conn, "cash_sessions", "opened_by_name", "TEXT")?;
    ensure_column(conn, "cash_sessions", "opened_at", "TEXT")?;
    ensure_column(
        conn,
        "cash_sessions",
        "opening_float_cents",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "cash_sessions",
        "status",
        "TEXT NOT NULL DEFAULT 'open'",
    )?;
    ensure_column(conn, "cash_sessions", "closed_at", "TEXT")?;
    ensure_column(conn, "cash_sessions", "closed_by", "TEXT")?;
    ensure_column(conn, "cash_sessions", "closure_id", "TEXT")?;

    ensure_column(conn, "cash_closures", "scope", "TEXT DEFAULT 'day'")?;
    ensure_column(conn, "cash_closures", "closed_at", "TEXT")?;
    ensure_column(conn, "cash_closures", "cash_session_id", "TEXT")?;
    ensure_column(conn, "cash_closures", "closed_by_name", "TEXT")?;
    ensure_column(conn, "cash_closures", "closed_by_role", "TEXT")?;
    ensure_column(
        conn,
        "cash_closures",
        "counted_cash_cents",
        "INTEGER DEFAULT 0",
    )?;
    ensure_column(conn, "cash_closures", "declared_cash", "REAL DEFAULT 0")?;
    ensure_column(
        conn,
        "cash_closures",
        "expected_cash_cents",
        "INTEGER DEFAULT 0",
    )?;
    ensure_column(conn, "cash_closures", "variance_cents", "INTEGER DEFAULT 0")?;
    ensure_column(conn, "cash_closures", "variance", "REAL DEFAULT 0")?;
    ensure_column(
        conn,
        "cash_closures",
        "total_sales_cents",
        "INTEGER DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "cash_closures",
        "gross_collected_cents",
        "INTEGER DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "cash_closures",
        "net_collected_cents",
        "INTEGER DEFAULT 0",
    )?;
    ensure_column(conn, "cash_closures", "dine_in_sales", "REAL DEFAULT 0")?;
    ensure_column(conn, "cash_closures", "takeaway_sales", "REAL DEFAULT 0")?;
    ensure_column(conn, "cash_closures", "delivery_sales", "REAL DEFAULT 0")?;
    ensure_column(conn, "cash_closures", "wallet_sales", "REAL DEFAULT 0")?;
    ensure_column(
        conn,
        "cash_closures",
        "total_orders_count",
        "INTEGER DEFAULT 0",
    )?;
    ensure_column(conn, "cash_closures", "expected_bom_cost", "REAL DEFAULT 0")?;
    ensure_column(
        conn,
        "cash_closures",
        "expected_gross_profit",
        "REAL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "cash_closures",
        "expected_net_profit",
        "REAL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "cash_closures",
        "declared_card_slips",
        "REAL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "cash_closures",
        "declared_wallet_slips",
        "REAL DEFAULT 0",
    )?;
    ensure_column(conn, "cash_closures", "linked_preblind_id", "TEXT")?;
    ensure_column(conn, "cash_closures", "z_number", "INTEGER DEFAULT 1")?;
    ensure_column(conn, "cash_closures", "notes", "TEXT")?;
    ensure_column(conn, "cash_closures", "deficit_amount", "REAL DEFAULT 0")?;
    ensure_column(conn, "cash_closures", "surplus_amount", "REAL DEFAULT 0")?;
    ensure_column(conn, "cash_closures", "sold_items_breakdown", "TEXT")?;
    ensure_column(conn, "cash_closures", "payment_methods_detailed", "TEXT")?;
    ensure_column(conn, "cash_closures", "cash_movements_detailed", "TEXT")?;
    ensure_column(conn, "cash_closures", "created_at", "TEXT")?;

    ensure_column(conn, "cash_drawer_movements", "voided_at", "TEXT")?;
    ensure_column(conn, "cash_drawer_movements", "voided_by", "TEXT")?;
    ensure_column(conn, "cash_drawer_movements", "void_reason", "TEXT")?;
    ensure_column(conn, "cash_drawer_movements", "cash_session_id", "TEXT")?;

    ensure_column(conn, "tables", "internal_label", "TEXT")?;
    ensure_column(conn, "tables", "section", "TEXT DEFAULT 'Floor'")?;
    ensure_column(conn, "tables", "floor", "TEXT DEFAULT 'Main'")?;
    ensure_column(conn, "tables", "pos_x", "REAL")?;
    ensure_column(conn, "tables", "pos_y", "REAL")?;
    ensure_column(conn, "tables", "is_active", "INTEGER NOT NULL DEFAULT 1")?;

    ensure_column(
        conn,
        "kitchen_stations",
        "category_ids",
        "TEXT DEFAULT '[]'",
    )?;
    ensure_column(conn, "kitchen_stations", "table_ids", "TEXT DEFAULT '[]'")?;
    ensure_column(conn, "kitchen_stations", "order_types", "TEXT DEFAULT '[]'")?;
    ensure_column(
        conn,
        "kitchen_stations",
        "is_active",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(
        conn,
        "kitchen_stations",
        "sort_order",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "kitchen_stations", "updated_at", "TEXT")?;

    Ok(())
}

fn actor_from_headers(headers: &HeaderMap) -> String {
    headers
        .get("x-orderix-user")
        .or_else(|| headers.get("x-user-id"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cashier-1")
        .to_string()
}

fn role_from_headers(headers: &HeaderMap) -> String {
    headers
        .get("x-orderix-role")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("owner")
        .to_string()
}

fn normalize_tender_type(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "CASH".to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "cash" => "CASH".to_string(),
        "card" | "visa" | "mastercard" | "pos_card" => "CARD".to_string(),
        "instapay" | "instapay_qr" => "INSTAPAY_QR".to_string(),
        "wallet" | "vodafone_cash" | "e_wallet" => "WALLET".to_string(),
        _ => trimmed.to_ascii_uppercase(),
    }
}

fn normalize_method_name(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        "cash".to_string()
    } else {
        trimmed
    }
}

fn verify_pin_hash(pin: &str, stored_hash: &str) -> bool {
    let h = stored_hash.trim();
    if h.is_empty() {
        return false;
    }
    let digest = hex::encode(Sha256::digest(pin.as_bytes()));
    if let Some(rest) = h.strip_prefix("sha256:") {
        return rest.eq_ignore_ascii_case(&digest);
    }
    if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return h.eq_ignore_ascii_case(&digest);
    }
    h == pin
}

type PinVerifyResult = Result<(String, String), (StatusCode, &'static str)>;

fn verify_manager_pin(
    conn: &Connection,
    pin_opt: Option<&str>,
    approver_id_opt: Option<&str>,
) -> anyhow::Result<PinVerifyResult> {
    let pin = pin_opt.map(str::trim).unwrap_or("");
    let approver_id = approver_id_opt.map(str::trim).filter(|s| !s.is_empty());

    // Check if any active manager/owner/admin has a configured pin_hash in users
    let configured_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users
         WHERE is_active = 1
           AND LOWER(COALESCE(role, '')) IN ('owner', 'manager', 'admin')
           AND COALESCE(pin_hash, '') != ''",
        [],
        |r| r.get(0),
    )?;

    if configured_count == 0 {
        // No manager PIN hashes configured in DB: reject if caller sent a clearly invalid short PIN,
        // otherwise allow default local flow if approver exists or no pins configured.
        if !pin.is_empty() && pin.len() < 4 {
            return Ok(Err((
                StatusCode::FORBIDDEN,
                "Invalid manager PIN (must be at least 4 characters)",
            )));
        }
        return Ok(Ok((
            approver_id.unwrap_or("manager").to_string(),
            "Manager".to_string(),
        )));
    }

    if pin.is_empty() {
        return Ok(Err((
            StatusCode::FORBIDDEN,
            "Manager PIN is required and must match configured manager pin_hash",
        )));
    }

    let mut stmt = if let Some(aid) = approver_id {
        let mut s = conn.prepare(
            "SELECT CAST(id AS TEXT), COALESCE(name, 'Manager'), COALESCE(pin_hash, ''), LOWER(COALESCE(role, ''))
             FROM users
             WHERE CAST(id AS TEXT) = ?1 AND is_active = 1",
        )?;
        let row: Option<(String, String, String, String)> = s
            .query_row([aid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        match row {
            Some((uid, uname, phash, urole)) => {
                if !matches!(urole.as_str(), "owner" | "manager" | "admin") {
                    return Ok(Err((
                        StatusCode::FORBIDDEN,
                        "Approver does not have manager or owner privileges",
                    )));
                }
                if !verify_pin_hash(pin, &phash) {
                    return Ok(Err((StatusCode::FORBIDDEN, "Invalid manager PIN")));
                }
                return Ok(Ok((uid, uname)));
            }
            None => return Ok(Err((StatusCode::FORBIDDEN, "Approver user not found"))),
        }
    } else {
        conn.prepare(
            "SELECT CAST(id AS TEXT), COALESCE(name, 'Manager'), COALESCE(pin_hash, '')
             FROM users
             WHERE is_active = 1
               AND LOWER(COALESCE(role, '')) IN ('owner', 'manager', 'admin')
               AND COALESCE(pin_hash, '') != ''",
        )?
    };

    let candidates = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for c in candidates {
        let (uid, uname, phash) = c?;
        if verify_pin_hash(pin, &phash) {
            return Ok(Ok((uid, uname)));
        }
    }

    Ok(Err((StatusCode::FORBIDDEN, "Invalid manager PIN")))
}

async fn method_not_allowed_json() -> impl IntoResponse {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({ "error": "Method not allowed", "ok": false })),
    )
}

fn bad_request(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": msg.into() })),
    )
}

fn unprocessable(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({ "error": msg.into() })),
    )
}

fn internal_err(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": msg.into() })),
    )
}

fn extract_id_from_order_or_bill(conn: &Connection, id: &str) -> Option<(String, String)> {
    // Returns (bill_id, order_id)
    if let Ok((bid, oid)) = conn.query_row(
        "SELECT CAST(id AS TEXT), CAST(order_id AS TEXT) FROM bills WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
        [id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    ) {
        return Some((bid, oid));
    }
    if let Ok((bid, oid)) = conn.query_row(
        "SELECT CAST(id AS TEXT), CAST(order_id AS TEXT) FROM bills WHERE order_id = ?1 ORDER BY created_at DESC LIMIT 1",
        [id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    ) {
        return Some((bid, oid));
    }
    None
}

fn enrich_order_json(conn: &Connection, mut order: Value) -> anyhow::Result<Value> {
    let oid = order
        .get("id")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default();
    if oid.is_empty() {
        return Ok(order);
    }
    let items = query_rows_params(
        conn,
        "SELECT * FROM order_items WHERE order_id = ?1 ORDER BY id ASC",
        &[oid.clone().into()],
    )?;
    let bills = query_rows_params(
        conn,
        "SELECT * FROM bills WHERE order_id = ?1 ORDER BY rowid ASC",
        &[oid.into()],
    )?;
    if let Some(obj) = order.as_object_mut() {
        obj.insert("items".into(), Value::Array(items));
        obj.insert("bills".into(), Value::Array(bills));
    }
    Ok(order)
}

fn enrich_table_json(conn: &Connection, mut table: Value) -> Value {
    let tid = table
        .get("id")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default();
    if !tid.is_empty()
        && let Ok(orders) = query_rows_params(
            conn,
            "SELECT * FROM orders WHERE table_id = ?1 AND status NOT IN ('completed', 'cancelled', 'voided') ORDER BY created_at DESC LIMIT 1",
            &[tid.into()],
        )
        && let Some(active_ord) = orders.into_iter().next()
        && let Some(obj) = table.as_object_mut()
        && let Ok(enriched) = enrich_order_json(conn, active_ord)
    {
        obj.insert("active_order".into(), enriched);
    }
    if let Some(obj) = table.as_object_mut() {
        if !obj.contains_key("position_x") {
            let px = obj.get("pos_x").cloned().unwrap_or(Value::Null);
            obj.insert("position_x".into(), px);
        }
        if !obj.contains_key("position_y") {
            let py = obj.get("pos_y").cloned().unwrap_or(Value::Null);
            obj.insert("position_y".into(), py);
        }
    }
    table
}

fn record_audit_log(
    conn: &Connection,
    order_id: &str,
    action: &str,
    actor_id: &str,
    details: &str,
) -> anyhow::Result<()> {
    let aid = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO order_audit_log (id, order_id, action, actor_id, details) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![aid, order_id, action, actor_id, details],
    )?;
    Ok(())
}

/// Applies BOM stock delta directly inside an active transaction, updating `supplies`/`products`
/// AND appending immutable rows to `inventory_ledger` and `stock_logs`.
pub(crate) fn apply_bom_delta_inline(
    conn: &Connection,
    lines: &[BomDeductionLine],
    sign: f64,
    reason: &str,
    reference_id: &str,
    actor_user_id: &str,
) -> anyhow::Result<()> {
    let now_ms = Utc::now().timestamp_millis();
    for line in lines {
        let delta = line.gross_qty * sign;
        let delta_micro = (delta * 1_000_000.0).round() as i64;
        if delta_micro == 0 {
            continue;
        }
        let unit_cost_minor = (line.unit_cost * 100.0).round() as i64;
        match line.target_type.as_str() {
            "supply" => {
                let prev_micro: i64 = conn
                    .query_row(
                        "SELECT quantity_micro FROM supplies WHERE CAST(id AS TEXT) = ?1",
                        [&line.target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let new_micro = (prev_micro + delta_micro).max(0);
                conn.execute(
                    "UPDATE supplies SET quantity_micro = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![new_micro, &line.target_id],
                )?;
                let _ = conn.execute(
                    "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, reason, reference_id, actor_user_id)
                     VALUES (?1, 'supply', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_id,
                        delta,
                        prev_micro as f64 / 1_000_000.0,
                        new_micro as f64 / 1_000_000.0,
                        reason,
                        reference_id,
                        actor_user_id
                    ],
                );
            }
            "product" => {
                let prev_micro: i64 = conn
                    .query_row(
                        "SELECT quantity_micro FROM products WHERE CAST(id AS TEXT) = ?1",
                        [&line.target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let new_micro = (prev_micro + delta_micro).max(0);
                conn.execute(
                    "UPDATE products SET quantity_micro = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![new_micro, &line.target_id],
                )?;
                let _ = conn.execute(
                    "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, reason, reference_id, actor_user_id)
                     VALUES (?1, 'product', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_id,
                        delta,
                        prev_micro as f64 / 1_000_000.0,
                        new_micro as f64 / 1_000_000.0,
                        reason,
                        reference_id,
                        actor_user_id
                    ],
                );
            }
            _ => {}
        }
        let _ = conn.execute(
            "INSERT INTO inventory_ledger (item_id, branch_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
             VALUES (?1, 'branch-1', ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                &line.target_id,
                delta_micro,
                unit_cost_minor,
                reason,
                reference_id,
                now_ms
            ],
        );
    }
    Ok(())
}

fn handle_refund_bom_inline(
    conn: &Connection,
    lines: &[BomDeductionLine],
    action: RefundBomAction,
    refund_id: &str,
    actor_user_id: &str,
) -> anyhow::Result<()> {
    match action {
        RefundBomAction::ReturnToStock => {
            apply_bom_delta_inline(conn, lines, 1.0, "refund_restock", refund_id, actor_user_id)
        }
        RefundBomAction::SpoiledWaste => {
            let now_ms = Utc::now().timestamp_millis();
            for line in lines {
                let total_cost = round2(line.gross_qty * line.unit_cost);
                let reason = format!("refund_spoiled_waste:{refund_id}");
                let _ = conn.execute(
                    "INSERT INTO waste_logs (id, waste_type, source_type, source_id, item_name, quantity, unit, total_cost, reason, logged_by, logged_at)
                     VALUES (?1, 'spoiled_refund', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, datetime('now'))",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_type,
                        &line.target_id,
                        &line.target_id,
                        line.gross_qty,
                        &line.unit,
                        total_cost,
                        reason,
                        actor_user_id
                    ],
                );
                let delta_micro = (line.gross_qty * 1_000_000.0).round() as i64;
                let _ = conn.execute(
                    "INSERT INTO inventory_ledger (item_id, branch_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
                     VALUES (?1, 'branch-1', ?2, ?3, 'spoiled_waste', ?4, ?5)",
                    rusqlite::params![
                        &line.target_id,
                        -delta_micro,
                        (line.unit_cost * 100.0).round() as i64,
                        refund_id,
                        now_ms
                    ],
                );
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// 1. ORDERS & SETTLEMENT ROUTES
// ---------------------------------------------------------------------------

async fn get_order_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let rows = query_rows_params(
            conn,
            "SELECT * FROM orders WHERE id = ?1 LIMIT 1",
            &[order_id.clone().into()],
        )?;
        match rows.into_iter().next() {
            Some(ord) => {
                let enriched = enrich_order_json(conn, ord)?;
                Ok(json!({ "ok": true, "order": enriched }))
            }
            None => Ok(json!({ "ok": false, "order": Value::Null, "error": "Order not found" })),
        }
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PaySplitLineReq {
    method: Option<String>,
    method_name: Option<String>,
    amount: Option<f64>,
    tendered: Option<f64>,
    change: Option<f64>,
}

#[derive(Deserialize)]
struct PayReq {
    payment_method: Option<String>,
    method: Option<String>,
    paid_amount: Option<f64>,
    amount: Option<f64>,
    tendered_amount: Option<f64>,
    cash_received: Option<f64>,
    tip_amount: Option<f64>,
    shift_id: Option<String>,
    customer_id: Option<String>,
    payments: Option<Vec<PaySplitLineReq>>,
}

#[derive(Clone)]
struct NormalizedSplitLine {
    method: String,
    tender_type: String,
    amount_minor: i64,
    tendered_minor: i64,
    change_minor: i64,
}

fn extract_payment_lines(
    req: &PayReq,
    default_amount_minor: i64,
) -> Result<Vec<NormalizedSplitLine>, (StatusCode, &'static str)> {
    if let Some(lines) = &req.payments {
        if lines.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "payments array cannot be empty"));
        }
        let mut out = Vec::with_capacity(lines.len());
        for line in lines {
            let raw_amt = line.amount.unwrap_or(0.0);
            if !raw_amt.is_finite() || raw_amt <= 0.0 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Each split payment amount must be a finite number > 0",
                ));
            }
            let amt_minor = (raw_amt * 100.0).round() as i64;
            if amt_minor <= 0 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Each split payment amount must be > 0",
                ));
            }
            let raw_method = line
                .method
                .as_deref()
                .or(line.method_name.as_deref())
                .unwrap_or("cash");
            let method = normalize_method_name(raw_method);
            let tender_type = normalize_tender_type(raw_method);
            let tendered_minor = line
                .tendered
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| (v * 100.0).round() as i64)
                .unwrap_or(amt_minor);
            let change_minor = line
                .change
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| (v * 100.0).round() as i64)
                .unwrap_or_else(|| (tendered_minor - amt_minor).max(0));
            out.push(NormalizedSplitLine {
                method,
                tender_type,
                amount_minor: amt_minor,
                tendered_minor,
                change_minor,
            });
        }
        return Ok(out);
    }

    let raw_amt = req.paid_amount.or(req.amount);
    let amt_minor = match raw_amt {
        Some(v) => {
            if !v.is_finite() || v <= 0.0 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Payment amount must be a finite number > 0",
                ));
            }
            (v * 100.0).round() as i64
        }
        None => default_amount_minor.max(0),
    };
    if amt_minor <= 0 {
        return Err((StatusCode::BAD_REQUEST, "Payment amount must be > 0"));
    }

    let raw_method = req
        .payment_method
        .as_deref()
        .or(req.method.as_deref())
        .unwrap_or("cash");
    let method = normalize_method_name(raw_method);
    let tender_type = normalize_tender_type(raw_method);
    let tendered_minor = req
        .tendered_amount
        .or(req.cash_received)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| (v * 100.0).round() as i64)
        .unwrap_or(amt_minor);
    let change_minor = (tendered_minor - amt_minor).max(0);

    Ok(vec![NormalizedSplitLine {
        method,
        tender_type,
        amount_minor: amt_minor,
        tendered_minor,
        change_minor,
    }])
}

fn execute_bill_payment_txn(
    conn: &Connection,
    bill_id: &str,
    order_id: &str,
    req: &PayReq,
    actor: &str,
    idempotency_key: Option<&str>,
) -> Result<Value, (StatusCode, String)> {
    // Check idempotency key on payments table (external_ref) or idempotency_keys if provided
    if let Some(idem) = idempotency_key.filter(|k| !k.trim().is_empty()) {
        let existing_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM payments WHERE external_ref = ?1",
                [idem],
                |r| r.get(0),
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if existing_count > 0 {
            let bill = query_rows_params(
                conn,
                "SELECT * FROM bills WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                &[bill_id.to_string().into()],
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .into_iter()
            .next()
            .unwrap_or_else(|| json!({ "id": bill_id, "payment_status": "paid" }));
            return Ok(json!({
                "ok": true,
                "idempotent_replay": true,
                "bill_id": bill_id,
                "order_id": order_id,
                "bill": bill
            }));
        }
    }

    let (bill_total, already_paid, current_status, order_shift_id, table_id): (
        f64,
        f64,
        String,
        Option<String>,
        Option<String>,
    ) = conn
        .query_row(
            "SELECT COALESCE(b.total, 0), COALESCE(b.paid_amount, 0), COALESCE(b.payment_status, 'unpaid'),
                    COALESCE(CAST(b.shift_id AS TEXT), CAST(o.shift_id AS TEXT)), CAST(o.table_id AS TEXT)
             FROM bills b
             LEFT JOIN orders o ON CAST(o.id AS TEXT) = CAST(b.order_id AS TEXT)
             WHERE CAST(b.id AS TEXT) = ?1 LIMIT 1",
            [bill_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|e| (StatusCode::NOT_FOUND, format!("Bill not found: {e}")))?;

    if current_status == "paid" {
        return Err((StatusCode::CONFLICT, "Bill is already paid".to_string()));
    }

    let remaining_minor = ((bill_total - already_paid).max(0.0) * 100.0).round() as i64;
    let lines = extract_payment_lines(req, remaining_minor)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    let total_pay_minor: i64 = lines.iter().map(|l| l.amount_minor).sum();
    let new_paid_minor = (already_paid * 100.0).round() as i64 + total_pay_minor;
    let bill_total_minor = (bill_total * 100.0).round() as i64;
    let new_balance_minor = (bill_total_minor - new_paid_minor).max(0);
    let fully_paid = new_balance_minor == 0;
    let new_status = if fully_paid { "paid" } else { "partial" };

    let summary_method = if lines.len() > 1 {
        "split".to_string()
    } else {
        lines[0].method.clone()
    };

    let active_shift_id: Option<String> = req.shift_id.clone().or(order_shift_id).or_else(|| {
        conn.query_row(
            "SELECT CAST(id AS TEXT) FROM cash_sessions WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok()
    });

    let now_ms = Utc::now().timestamp_millis();
    let now_iso = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let total_tendered_minor: i64 = lines.iter().map(|l| l.tendered_minor).sum();
    let total_change_minor: i64 = lines.iter().map(|l| l.change_minor).sum();

    let mut details_arr = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let pay_uuid = Uuid::new_v4().to_string();
        let line_idem = idempotency_key.map(|k| {
            if idx == 0 {
                k.to_string()
            } else {
                format!("{k}:{idx}")
            }
        });
        conn.execute(
            "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, mdr_fee_minor, external_ref, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
            rusqlite::params![
                pay_uuid,
                order_id,
                active_shift_id.as_deref().unwrap_or("default-shift"),
                line.tender_type,
                line.amount_minor,
                line_idem,
                now_ms
            ],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        details_arr.push(json!({
            "payment_uuid": pay_uuid,
            "method": line.method,
            "method_name": line.method,
            "tender_type": line.tender_type,
            "amount": line.amount_minor as f64 / 100.0,
            "amount_cents": line.amount_minor,
            "tendered": line.tendered_minor as f64 / 100.0,
            "change": line.change_minor as f64 / 100.0,
            "timestamp": now_iso,
        }));
    }

    let tip_amount = req
        .tip_amount
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let details_json = serde_json::to_string(&details_arr).unwrap_or_else(|_| "[]".to_string());

    conn.execute(
        "UPDATE bills
         SET paid_amount = ?1,
             tendered_amount = ?2,
             cash_received = ?2,
             change_amount = ?3,
             tip_amount = COALESCE(tip_amount, 0) + ?4,
             balance = ?5,
             payment_status = ?6,
             payment_method = ?7,
             payment_details = ?8,
             shift_id = COALESCE(shift_id, ?9),
             paid_at = CASE WHEN ?6 = 'paid' THEN COALESCE(paid_at, datetime('now')) ELSE paid_at END
         WHERE CAST(id AS TEXT) = ?10",
        rusqlite::params![
            new_paid_minor as f64 / 100.0,
            total_tendered_minor as f64 / 100.0,
            total_change_minor as f64 / 100.0,
            tip_amount,
            new_balance_minor as f64 / 100.0,
            new_status,
            summary_method,
            details_json,
            active_shift_id,
            bill_id
        ],
    )
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(cid) = req.customer_id.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = conn.execute(
            "UPDATE orders SET customer_id = ?1 WHERE CAST(id AS TEXT) = ?2",
            rusqlite::params![cid, order_id],
        );
    }

    if fully_paid {
        conn.execute(
            "UPDATE orders
             SET status = 'completed',
                 payment_method = ?1,
                 settled_at = datetime('now'),
                 updated_at = datetime('now')
             WHERE CAST(id AS TEXT) = ?2",
            rusqlite::params![summary_method, order_id],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        // Free table only if no other active/unpaid orders remain on it
        if let Some(tid) = table_id {
            let remaining_open: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM orders
                     WHERE CAST(table_id AS TEXT) = ?1
                       AND CAST(id AS TEXT) != ?2
                       AND COALESCE(status, '') NOT IN ('completed', 'cancelled', 'voided')",
                    rusqlite::params![tid, order_id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if remaining_open == 0 {
                let _ = conn.execute(
                    "UPDATE tables SET status = 'available' WHERE CAST(id AS TEXT) = ?1",
                    [&tid],
                );
            }
        }
        let _ = orderix_db::emit_event(
            conn,
            "order.paid",
            "ORDER",
            order_id,
            "branch-1",
            "pos-1",
            &json!({
                "bill_id": bill_id,
                "paid": new_paid_minor as f64 / 100.0,
                "method": summary_method,
                "payments": details_arr
            }),
        );
    } else {
        conn.execute(
            "UPDATE orders SET payment_method = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
            rusqlite::params![summary_method, order_id],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let _ = record_audit_log(
        conn,
        order_id,
        "order.paid",
        actor,
        &format!("bill={bill_id} method={summary_method} paid_minor={total_pay_minor}"),
    );

    let bill = query_rows_params(
        conn,
        "SELECT * FROM bills WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
        &[bill_id.to_string().into()],
    )
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .into_iter()
    .next()
    .unwrap_or_else(|| {
        json!({
            "id": bill_id,
            "order_id": order_id,
            "payment_status": new_status,
            "payment_method": summary_method,
            "paid_amount": new_paid_minor as f64 / 100.0,
            "balance": new_balance_minor as f64 / 100.0,
        })
    });

    Ok(json!({
        "ok": true,
        "bill_id": bill_id,
        "order_id": order_id,
        "status": if fully_paid { "completed" } else { "partial" },
        "payment_status": new_status,
        "payment_method": summary_method,
        "paid": new_paid_minor as f64 / 100.0,
        "balance": new_balance_minor as f64 / 100.0,
        "payments": details_arr,
        "bill": bill,
        "loyaltyPointsEarned": 0
    }))
}

async fn pay_order_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<PayReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let idem = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let existing_bill: Option<String> = tx
                .query_row(
                    "SELECT CAST(id AS TEXT) FROM bills WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(payment_status, 'unpaid') != 'paid' ORDER BY rowid ASC LIMIT 1",
                    [&order_id],
                    |r| r.get(0),
                )
                .optional()?;
            let bill_id = match existing_bill {
                Some(bid) => bid,
                None => {
                    let (subtotal, tax_amount, total, shift_id): (f64, f64, f64, Option<String>) = tx
                        .query_row(
                            "SELECT COALESCE(subtotal, total, 0), COALESCE(tax_amount, 0), COALESCE(total, 0), CAST(shift_id AS TEXT)
                             FROM orders WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                            [&order_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .map_err(|_| anyhow::anyhow!("ERR_404:Order not found"))?;
                    let bid = Uuid::new_v4().to_string();
                    let bnum = format!("BILL-{}", bid[..8].to_uppercase());
                    tx.execute(
                        "INSERT INTO bills (id, bill_number, order_id, shift_id, subtotal, tax_amount, total, balance, payment_status, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'unpaid', datetime('now'))",
                        rusqlite::params![bid, bnum, order_id, shift_id, subtotal, tax_amount, total],
                    )?;
                    bid
                }
            };
            let out = execute_bill_payment_txn(&tx, &bill_id, &order_id, &req, &actor, idem.as_deref())
                .map_err(|(code, msg)| anyhow::anyhow!("ERR_{}:{msg}", code.as_u16()))?;
            tx.commit()?;
            Ok(out)
        })
        .await;

    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

fn map_anyhow_err(e: anyhow::Error) -> axum::response::Response {
    let msg = e.to_string();
    if let Some(rest) = msg.strip_prefix("ERR_")
        && let Some((code_str, clean)) = rest.split_once(':')
        && let Ok(code) = code_str.parse::<u16>()
        && let Ok(status) = StatusCode::from_u16(code)
    {
        return (status, Json(json!({ "error": clean }))).into_response();
    }
    bad_request(msg).into_response()
}

#[derive(Deserialize)]
struct DiscountReq {
    discount_amount: Option<f64>,
    discount_percent: Option<f64>,
    reason: Option<String>,
}

async fn apply_order_discount_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<DiscountReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    if let Some(amt) = req.discount_amount
        && (!amt.is_finite() || amt < 0.0)
    {
        return bad_request("discount_amount must be >= 0").into_response();
    }
    if let Some(pct) = req.discount_percent
        && (!pct.is_finite() || !(0.0..=100.0).contains(&pct))
    {
        return unprocessable("discount_percent must be between 0 and 100").into_response();
    }
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let (subtotal, tax_amount): (f64, f64) = tx
                .query_row(
                    "SELECT COALESCE(subtotal, 0), COALESCE(tax_amount, 0) FROM orders WHERE CAST(id AS TEXT) = ?1",
                    [&order_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| anyhow::anyhow!("ERR_404:Order not found"))?;
            let discount = if let Some(amt) = req.discount_amount {
                amt
            } else if let Some(pct) = req.discount_percent {
                round2(subtotal * (pct / 100.0))
            } else {
                0.0
            };
            if discount > subtotal + tax_amount + 0.001 {
                anyhow::bail!("ERR_422:Discount cannot exceed order total");
            }
            let new_total = round2((subtotal + tax_amount - discount).max(0.0));
            tx.execute(
                "UPDATE orders SET discount_amount = ?1, discount_reason = ?2, total = ?3, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?4",
                rusqlite::params![discount, req.reason, new_total, order_id],
            )?;
            let _ = tx.execute(
                "UPDATE bills SET discount_amount = ?1, total = ?2, balance = CASE WHEN payment_status = 'paid' THEN 0 ELSE MAX(0, ?2 - COALESCE(paid_amount, 0)) END
                 WHERE CAST(order_id AS TEXT) = ?3 AND COALESCE(payment_status, 'unpaid') != 'paid'",
                rusqlite::params![discount, new_total, order_id],
            );
            record_audit_log(&tx, &order_id, "order.discount", &actor, &format!("discount={discount}"))?;
            tx.commit()?;
            Ok(json!({ "ok": true, "order_id": order_id, "discount_amount": discount, "total": new_total }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct AssignCustomerReq {
    customer_id: Option<String>,
}

async fn assign_order_customer_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<AssignCustomerReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let changed = conn.execute(
                "UPDATE orders SET customer_id = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                rusqlite::params![req.customer_id, order_id],
            )?;
            if changed == 0 {
                anyhow::bail!("ERR_404:Order not found");
            }
            record_audit_log(conn, &order_id, "order.customer", &actor, "customer updated")?;
            Ok(json!({ "ok": true, "order_id": order_id, "customer_id": req.customer_id }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct CancelItemReq {
    reason: Option<String>,
    restore_bom: Option<bool>,
}

async fn cancel_order_item_handler(
    State(st): State<AppState>,
    AxumPath((order_id, item_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
    body: Option<Json<CancelItemReq>>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let reason = body
        .as_ref()
        .and_then(|b| b.reason.clone())
        .unwrap_or_else(|| "Cancelled".to_string());
    let restore_bom = body.as_ref().and_then(|b| b.restore_bom).unwrap_or(true);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let (product_id, qty, variant_id, item_status): (String, f64, Option<String>, String) = tx
                .query_row(
                    "SELECT CAST(product_id AS TEXT), COALESCE(quantity, 1), CAST(variant_id AS TEXT), COALESCE(status, 'pending')
                     FROM order_items
                     WHERE CAST(id AS TEXT) = ?1 AND CAST(order_id AS TEXT) = ?2",
                    rusqlite::params![item_id, order_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|_| anyhow::anyhow!("ERR_404:Order item not found"))?;
            if item_status == "cancelled" {
                anyhow::bail!("ERR_409:Order item is already cancelled");
            }
            tx.execute(
                "UPDATE order_items SET status = 'cancelled', cancelled_at = datetime('now'), cancelled_by = ?1, cancel_reason = ?2 WHERE CAST(id AS TEXT) = ?3",
                rusqlite::params![actor, reason, item_id],
            )?;
            if restore_bom {
                let bom_lines = resolve_item_bom_lines(&tx, &product_id, qty, variant_id.as_deref(), &[])?;
                if !bom_lines.is_empty() {
                    apply_bom_delta_inline(&tx, &bom_lines, 1.0, "order_item_cancel", &order_id, &actor)?;
                }
            }
            let new_subtotal: f64 = tx.query_row(
                "SELECT COALESCE(SUM(total), 0) FROM order_items WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(status, '') NOT IN ('cancelled', 'voided')",
                [&order_id],
                |r| r.get(0),
            )?;
            let discount: f64 = tx
                .query_row(
                    "SELECT COALESCE(discount_amount, 0) FROM orders WHERE CAST(id AS TEXT) = ?1",
                    [&order_id],
                    |r| r.get(0),
                )
                .unwrap_or(0.0);
            let new_total = round2((new_subtotal - discount).max(0.0));
            tx.execute(
                "UPDATE orders SET subtotal = ?1, total = ?2, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?3",
                rusqlite::params![round2(new_subtotal), new_total, order_id],
            )?;
            record_audit_log(&tx, &order_id, "order.item_cancelled", &actor, &format!("item={item_id}"))?;
            tx.commit()?;
            Ok(json!({ "ok": true, "order_id": order_id, "item_id": item_id, "status": "cancelled", "total": new_total }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

async fn restore_order_item_handler(
    State(st): State<AppState>,
    AxumPath((order_id, item_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let changed = tx.execute(
                "UPDATE order_items SET status = 'pending', cancelled_at = NULL, cancelled_by = NULL, cancel_reason = NULL
                 WHERE CAST(id AS TEXT) = ?1 AND CAST(order_id AS TEXT) = ?2",
                rusqlite::params![item_id, order_id],
            )?;
            if changed == 0 {
                anyhow::bail!("ERR_404:Order item not found");
            }
            let new_subtotal: f64 = tx.query_row(
                "SELECT COALESCE(SUM(total), 0) FROM order_items WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(status, '') NOT IN ('cancelled', 'voided')",
                [&order_id],
                |r| r.get(0),
            )?;
            tx.execute(
                "UPDATE orders SET subtotal = ?1, total = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                rusqlite::params![round2(new_subtotal), order_id],
            )?;
            record_audit_log(&tx, &order_id, "order.item_restored", &actor, &format!("item={item_id}"))?;
            tx.commit()?;
            Ok(json!({ "ok": true, "order_id": order_id, "item_id": item_id, "status": "pending", "total": round2(new_subtotal) }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct OrderStatusReq {
    status: String,
}

async fn update_order_status_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<OrderStatusReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let st_val = req.status.trim().to_ascii_lowercase();
    if !matches!(
        st_val.as_str(),
        "pending"
            | "preparing"
            | "ready"
            | "served"
            | "completed"
            | "cancelled"
            | "voided"
            | "held"
    ) {
        return bad_request("Invalid order status").into_response();
    }
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let changed = conn.execute(
                "UPDATE orders SET status = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                rusqlite::params![st_val, order_id],
            )?;
            if changed == 0 {
                anyhow::bail!("ERR_404:Order not found");
            }
            if matches!(st_val.as_str(), "completed" | "cancelled" | "voided") {
                let _ = conn.execute(
                    "UPDATE tables SET status = 'available' WHERE CAST(id AS TEXT) = (SELECT CAST(table_id AS TEXT) FROM orders WHERE CAST(id AS TEXT) = ?1)",
                    [&order_id],
                );
            }
            record_audit_log(conn, &order_id, "order.status_updated", &actor, &st_val)?;
            Ok(json!({ "ok": true, "order_id": order_id, "status": st_val }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct AddOrderItemsReq {
    items: Vec<AddOrderItemLine>,
}

#[derive(Deserialize)]
struct AddOrderItemLine {
    product_id: String,
    quantity: f64,
    variant_id: Option<String>,
    special_instructions: Option<String>,
}

async fn add_order_items_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<AddOrderItemsReq>,
) -> impl IntoResponse {
    if req.items.is_empty() {
        return bad_request("items cannot be empty").into_response();
    }
    for it in &req.items {
        if !it.quantity.is_finite() || it.quantity <= 0.0 || it.quantity > 10_000.0 {
            return bad_request("Each item quantity must be > 0 and <= 10000").into_response();
        }
    }
    let actor = actor_from_headers(&headers);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let exists: bool = tx
                .query_row(
                    "SELECT 1 FROM orders WHERE CAST(id AS TEXT) = ?1",
                    [&order_id],
                    |_| Ok(()),
                )
                .is_ok();
            if !exists {
                anyhow::bail!("ERR_404:Order not found");
            }
            for item in &req.items {
                let (pname, price): (String, f64) = tx
                    .query_row(
                        "SELECT name, price FROM products WHERE CAST(id AS TEXT) = ?1 AND deleted_at IS NULL",
                        [&item.product_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(|_| anyhow::anyhow!("ERR_404:Product not found: {}", item.product_id))?;
                let line_total = round2(price * item.quantity);
                tx.execute(
                    "INSERT INTO order_items (order_id, product_id, product_name, variant_id, quantity, unit_price, subtotal, total, status, special_instructions)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'pending', ?8)",
                    rusqlite::params![order_id, item.product_id, pname, item.variant_id, item.quantity, price, line_total, item.special_instructions],
                )?;
                let bom_lines = resolve_item_bom_lines(&tx, &item.product_id, item.quantity, item.variant_id.as_deref(), &[])?;
                if !bom_lines.is_empty() {
                    apply_bom_delta_inline(&tx, &bom_lines, -1.0, "pos_sale", &order_id, &actor)?;
                }
            }
            let new_subtotal: f64 = tx.query_row(
                "SELECT COALESCE(SUM(total), 0) FROM order_items WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(status, '') NOT IN ('cancelled', 'voided')",
                [&order_id],
                |r| r.get(0),
            )?;
            let discount: f64 = tx
                .query_row("SELECT COALESCE(discount_amount, 0) FROM orders WHERE CAST(id AS TEXT) = ?1", [&order_id], |r| r.get(0))
                .unwrap_or(0.0);
            let new_total = round2((new_subtotal - discount).max(0.0));
            tx.execute(
                "UPDATE orders SET subtotal = ?1, total = ?2, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?3",
                rusqlite::params![round2(new_subtotal), new_total, order_id],
            )?;
            tx.commit()?;
            Ok(json!({ "ok": true, "order_id": order_id, "subtotal": round2(new_subtotal), "total": new_total }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

async fn pre_bill_printed_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE orders SET pre_bill_printed = 1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                [&order_id],
            )?;
            Ok(json!({ "ok": true, "order_id": order_id, "pre_bill_printed": true }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn convert_to_takeaway_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            let tid: Option<String> = conn
                .query_row(
                    "SELECT CAST(table_id AS TEXT) FROM orders WHERE CAST(id AS TEXT) = ?1",
                    [&order_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            conn.execute(
                "UPDATE orders SET type = 'takeaway', table_id = NULL, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                [&order_id],
            )?;
            if let Some(t) = tid {
                let _ = conn.execute("UPDATE tables SET status = 'available' WHERE CAST(id AS TEXT) = ?1", [t]);
            }
            Ok(json!({ "ok": true, "order_id": order_id, "type": "takeaway" }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn defer_payment_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE orders SET status = 'pending', payment_method = COALESCE(payment_method, 'deferred'), updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                [&order_id],
            )?;
            Ok(json!({ "ok": true, "order_id": order_id, "deferred": true }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn finish_later_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE orders SET status = 'held', updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                [&order_id],
            )?;
            Ok(json!({ "ok": true, "order_id": order_id, "status": "held" }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct TransferItemsReq {
    target_order_id: Option<String>,
    target_table_id: Option<String>,
    item_ids: Vec<Value>,
}

async fn transfer_items_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    Json(req): Json<TransferItemsReq>,
) -> impl IntoResponse {
    let item_ids: Vec<String> = req
        .item_ids
        .into_iter()
        .filter_map(|v| match v {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    if item_ids.is_empty() {
        return bad_request("item_ids cannot be empty").into_response();
    }
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let target_oid = if let Some(toid) = req.target_order_id.filter(|s| !s.trim().is_empty()) {
                toid
            } else if let Some(ttid) = req.target_table_id.filter(|s| !s.trim().is_empty()) {
                let existing: Option<String> = tx
                    .query_row(
                        "SELECT CAST(id AS TEXT) FROM orders WHERE CAST(table_id AS TEXT) = ?1 AND status NOT IN ('completed','cancelled','voided') LIMIT 1",
                        [&ttid],
                        |r| r.get(0),
                    )
                    .optional()?;
                match existing {
                    Some(id) => id,
                    None => {
                        let new_oid = Uuid::new_v4().to_string();
                        let onum = format!("ORD-{}", new_oid[..6].to_uppercase());
                        tx.execute(
                            "INSERT INTO orders (id, order_number, type, status, table_id, subtotal, total) VALUES (?1, ?2, 'dine_in', 'pending', ?3, 0, 0)",
                            rusqlite::params![new_oid, onum, ttid],
                        )?;
                        tx.execute("UPDATE tables SET status = 'occupied' WHERE CAST(id AS TEXT) = ?1", [&ttid])?;
                        new_oid
                    }
                }
            } else {
                anyhow::bail!("ERR_400:target_order_id or target_table_id is required");
            };

            for iid in &item_ids {
                tx.execute(
                    "UPDATE order_items SET order_id = ?1 WHERE CAST(id AS TEXT) = ?2 AND CAST(order_id AS TEXT) = ?3",
                    rusqlite::params![target_oid, iid, order_id],
                )?;
            }
            for oid in [&order_id, &target_oid] {
                let sub: f64 = tx.query_row(
                    "SELECT COALESCE(SUM(total), 0) FROM order_items WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(status, '') NOT IN ('cancelled','voided')",
                    [oid],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE orders SET subtotal = ?1, total = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![round2(sub), oid],
                )?;
            }
            tx.commit()?;
            Ok(json!({ "ok": true, "source_order_id": order_id, "target_order_id": target_oid, "moved_count": item_ids.len() }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

async fn export_orders_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let rows = query_rows_params(
            conn,
            "SELECT CAST(id AS TEXT) AS id, order_number, type, status, subtotal, tax_amount, total, COALESCE(payment_method, '') AS payment_method, created_at
             FROM orders ORDER BY created_at DESC LIMIT 1000",
            &[],
        )?;
        Ok(json!({ "orders": rows, "count": rows.len() }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn list_driver_settlements_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let orders = query_rows_params(
            conn,
            "SELECT CAST(id AS TEXT) AS id, order_number, courier_name, courier_staff_id, total, created_at
             FROM orders
             WHERE LOWER(COALESCE(type, '')) = 'delivery'
               AND COALESCE(courier_settled, 0) = 0
               AND COALESCE(status, '') NOT IN ('cancelled', 'voided')
             ORDER BY created_at DESC LIMIT 200",
            &[],
        )?;
        let settlements = query_rows_params(
            conn,
            "SELECT * FROM driver_settlements ORDER BY created_at DESC LIMIT 200",
            &[],
        )?;
        Ok(json!({
            "unsettled_orders": orders,
            "settlements": settlements,
            "orders": orders
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SettleDriverReq {
    courier_staff_id: Option<String>,
    order_ids: Option<Vec<Value>>,
    shift_id: Option<String>,
}

async fn settle_driver_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SettleDriverReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let order_ids: Vec<String> = req
        .order_ids
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| match v {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let target_rows = if !order_ids.is_empty() {
                let mut rows = Vec::new();
                for oid in &order_ids {
                    if let Ok(r) = tx.query_row(
                        "SELECT CAST(id AS TEXT), order_number, courier_staff_id, courier_name, total
                         FROM orders WHERE CAST(id AS TEXT) = ?1 AND COALESCE(courier_settled, 0) = 0",
                        [oid],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?,
                                r.get::<_, Option<String>>(3)?,
                                r.get::<_, f64>(4)?,
                            ))
                        },
                    ) {
                        rows.push(r);
                    }
                }
                rows
            } else {
                let mut stmt = tx.prepare(
                    "SELECT CAST(id AS TEXT), order_number, courier_staff_id, courier_name, total
                     FROM orders
                     WHERE LOWER(COALESCE(type, '')) = 'delivery'
                       AND COALESCE(courier_settled, 0) = 0
                       AND (?1 IS NULL OR CAST(courier_staff_id AS TEXT) = ?1)",
                )?;
                let mapped = stmt.query_map([req.courier_staff_id.as_deref()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, f64>(4)?,
                    ))
                })?;
                let mut out = Vec::new();
                for r in mapped {
                    out.push(r?);
                }
                out
            };

            let mut total_cents: i64 = 0;
            let count = target_rows.len();
            for (oid, onum, csid, cname, total) in target_rows {
                let cents = (total * 100.0).round() as i64;
                total_cents += cents;
                let sid = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO driver_settlements (id, order_id, order_number, courier_staff_id, courier_name, amount_cents, status, cash_session_id, settled_by, settled_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'settled', ?7, ?8, datetime('now'))",
                    rusqlite::params![sid, oid, onum, csid, cname, cents, req.shift_id, actor],
                )?;
                tx.execute(
                    "UPDATE orders SET courier_settled = 1, status = 'completed', settled_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                    [&oid],
                )?;
            }
            if total_cents > 0 {
                let mid = Uuid::new_v4().to_string();
                let bdate = crate::accounting::business_date_for_store(&tx);
                tx.execute(
                    "INSERT INTO cash_drawer_movements (id, business_date, movement_type, amount_cents, reason, created_by, cash_session_id)
                     VALUES (?1, ?2, 'cash_in', ?3, 'Driver COD settlement', ?4, ?5)",
                    rusqlite::params![mid, bdate, total_cents, actor, req.shift_id],
                )?;
            }
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "settled_count": count,
                "settled_cents": total_cents,
                "message": format!("Settled {count} driver order(s)")
            }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// 2. BILLS & SPLIT-CHECK ROUTES
// ---------------------------------------------------------------------------

// Port of TS buildSimplePdf (main/lib/pdf.ts): zero-dependency PDF 1.4 writer.
fn transliterate_arabic(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        out.push_str(match c {
            'ا' | 'آ' | 'أ' | 'ع' | 'ى' | 'ة' => "a",
            'إ' => "i",
            'ب' => "b",
            'ت' | 'ط' => "t",
            'ث' => "th",
            'ج' => "j",
            'ح' | 'ه' => "h",
            'خ' => "kh",
            'د' | 'ض' => "d",
            'ذ' => "dh",
            'ر' => "r",
            'ز' | 'ظ' => "z",
            'س' | 'ص' => "s",
            'ش' => "sh",
            'غ' => "gh",
            'ف' => "f",
            'ق' => "q",
            'ك' => "k",
            'ل' => "l",
            'م' => "m",
            'ن' => "n",
            'و' | 'ؤ' => "w",
            'ي' | 'ئ' => "y",
            'ء' => "'",
            'َ' => "a",
            'ِ' => "i",
            'ُ' => "u",
            'ـ' | 'ّ' | 'ْ' | 'ً' | 'ٍ' | 'ٌ' => "",
            other => {
                let mut buf = [0u8; 4];
                out.push_str(other.encode_utf8(&mut buf));
                continue;
            }
        });
    }
    out
}

fn escape_pdf_text(input: &str) -> String {
    let transliterated = transliterate_arabic(input);
    let mut out = String::with_capacity(transliterated.len());
    for c in transliterated.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if (' '..='~').contains(&c) => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

fn build_simple_pdf(pages: &[(String, Vec<String>)]) -> Vec<u8> {
    let empty: Vec<(String, Vec<String>)> = vec![(String::from("Empty Report"), Vec::new())];
    let pages: &[(String, Vec<String>)] = if pages.is_empty() { &empty } else { pages };
    let mut objects: Vec<String> = Vec::new();
    objects.push(String::from(
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    ));
    let page_ids: Vec<usize> = (0..pages.len()).map(|i| 5 + i * 2).collect();
    let kids: Vec<String> = page_ids.iter().map(|id| format!("{id} 0 R")).collect();
    objects.push(format!(
        "2 0 obj\n<< /Type /Pages /Kids [{}] /Count {} >>\nendobj\n",
        kids.join(" "),
        page_ids.len()
    ));
    objects.push(String::from(
        "3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    ));
    objects.push(String::from(
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>\nendobj\n",
    ));
    for (i, (title, lines)) in pages.iter().enumerate() {
        let page_id = 5 + i * 2;
        let content_id = page_id + 1;
        let mut stream_lines: Vec<String> = vec![
            String::from("BT"),
            String::from("/F2 14 Tf"),
            String::from("50 760 Td"),
            format!("({}) Tj", escape_pdf_text(title)),
            String::from("/F1 10 Tf"),
            String::from("0 -24 Td"),
        ];
        for line in lines.iter().take(48) {
            stream_lines.push(format!("({}) Tj", escape_pdf_text(line)));
            stream_lines.push(String::from("0 -14 Td"));
        }
        stream_lines.push(String::from("ET"));
        let stream = stream_lines.join("\n");
        objects.push(format!(
            "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
        ));
        objects.push(format!(
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
            stream.len()
        ));
    }
    let mut body = String::from("%PDF-1.4\n");
    let mut offsets: Vec<usize> = vec![0];
    for obj in &objects {
        offsets.push(body.len());
        body.push_str(obj);
    }
    let xref_start = body.len();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets.iter().skip(1) {
        xref.push_str(&format!("{:010} 00000 n \n", offset));
    }
    let trailer = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_start}\n%%EOF\n",
        objects.len() + 1
    );
    let mut out = body.into_bytes();
    out.extend_from_slice(xref.as_bytes());
    out.extend_from_slice(trailer.as_bytes());
    out
}

#[derive(Deserialize)]
struct BatchDailyPdfQuery {
    date: Option<String>,
}

fn utc_day_bounds(date: &str) -> Option<(String, String)> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let start = d.and_hms_opt(0, 0, 0)?;
    let end = start + chrono::Duration::days(1);
    let fmt = "%Y-%m-%d %H:%M:%S";
    Some((start.format(fmt).to_string(), end.format(fmt).to_string()))
}

// GET /api/bills/batch-daily-pdf — port of main/routes/bills.ts handler.
// Registered before /api/bills/{id} so Axum does not treat the literal
// segment as a bill id.
async fn batch_daily_pdf_handler(
    State(st): State<AppState>,
    Query(q): Query<BatchDailyPdfQuery>,
) -> impl IntoResponse {
    let explicit_date = match &q.date {
        Some(d) if chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() => Some(d.clone()),
        _ => None,
    };
    let result = st.db.read(move |conn| {
        let date = explicit_date
            .unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
        let (day_start, day_end) = utc_day_bounds(&date).unwrap_or_default();
        let rows = query_rows_params(
            conn,
            "SELECT b.id, b.bill_number, b.order_id, b.total AS total_amount, b.tax_amount, \
             b.discount_amount, b.payment_status, b.payment_method, b.created_at, \
             o.order_number, o.type AS order_type \
             FROM bills b LEFT JOIN orders o ON b.order_id = o.id \
             WHERE b.created_at >= ?1 AND b.created_at < ?2 ORDER BY b.created_at ASC",
            &[day_start.clone().into(), day_end.clone().into()],
        )?;
        Ok((date, rows))
    });
    match result {
        Ok((date, rows)) => {
            let pages: Vec<(String, Vec<String>)> = if rows.is_empty() {
                vec![(
                    format!("Daily Invoices ({date})"),
                    vec![String::from("No invoices found for this business date.")],
                )]
            } else {
                rows.iter()
                    .map(|row| {
                        let s = |k: &str| match row.get(k) {
                            Some(Value::String(v)) => v.clone(),
                            Some(Value::Number(n)) => n.to_string(),
                            _ => String::from("-"),
                        };
                        let title = format!("Invoice {} ({date})", s("bill_number"));
                        let lines = vec![
                            format!(
                                "Order: #{}  |  Type: {}",
                                s("order_number"),
                                s("order_type")
                            ),
                            format!(
                                "Status: {}  |  Method: {}",
                                s("payment_status"),
                                s("payment_method")
                            ),
                            format!(
                                "Discount: {:.2}  |  Tax: {:.2}",
                                row.get("discount_amount")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.0),
                                row.get("tax_amount").and_then(Value::as_f64).unwrap_or(0.0)
                            ),
                            format!(
                                "Total: {:.2}",
                                row.get("total_amount")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.0)
                            ),
                            format!("Issued: {}", s("created_at")),
                        ];
                        (title, lines)
                    })
                    .collect()
            };
            let pdf = build_simple_pdf(&pages);
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/pdf")],
                axum::body::Body::from(pdf),
            )
                .into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn list_bills_handler(
    State(st): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let limit: i64 = q
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(200)
        .clamp(1, 500);
    let offset: i64 = q
        .get("offset")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
        .max(0);
    match st.db.read(move |conn| {
        let bills = query_rows_params(
            conn,
            "SELECT * FROM bills ORDER BY created_at DESC LIMIT ?1 OFFSET ?2",
            &[limit.into(), offset.into()],
        )?;
        Ok(json!({
            "bills": bills,
            "pagination": { "limit": limit, "offset": offset }
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct GenerateBillReq {
    order_id: Value,
    discount_amount: Option<f64>,
    tip_amount: Option<f64>,
}

async fn generate_bill_handler(
    State(st): State<AppState>,
    Json(req): Json<GenerateBillReq>,
) -> impl IntoResponse {
    let order_id = match req.order_id {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => return bad_request("order_id is required").into_response(),
    };
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            if let Ok(existing) = query_rows_params(
                &tx,
                "SELECT * FROM bills WHERE order_id = ?1 AND COALESCE(payment_status, 'unpaid') != 'paid' LIMIT 1",
                &[order_id.clone().into()],
            ) && let Some(bill) = existing.into_iter().next()
            {
                tx.commit()?;
                return Ok(json!({ "_status": 200, "bill": bill }));
            }
            let (subtotal, tax_amount, total, shift_id): (f64, f64, f64, Option<String>) = tx
                .query_row(
                    "SELECT COALESCE(subtotal, 0), COALESCE(tax_amount, 0), COALESCE(total, 0), CAST(shift_id AS TEXT)
                     FROM orders WHERE id = ?1 LIMIT 1",
                    [&order_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|_| anyhow::anyhow!("ERR_404:Order not found"))?;
            let discount = req.discount_amount.unwrap_or(0.0).max(0.0);
            let tip = req.tip_amount.unwrap_or(0.0).max(0.0);
            let final_total = round2((total - discount + tip).max(0.0));
            let bid = Uuid::new_v4().to_string();
            let bnum = format!("BILL-{}", bid[..8].to_uppercase());
            tx.execute(
                "INSERT INTO bills (id, bill_number, order_id, shift_id, subtotal, tax_amount, discount_amount, tip_amount, total, balance, payment_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, 'unpaid', datetime('now'))",
                rusqlite::params![bid, bnum, order_id, shift_id, subtotal, tax_amount, discount, tip, final_total],
            )?;
            let bill = query_rows_params(
                &tx,
                "SELECT * FROM bills WHERE id = ?1 LIMIT 1",
                &[bid.into()],
            )?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
            tx.commit()?;
            Ok(json!({ "_status": 201, "bill": bill }))
        })
        .await;
    match res {
        Ok(mut v) => {
            let code = if v.get("_status").and_then(|s| s.as_u64()) == Some(201) {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            if let Some(obj) = v.as_object_mut() {
                obj.remove("_status");
            }
            (code, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

async fn get_bill_handler(
    State(st): State<AppState>,
    AxumPath(bill_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let bill = query_rows_params(
            conn,
            "SELECT * FROM bills WHERE id = ?1 LIMIT 1",
            &[bill_id.clone().into()],
        )?
        .into_iter()
        .next();
        match bill {
            Some(b) => Ok(json!({ "ok": true, "bill": b })),
            None => Ok(json!({ "ok": false, "bill": Value::Null, "error": "Bill not found" })),
        }
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn get_bill_by_order_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let bills = query_rows_params(
            conn,
            "SELECT * FROM bills WHERE order_id = ?1 ORDER BY rowid ASC",
            &[order_id.into()],
        )?;
        let first = bills.first().cloned().unwrap_or(Value::Null);
        Ok(json!({ "ok": !bills.is_empty(), "bill": first, "bills": bills }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn pay_bill_handler(
    State(st): State<AppState>,
    AxumPath(bill_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<PayReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let idem = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let order_id: String = tx
                .query_row(
                    "SELECT CAST(order_id AS TEXT) FROM bills WHERE id = ?1 LIMIT 1",
                    [&bill_id],
                    |r| r.get(0),
                )
                .map_err(|_| anyhow::anyhow!("ERR_404:Bill not found"))?;
            let out =
                execute_bill_payment_txn(&tx, &bill_id, &order_id, &req, &actor, idem.as_deref())
                    .map_err(|(code, msg)| anyhow::anyhow!("ERR_{}:{msg}", code.as_u16()))?;
            tx.commit()?;
            Ok(out)
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct SplitBillReq {
    ways: Option<usize>,
    amounts: Option<Vec<f64>>,
}

async fn split_bill_handler(
    State(st): State<AppState>,
    AxumPath(bill_id): AxumPath<String>,
    Json(req): Json<SplitBillReq>,
) -> impl IntoResponse {
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let (order_id, total, payment_status): (String, f64, String) = tx
                .query_row(
                    "SELECT CAST(order_id AS TEXT), COALESCE(total, 0), COALESCE(payment_status, 'unpaid')
                     FROM bills WHERE id = ?1 OR order_id = ?1 LIMIT 1",
                    [&bill_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| anyhow::anyhow!("ERR_404:Bill or order not found"))?;
            if payment_status == "paid" {
                anyhow::bail!("ERR_409:Cannot split a paid bill");
            }
            let shares: Vec<f64> = if let Some(amts) = req.amounts {
                if amts.len() < 2 {
                    anyhow::bail!("ERR_400:At least 2 split amounts required");
                }
                for a in &amts {
                    if !a.is_finite() || *a <= 0.0 {
                        anyhow::bail!("ERR_400:Split amounts must be > 0");
                    }
                }
                amts
            } else {
                let ways = req.ways.unwrap_or(2).clamp(2, 20);
                let per = round2(total / ways as f64);
                (0..ways)
                    .map(|i| {
                        if i == ways - 1 {
                            round2(total - per * (ways - 1) as f64)
                        } else {
                            per
                        }
                    })
                    .collect()
            };

            let group_id = Uuid::new_v4().to_string();
            let _ = tx.execute(
                "DELETE FROM bills WHERE id = ?1 AND payment_status = 'unpaid'",
                [&bill_id],
            );
            let mut created = Vec::with_capacity(shares.len());
            for (idx, amt) in shares.into_iter().enumerate() {
                let sid = Uuid::new_v4().to_string();
                let bnum = format!("SPL-{}-{}", sid[..6].to_uppercase(), idx + 1);
                tx.execute(
                    "INSERT INTO bills (id, bill_number, order_id, total, balance, payment_status, split_type, split_group_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?4, 'unpaid', 'equal', ?5, datetime('now'))",
                    rusqlite::params![sid, bnum, order_id, amt, group_id],
                )?;
                created.push(json!({ "id": sid, "bill_number": bnum, "order_id": order_id, "total": amt, "balance": amt, "payment_status": "unpaid" }));
            }
            tx.commit()?;
            Ok(json!({ "ok": true, "bills": created, "splits": created }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct PrintBillReq {
    reprint_reason: Option<String>,
    is_reprint: Option<bool>,
}

async fn print_bill_handler(
    State(st): State<AppState>,
    AxumPath(bill_id): AxumPath<String>,
    headers: HeaderMap,
    body: Option<Json<PrintBillReq>>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let reason = body.as_ref().and_then(|b| b.reprint_reason.clone());
    let is_reprint = body.as_ref().and_then(|b| b.is_reprint).unwrap_or(false);
    match st
        .db
        .write(move |conn| {
            let pid = Uuid::new_v4().to_string();
            let order_id: Option<String> = conn
                .query_row(
                    "SELECT CAST(order_id AS TEXT) FROM bills WHERE id = ?1 LIMIT 1",
                    [&bill_id],
                    |r| r.get(0),
                )
                .optional()?;
            conn.execute(
                "INSERT INTO print_history (id, bill_id, order_id, print_type, printed_by, reprint_reason, is_reprint)
                 VALUES (?1, ?2, ?3, 'bill', ?4, ?5, ?6)",
                rusqlite::params![pid, bill_id, order_id, actor, reason, if is_reprint { 1 } else { 0 }],
            )?;
            Ok(json!({ "ok": true, "print_id": pid, "bill_id": bill_id }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn bill_print_history_handler(
    State(st): State<AppState>,
    AxumPath(bill_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let logs = query_rows_params(
            conn,
            "SELECT * FROM print_history WHERE bill_id = ?1 ORDER BY printed_at DESC",
            &[bill_id.into()],
        )?;
        Ok(json!({ "history": logs, "logs": logs }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// 3. REFUNDS (GET /api/refunds + POST /api/refunds + POST /api/orders/{id}/refund)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ListRefundsQuery {
    bill_id: Option<String>,
    order_id: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn list_refunds_handler(
    State(st): State<AppState>,
    Query(q): Query<ListRefundsQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    match st.db.read(|conn| {
        let mut sql = String::from(
            "SELECT *, CAST(ROUND(COALESCE(amount, 0) * 100.0) AS INTEGER) AS amount_cents
             FROM refunds WHERE 1=1",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(ref bid) = q.bill_id
            && !bid.trim().is_empty()
        {
            sql.push_str(" AND bill_id = ?");
            params.push(bid.clone().into());
        }
        if let Some(ref oid) = q.order_id
            && !oid.trim().is_empty()
        {
            sql.push_str(" AND order_id = ?");
            params.push(oid.clone().into());
        }
        sql.push_str(" ORDER BY created_at DESC LIMIT ? OFFSET ?");
        params.push(limit.into());
        params.push(offset.into());
        let rows = query_rows_params(conn, &sql, &params)?;
        Ok(json!({ "refunds": rows, "count": rows.len() }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RefundPostReq {
    bill_id: Option<Value>,
    order_id: Option<Value>,
    order_item_id: Option<Value>,
    product_id: Option<String>,
    quantity: Option<f64>,
    amount: Option<f64>,
    method: Option<String>,
    reason: Option<String>,
    bom_action: Option<String>,
    waste: Option<bool>,
    shift_id: Option<String>,
    actor_user_id: Option<String>,
    approver_id: Option<Value>,
    manager_id: Option<Value>,
    override_pin: Option<String>,
    manager_pin: Option<String>,
    pin: Option<String>,
}

fn value_as_string(v: &Option<Value>) -> Option<String> {
    v.as_ref().and_then(|val| match val {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn execute_refund_txn(
    conn: &Connection,
    req: RefundPostReq,
    path_order_id: Option<String>,
    actor: String,
    idempotency_key: Option<String>,
) -> Result<Value, (StatusCode, String)> {
    // Check idempotency if key provided (via idempotency_keys table)
    if let Some(idem) = idempotency_key.as_deref().filter(|s| !s.trim().is_empty())
        && let Ok(Some((_status, resp_body))) = conn
            .query_row(
                "SELECT response_status, response_body FROM idempotency_keys WHERE idempotency_key = ?1 AND route = '/api/refunds' LIMIT 1",
                [idem],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
        && let Ok(parsed) = serde_json::from_str::<Value>(&resp_body)
    {
        return Ok(parsed);
    }

    let pin_supplied = req
        .override_pin
        .as_deref()
        .or(req.manager_pin.as_deref())
        .or(req.pin.as_deref());
    let approver_id =
        value_as_string(&req.approver_id).or_else(|| value_as_string(&req.manager_id));
    let (approver_uid, _approver_name) =
        verify_manager_pin(conn, pin_supplied, approver_id.as_deref())
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(|(code, msg)| (code, msg.to_string()))?;

    let raw_bill_id = value_as_string(&req.bill_id);
    let raw_order_id = path_order_id.or_else(|| value_as_string(&req.order_id));
    let item_id = value_as_string(&req.order_item_id);

    let (bill_id, order_id) = match (raw_bill_id, raw_order_id) {
        (Some(bid), Some(oid)) => (Some(bid), Some(oid)),
        (Some(bid), None) => {
            if let Some((b, o)) = extract_id_from_order_or_bill(conn, &bid) {
                (Some(b), Some(o))
            } else {
                (Some(bid), None)
            }
        }
        (None, Some(oid)) => {
            if let Some((b, o)) = extract_id_from_order_or_bill(conn, &oid) {
                (Some(b), Some(o))
            } else {
                (None, Some(oid))
            }
        }
        (None, None) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "bill_id or order_id is required".to_string(),
            ));
        }
    };

    // Determine item details if order_item_id supplied
    let mut resolved_product_id = req.product_id.clone();
    let mut resolved_qty = req.quantity.unwrap_or(1.0);
    let mut item_total: Option<f64> = None;
    if let Some(ref iid) = item_id {
        let (pid, qty, tot): (String, f64, f64) = conn
            .query_row(
                "SELECT CAST(product_id AS TEXT), COALESCE(quantity, 1), COALESCE(total, 0)
                 FROM order_items WHERE id = ?1 LIMIT 1",
                [iid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| (StatusCode::NOT_FOUND, "Order item not found".to_string()))?;
        if resolved_product_id.is_none() {
            resolved_product_id = Some(pid);
        }
        if req.quantity.is_none() {
            resolved_qty = qty;
        }
        item_total = Some(tot);
    }

    let amount = req.amount.or(item_total).unwrap_or(0.0);
    if !amount.is_finite() || amount <= 0.0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Refund amount must be a finite number greater than zero".to_string(),
        ));
    }

    // Bounds check against bill/order paid or total
    if let Some(ref bid) = bill_id
        && let Ok((paid_or_total, already_refunded)) = conn.query_row(
            "SELECT CASE WHEN COALESCE(b.paid_amount, 0) > 0 THEN b.paid_amount ELSE COALESCE(b.total, 0) END,
                    COALESCE((SELECT SUM(r.amount) FROM refunds r WHERE r.bill_id = b.id), 0)
             FROM bills b WHERE b.id = ?1 LIMIT 1",
            [bid],
            |r| Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?)),
        )
        && paid_or_total > 0.0
    {
        let remaining = (paid_or_total - already_refunded).max(0.0);
        if amount > remaining + 0.005 {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "Refund amount ({amount:.2}) exceeds remaining refundable balance ({remaining:.2})"
                ),
            ));
        }
    } else if let Some(ref oid) = order_id
        && let Ok(order_total) = conn.query_row(
            "SELECT COALESCE(total, 0) FROM orders WHERE id = ?1 LIMIT 1",
            [oid],
            |r| r.get::<_, f64>(0),
        )
        && order_total > 0.0
        && amount > order_total + 0.005
    {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Refund amount ({amount:.2}) exceeds order total ({order_total:.2})"),
        ));
    }

    let is_waste = req.waste.unwrap_or(false)
        || matches!(
            req.bom_action.as_deref(),
            Some("waste" | "spoiled_waste" | "SpoiledWaste")
        );
    let bom_action = if is_waste {
        RefundBomAction::SpoiledWaste
    } else {
        RefundBomAction::ReturnToStock
    };
    let action_str = match bom_action {
        RefundBomAction::ReturnToStock => "return_to_stock",
        RefundBomAction::SpoiledWaste => "spoiled_waste",
    };

    let method = normalize_method_name(req.method.as_deref().unwrap_or("cash"));
    let tender = normalize_tender_type(&method);
    let refund_id = Uuid::new_v4().to_string();
    let refund_number = format!("REF-{}", refund_id[..8].to_uppercase());
    let final_actor = req.actor_user_id.unwrap_or(actor);
    let amount_minor = (amount * 100.0).round() as i64;

    conn.execute(
        "INSERT INTO refunds (id, refund_number, bill_id, order_id, order_item_id, amount, method, reason, bom_action, shift_id, created_by, processed_by, manager_pin_verified)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1)",
        rusqlite::params![
            refund_id,
            refund_number,
            bill_id,
            order_id,
            item_id,
            round2(amount),
            method,
            req.reason,
            action_str,
            req.shift_id,
            final_actor,
            approver_uid
        ],
    )
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Append-only payment_reversals entry when a payment row exists for this order
    let bom_disposition = match bom_action {
        RefundBomAction::ReturnToStock => "RETURN_TO_STOCK",
        RefundBomAction::SpoiledWaste => "SPOILED_WASTE",
    };
    if let Some(ref oid) = order_id
        && let Ok(Some(payment_id)) = conn
            .query_row(
                "SELECT payment_id FROM payments WHERE order_id = ?1 ORDER BY payment_id ASC LIMIT 1",
                [oid],
                |r| r.get::<_, i64>(0),
            )
            .optional()
    {
        let now_ms = Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO payment_reversals (reversal_uuid, payment_id, order_id, amount_minor, refund_tender, reason_code, approved_by, bom_disposition, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                refund_id,
                payment_id,
                oid,
                amount_minor,
                tender,
                req.reason.as_deref().unwrap_or("REFUND"),
                approver_uid,
                bom_disposition,
                now_ms
            ],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    // BOM restock or waste logging (atomic inside current transaction)
    if let Some(pid) = resolved_product_id {
        let bom_lines = resolve_item_bom_lines(conn, &pid, resolved_qty, None, &[])
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if !bom_lines.is_empty() {
            handle_refund_bom_inline(conn, &bom_lines, bom_action, &refund_id, &final_actor)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
    } else if let Some(ref oid) = order_id {
        let mut item_stmt = conn
            .prepare(
                "SELECT CAST(product_id AS TEXT), COALESCE(quantity, 1), CAST(variant_id AS TEXT)
                 FROM order_items WHERE order_id = ?1 AND COALESCE(status, '') != 'cancelled'",
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let items: Vec<(String, f64, Option<String>)> = item_stmt
            .query_map([oid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        for (pid, qty, vid) in items {
            let bom_lines = resolve_item_bom_lines(conn, &pid, qty, vid.as_deref(), &[])
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if !bom_lines.is_empty() {
                handle_refund_bom_inline(conn, &bom_lines, bom_action, &refund_id, &final_actor)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            }
        }
    }

    // Update bill payment_status to partially_refunded / refunded
    if let Some(ref bid) = bill_id {
        let _ = conn.execute(
            "UPDATE bills SET payment_status = CASE
                WHEN COALESCE((SELECT SUM(r.amount) FROM refunds r WHERE r.bill_id = bills.id), 0) >= COALESCE(paid_amount, total, 0) - 0.005 THEN 'refunded'
                ELSE 'partially_refunded'
             END WHERE id = ?1",
            [bid],
        );
    }

    let response_json = json!({
        "ok": true,
        "refund_id": refund_id,
        "refund_number": refund_number,
        "bill_id": bill_id,
        "order_id": order_id,
        "amount": round2(amount),
        "amount_cents": amount_minor,
        "method": method,
        "bom_action": action_str
    });

    if let Some(idem) = idempotency_key.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO idempotency_keys (idempotency_key, route, request_hash, response_status, response_body, created_at_ms)
             VALUES (?1, '/api/refunds', ?2, 201, ?3, ?4)",
            rusqlite::params![
                idem,
                refund_id,
                serde_json::to_string(&response_json).unwrap_or_default(),
                Utc::now().timestamp_millis()
            ],
        );
    }

    Ok(response_json)
}

async fn create_refund_v2_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RefundPostReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let idem = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let out = execute_refund_txn(&tx, req, None, actor, idem)
                .map_err(|(code, msg)| anyhow::anyhow!("ERR_{}:{msg}", code.as_u16()))?;
            tx.commit()?;
            Ok(out)
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("refund_created", v.clone());
            (StatusCode::CREATED, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

async fn refund_order_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<RefundPostReq>,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    let idem = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let out = execute_refund_txn(&tx, req, Some(order_id), actor, idem)
                .map_err(|(code, msg)| anyhow::anyhow!("ERR_{}:{msg}", code.as_u16()))?;
            tx.commit()?;
            Ok(out)
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("refund_created", v.clone());
            (StatusCode::CREATED, Json(v)).into_response()
        }
        Err(e) => map_anyhow_err(e),
    }
}

// ---------------------------------------------------------------------------
// 4. HELD ORDERS CRUD (/api/held-orders)
// ---------------------------------------------------------------------------

async fn list_held_orders_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let rows = query_rows_params(
            conn,
            "SELECT * FROM held_orders ORDER BY updated_at DESC",
            &[],
        )?;
        let formatted: Vec<Value> = rows
            .into_iter()
            .map(|mut row| {
                if let Some(obj) = row.as_object_mut()
                    && let Some(Value::String(items_str)) = obj.get("items")
                    && let Ok(parsed) = serde_json::from_str::<Value>(items_str)
                {
                    obj.insert("items".into(), parsed);
                }
                row
            })
            .collect();
        Ok(json!({ "heldOrders": formatted, "held_orders": formatted }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UpsertHeldOrderReq {
    #[serde(alias = "table_id")]
    #[serde(rename = "tableId")]
    table_id: Option<String>,
    items: Value,
    #[serde(alias = "customer_id")]
    #[serde(rename = "customerId")]
    customer_id: Option<Value>,
    #[serde(alias = "guest_count")]
    #[serde(rename = "guestCount")]
    guest_count: Option<i64>,
    #[serde(alias = "order_notes")]
    #[serde(rename = "orderNotes")]
    order_notes: Option<String>,
}

async fn upsert_held_order_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertHeldOrderReq>,
) -> impl IntoResponse {
    let table_id = req.table_id.unwrap_or_default().trim().to_string();
    if table_id.is_empty() {
        return bad_request("tableId is required").into_response();
    }
    let Some(items_arr) = req.items.as_array() else {
        return bad_request("items must be a non-empty array").into_response();
    };
    if items_arr.is_empty() || items_arr.len() > 200 {
        return bad_request("items must contain between 1 and 200 items").into_response();
    }
    let guest_count = req.guest_count.unwrap_or(1);
    if guest_count <= 0 {
        return bad_request("guestCount must be > 0").into_response();
    }
    let actor = actor_from_headers(&headers);
    let customer_id = value_as_string(&req.customer_id);
    let items_json = serde_json::to_string(items_arr).unwrap_or_else(|_| "[]".to_string());
    let notes = req.order_notes.unwrap_or_default();

    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO held_orders (id, table_id, items, customer_id, guest_count, order_notes, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'), datetime('now'))
                 ON CONFLICT(table_id) DO UPDATE SET
                   items = excluded.items,
                   customer_id = excluded.customer_id,
                   guest_count = excluded.guest_count,
                   order_notes = excluded.order_notes,
                   updated_at = datetime('now')",
                rusqlite::params![id, table_id, items_json, customer_id, guest_count, notes, actor],
            )?;
            let _ = tx.execute(
                "UPDATE tables SET status = 'held' WHERE CAST(id AS TEXT) = ?1",
                [&table_id],
            );
            tx.commit()?;
            Ok(json!({ "ok": true, "tableId": table_id, "table_id": table_id }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn delete_held_order_handler(
    State(st): State<AppState>,
    AxumPath(table_id): AxumPath<String>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM held_orders WHERE CAST(table_id AS TEXT) = ?1 OR CAST(id AS TEXT) = ?1",
                [&table_id],
            )?;
            let _ = tx.execute(
                "UPDATE tables SET status = 'available' WHERE CAST(id AS TEXT) = ?1 AND status = 'held'",
                [&table_id],
            );
            tx.commit()?;
            Ok(json!({ "ok": true, "tableId": table_id }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// 5. CASH SESSIONS, CASH CLOSURES, SHIFTS, X/Z REPORTS
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct OpenCashSessionReq {
    opening_float_cents: Option<i64>,
    opening_cash: Option<f64>,
}

async fn open_cash_session_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OpenCashSessionReq>,
) -> impl IntoResponse {
    let float_cents = match (req.opening_float_cents, req.opening_cash) {
        (Some(c), _) => c,
        (None, Some(f)) if f.is_finite() => (f * 100.0).round() as i64,
        (None, Some(_)) => return bad_request("opening_cash must be finite").into_response(),
        (None, None) => 0,
    };
    if float_cents < 0 {
        return bad_request("opening_float_cents must be >= 0").into_response();
    }
    let actor = actor_from_headers(&headers);
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let existing_open: Option<String> = tx
                .query_row(
                    "SELECT CAST(id AS TEXT) FROM cash_sessions WHERE status = 'open' LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if existing_open.is_some() {
                anyhow::bail!("ERR_409:A shift is already open");
            }
            let actor_name: String = tx
                .query_row(
                    "SELECT name FROM users WHERE id = ?1 LIMIT 1",
                    [&actor],
                    |r| r.get(0),
                )
                .unwrap_or_else(|_| actor.clone());
            let sid = Uuid::new_v4().to_string();
            let opened_at = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
            tx.execute(
                "INSERT INTO cash_sessions (id, user_id, user_name, opened_by, opened_by_name, opened_at, opening_float_cents, status)
                 VALUES (?1, ?2, ?3, ?2, ?3, ?4, ?5, 'open')",
                rusqlite::params![sid, actor, actor_name, opened_at, float_cents],
            )?;
            let row = query_rows_params(
                &tx,
                "SELECT CAST(id AS TEXT) AS id, opened_by, opened_by_name, opened_at, opening_float_cents, status FROM cash_sessions WHERE id = ?1 LIMIT 1",
                &[sid.clone().into()],
            )?
            .into_iter()
            .next()
            .unwrap_or(json!({
                "id": sid,
                "opened_by": actor,
                "opened_by_name": actor_name,
                "opened_at": opened_at,
                "opening_float_cents": float_cents,
                "status": "open"
            }));
            tx.commit()?;
            Ok(row)
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => map_anyhow_err(e),
    }
}

async fn current_cash_session_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let found: Option<(String, String, String, String, i64, String)> = conn
            .query_row(
                "SELECT CAST(id AS TEXT), COALESCE(opened_by, ''), COALESCE(opened_by_name, ''), COALESCE(opened_at, ''), COALESCE(opening_float_cents, 0), COALESCE(status, 'open')
                 FROM cash_sessions WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?;
        match found {
            Some((id, opened_by, opened_by_name, opened_at, opening_float_cents, status)) => {
                let as_of = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
                let expected = compute_cash_session_expected_cash_cents(
                    conn,
                    &id,
                    opening_float_cents,
                    &opened_at,
                    &as_of,
                )?;
                Ok(json!({
                    "id": id,
                    "opened_by": opened_by,
                    "opened_by_name": opened_by_name,
                    "opened_at": opened_at,
                    "opening_float_cents": opening_float_cents,
                    "status": status,
                    "expected_cash_cents": expected,
                    "active": true
                }))
            }
            None => Ok(json!({ "active": false, "session": Value::Null })),
        }
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CloseCashSessionReq {
    counted_cash_cents: Option<i64>,
    actual_cash: Option<f64>,
    notes: Option<String>,
    skip_unpaid_block: Option<bool>,
}

async fn close_cash_session_handler(
    State(st): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<CloseCashSessionReq>,
) -> impl IntoResponse {
    let counted_cents = match (req.counted_cash_cents, req.actual_cash) {
        (Some(c), _) => c,
        (None, Some(f)) if f.is_finite() => (f * 100.0).round() as i64,
        (None, Some(_)) => return bad_request("actual_cash must be finite").into_response(),
        (None, None) => return bad_request("counted_cash_cents is required").into_response(),
    };
    if counted_cents < 0 {
        return bad_request("counted_cash_cents must be >= 0").into_response();
    }
    let actor = actor_from_headers(&headers);
    let role = role_from_headers(&headers);
    let notes = req.notes.map(|s| s.chars().take(500).collect::<String>());
    let skip_unpaid = req.skip_unpaid_block.unwrap_or(true);

    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let (opened_at, opening_float_cents, status): (String, i64, String) = tx
                .query_row(
                    "SELECT COALESCE(opened_at, datetime('now')), COALESCE(opening_float_cents, 0), COALESCE(status, 'open')
                     FROM cash_sessions WHERE id = ?1 LIMIT 1",
                    [&session_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| anyhow::anyhow!("ERR_404:Cash session not found"))?;
            if status != "open" {
                anyhow::bail!("ERR_409:Shift is already closed");
            }
            if !skip_unpaid {
                let unpaid_cnt: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM orders WHERE shift_id = ?1 AND status NOT IN ('completed','cancelled','voided')",
                    [&session_id],
                    |r| r.get(0),
                )?;
                if unpaid_cnt > 0 {
                    anyhow::bail!("ERR_409:Cannot close shift with {unpaid_cnt} unpaid open order(s)");
                }
            }
            let closed_at = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
            let business_date = crate::accounting::business_date_for_store(&tx);
            let closure_scope = format!("session:{session_id}");
            let expected_cents = compute_cash_session_expected_cash_cents(
                &tx,
                &session_id,
                opening_float_cents,
                &opened_at,
                &closed_at,
            )?;
            let variance_cents = counted_cents - expected_cents;
            let agg = compute_detailed_period_aggregates(
                &tx,
                Some(&session_id),
                &business_date,
                &opened_at,
                &closed_at,
                opening_float_cents,
                counted_cents,
            )?;

            let closure_id = Uuid::new_v4().to_string();
            let z_num: i64 = tx
                .query_row("SELECT COALESCE(MAX(z_number), 0) + 1 FROM cash_closures", [], |r| r.get(0))
                .unwrap_or(1);
            let sold_json = serde_json::to_string(&agg.summary.sold_items_breakdown).unwrap_or_else(|_| "[]".into());
            let pm_json = serde_json::to_string(&agg.summary.payment_methods_detailed).unwrap_or_else(|_| "[]".into());
            let mov_json = serde_json::to_string(&agg.summary.cash_movements_detailed).unwrap_or_else(|_| "[]".into());

            tx.execute(
                "INSERT INTO cash_closures (
                    id, closure_type, scope, cash_session_id, business_date, period_start, period_end,
                    opening_cash, expected_cash, actual_cash, variance,
                    counted_cash_cents, declared_cash, expected_cash_cents, variance_cents,
                    total_sales_cents, gross_collected_cents, net_collected_cents,
                    dine_in_sales, takeaway_sales, delivery_sales, total_orders_count,
                    expected_bom_cost, expected_gross_profit, expected_net_profit,
                    z_number, notes, closed_by, closed_by_name, closed_by_role,
                    sold_items_breakdown, payment_methods_detailed, cash_movements_detailed,
                    closed_at, created_at
                ) VALUES (
                    ?1, 'session_close', ?28, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9,
                    ?10, ?8, ?11, ?12,
                    ?13, ?13, ?13,
                    ?14, ?15, ?16, ?17,
                    ?18, ?19, ?20,
                    ?21, ?22, ?23, ?23, ?24,
                    ?25, ?26, ?27,
                    ?5, ?5
                )",
                rusqlite::params![
                    closure_id,
                    session_id,
                    business_date,
                    opened_at,
                    closed_at,
                    opening_float_cents as f64 / 100.0,
                    expected_cents as f64 / 100.0,
                    counted_cents as f64 / 100.0,
                    variance_cents as f64 / 100.0,
                    counted_cents,
                    expected_cents,
                    variance_cents,
                    agg.total_sales_cents,
                    agg.dine_in_sales,
                    agg.takeaway_sales,
                    agg.delivery_sales,
                    agg.total_orders_count,
                    agg.expected_bom_cost,
                    agg.expected_gross_profit,
                    agg.expected_net_profit,
                    z_num,
                    notes,
                    actor,
                    role,
                    sold_json,
                    pm_json,
                    mov_json,
                    closure_scope
                ],
            )?;

            let updated = tx.execute(
                "UPDATE cash_sessions SET status = 'closed', closed_at = ?1, closed_by = ?2, closure_id = ?3
                 WHERE id = ?4 AND status = 'open'",
                rusqlite::params![closed_at, actor, closure_id, session_id],
            )?;
            if updated == 0 {
                anyhow::bail!("ERR_409:Shift was concurrently closed");
            }
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "closure_id": closure_id,
                "session_id": session_id,
                "business_date": business_date,
                "closed_at": closed_at,
                "expected_cash_cents": expected_cents,
                "counted_cash_cents": counted_cents,
                "variance_cents": variance_cents,
                "z_number": z_num
            }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct CashMovementReq {
    business_date: Option<String>,
    movement_type: Option<String>,
    #[serde(alias = "type")]
    kind: Option<String>,
    amount_cents: Option<i64>,
    amount: Option<f64>,
    reason: Option<String>,
    cash_session_id: Option<String>,
    shift_id: Option<String>,
}

async fn list_cash_movements_handler(
    State(st): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let bdate = q.get("business_date").or_else(|| q.get("date")).cloned();
    match st.db.read(|conn| {
        let rows = if let Some(d) = bdate {
            query_rows_params(
                conn,
                "SELECT * FROM cash_drawer_movements WHERE business_date = ?1 ORDER BY created_at DESC",
                &[d.into()],
            )?
        } else {
            query_rows_params(
                conn,
                "SELECT * FROM cash_drawer_movements ORDER BY created_at DESC LIMIT 200",
                &[],
            )?
        };
        Ok(json!({ "movements": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn create_cash_movement_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CashMovementReq>,
) -> impl IntoResponse {
    let mtype = req
        .movement_type
        .or(req.kind)
        .unwrap_or_else(|| "pay_out".to_string());
    let amt_cents = match (req.amount_cents, req.amount) {
        (Some(c), _) => c,
        (None, Some(f)) if f.is_finite() => (f * 100.0).round() as i64,
        _ => return bad_request("amount_cents or amount is required").into_response(),
    };
    if amt_cents <= 0 {
        return bad_request("Movement amount must be > 0").into_response();
    }
    let req_bdate = req.business_date;
    let actor = actor_from_headers(&headers);
    let res = st
        .db
        .write(move |conn| {
            let bdate = req_bdate
                .unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
            let sid = req.cash_session_id.or(req.shift_id).or_else(|| {
                conn.query_row(
                    "SELECT CAST(id AS TEXT) FROM cash_sessions WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .ok()
            });
            let mid = Uuid::new_v4().to_string();
            let normalized = match mtype.as_str() {
                "pay_in" | "in" => "cash_in",
                "pay_out" | "out" => "cash_out",
                other => other,
            };
            conn.execute(
                "INSERT INTO cash_drawer_movements (id, business_date, movement_type, amount_cents, reason, created_by, cash_session_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![mid, bdate, normalized, amt_cents, req.reason.unwrap_or_default(), actor, sid],
            )?;
            Ok(json!({ "ok": true, "id": mid, "movement_type": normalized, "amount_cents": amt_cents, "business_date": bdate }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn void_cash_movement_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    match st
        .db
        .write(move |conn| {
            let changed = conn.execute(
                "UPDATE cash_drawer_movements SET voided_at = datetime('now'), voided_by = ?1 WHERE CAST(id AS TEXT) = ?2 AND voided_at IS NULL",
                rusqlite::params![actor, id],
            )?;
            if changed == 0 {
                anyhow::bail!("ERR_404:Movement not found or already voided");
            }
            Ok(json!({ "ok": true, "id": id, "voided": true }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => map_anyhow_err(e),
    }
}

#[derive(Deserialize)]
struct CashClosureCreateReq {
    business_date: Option<String>,
    opening_float_cents: Option<i64>,
    counted_cash_cents: Option<i64>,
    opening_cash: Option<f64>,
    actual_cash: Option<f64>,
    closure_type: Option<String>,
    declared_card_slips: Option<f64>,
    declared_wallet_slips: Option<f64>,
    notes: Option<String>,
}

fn build_x_report_json(conn: &Connection, business_date: &str) -> anyhow::Result<Value> {
    let period_start = format!("{business_date} 00:00:00");
    let period_end = format!("{business_date} 23:59:59");
    let existing_closure: Option<String> = conn
        .query_row(
            "SELECT CAST(id AS TEXT) FROM cash_closures
             WHERE business_date = ?1 AND COALESCE(scope, 'day') = 'day'
             LIMIT 1",
            [business_date],
            |r| r.get(0),
        )
        .optional()?;
    let opening_float_cents: Option<i64> = conn
        .query_row(
            "SELECT amount_cents FROM cash_drawer_movements WHERE business_date = ?1 AND movement_type = 'opening_float' AND voided_at IS NULL LIMIT 1",
            [business_date],
            |r| r.get(0),
        )
        .optional()?;
    let prior: Option<(String, i64)> = conn
        .query_row(
            "SELECT business_date, COALESCE(counted_cash_cents, CAST(ROUND(COALESCE(actual_cash, 0) * 100.0) AS INTEGER))
             FROM cash_closures WHERE business_date < ?1 ORDER BY business_date DESC LIMIT 1",
            [business_date],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let agg = compute_detailed_period_aggregates(
        conn,
        None,
        business_date,
        &period_start,
        &period_end,
        opening_float_cents.unwrap_or(0),
        0,
    )?;

    Ok(json!({
        "businessDate": business_date,
        "alreadyClosed": existing_closure.is_some(),
        "openingFloatCents": opening_float_cents,
        "priorBusinessDate": prior.as_ref().map(|p| p.0.clone()),
        "priorClosedCashCents": prior.as_ref().map(|p| p.1),
        "cashSalesCents": agg.cash_sales_cents,
        "cardSalesCents": agg.card_sales_cents,
        "walletSalesCents": agg.wallet_sales_cents,
        "cashRefundsCents": agg.cash_refunds_cents,
        "otherRefundsCents": agg.other_refunds_cents,
        "cashInCents": agg.cash_in_cents,
        "cashOutCents": agg.cash_out_cents,
        "expectedCashCents": agg.expected_cash_cents,
        "totalSalesCents": agg.total_sales_cents,
        "totalOrdersCount": agg.total_orders_count,
        "dineInSales": agg.dine_in_sales,
        "takeawaySales": agg.takeaway_sales,
        "deliverySales": agg.delivery_sales,
        "expectedBomCost": agg.expected_bom_cost,
        "expectedGrossProfit": agg.expected_gross_profit,
        "expectedNetProfit": agg.expected_net_profit,
        "soldItemsBreakdown": agg.summary.sold_items_breakdown,
        "paymentMethodsDetailed": agg.summary.payment_methods_detailed,
        "cashMovementsDetailed": agg.summary.cash_movements_detailed,
    }))
}

async fn x_report_handler(
    State(st): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let req_bdate = q.get("date").or_else(|| q.get("business_date")).cloned();
    match st.db.read(move |conn| {
        let bdate =
            req_bdate.unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
        let xr = build_x_report_json(conn, &bdate)?;
        Ok(json!({ "xReport": xr, "x_report": xr }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn z_report_get_handler(
    State(st): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let bdate = q.get("date").or_else(|| q.get("business_date")).cloned();
    match st.db.read(|conn| {
        if let Some(d) = bdate {
            let row = query_rows_params(
                conn,
                "SELECT * FROM cash_closures WHERE business_date = ?1 ORDER BY created_at DESC LIMIT 1",
                &[d.into()],
            )?
            .into_iter()
            .next();
            Ok(json!({ "zReport": row, "closure": row }))
        } else {
            let rows = query_rows_params(
                conn,
                "SELECT * FROM cash_closures ORDER BY created_at DESC LIMIT 50",
                &[],
            )?;
            Ok(json!({ "zReport": rows.first().cloned().unwrap_or(Value::Null), "closures": rows }))
        }
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn list_cash_closures_handler(
    State(st): State<AppState>,
    user_ext: Option<axum::extract::Extension<crate::security::AuthenticatedUser>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    if let Some(axum::extract::Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "accountant" | "auditor"
        )
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Insufficient permissions to view cash closures" })),
        )
            .into_response();
    }
    let limit: i64 = q
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(100)
        .clamp(1, 500);
    let offset: i64 = q
        .get("offset")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
        .max(0);
    match st.db.read(move |conn| {
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM cash_closures", [], |r| r.get(0))
            .unwrap_or(0);
        let rows = query_rows_params(
            conn,
            "SELECT * FROM cash_closures ORDER BY created_at DESC LIMIT ?1 OFFSET ?2",
            &[limit.into(), offset.into()],
        )?;
        Ok(json!({
            "closures": rows,
            "pagination": { "limit": limit, "offset": offset, "total": total }
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn create_cash_closure_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CashClosureCreateReq>,
) -> impl IntoResponse {
    let req_bdate = req.business_date;
    let opening_float_cents = match (req.opening_float_cents, req.opening_cash) {
        (Some(c), _) => c,
        (None, Some(f)) if f.is_finite() => (f * 100.0).round() as i64,
        (None, None) => 0,
        _ => return bad_request("opening_cash must be finite").into_response(),
    };
    let counted_cents = match (req.counted_cash_cents, req.actual_cash) {
        (Some(c), _) => c,
        (None, Some(f)) if f.is_finite() => (f * 100.0).round() as i64,
        _ => return bad_request("counted_cash_cents or actual_cash is required").into_response(),
    };
    if opening_float_cents < 0 || counted_cents < 0 {
        return bad_request("Cash amounts must be >= 0").into_response();
    }
    let actor = actor_from_headers(&headers);
    let role = role_from_headers(&headers);
    let ctype = req
        .closure_type
        .unwrap_or_else(|| "full_day_close".to_string());
    let scope = if ctype == "pre_blind_cashier" {
        "pre_blind"
    } else {
        "day"
    };

    let res = st
        .db
        .write(move |conn| {
            let bdate =
                req_bdate.unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
            let tx = conn.unchecked_transaction()?;
            if scope == "day" {
                let already: Option<String> = tx
                    .query_row(
                        "SELECT CAST(id AS TEXT) FROM cash_closures WHERE business_date = ?1 AND COALESCE(scope, 'day') = 'day' LIMIT 1",
                        [&bdate],
                        |r| r.get(0),
                    )
                    .optional()?;
                if already.is_some() {
                    anyhow::bail!("ERR_409:Business day {bdate} is already closed");
                }
            }

            let period_start = format!("{bdate} 00:00:00");
            let period_end = format!("{bdate} 23:59:59");
            let agg = compute_detailed_period_aggregates(
                &tx,
                None,
                &bdate,
                &period_start,
                &period_end,
                opening_float_cents,
                counted_cents,
            )?;
            let variance_cents = counted_cents - agg.expected_cash_cents;
            let deficit_amount = if variance_cents < 0 {
                (-variance_cents) as f64 / 100.0
            } else {
                0.0
            };
            let surplus_amount = if variance_cents > 0 {
                variance_cents as f64 / 100.0
            } else {
                0.0
            };

            let cid = Uuid::new_v4().to_string();
            let z_num: i64 = tx
                .query_row("SELECT COALESCE(MAX(z_number), 0) + 1 FROM cash_closures", [], |r| r.get(0))
                .unwrap_or(1);
            let sold_json = serde_json::to_string(&agg.summary.sold_items_breakdown).unwrap_or_else(|_| "[]".into());
            let pm_json = serde_json::to_string(&agg.summary.payment_methods_detailed).unwrap_or_else(|_| "[]".into());
            let mov_json = serde_json::to_string(&agg.summary.cash_movements_detailed).unwrap_or_else(|_| "[]".into());
            let now_iso = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

            tx.execute(
                "INSERT INTO cash_closures (
                    id, closure_type, scope, business_date, period_start, period_end,
                    opening_cash, expected_cash, actual_cash, variance,
                    counted_cash_cents, declared_cash, expected_cash_cents, variance_cents,
                    total_sales_cents, gross_collected_cents, net_collected_cents,
                    dine_in_sales, takeaway_sales, delivery_sales, total_orders_count,
                    expected_bom_cost, expected_gross_profit, expected_net_profit,
                    declared_card_slips, declared_wallet_slips, z_number, notes,
                    deficit_amount, surplus_amount, closed_by, closed_by_name, closed_by_role,
                    sold_items_breakdown, payment_methods_detailed, cash_movements_detailed,
                    closed_at, created_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9, ?10,
                    ?11, ?9, ?12, ?13,
                    ?14, ?14, ?14,
                    ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21,
                    ?22, ?23, ?24, ?25,
                    ?26, ?27, ?28, ?28, ?29,
                    ?30, ?31, ?32,
                    ?33, ?33
                )",
                rusqlite::params![
                    cid,
                    ctype,
                    scope,
                    bdate,
                    period_start,
                    period_end,
                    opening_float_cents as f64 / 100.0,
                    agg.expected_cash_cents as f64 / 100.0,
                    counted_cents as f64 / 100.0,
                    variance_cents as f64 / 100.0,
                    counted_cents,
                    agg.expected_cash_cents,
                    variance_cents,
                    agg.total_sales_cents,
                    agg.dine_in_sales,
                    agg.takeaway_sales,
                    agg.delivery_sales,
                    agg.total_orders_count,
                    agg.expected_bom_cost,
                    agg.expected_gross_profit,
                    agg.expected_net_profit,
                    req.declared_card_slips.unwrap_or(0.0),
                    req.declared_wallet_slips.unwrap_or(0.0),
                    z_num,
                    req.notes,
                    deficit_amount,
                    surplus_amount,
                    actor,
                    role,
                    sold_json,
                    pm_json,
                    mov_json,
                    now_iso
                ],
            )?;
            let row = query_rows_params(
                &tx,
                "SELECT * FROM cash_closures WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                &[cid.into()],
            )?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
            tx.commit()?;
            Ok(json!({ "ok": true, "zReport": row, "closure": row }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => map_anyhow_err(e),
    }
}

async fn cash_closure_preview_handler(
    State(st): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let req_bdate = q
        .get("business_date")
        .or_else(|| q.get("date"))
        .cloned();
    match st.db.read(move |conn| {
        let bdate =
            req_bdate.unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
        let period_start = format!("{bdate} 00:00:00");
        let period_end = format!("{bdate} 23:59:59");
        let agg = compute_detailed_period_aggregates(conn, None, &bdate, &period_start, &period_end, 0, 0)?;
        let preblind = query_rows_params(
            conn,
            "SELECT * FROM cash_closures WHERE business_date = ?1 AND closure_type = 'pre_blind_cashier' ORDER BY created_at DESC LIMIT 1",
            &[bdate.into()],
        )?
        .into_iter()
        .next();
        Ok(json!({
            "expected_cash": agg.expected_cash_cents as f64 / 100.0,
            "expected_cash_cents": agg.expected_cash_cents,
            "expected_bom_cost": agg.expected_bom_cost,
            "total_orders_count": agg.total_orders_count,
            "gross_sales": agg.total_sales_cents as f64 / 100.0,
            "net_sales": agg.total_sales_cents as f64 / 100.0,
            "sold_items_breakdown": agg.summary.sold_items_breakdown,
            "total_sold_items_qty": agg.summary.total_sold_items_qty_micro as f64 / 1_000_000.0,
            "latest_preblind_closure": preblind
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn print_cash_closure_handler(
    State(st): State<AppState>,
    AxumPath(closure_id): AxumPath<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let actor = actor_from_headers(&headers);
    match st
        .db
        .write(move |conn| {
            let pid = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO print_history (id, closure_id, print_type, printed_by) VALUES (?1, ?2, 'z_report', ?3)",
                rusqlite::params![pid, closure_id, actor],
            )?;
            Ok(json!({ "ok": true, "print_id": pid, "closure_id": closure_id }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn print_thermal_closure_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let printer_target = st.db.read(|conn| {
        let row: Option<(String, Option<i64>)> = conn
            .query_row(
                "SELECT ip_address, port FROM printers WHERE is_active = 1 AND (printer_type = 'receipt' OR is_default = 1) ORDER BY is_default DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        Ok(row)
    });
    let (ip, port) = match printer_target {
        Ok(Some((ip, port))) if !ip.trim().is_empty() => (ip, port.unwrap_or(9100) as u16),
        _ => {
            return (
                StatusCode::OK,
                Json(json!({
                    "ok": false,
                    "printed": false,
                    "reason": "No active thermal receipt printer configured"
                })),
            )
                .into_response();
        }
    };
    let addr = format!("{}:{}", ip.trim(), port);
    let summary = body
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("CASH CLOSURE Z-REPORT");
    let mut payload = Vec::new();
    payload.extend_from_slice(&[0x1B, 0x40]); // ESC @ initialize
    payload.extend_from_slice(summary.as_bytes());
    payload.extend_from_slice(b"\n\n\n\x1D\x56\x00"); // GS V 0 cut

    match tokio::net::TcpStream::connect(&addr).await {
        Ok(mut stream) => {
            use tokio::io::AsyncWriteExt;
            if let Err(e) = stream.write_all(&payload).await {
                return (
                    StatusCode::OK,
                    Json(json!({ "ok": false, "printed": false, "reason": e.to_string() })),
                )
                    .into_response();
            }
            (StatusCode::OK, Json(json!({ "ok": true, "printed": true }))).into_response()
        }
        Err(e) => (
            StatusCode::OK,
            Json(json!({ "ok": false, "printed": false, "reason": e.to_string() })),
        )
            .into_response(),
    }
}

async fn purchase_options_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let suppliers = query_rows_params(conn, "SELECT * FROM suppliers LIMIT 100", &[]).unwrap_or_default();
        Ok(json!({ "suppliers": suppliers, "categories": ["Inventory", "Utilities", "Maintenance", "Other"] }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CashClosureZReportReq {
    shift_id: Option<String>,
    business_date: String,
    period_start: String,
    period_end: String,
    opening_cash_minor: Option<i64>,
    actual_cash_minor: Option<i64>,
    opening_cash: Option<f64>,
    actual_cash: Option<f64>,
    role: Option<String>,
}

async fn cash_closure_z_report_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CashClosureZReportReq>,
) -> impl IntoResponse {
    let role = headers
        .get("x-orderix-role")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or(req.role.clone())
        .unwrap_or_else(|| "MANAGER".to_string());
    let is_mgr = matches!(
        role.trim().to_ascii_uppercase().as_str(),
        "MANAGER" | "OWNER" | "ADMIN"
    );
    if !is_mgr {
        let sid = req.shift_id.clone().unwrap_or_default();
        return match st
            .db
            .read(move |conn| build_blind_shift_z_report(conn, &sid, &role))
        {
            Ok(v) => (StatusCode::OK, Json(v)).into_response(),
            Err(e) => bad_request(e.to_string()).into_response(),
        };
    }
    let opening_minor = req
        .opening_cash_minor
        .unwrap_or_else(|| (req.opening_cash.unwrap_or(0.0) * 100.0).round() as i64);
    let actual_minor = req
        .actual_cash_minor
        .unwrap_or_else(|| (req.actual_cash.unwrap_or(0.0) * 100.0).round() as i64);
    match st.db.read(|conn| {
        build_shift_z_report(
            conn,
            req.shift_id.as_deref(),
            &req.business_date,
            &req.period_start,
            &req.period_end,
            opening_minor,
            actual_minor,
        )
    }) {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::to_value(report).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => bad_request(e.to_string()).into_response(),
    }
}

async fn list_shifts_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let sessions = query_rows_params(
            conn,
            "SELECT CAST(id AS TEXT) AS id, opened_by AS user_id, opened_by_name, opened_at, closed_at,
                    opening_float_cents / 100.0 AS opening_cash, opening_float_cents, status, closed_by
             FROM cash_sessions ORDER BY opened_at DESC LIMIT 100",
            &[],
        )?;
        Ok(json!({ "shifts": sessions, "cash_sessions": sessions }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// 6. TABLES ROUTES (/api/tables/*)
// ---------------------------------------------------------------------------

async fn list_tables_handler(
    State(st): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let include_inactive = q
        .get("includeInactive")
        .map(|s| s == "true" || s == "1")
        .unwrap_or(false);
    match st.db.read(|conn| {
        let sql = if include_inactive {
            "SELECT * FROM tables ORDER BY number ASC LIMIT 200"
        } else {
            "SELECT * FROM tables WHERE COALESCE(is_active, 1) = 1 ORDER BY number ASC LIMIT 200"
        };
        let active_rows = query_rows_params(
            conn,
            "SELECT * FROM orders WHERE status IN ('open', 'pending', 'preparing', 'ready', 'served', 'occupied', 'billed', 'confirmed', 'in_progress') AND table_id IS NOT NULL ORDER BY created_at DESC LIMIT 500",
            &[],
        )
        .unwrap_or_default();
        let mut active_by_table: std::collections::HashMap<String, Value> =
            std::collections::HashMap::new();
        for ord in active_rows {
            let tid = ord
                .get("table_id")
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .unwrap_or_default();
            if !tid.is_empty() && !active_by_table.contains_key(&tid) {
                active_by_table.insert(tid, ord);
            }
        }
        let tables: Vec<Value> = query_rows_params(conn, sql, &[])?
            .into_iter()
            .map(|mut table| {
                let tid = table
                    .get("id")
                    .and_then(|v| match v {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .unwrap_or_default();
                if let Some(active_ord) = active_by_table.remove(&tid)
                    && let Ok(enriched) = enrich_order_json(conn, active_ord)
                    && let Some(obj) = table.as_object_mut()
                {
                    obj.insert("active_order".into(), enriched);
                }
                if let Some(obj) = table.as_object_mut() {
                    if !obj.contains_key("position_x") {
                        let px = obj.get("pos_x").cloned().unwrap_or(Value::Null);
                        obj.insert("position_x".into(), px);
                    }
                    if !obj.contains_key("position_y") {
                        let py = obj.get("pos_y").cloned().unwrap_or(Value::Null);
                        obj.insert("position_y".into(), py);
                    }
                }
                table
            })
            .collect();
        Ok(json!({ "tables": tables }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateTableReq {
    number: Option<String>,
    name: Option<String>,
    capacity: Option<i64>,
    floor: Option<String>,
    section: Option<String>,
    position_x: Option<f64>,
    position_y: Option<f64>,
}

async fn create_table_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateTableReq>,
) -> impl IntoResponse {
    let number = req
        .number
        .or(req.name)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "T-New".to_string());
    let cap = req.capacity.unwrap_or(4);
    if cap <= 0 {
        return bad_request("capacity must be > 0").into_response();
    }
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            let id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO tables (id, number, floor, section, capacity, status, pos_x, pos_y, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'available', ?6, ?7, 1)",
                rusqlite::params![
                    id,
                    number,
                    req.floor.unwrap_or_else(|| "Main".to_string()),
                    req.section.unwrap_or_else(|| "Floor".to_string()),
                    cap,
                    req.position_x,
                    req.position_y
                ],
            )?;
            let row = query_rows_params(
                conn,
                "SELECT * FROM tables WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                &[id.clone().into()],
            )?
            .into_iter()
            .next()
            .map(|r| enrich_table_json(conn, r))
            .unwrap_or_else(|| json!({ "id": id, "number": number }));
            Ok(json!({ "table": row, "id": id }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::CREATED, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn get_table_handler(
    State(st): State<AppState>,
    AxumPath(table_id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let row = query_rows_params(
            conn,
            "SELECT * FROM tables WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
            &[table_id.into()],
        )?
        .into_iter()
        .next()
        .map(|r| enrich_table_json(conn, r));
        match row {
            Some(t) => Ok(json!({ "ok": true, "table": t })),
            None => Ok(json!({ "ok": false, "table": Value::Null })),
        }
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UpdateTableReq {
    number: Option<String>,
    capacity: Option<i64>,
    floor: Option<String>,
    section: Option<String>,
    status: Option<String>,
}

async fn update_table_handler(
    State(st): State<AppState>,
    AxumPath(table_id): AxumPath<String>,
    Json(req): Json<UpdateTableReq>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            if let Some(cap) = req.capacity {
                conn.execute(
                    "UPDATE tables SET capacity = ?1 WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![cap, table_id],
                )?;
            }
            if let Some(num) = req.number {
                conn.execute(
                    "UPDATE tables SET number = ?1 WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![num, table_id],
                )?;
            }
            if let Some(fl) = req.floor {
                conn.execute(
                    "UPDATE tables SET floor = ?1 WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![fl, table_id],
                )?;
            }
            if let Some(sec) = req.section {
                conn.execute(
                    "UPDATE tables SET section = ?1 WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![sec, table_id],
                )?;
            }
            if let Some(stv) = req.status {
                conn.execute(
                    "UPDATE tables SET status = ?1 WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![stv, table_id],
                )?;
            }
            Ok(json!({ "ok": true, "id": table_id }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn deactivate_table_handler(
    State(st): State<AppState>,
    AxumPath(table_id): AxumPath<String>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE tables SET is_active = 0 WHERE CAST(id AS TEXT) = ?1",
                [&table_id],
            )?;
            Ok(json!({ "ok": true, "id": table_id, "is_active": 0 }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn reactivate_table_handler(
    State(st): State<AppState>,
    AxumPath(table_id): AxumPath<String>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE tables SET is_active = 1 WHERE CAST(id AS TEXT) = ?1",
                [&table_id],
            )?;
            Ok(json!({ "ok": true, "id": table_id, "is_active": 1 }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct TableInternalLabelReq {
    internal_label: Option<String>,
    label: Option<String>,
}

async fn table_internal_label_handler(
    State(st): State<AppState>,
    AxumPath(table_id): AxumPath<String>,
    Json(req): Json<TableInternalLabelReq>,
) -> impl IntoResponse {
    let lbl = req.internal_label.or(req.label).unwrap_or_default();
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE tables SET internal_label = ?1 WHERE CAST(id AS TEXT) = ?2",
                rusqlite::params![lbl, table_id],
            )?;
            Ok(json!({ "ok": true, "id": table_id, "internal_label": lbl }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct TableMoveOrderReq {
    target_table_id: String,
    order_id: Option<String>,
}

async fn table_move_order_handler(
    State(st): State<AppState>,
    AxumPath(source_table_id): AxumPath<String>,
    Json(req): Json<TableMoveOrderReq>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let moved = if let Some(oid) = req.order_id {
                tx.execute(
                    "UPDATE orders SET table_id = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![req.target_table_id, oid],
                )?
            } else {
                tx.execute(
                    "UPDATE orders SET table_id = ?1, updated_at = datetime('now')
                     WHERE CAST(table_id AS TEXT) = ?2 AND COALESCE(status, '') NOT IN ('completed','cancelled','voided')",
                    rusqlite::params![req.target_table_id, source_table_id],
                )?
            };
            let _ = tx.execute(
                "UPDATE held_orders SET table_id = ?1, updated_at = datetime('now') WHERE CAST(table_id AS TEXT) = ?2",
                rusqlite::params![req.target_table_id, source_table_id],
            );
            tx.execute(
                "UPDATE tables SET status = 'occupied' WHERE CAST(id AS TEXT) = ?1",
                [&req.target_table_id],
            )?;
            tx.execute(
                "UPDATE tables SET status = 'available' WHERE CAST(id AS TEXT) = ?1",
                [&source_table_id],
            )?;
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "source_table_id": source_table_id,
                "target_table_id": req.target_table_id,
                "moved_orders": moved
            }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct TablePositionsReq {
    positions: Vec<TablePositionItem>,
}

#[derive(Deserialize)]
struct TablePositionItem {
    id: Value,
    position_x: Option<f64>,
    pos_x: Option<f64>,
    position_y: Option<f64>,
    pos_y: Option<f64>,
}

async fn update_table_positions_handler(
    State(st): State<AppState>,
    Json(req): Json<TablePositionsReq>,
) -> impl IntoResponse {
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            for item in &req.positions {
                let Some(id) = (match &item.id {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                }) else {
                    continue;
                };
                let px = item.position_x.or(item.pos_x);
                let py = item.position_y.or(item.pos_y);
                tx.execute(
                    "UPDATE tables SET pos_x = ?1, pos_y = ?2 WHERE CAST(id AS TEXT) = ?3",
                    rusqlite::params![px, py, id],
                )?;
            }
            tx.commit()?;
            Ok(json!({ "ok": true }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("tables_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn delete_table_floor_handler(
    State(st): State<AppState>,
    AxumPath(floor_name): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let affected = conn.execute(
                "UPDATE tables SET floor = 'Main' WHERE LOWER(COALESCE(floor, 'Main')) = LOWER(?1)",
                rusqlite::params![floor_name],
            )?;
            Ok(json!({ "deleted": true, "reassigned_tables": affected }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn table_floor_handler(
    State(st): State<AppState>,
    AxumPath(floor_name): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let tables: Vec<Value> = query_rows_params(
            conn,
            "SELECT * FROM tables WHERE COALESCE(is_active, 1) = 1 AND (LOWER(COALESCE(floor, 'Main')) = LOWER(?1) OR ?1 = '1' OR LOWER(?1) = 'all') ORDER BY number ASC",
            &[floor_name.into()],
        )?
        .into_iter()
        .map(|r| enrich_table_json(conn, r))
        .collect();
        Ok(json!({ "tables": tables }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn list_table_floors_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let floors = query_rows_params(
            conn,
            "SELECT DISTINCT COALESCE(floor, 'Main') AS floor FROM tables WHERE COALESCE(is_active, 1) = 1 ORDER BY floor ASC",
            &[],
        )?;
        Ok(json!({ "floors": floors }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// ROUTER ASSEMBLY
// ---------------------------------------------------------------------------

pub fn orders_cash_router() -> Router<AppState> {
    Router::new()
        // Static order sub-routes FIRST so they never collide with /api/orders/{id}
        .route("/api/orders/export", get(export_orders_handler))
        .route(
            "/api/orders/driver-settlements",
            get(list_driver_settlements_handler),
        )
        .route(
            "/api/orders/driver-settlements/settle",
            post(settle_driver_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/courier-unsettled",
            get(list_driver_settlements_handler),
        )
        .route(
            "/api/orders/courier-settle",
            post(settle_driver_handler).get(method_not_allowed_json),
        )
        .route("/api/orders/{id}", get(get_order_handler))
        .route(
            "/api/orders/{id}/pay",
            post(pay_order_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/discount",
            patch(apply_order_discount_handler)
                .post(apply_order_discount_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/customer",
            patch(assign_order_customer_handler)
                .post(assign_order_customer_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/items",
            post(add_order_items_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/items/{itemId}/cancel",
            patch(cancel_order_item_handler)
                .post(cancel_order_item_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/items/{itemId}/restore",
            patch(restore_order_item_handler)
                .post(restore_order_item_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/status",
            patch(update_order_status_handler)
                .put(update_order_status_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/pre-bill-printed",
            post(pre_bill_printed_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/convert-to-takeaway",
            post(convert_to_takeaway_handler)
                .patch(convert_to_takeaway_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/defer-payment",
            post(defer_payment_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/finish-later",
            post(finish_later_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/transfer-items",
            post(transfer_items_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/orders/{id}/refund",
            post(refund_order_handler).get(method_not_allowed_json),
        )
        // Bills & Payments
        .route("/api/bills", get(list_bills_handler))
        .route("/api/bills/batch-daily-pdf", get(batch_daily_pdf_handler))
        .route(
            "/api/bills/generate",
            post(generate_bill_handler).get(method_not_allowed_json),
        )
        .route("/api/bills/order/{id}", get(get_bill_by_order_handler))
        .route(
            "/api/bills/order/{id}/split",
            post(split_bill_handler).get(method_not_allowed_json),
        )
        .route("/api/bills/{id}", get(get_bill_handler))
        .route(
            "/api/bills/{id}/pay",
            post(pay_bill_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/bills/{id}/payment",
            post(pay_bill_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/bills/{id}/payments",
            post(pay_bill_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/bills/{id}/split-check",
            post(split_bill_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/bills/{id}/print",
            post(print_bill_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/bills/{id}/print-history",
            get(bill_print_history_handler),
        )
        // Refunds (v2 is canonical since 6.3.0: integer-exact txn + idempotency +
        // Approver-PIN policy in execute_refund_txn; the legacy float handler in
        // server.rs was retired. GET list added here — previously 405.)
        .route(
            "/api/refunds",
            get(list_refunds_handler).post(create_refund_v2_handler),
        )
        // Held Orders
        .route(
            "/api/held-orders",
            get(list_held_orders_handler).post(upsert_held_order_handler),
        )
        .route(
            "/api/held-orders/{tableId}",
            delete(delete_held_order_handler),
        )
        // Cash Sessions & Shifts
        .route(
            "/api/cash-sessions/open",
            post(open_cash_session_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/cash-sessions/current",
            get(current_cash_session_handler),
        )
        .route(
            "/api/cash-sessions/active",
            get(current_cash_session_handler),
        )
        .route(
            "/api/cash-sessions/{id}/close",
            post(close_cash_session_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/cash-sessions/movements",
            get(list_cash_movements_handler).post(create_cash_movement_handler),
        )
        .route("/api/shifts", get(list_shifts_handler))
        // Cash Closures & X/Z Reports
        .route(
            "/api/cash-closures",
            get(list_cash_closures_handler).post(create_cash_closure_handler),
        )
        .route(
            "/api/cash-closures/history",
            get(list_cash_closures_handler),
        )
        .route(
            "/api/cash-closures/preview",
            get(cash_closure_preview_handler),
        )
        .route(
            "/api/cash-closures/movements",
            get(list_cash_movements_handler).post(create_cash_movement_handler),
        )
        .route(
            "/api/cash-closures/movements/{id}/void",
            post(void_cash_movement_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/cash-closures/purchase-options",
            get(purchase_options_handler),
        )
        .route(
            "/api/cash-closures/{id}/print",
            post(print_cash_closure_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/cash-closures/print-thermal",
            post(print_thermal_closure_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/cash-closures/z-report",
            any(cash_closure_z_report_handler),
        )
        .route("/api/reports/x-report", get(x_report_handler))
        .route("/api/reports/z-report", get(z_report_get_handler))
        // Tables
        .route(
            "/api/tables",
            get(list_tables_handler).post(create_table_handler),
        )
        .route(
            "/api/tables/positions",
            patch(update_table_positions_handler)
                .put(update_table_positions_handler)
                .get(method_not_allowed_json),
        )
        .route("/api/tables/floors", get(list_table_floors_handler))
        .route(
            "/api/tables/floors/{p0}",
            get(table_floor_handler).delete(delete_table_floor_handler),
        )
        .route(
            "/api/tables/{id}",
            get(get_table_handler)
                .put(update_table_handler)
                .patch(update_table_handler)
                .delete(deactivate_table_handler),
        )
        .route(
            "/api/tables/{id}/status",
            patch(update_table_handler)
                .put(update_table_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/tables/{id}/deactivate",
            post(deactivate_table_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/tables/{id}/reactivate",
            post(reactivate_table_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/tables/{id}/internal-label",
            patch(table_internal_label_handler)
                .put(table_internal_label_handler)
                .post(table_internal_label_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/tables/{id}/move-order",
            post(table_move_order_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/tables/{id}/transfer",
            post(table_move_order_handler).get(method_not_allowed_json),
        )
}
