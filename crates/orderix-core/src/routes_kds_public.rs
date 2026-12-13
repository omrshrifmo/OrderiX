use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, patch, post};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::bom::resolve_item_bom_lines;
use crate::routes_orders_cash::{apply_bom_delta_inline, query_rows_params, val_to_string};
use crate::security::IpRateLimiter;
use crate::server::AppState;

static PUBLIC_GUEST_LIMITER: LazyLock<IpRateLimiter> =
    LazyLock::new(|| IpRateLimiter::new(Duration::from_secs(60), 60));

static KDS_TOKEN_CACHE: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn client_ip_from_headers(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1")
        .to_string()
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

fn not_found(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg.into() })))
}

fn internal_err(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": msg.into() })),
    )
}

/// Loads KDS orders from SQLite safely across both Node (`INTEGER id`) and Rust (`TEXT id`) schemas.
pub fn load_kds_orders_json(
    conn: &Connection,
    station_id_filter: Option<&str>,
) -> anyhow::Result<Vec<Value>> {
    let station_cat_filter: Option<Vec<String>> = if let Some(sid) =
        station_id_filter.filter(|s| !s.trim().is_empty())
    {
        let raw_cats: Option<String> = conn
            .query_row(
                "SELECT category_ids FROM kitchen_stations WHERE CAST(id AS TEXT) = ?1 AND COALESCE(is_active, 1) = 1 LIMIT 1",
                [sid],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        raw_cats.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
    } else {
        None
    };

    let mut stmt = conn.prepare(
        "SELECT o.id, o.order_number, o.daily_token, o.type, o.status,
                o.table_id, t.number AS table_number, o.created_at, o.notes
         FROM orders o
         LEFT JOIN tables t ON CAST(t.id AS TEXT) = CAST(o.table_id AS TEXT)
         WHERE COALESCE(o.status, 'pending') IN ('pending', 'preparing', 'ready', 'served')
         ORDER BY o.created_at ASC
         LIMIT 200",
    )?;

    let mut orders = Vec::new();
    let rows = stmt.query_map([], |r| {
        let id = r
            .get_ref(0)
            .ok()
            .and_then(val_to_string)
            .unwrap_or_default();
        let order_number: String = r.get::<_, Option<String>>(1)?.unwrap_or_default();
        let daily_token: Option<i64> = r.get(2)?;
        let order_type: String = r
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| "dine_in".to_string());
        let status: String = r
            .get::<_, Option<String>>(4)?
            .unwrap_or_else(|| "pending".to_string());
        let table_id = r.get_ref(5).ok().and_then(val_to_string);
        let table_number = r.get_ref(6).ok().and_then(val_to_string);
        let created_at: String = r.get::<_, Option<String>>(7)?.unwrap_or_default();
        let notes: String = r.get::<_, Option<String>>(8)?.unwrap_or_default();
        Ok((
            id,
            order_number,
            daily_token,
            order_type,
            status,
            table_id,
            table_number,
            created_at,
            notes,
        ))
    })?;

    for row in rows {
        let (
            id,
            order_number,
            daily_token,
            order_type,
            status,
            table_id,
            table_number,
            created_at,
            notes,
        ) = row?;
        let mut items_stmt = conn.prepare(
            "SELECT oi.id, oi.product_id, oi.product_name, oi.variant_id, oi.quantity,
                    oi.status, oi.special_instructions, oi.station_id, oi.seat_number, oi.course,
                    p.category_id
             FROM order_items oi
             LEFT JOIN products p ON CAST(p.id AS TEXT) = CAST(oi.product_id AS TEXT)
             WHERE CAST(oi.order_id AS TEXT) = ?1
               AND COALESCE(oi.status, 'pending') NOT IN ('cancelled', 'voided')
             ORDER BY oi.id ASC",
        )?;
        let item_rows = items_stmt.query_map([&id], |ir| {
            let item_id = ir
                .get_ref(0)
                .ok()
                .and_then(val_to_string)
                .unwrap_or_default();
            let product_id = ir
                .get_ref(1)
                .ok()
                .and_then(val_to_string)
                .unwrap_or_default();
            let product_name: String = ir.get::<_, Option<String>>(2)?.unwrap_or_default();
            let variant_id = ir.get_ref(3).ok().and_then(val_to_string);
            let quantity: f64 = ir.get::<_, Option<f64>>(4)?.unwrap_or(1.0);
            let istatus: String = ir
                .get::<_, Option<String>>(5)?
                .unwrap_or_else(|| "pending".to_string());
            let notes: Option<String> = ir.get(6)?;
            let station_id = ir.get_ref(7).ok().and_then(val_to_string);
            let seat_number: i64 = ir.get::<_, Option<i64>>(8)?.unwrap_or(1);
            let course: String = ir
                .get::<_, Option<String>>(9)?
                .unwrap_or_else(|| "main".to_string());
            let category_id = ir.get_ref(10).ok().and_then(val_to_string);
            Ok((
                item_id,
                product_id,
                product_name,
                variant_id,
                quantity,
                istatus,
                notes,
                station_id,
                seat_number,
                course,
                category_id,
            ))
        })?;

        let mut items = Vec::new();
        for ir in item_rows {
            let (
                item_id,
                product_id,
                product_name,
                variant_id,
                quantity,
                istatus,
                special_instructions,
                item_station_id,
                seat_number,
                course,
                category_id,
            ) = ir?;

            if let Some(ref cats) = station_cat_filter
                && !cats.is_empty()
            {
                let cat_match = category_id
                    .as_deref()
                    .map(|cid| cats.iter().any(|c| c == cid))
                    .unwrap_or(false);
                let sid_match = station_id_filter
                    .zip(item_station_id.as_deref())
                    .map(|(a, b)| a == b)
                    .unwrap_or(false);
                if !cat_match && !sid_match {
                    continue;
                }
            }

            let addons = query_rows_params(
                conn,
                "SELECT * FROM order_item_addons WHERE CAST(order_item_id AS TEXT) = ?1",
                &[item_id.clone().into()],
            )
            .unwrap_or_default();

            items.push(json!({
                "id": item_id,
                "order_id": id,
                "product_id": product_id,
                "product_name": product_name,
                "variant_id": variant_id,
                "quantity": quantity,
                "status": istatus,
                "special_instructions": special_instructions,
                "station_id": item_station_id,
                "seat_number": seat_number,
                "course": course,
                "category_id": category_id,
                "addons": addons
            }));
        }

        if station_cat_filter.is_some() && items.is_empty() {
            continue;
        }

        orders.push(json!({
            "id": id,
            "order_number": order_number,
            "daily_token": daily_token,
            "type": order_type,
            "status": status,
            "table_id": table_id,
            "table_number": table_number,
            "created_at": created_at,
            "notes": notes,
            "items": items
        }));
    }

    Ok(orders)
}

fn update_kds_item_status_in_db(
    conn: &Connection,
    item_id: &str,
    new_status: &str,
) -> anyhow::Result<Value> {
    let order_id: String = conn
        .query_row(
            "SELECT CAST(order_id AS TEXT) FROM order_items WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
            [item_id],
            |r| r.get(0),
        )
        .map_err(|_| anyhow::anyhow!("ERR_404:Order item not found"))?;

    conn.execute(
        "UPDATE order_items SET status = ?1 WHERE CAST(id AS TEXT) = ?2",
        rusqlite::params![new_status, item_id],
    )?;

    // Derive parent order status from active order_items
    let mut stmt = conn.prepare(
        "SELECT COALESCE(status, 'pending') FROM order_items
         WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(status, '') NOT IN ('cancelled', 'voided')",
    )?;
    let statuses: Vec<String> = stmt
        .query_map([&order_id], |r| r.get(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let derived_order_status = if statuses.is_empty() {
        new_status.to_string()
    } else if statuses.iter().all(|s| s == "completed" || s == "served") {
        if statuses.iter().all(|s| s == "completed") {
            "completed".to_string()
        } else {
            "served".to_string()
        }
    } else if statuses
        .iter()
        .all(|s| s == "ready" || s == "served" || s == "completed")
    {
        "ready".to_string()
    } else if statuses.iter().any(|s| s == "preparing" || s == "ready") {
        "preparing".to_string()
    } else {
        "pending".to_string()
    };

    conn.execute(
        "UPDATE orders SET status = ?1, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?2 AND COALESCE(status, '') != 'completed'",
        rusqlite::params![derived_order_status, order_id],
    )?;

    Ok(json!({
        "ok": true,
        "item_id": item_id,
        "order_id": order_id,
        "status": new_status,
        "order_status": derived_order_status
    }))
}

async fn get_kitchen_orders_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let station_id = q.get("station_id").cloned();
    match st.db.read(|conn| {
        let orders = load_kds_orders_json(conn, station_id.as_deref())?;
        Ok(json!({ "orders": orders, "count": orders.len() }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UpdateKdsItemStatusReq {
    status: String,
}

async fn update_kds_item_status_handler(
    State(st): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
    Json(req): Json<UpdateKdsItemStatusReq>,
) -> impl IntoResponse {
    let status = req.status.trim().to_ascii_lowercase();
    if !matches!(
        status.as_str(),
        "pending" | "preparing" | "ready" | "served" | "completed" | "cancelled"
    ) {
        return bad_request("Invalid item status").into_response();
    }
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let v = update_kds_item_status_in_db(&tx, &item_id, &status)?;
            tx.commit()?;
            Ok(v)
        })
        .await;

    match res {
        Ok(v) => {
            db_clone.emit_delta("kds_item_status_updated", v.clone());
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            if let Some(clean) = msg.strip_prefix("ERR_404:") {
                not_found(clean).into_response()
            } else {
                internal_err(msg).into_response()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// KITCHEN STATIONS CRUD & INFO
// ---------------------------------------------------------------------------

async fn list_kitchen_stations_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let rows = query_rows_params(
            conn,
            "SELECT * FROM kitchen_stations WHERE COALESCE(is_active, 1) = 1 ORDER BY sort_order ASC, name ASC",
            &[],
        )?;
        Ok(json!({ "stations": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct KitchenStationReq {
    name: String,
    category_ids: Option<Value>,
    table_ids: Option<Value>,
    order_types: Option<Value>,
    sort_order: Option<i64>,
    is_active: Option<bool>,
}

async fn create_kitchen_station_handler(
    State(st): State<AppState>,
    Json(req): Json<KitchenStationReq>,
) -> impl IntoResponse {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return bad_request("Station name is required").into_response();
    }
    let cats = req
        .category_ids
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "[]".to_string());
    let tabs = req
        .table_ids
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "[]".to_string());
    let otypes = req
        .order_types
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "[]".to_string());
    let sort_order = req.sort_order.unwrap_or(0);

    match st
        .db
        .write(move |conn| {
            let id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO kitchen_stations (id, name, category_ids, table_ids, order_types, sort_order, is_active, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, datetime('now'))",
                rusqlite::params![id, name, cats, tabs, otypes, sort_order],
            )?;
            let station = query_rows_params(
                conn,
                "SELECT * FROM kitchen_stations WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                &[id.clone().into()],
            )?
            .into_iter()
            .next()
            .unwrap_or_else(|| json!({ "id": id, "name": name }));
            Ok(json!({ "ok": true, "station": station }))
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn get_kitchen_station_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let station = query_rows_params(
            conn,
            "SELECT * FROM kitchen_stations WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
            &[id.clone().into()],
        )?
        .into_iter()
        .next();
        match station {
            Some(s) => Ok(json!({ "ok": true, "station": s })),
            None => Ok(json!({ "ok": false, "station": Value::Null })),
        }
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn update_kitchen_station_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<KitchenStationReq>,
) -> impl IntoResponse {
    let cats = req
        .category_ids
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok());
    let tabs = req
        .table_ids
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok());
    let otypes = req
        .order_types
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok());
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE kitchen_stations
                 SET name = ?1,
                     category_ids = COALESCE(?2, category_ids),
                     table_ids = COALESCE(?3, table_ids),
                     order_types = COALESCE(?4, order_types),
                     sort_order = COALESCE(?5, sort_order),
                     is_active = COALESCE(?6, is_active),
                     updated_at = datetime('now')
                 WHERE CAST(id AS TEXT) = ?7",
                rusqlite::params![
                    req.name.trim(),
                    cats,
                    tabs,
                    otypes,
                    req.sort_order,
                    req.is_active.map(|b| if b { 1 } else { 0 }),
                    id
                ],
            )?;
            Ok(json!({ "ok": true, "id": id }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn delete_kitchen_station_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE kitchen_stations SET is_active = 0, updated_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                [&id],
            )?;
            Ok(json!({ "ok": true, "id": id }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct StationUsersReq {
    user_ids: Vec<Value>,
}

async fn get_station_users_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match st.db.read(|conn| {
        let rows = query_rows_params(
            conn,
            "SELECT user_id FROM station_users WHERE CAST(station_id AS TEXT) = ?1",
            &[id.into()],
        )?;
        let user_ids: Vec<String> = rows
            .into_iter()
            .filter_map(|r| {
                r.get("user_id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .collect();
        Ok(json!({ "user_ids": user_ids }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn set_station_users_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<StationUsersReq>,
) -> impl IntoResponse {
    let uids: Vec<String> = req
        .user_ids
        .into_iter()
        .filter_map(|v| match v {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    match st
        .db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM station_users WHERE CAST(station_id AS TEXT) = ?1",
                [&id],
            )?;
            for uid in &uids {
                let row_id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT OR IGNORE INTO station_users (id, station_id, user_id) VALUES (?1, ?2, ?3)",
                    rusqlite::params![row_id, id, uid],
                )?;
            }
            tx.commit()?;
            Ok(json!({ "ok": true, "station_id": id, "user_ids": uids }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn kds_info_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let enabled: bool = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'kds_enabled'",
                [],
                |r| r.get::<_, String>(0),
            )
            .map(|v| v != "false" && v != "0")
            .unwrap_or(true);
        let stations = query_rows_params(
            conn,
            "SELECT * FROM kitchen_stations WHERE COALESCE(is_active, 1) = 1",
            &[],
        )
        .unwrap_or_default();
        Ok(json!({
            "kds_enabled": enabled,
            "ws_path": "/ws/kds",
            "port": 3002,
            "stations": stations
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn server_app_info_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let enabled: bool = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'server_app_enabled'",
                [],
                |r| r.get::<_, String>(0),
            )
            .map(|v| v != "false" && v != "0")
            .unwrap_or(true);
        Ok(json!({
            "server_app_enabled": enabled,
            "port": 3003,
            "url": "/server-standalone/",
            "kiosk_url": "/kiosk",
            "pay_at_table_url": "/pay-at-table"
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// KDS WEBSOCKET HANDLER (/ws/kds and Upgrade on /kds)
// ---------------------------------------------------------------------------

pub async fn kds_ws_handler(ws: WebSocketUpgrade, State(st): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_kds_socket(socket, st))
}

/// Handles `/kds` directly: upgrades WebSocket requests immediately without hitting `ServeDir`
/// (preventing any 307 `/kds` -> `/kds/` redirect loop) and serves a non-redirecting response for HTTP GET.
pub async fn kds_upgrade_or_page_handler(
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    State(st): State<AppState>,
) -> impl IntoResponse {
    match ws {
        Ok(upgrade) => upgrade
            .on_upgrade(move |socket| handle_kds_socket(socket, st))
            .into_response(),
        Err(_) => (
            StatusCode::OK,
            axum::response::Html(
                "<!doctype html><html><head><meta charset=\"utf-8\"><title>OrderiX KDS</title></head><body><script>location.replace('/kds-standalone/');</script></body></html>",
            ),
        )
            .into_response(),
    }
}

async fn handle_kds_socket(mut socket: WebSocket, st: AppState) {
    let mut rx = st.db.subscribe_deltas();

    // Send initial snapshot immediately upon connection
    if let Ok((orders, stations)) = st.db.read(|conn| {
        let o = load_kds_orders_json(conn, None)?;
        let s = query_rows_params(
            conn,
            "SELECT * FROM kitchen_stations WHERE COALESCE(is_active, 1) = 1",
            &[],
        )
        .unwrap_or_default();
        Ok((o, s))
    }) {
        let init_msg = json!({
            "type": "initial_data",
            "orders": orders,
            "stations": stations
        });
        let _ = socket
            .send(Message::Text(init_msg.to_string().into()))
            .await;
    }

    loop {
        tokio::select! {
            recv = rx.recv() => {
                match recv {
                    Ok(ev) => {
                        if matches!(
                            ev.kind.as_str(),
                            "order_created"
                                | "order_updated"
                                | "kds_item_status_updated"
                                | "kds_ticket_bumped"
                                | "tables_updated"
                        ) {
                            let snapshot = st.db.read(|conn| load_kds_orders_json(conn, None)).unwrap_or_default();
                            let payload = json!({
                                "type": "orders_updated",
                                "event": ev.kind,
                                "orders": snapshot,
                                "delta": ev
                            });
                            if socket.send(Message::Text(payload.to_string().into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(txt))) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                            let mtype = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            match mtype {
                                "auth" => {
                                    let snapshot = st.db.read(|conn| load_kds_orders_json(conn, None)).unwrap_or_default();
                                    let reply = json!({
                                        "type": "auth_success",
                                        "orders": snapshot
                                    });
                                    let _ = socket.send(Message::Text(reply.to_string().into())).await;
                                }
                                "ping" => {
                                    let _ = socket.send(Message::Text(json!({ "type": "pong" }).to_string().into())).await;
                                }
                                "status_update" => {
                                    if let (Some(item_id), Some(status)) = (
                                        val.get("order_item_id").and_then(|v| match v {
                                            Value::String(s) => Some(s.clone()),
                                            Value::Number(n) => Some(n.to_string()),
                                            _ => None,
                                        }),
                                        val.get("status").and_then(|v| v.as_str()).map(str::to_string),
                                    )
                                        && matches!(status.as_str(), "pending" | "preparing" | "ready" | "served" | "completed")
                                        && let Ok(res) = st.db.write(move |conn| {
                                            update_kds_item_status_in_db(conn, &item_id, &status)
                                        }).await
                                    {
                                        st.db.emit_delta("kds_item_status_updated", res);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 8 HOSPITALITY ROUTES (SQLite-backed)
// ---------------------------------------------------------------------------

async fn list_drive_thru_lanes_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let tickets = query_rows_params(
            conn,
            "SELECT * FROM hospitality_drive_thru_lanes WHERE status = 'active' ORDER BY started_at_ms ASC",
            &[],
        )?;
        Ok(json!({ "tickets": tickets }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateDriveThruReq {
    lane: Option<i64>,
    car_label: Option<String>,
    sla_target_sec: Option<i64>,
}

async fn create_drive_thru_lane_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateDriveThruReq>,
) -> impl IntoResponse {
    let lane = req.lane.unwrap_or(1).clamp(1, 8);
    let sla = req.sla_target_sec.unwrap_or(120).max(10);
    let now_ms = Utc::now().timestamp_millis();
    let label = req
        .car_label
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Car-{}", now_ms % 1000));
    match st
        .db
        .write(move |conn| {
            let id = Uuid::new_v4().to_string();
            let order_number = format!("DT-{lane}-{:03}", now_ms % 1000);
            conn.execute(
                "INSERT INTO hospitality_drive_thru_lanes (id, lane, order_number, car_label, started_at_ms, sla_target_sec, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active')",
                rusqlite::params![id, lane, order_number, label, now_ms, sla],
            )?;
            let ticket = json!({
                "id": id,
                "lane": lane,
                "order_number": order_number,
                "car_label": label,
                "started_at_ms": now_ms,
                "sla_target_sec": sla,
                "status": "active"
            });
            Ok(json!({ "success": true, "ticket": ticket }))
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

async fn complete_drive_thru_lane_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let changed = conn.execute(
                "UPDATE hospitality_drive_thru_lanes SET status = 'completed', completed_at = datetime('now') WHERE CAST(id AS TEXT) = ?1",
                [&id],
            )?;
            if changed == 0 {
                anyhow::bail!("ERR_404:Drive-thru ticket not found");
            }
            let ticket = query_rows_params(
                conn,
                "SELECT * FROM hospitality_drive_thru_lanes WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                &[id.into()],
            )?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
            Ok(json!({ "success": true, "ticket": ticket }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => {
            let msg = e.to_string();
            if let Some(clean) = msg.strip_prefix("ERR_404:") {
                not_found(clean).into_response()
            } else {
                internal_err(msg).into_response()
            }
        }
    }
}

async fn list_seat_courses_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let tid = q
        .get("table_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match st.db.read(|conn| {
        let rows = if let Some(t) = tid {
            query_rows_params(
                conn,
                "SELECT * FROM hospitality_seat_courses WHERE table_id = ?1 ORDER BY created_at ASC",
                &[t.into()],
            )?
        } else {
            query_rows_params(
                conn,
                "SELECT * FROM hospitality_seat_courses ORDER BY created_at ASC",
                &[],
            )?
        };
        Ok(json!({ "courses": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CreateSeatCourseReq {
    table_id: Option<String>,
    seat_number: Option<i64>,
    course: Option<String>,
    item_name: String,
    fire_now: Option<bool>,
}

async fn create_seat_course_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateSeatCourseReq>,
) -> impl IntoResponse {
    let item_name = req.item_name.trim().to_string();
    if item_name.is_empty() {
        return bad_request("item_name is required").into_response();
    }
    let table_id = req
        .table_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "T1".to_string());
    let seat_number = req.seat_number.unwrap_or(1).max(1);
    let course = match req.course.as_deref() {
        Some("drinks" | "appetizer" | "main" | "dessert") => {
            req.course.unwrap_or_else(|| "main".to_string())
        }
        _ => "main".to_string(),
    };
    let status = if req.fire_now.unwrap_or(false) {
        "fired"
    } else {
        "held"
    };

    match st
        .db
        .write(move |conn| {
            let id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO hospitality_seat_courses (id, table_id, seat_number, course, item_name, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![id, table_id, seat_number, course, item_name, status],
            )?;
            let entry = query_rows_params(
                conn,
                "SELECT * FROM hospitality_seat_courses WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                &[id.into()],
            )?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
            Ok(json!({ "success": true, "entry": entry }))
        })
        .await
    {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct FireCourseReq {
    table_id: Option<String>,
    course: Option<String>,
}

async fn fire_course_handler(
    State(st): State<AppState>,
    Json(req): Json<FireCourseReq>,
) -> impl IntoResponse {
    let tid = req.table_id.unwrap_or_default().trim().to_string();
    let course = req.course.unwrap_or_default().trim().to_string();
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            let mut sql = String::from(
                "UPDATE hospitality_seat_courses SET status = 'fired', fired_at = datetime('now') WHERE status = 'held'",
            );
            let mut params: Vec<rusqlite::types::Value> = Vec::new();
            if !tid.is_empty() {
                sql.push_str(" AND table_id = ?");
                params.push(tid.into());
            }
            if !course.is_empty() {
                sql.push_str(" AND course = ?");
                params.push(course.into());
            }
            let fired_count = conn.execute(&sql, rusqlite::params_from_iter(params.iter()))?;
            Ok(json!({ "success": true, "fired_count": fired_count }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("kds_item_status_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct CallCenterDispatchReq {
    customer_phone: Option<String>,
    customer_name: Option<String>,
    branch_id: Option<String>,
    delivery_address: Option<String>,
    link_channel: Option<String>,
    total: Option<f64>,
}

async fn call_center_dispatch_handler(
    State(st): State<AppState>,
    Json(req): Json<CallCenterDispatchReq>,
) -> impl IntoResponse {
    let phone = req.customer_phone.unwrap_or_default().trim().to_string();
    if phone.is_empty() {
        return bad_request("customer_phone is required").into_response();
    }
    let total = req.total.unwrap_or(0.0);
    if !total.is_finite() || total <= 0.0 {
        return bad_request("total must be greater than zero").into_response();
    }
    let customer_name = req
        .customer_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Guest".to_string());
    let branch_id = req
        .branch_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "branch-main".to_string());
    let address = req.delivery_address.unwrap_or_default().trim().to_string();
    let dispatch_channel = if req
        .link_channel
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case("sms"))
        .unwrap_or(false)
    {
        "SMS"
    } else {
        "WHATSAPP"
    };

    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            let oid = Uuid::new_v4().to_string();
            let now_ms = Utc::now().timestamp_millis();
            let order_number = format!("CC-{:04}", now_ms % 10000);
            let notes = format!("CallCenter [{branch_id}] {customer_name} ({phone}) {address}")
                .trim()
                .to_string();
            conn.execute(
                "INSERT INTO orders (id, order_number, type, status, subtotal, total, notes, created_at, updated_at)
                 VALUES (?1, ?2, 'delivery', 'pending', ?3, ?3, ?4, datetime('now'), datetime('now'))",
                rusqlite::params![oid, order_number, round2(total), notes],
            )?;
            let tok = &Uuid::new_v4().to_string()[..8];
            let payment_link = format!(
                "https://pay.orderix.local/cc/{order_number}?tok={tok}&branch={branch_id}"
            );
            Ok(json!({
                "success": true,
                "order_id": oid,
                "order_number": order_number,
                "branch_id": branch_id,
                "dispatch_channel": dispatch_channel,
                "payment_link": payment_link
            }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("order_created", v.clone());
            (StatusCode::CREATED, Json(v)).into_response()
        }
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct TipPoolParticipantReq {
    user_id: Option<Value>,
    name: Option<String>,
    role: Option<String>,
    hours: Option<f64>,
    weight: Option<f64>,
}

#[derive(Deserialize)]
struct TipPoolDistributeReq {
    total_tips: f64,
    participants: Vec<TipPoolParticipantReq>,
}

async fn tip_pool_distribute_handler(Json(req): Json<TipPoolDistributeReq>) -> impl IntoResponse {
    if !req.total_tips.is_finite() || req.total_tips < 0.0 || req.participants.is_empty() {
        return bad_request("total_tips >= 0 and non-empty participants required").into_response();
    }
    let mut scored = Vec::with_capacity(req.participants.len());
    let mut total_score = 0.0_f64;
    for p in req.participants {
        let h = p.hours.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(8.0);
        let w = p
            .weight
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(1.0);
        let score = h * w;
        total_score += score;
        let uid = match p.user_id {
            Some(Value::String(s)) => s,
            Some(Value::Number(n)) => n.to_string(),
            _ => p.name.clone().unwrap_or_else(|| "staff".to_string()),
        };
        scored.push((
            uid,
            p.name.unwrap_or_else(|| "Staff".to_string()),
            p.role.unwrap_or_else(|| "server".to_string()),
            score,
        ));
    }

    let total_cents = (req.total_tips * 100.0).round() as i64;
    let mut distributed_cents: i64 = 0;
    let count = scored.len();
    let mut payouts = Vec::with_capacity(count);
    for (idx, (uid, name, role, score)) in scored.into_iter().enumerate() {
        let ratio = if total_score > 0.0 {
            score / total_score
        } else {
            1.0 / count as f64
        };
        let cents = if idx + 1 == count {
            (total_cents - distributed_cents).max(0)
        } else {
            let c = (total_cents as f64 * ratio).round() as i64;
            distributed_cents += c;
            c
        };
        payouts.push(json!({
            "user_id": uid,
            "name": name,
            "role": role,
            "share_pct": round2(ratio * 100.0),
            "payout": cents as f64 / 100.0,
            "payout_cents": cents
        }));
    }

    (
        StatusCode::OK,
        Json(json!({
            "success": true,
            "total_tips": round2(req.total_tips),
            "payouts": payouts
        })),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// 4 PUBLIC GUEST PORTAL ROUTES (Rate-limited & Token-scoped)
// ---------------------------------------------------------------------------

fn verify_guest_scope_token(
    conn: &Connection,
    setting_key: &str,
    supplied_token: Option<&str>,
) -> Result<(), (StatusCode, Json<Value>)> {
    let configured: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1 LIMIT 1",
            [setting_key],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
        .map(|s: String| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(expected) = configured {
        let got = supplied_token.map(str::trim).unwrap_or("");
        if got != expected {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Invalid or missing guest scope token" })),
            ));
        }
    }
    Ok(())
}

async fn public_kiosk_menu_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let ip = client_ip_from_headers(&headers);
    if !PUBLIC_GUEST_LIMITER.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Rate limit exceeded; please wait before retrying" })),
        )
            .into_response();
    }
    let tok = q
        .get("token")
        .map(String::as_str)
        .or_else(|| headers.get("x-kiosk-token").and_then(|v| v.to_str().ok()));

    match st.db.read(|conn| {
        if let Err(err_resp) = verify_guest_scope_token(conn, "kiosk_access_token", tok) {
            return Ok(Err(err_resp));
        }
        let categories = query_rows_params(
            conn,
            "SELECT CAST(id AS TEXT) AS id, name, name_ar, sort_order FROM categories WHERE COALESCE(is_active, 1) = 1 ORDER BY sort_order ASC, name ASC",
            &[],
        )?;
        let products = query_rows_params(
            conn,
            "SELECT CAST(id AS TEXT) AS id, CAST(category_id AS TEXT) AS category_id, name, name_ar, COALESCE(price_minor, 0) / 100.0 AS price, COALESCE(price_minor, 0) AS price_minor
             FROM products WHERE COALESCE(is_active, 1) = 1 AND deleted_at IS NULL ORDER BY name ASC",
            &[],
        )?;
        Ok(Ok(json!({ "categories": categories, "products": products })))
    }) {
        Ok(Ok(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(Err(resp)) => resp.into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct KioskOrderItemReq {
    product_id: Value,
    quantity: f64,
    variant_id: Option<String>,
}

#[derive(Deserialize)]
struct KioskOrderReq {
    items: Vec<KioskOrderItemReq>,
    table_id: Option<String>,
    token: Option<String>,
    notes: Option<String>,
}

async fn public_kiosk_order_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<KioskOrderReq>,
) -> impl IntoResponse {
    let ip = client_ip_from_headers(&headers);
    if !PUBLIC_GUEST_LIMITER.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Rate limit exceeded" })),
        )
            .into_response();
    }
    if req.items.is_empty() || req.items.len() > 100 {
        return bad_request("items must contain between 1 and 100 items").into_response();
    }
    for it in &req.items {
        if !it.quantity.is_finite() || it.quantity <= 0.0 || it.quantity > 500.0 {
            return bad_request("Each kiosk item quantity must be > 0 and <= 500").into_response();
        }
    }
    let tok = req.token.clone().or_else(|| {
        headers
            .get("x-kiosk-token")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    });

    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            if let Err((code, Json(val))) =
                verify_guest_scope_token(conn, "kiosk_access_token", tok.as_deref())
            {
                let msg = val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unauthorized");
                anyhow::bail!("ERR_{}:{msg}", code.as_u16());
            }

            let tx = conn.unchecked_transaction()?;
            let mut subtotal = 0.0_f64;
            let mut resolved = Vec::with_capacity(req.items.len());
            for item in &req.items {
                let pid = match &item.product_id {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => anyhow::bail!("ERR_400:Invalid product_id"),
                };
                let (pname, db_price): (String, f64) = tx
                    .query_row(
                        "SELECT name, price FROM products WHERE CAST(id AS TEXT) = ?1 AND COALESCE(is_active, 1) = 1 AND deleted_at IS NULL LIMIT 1",
                        [&pid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(|_| anyhow::anyhow!("ERR_404:Product not found: {pid}"))?;
                subtotal += db_price * item.quantity;
                resolved.push((pid, pname, item.variant_id.clone(), item.quantity, db_price));
            }
            let taxes_on: bool = tx
                .query_row(
                    "SELECT value FROM settings WHERE key = 'taxes_enabled'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .map(|v| v == "true")
                .unwrap_or(false);
            subtotal = round2(subtotal);
            let tax_amount = if taxes_on { round2(subtotal * 0.07) } else { 0.0 };
            let total = round2(subtotal + tax_amount);
            let oid = Uuid::new_v4().to_string();
            let bdate = Utc::now().format("%Y-%m-%d").to_string();
            let token_num: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(daily_token), 0) + 1 FROM orders WHERE COALESCE(business_date, substr(created_at, 1, 10)) = ?1",
                    [&bdate],
                    |r| r.get(0),
                )
                .unwrap_or(1);
            let order_number = format!("K-{token_num:03}");

            tx.execute(
                "INSERT INTO orders (id, order_number, daily_token, type, status, table_id, business_date, subtotal, tax_amount, total, notes)
                 VALUES (?1, ?2, ?3, 'kiosk', 'pending', ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![oid, order_number, token_num, req.table_id, bdate, subtotal, tax_amount, total, req.notes.unwrap_or_default()],
            )?;

            for (pid, pname, vid, qty, unit_price) in &resolved {
                let line_total = round2(qty * unit_price);
                tx.execute(
                    "INSERT INTO order_items (order_id, product_id, product_name, variant_id, quantity, unit_price, subtotal, total, status)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'pending')",
                    rusqlite::params![oid, pid, pname, vid, qty, unit_price, line_total],
                )?;
                let bom_lines = resolve_item_bom_lines(&tx, pid, *qty, vid.as_deref(), &[])?;
                if !bom_lines.is_empty() {
                    apply_bom_delta_inline(&tx, &bom_lines, -1.0, "kiosk_sale", &oid, "kiosk")?;
                }
            }
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "id": oid,
                "order_id": oid,
                "order_number": order_number,
                "daily_token": token_num,
                "subtotal": subtotal,
                "tax_amount": tax_amount,
                "total": total
            }))
        })
        .await;

    match res {
        Ok(v) => {
            db_clone.emit_delta("order_created", v.clone());
            (StatusCode::CREATED, Json(v)).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            if let Some(rest) = msg.strip_prefix("ERR_")
                && let Some((c, m)) = rest.split_once(':')
                && let Ok(code) = c.parse::<u16>()
                && let Ok(st) = StatusCode::from_u16(code)
            {
                return (st, Json(json!({ "error": m }))).into_response();
            }
            bad_request(msg).into_response()
        }
    }
}

async fn public_pay_at_table_bill_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let ip = client_ip_from_headers(&headers);
    if !PUBLIC_GUEST_LIMITER.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Rate limit exceeded" })),
        )
            .into_response();
    }
    let table_ref = q
        .get("table")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if table_ref.is_empty() {
        return bad_request("table query parameter is required").into_response();
    }
    let tok = q.get("token").map(String::as_str);

    match st.db.read(|conn| {
        if let Err(err_resp) = verify_guest_scope_token(conn, "pay_at_table_token", tok) {
            return Ok(Err(err_resp));
        }
        let table_info: Option<(String, String)> = conn
            .query_row(
                "SELECT CAST(id AS TEXT), COALESCE(number, CAST(id AS TEXT))
                 FROM tables WHERE CAST(id AS TEXT) = ?1 OR LOWER(COALESCE(number, '')) = LOWER(?1) LIMIT 1",
                [&table_ref],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (tid, tname) = table_info.unwrap_or_else(|| (table_ref.clone(), table_ref.clone()));

        let order_row: Option<(String, String, f64)> = conn
            .query_row(
                "SELECT CAST(id AS TEXT), order_number, COALESCE(total, 0)
                 FROM orders
                 WHERE (CAST(table_id AS TEXT) = ?1 OR LOWER(COALESCE(table_id, '')) = LOWER(?2))
                   AND COALESCE(status, '') NOT IN ('cancelled', 'voided')
                 ORDER BY created_at DESC LIMIT 1",
                rusqlite::params![tid, tname],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let Some((oid, onum, ototal)) = order_row else {
            return Ok(Ok(json!({ "bill": Value::Null, "items": [] })));
        };

        // Issue a short-lived scoped table token for pay verification
        let table_token = Uuid::new_v4().to_string();
        if let Ok(mut cache) = KDS_TOKEN_CACHE.lock() {
            cache.insert(oid.clone(), table_token.clone());
        }

        let bill_row: Option<(String, String, f64, f64, String)> = conn
            .query_row(
                "SELECT CAST(id AS TEXT), bill_number, COALESCE(total, 0), COALESCE(paid_amount, 0), COALESCE(payment_status, 'unpaid')
                 FROM bills WHERE CAST(order_id AS TEXT) = ?1 ORDER BY rowid DESC LIMIT 1",
                [&oid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;

        let bill_json = match bill_row {
            Some((bid, bnum, btot, bpaid, bstat)) => json!({
                "id": bid,
                "bill_number": bnum,
                "order_id": oid,
                "order_number": onum,
                "total": btot,
                "total_amount": btot,
                "paid_amount": bpaid,
                "payment_status": bstat,
                "table_name": tname,
                "table_token": table_token
            }),
            None => json!({
                "id": oid,
                "bill_number": format!("PRE-{onum}"),
                "order_id": oid,
                "order_number": onum,
                "total": ototal,
                "total_amount": ototal,
                "paid_amount": 0.0,
                "payment_status": "unpaid",
                "table_name": tname,
                "table_token": table_token
            }),
        };

        let items = query_rows_params(
            conn,
            "SELECT CAST(id AS TEXT) AS id, product_name, quantity, unit_price, total AS total_price, total
             FROM order_items WHERE CAST(order_id AS TEXT) = ?1 AND COALESCE(status, '') NOT IN ('cancelled', 'voided')",
            &[oid.into()],
        )?;

        Ok(Ok(json!({ "bill": bill_json, "items": items })))
    }) {
        Ok(Ok(v)) => (StatusCode::OK, Json(v)).into_response(),
        Ok(Err(resp)) => resp.into_response(),
        Err(e) => internal_err(e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PayAtTableReq {
    bill_id: Value,
    method: Option<String>,
    amount: f64,
    tip_amount: Option<f64>,
    token: Option<String>,
}

async fn public_pay_at_table_pay_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PayAtTableReq>,
) -> impl IntoResponse {
    let ip = client_ip_from_headers(&headers);
    if !PUBLIC_GUEST_LIMITER.allow(&ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Rate limit exceeded" })),
        )
            .into_response();
    }
    if !req.amount.is_finite() || req.amount <= 0.0 {
        return bad_request("amount must be > 0").into_response();
    }
    let tip = req.tip_amount.unwrap_or(0.0);
    if !tip.is_finite() || tip < 0.0 {
        return bad_request("tip_amount must be >= 0").into_response();
    }
    let bill_or_order_id = match req.bill_id {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => return bad_request("bill_id is required").into_response(),
    };
    let method = req
        .method
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("card")
        .to_ascii_lowercase();
    let tender = match method.as_str() {
        "cash" => "CASH",
        "instapay" | "instapay_qr" => "INSTAPAY_QR",
        "wallet" | "apple_pay" => "WALLET",
        _ => "CARD",
    };

    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            if let Err((code, Json(val))) =
                verify_guest_scope_token(conn, "pay_at_table_token", req.token.as_deref())
            {
                let msg = val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unauthorized");
                anyhow::bail!("ERR_{}:{msg}", code.as_u16());
            }

            let tx = conn.unchecked_transaction()?;
            // Resolve existing bill or create one from order
            let bill_info: Option<(String, String, f64, f64)> = tx
                .query_row(
                    "SELECT CAST(id AS TEXT), CAST(order_id AS TEXT), COALESCE(total, 0), COALESCE(paid_amount, 0)
                     FROM bills WHERE CAST(id AS TEXT) = ?1 OR CAST(order_id AS TEXT) = ?1 LIMIT 1",
                    [&bill_or_order_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;

            let (bid, oid, btotal, bpaid) = match bill_info {
                Some(t) => t,
                None => {
                    let ototal: f64 = tx
                        .query_row(
                            "SELECT COALESCE(total, 0) FROM orders WHERE CAST(id AS TEXT) = ?1 LIMIT 1",
                            [&bill_or_order_id],
                            |r| r.get(0),
                        )
                        .map_err(|_| anyhow::anyhow!("ERR_404:Bill or order not found"))?;
                    let new_bid = Uuid::new_v4().to_string();
                    let bnum = format!("BILL-{}", new_bid[..8].to_uppercase());
                    tx.execute(
                        "INSERT INTO bills (id, bill_number, order_id, total, balance, payment_status, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?4, 'unpaid', datetime('now'))",
                        rusqlite::params![new_bid, bnum, bill_or_order_id, ototal],
                    )?;
                    (new_bid, bill_or_order_id, ototal, 0.0)
                }
            };

            let new_paid = round2(bpaid + req.amount);
            let new_balance = round2((btotal - new_paid).max(0.0));
            let fully_paid = new_balance <= 0.005;
            let new_status = if fully_paid { "paid" } else { "partial" };
            let pay_uuid = Uuid::new_v4().to_string();
            let now_ms = Utc::now().timestamp_millis();

            tx.execute(
                "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, mdr_fee_minor, created_at_ms)
                 VALUES (?1, ?2, 'pay-at-table', ?3, ?4, 0, ?5)",
                rusqlite::params![pay_uuid, oid, tender, (req.amount * 100.0).round() as i64, now_ms],
            )?;
            tx.execute(
                "UPDATE bills
                 SET paid_amount = ?1,
                     tip_amount = COALESCE(tip_amount, 0) + ?2,
                     balance = ?3,
                     payment_status = ?4,
                     payment_method = ?5,
                     paid_at = CASE WHEN ?4 = 'paid' THEN COALESCE(paid_at, datetime('now')) ELSE paid_at END
                 WHERE CAST(id AS TEXT) = ?6",
                rusqlite::params![new_paid, tip, new_balance, new_status, method, bid],
            )?;
            if fully_paid {
                tx.execute(
                    "UPDATE orders SET status = 'completed', payment_method = ?1, settled_at = datetime('now'), updated_at = datetime('now')
                     WHERE CAST(id AS TEXT) = ?2",
                    rusqlite::params![method, oid],
                )?;
            }
            tx.commit()?;
            Ok(json!({
                "ok": true,
                "receipt_ref": pay_uuid,
                "bill_id": bid,
                "order_id": oid,
                "paid_amount": new_paid,
                "balance": new_balance,
                "payment_status": new_status,
                "payment_method": method
            }))
        })
        .await;

    match res {
        Ok(v) => {
            db_clone.emit_delta("order_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            if let Some(rest) = msg.strip_prefix("ERR_")
                && let Some((c, m)) = rest.split_once(':')
                && let Ok(code) = c.parse::<u16>()
                && let Ok(st) = StatusCode::from_u16(code)
            {
                return (st, Json(json!({ "error": m }))).into_response();
            }
            bad_request(msg).into_response()
        }
    }
}

pub fn kds_public_router() -> Router<AppState> {
    Router::new()
        // KDS & Kitchen Orders
        .route("/api/kitchen/orders", get(get_kitchen_orders_handler))
        .route("/api/kds/orders", get(get_kitchen_orders_handler))
        .route(
            "/api/order-items/{id}/status",
            patch(update_kds_item_status_handler)
                .put(update_kds_item_status_handler)
                .post(update_kds_item_status_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/kds/items/{id}/status",
            patch(update_kds_item_status_handler)
                .put(update_kds_item_status_handler)
                .post(update_kds_item_status_handler)
                .get(method_not_allowed_json),
        )
        .route(
            "/api/kitchen-stations",
            get(list_kitchen_stations_handler).post(create_kitchen_station_handler),
        )
        .route(
            "/api/kitchen-stations/{id}",
            get(get_kitchen_station_handler)
                .put(update_kitchen_station_handler)
                .patch(update_kitchen_station_handler)
                .delete(delete_kitchen_station_handler),
        )
        .route(
            "/api/kitchen-stations/{id}/users",
            get(get_station_users_handler)
                .put(set_station_users_handler)
                .post(set_station_users_handler),
        )
        .route("/api/kds-info", get(kds_info_handler))
        .route("/api/kds/info", get(kds_info_handler))
        .route("/api/server-app-info", get(server_app_info_handler))
        .route("/api/server-app/info", get(server_app_info_handler))
        // 8 Hospitality routes
        .route(
            "/api/hospitality/drive-thru/lanes",
            get(list_drive_thru_lanes_handler).post(create_drive_thru_lane_handler),
        )
        .route(
            "/api/hospitality/drive-thru/lanes/{id}/complete",
            post(complete_drive_thru_lane_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/hospitality/fine-dining/seat-course",
            get(list_seat_courses_handler).post(create_seat_course_handler),
        )
        .route(
            "/api/hospitality/fine-dining/fire-course",
            post(fire_course_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/hospitality/call-center/dispatch",
            post(call_center_dispatch_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/hospitality/tip-pool/distribute",
            post(tip_pool_distribute_handler).get(method_not_allowed_json),
        )
        // 4 Public Guest Portal routes
        .route("/api/public/kiosk/menu", get(public_kiosk_menu_handler))
        .route(
            "/api/public/kiosk/orders",
            post(public_kiosk_order_handler).get(method_not_allowed_json),
        )
        .route(
            "/api/public/pay-at-table/bill",
            get(public_pay_at_table_bill_handler),
        )
        .route(
            "/api/public/pay-at-table/pay",
            post(public_pay_at_table_pay_handler).get(method_not_allowed_json),
        )
}
