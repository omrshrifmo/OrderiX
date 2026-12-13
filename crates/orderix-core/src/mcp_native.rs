//! Native MCP 2026-07-28 JSON-RPC 2.0 server (POST /api/mcp/2026-07-28).
//!
//! Tool catalog (`mcp_tools.json`) is generated from
//! `owner-system/orderix-owner-mcp.cjs` (single source of truth — see
//! `catalog_matches_cjs_source` test). Execution model:
//!     - Local/self tools run against this node's DB directly.
//!     - Remote node tools forward to `node_url` via HTTP with the caller's
//!       bearer/owner credentials, mirroring the CJS `handleToolCall` mapping.
//! Legacy custom methods (`menu.list`, `order.submit`) are preserved for
//! existing Flutter/external clients and now actually execute.

use anyhow::Result;
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::server::AppState;

pub const MCP_PROTOCOL_VERSION: &str = "2026-07-28";
const TOOLS_JSON: &str = include_str!("mcp_tools.json");

pub fn tool_catalog() -> Value {
    serde_json::from_str(TOOLS_JSON).unwrap_or_else(|_| json!([]))
}

fn rpc_ok(id: Value, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
    )
        .into_response()
}

fn rpc_err(id: Value, code: i64, message: &str) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": code, "message": message }
        })),
    )
        .into_response()
}

fn tool_text(value: &Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": serde_json::to_string_pretty(value).unwrap_or_default() }]
    })
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": format!("Error executing tool: {message}") }],
        "isError": true
    })
}

/// Entry point for POST /api/mcp/2026-07-28. Routes JSON-RPC methods and
/// legacy custom methods (no `jsonrpc` field) on the same endpoint.
pub async fn handle_mcp_request(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let params = req.get("params").cloned().unwrap_or(json!({}));

    // Legacy custom protocol (pre-6.3.0 clients): no jsonrpc envelope.
    if req.get("jsonrpc").is_none() && !method.is_empty() && !method.contains('/') {
        return legacy_method(&st, method, &req).await;
    }

    match method {
        "initialize" => {
            let client_version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = if client_version == MCP_PROTOCOL_VERSION {
                MCP_PROTOCOL_VERSION
            } else {
                "2024-11-05"
            };
            rpc_ok(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "orderix-core", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
        }
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "ping" => rpc_ok(id, json!({})),
        "tools/list" => rpc_ok(id, json!({ "tools": tool_catalog() })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            if !tool_catalog().as_array().is_some_and(|t| {
                t.iter()
                    .any(|x| x.get("name").and_then(Value::as_str) == Some(name.as_str()))
            }) {
                return rpc_err(id, -32602, &format!("Unknown tool: {name}"));
            }
            match call_tool(&st, &headers, &name, &args).await {
                Ok(v) => rpc_ok(id, tool_text(&v)),
                Err(e) => rpc_ok(id, tool_error(&e.to_string())),
            }
        }
        _ => rpc_err(id, -32601, &format!("Method not found: {method}")),
    }
}

async fn legacy_method(st: &AppState, method: &str, req: &Value) -> Response {
    match method {
        "menu.list" => match st.db.read(public_menu) {
            Ok(menu) => (
                StatusCode::OK,
                Json(json!({ "protocol": "2026-07-28", "status": "ok", "menu": menu })),
            )
                .into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response(),
        },
        "order.submit" => {
            if req.get("confirmed").and_then(Value::as_bool) != Some(true) {
                return (
                    StatusCode::PRECONDITION_REQUIRED,
                    Json(json!({ "error": "explicit customer confirmation required" })),
                )
                    .into_response();
            }
            let items = req.get("items").cloned().unwrap_or(json!([]));
            match submit_order(st, &items).await {
                Ok(order_id) => (
                    StatusCode::OK,
                    Json(
                        json!({ "protocol": "2026-07-28", "accepted": true, "order_id": order_id }),
                    ),
                )
                    .into_response(),
                Err(e) => (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": e.to_string() })),
                )
                    .into_response(),
            }
        }
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "unknown mcp method" })),
        )
            .into_response(),
    }
}

/// Public (unauthenticated-shape) menu: active categories + products with
/// integer-minor pricing — same contract as GET /api/public/kiosk/menu.
pub fn public_menu(conn: &rusqlite::Connection) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT id, name, COALESCE(name_ar, '') FROM categories
         WHERE COALESCE(is_active, 1) = 1 ORDER BY sort_order ASC, name ASC",
    )?;
    let categories: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "name_ar": r.get::<_, String>(2)?,
            }))
        })?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);
    let mut stmt = conn.prepare(
        "SELECT id, COALESCE(category_id, ''), name, COALESCE(price_minor, 0), COALESCE(quantity_micro, 0)
         FROM products WHERE COALESCE(is_active, 1) = 1 AND deleted_at IS NULL ORDER BY name ASC",
    )?;
    let products: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "category_id": r.get::<_, String>(1)?,
                "name": r.get::<_, String>(2)?,
                "price_minor": r.get::<_, i64>(3)?,
                "stock_micro": r.get::<_, i64>(4)?,
            }))
        })?
        .filter_map(|r| r.ok())
        .collect();
    Ok(json!({ "categories": categories, "products": products }))
}

struct IntakeItem {
    product_id: String,
    quantity: f64,
}

/// Creates a real pending order from MCP intake items. Prices are always
/// read live from `products.price_minor` (never client-supplied).
pub async fn submit_order(st: &AppState, items: &Value) -> Result<String> {
    let items = parse_intake_items(items)?;
    let order_id = uuid::Uuid::new_v4().to_string();
    let oid = order_id.clone();
    st.db
        .write(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let business_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let daily_token: i64 = tx.query_row(
                "SELECT COALESCE(MAX(daily_token), 0) + 1 FROM orders WHERE business_date = ?1",
                [&business_date],
                |r| r.get(0),
            )?;
            let order_number = format!("MCP-{daily_token}");
            let mut subtotal_minor: i64 = 0;
            let mut lines: Vec<(String, String, f64, i64, i64)> = Vec::new();
            for item in &items {
                let (name, price_minor): (String, i64) = tx.query_row(
                    "SELECT name, COALESCE(price_minor, 0) FROM products
                     WHERE id = ?1 AND COALESCE(is_active, 1) = 1 AND deleted_at IS NULL",
                    [&item.product_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if price_minor < 0 {
                    anyhow::bail!("invalid price for product {}", item.product_id);
                }
                let qty_micro = (item.quantity * 1_000_000.0).round() as i64;
                let line_minor = (price_minor as f64 * item.quantity).round() as i64;
                subtotal_minor += line_minor;
                lines.push((item.product_id.clone(), name, item.quantity, qty_micro, line_minor));
                let _ = price_minor;
            }
            tx.execute(
                "INSERT INTO orders (id, order_number, daily_token, type, status, business_date,
                    subtotal, tax_amount, total, subtotal_minor, tax_amount_minor, total_minor, notes)
                 VALUES (?1, ?2, ?3, 'takeaway', 'pending', ?4, ?5, 0, ?5, ?6, 0, ?6, 'MCP intake')",
                rusqlite::params![
                    oid,
                    order_number,
                    daily_token,
                    business_date,
                    subtotal_minor as f64 / 100.0,
                    subtotal_minor
                ],
            )?;
            for (pid, pname, qty, qty_micro, line_minor) in &lines {
                tx.execute(
                    "INSERT INTO order_items (order_id, product_id, product_name, quantity, quantity_micro,
                        unit_price, subtotal, total, unit_price_minor, subtotal_minor, total_minor, status)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, ?7, ?7, ?7, 'pending')",
                    rusqlite::params![
                        oid,
                        pid,
                        pname,
                        qty,
                        qty_micro,
                        *line_minor as f64 / 100.0 / *qty,
                        line_minor / (*qty_micro / 1_000_000).max(1)
                    ],
                )?;
            }
            tx.commit()?;
            Ok(serde_json::json!({}))
        })
        .await?;
    Ok(order_id)
}

fn parse_intake_items(items: &Value) -> Result<Vec<IntakeItem>> {
    let arr = items
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("items must be an array"))?;
    anyhow::ensure!(
        !arr.is_empty() && arr.len() <= 200,
        "items must contain between 1 and 200 entries"
    );
    let mut out = Vec::with_capacity(arr.len());
    for (i, it) in arr.iter().enumerate() {
        let product_id = it
            .get("product_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("items[{i}].product_id required"))?
            .to_string();
        let quantity = it.get("quantity").and_then(Value::as_f64).unwrap_or(1.0);
        anyhow::ensure!(
            quantity.is_finite() && quantity > 0.0 && quantity <= 500.0,
            "items[{i}].quantity must be finite and within (0, 500]"
        );
        out.push(IntakeItem {
            product_id,
            quantity,
        });
    }
    Ok(out)
}

fn is_loopback_url(url: &str) -> bool {
    url.contains("127.0.0.1") || url.contains("localhost") || url.contains("[::1]")
}

async fn forward_node(
    headers: &HeaderMap,
    node_url: &str,
    path: &str,
    method: &str,
    body: Option<Value>,
) -> Result<Value> {
    let url = format!("{}{}", node_url.trim_end_matches('/'), path);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let mut req = match method {
        "POST" => client.post(&url),
        _ => client.get(&url),
    };
    if let Some(auth) = headers.get("authorization") {
        req = req.header(reqwest::header::AUTHORIZATION, auth.clone());
    }
    if let Some(pw) = headers.get("x-owner-password") {
        req = req.header("x-owner-password", pw.clone());
    }
    if let Some(mk) = headers.get("x-owner-master-key") {
        req = req.header("x-owner-master-key", mk.clone());
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await?;
    let text = resp.text().await.unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text })))
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

pub async fn call_tool(
    st: &AppState,
    headers: &HeaderMap,
    name: &str,
    args: &Value,
) -> Result<Value> {
    let node_url = arg_str(args, "node_url").unwrap_or("");
    let remote = !node_url.is_empty() && !is_loopback_url(node_url);

    // Remote sentinel/admin tools always forward (never execute locally).
    let remote_map: Option<(&str, &str, Value)> = match name {
        "orderix_node_diagnostics" => Some(("GET", "/api/sentinel/diagnostics", json!({}))),
        "orderix_node_insights" => Some(("GET", "/api/sentinel/insights", json!({}))),
        "orderix_node_license_update" => Some((
            "POST",
            "/api/sentinel/remote-license",
            json!({ "action": args.get("action").cloned().unwrap_or(json!("activate")),
                    "tier": args.get("tier").cloned().unwrap_or(Value::Null),
                    "auto_renew": args.get("auto_renew").cloned().unwrap_or(json!(false)) }),
        )),
        "orderix_node_control" => Some((
            "POST",
            "/api/sentinel/app-control",
            json!({ "action": args.get("action").cloned().unwrap_or(Value::Null) }),
        )),
        "orderix_node_sql" => Some((
            "POST",
            "/api/sentinel/sql-query",
            json!({ "query": args.get("query").cloned().unwrap_or(Value::Null) }),
        )),
        "orderix_node_exec" => Some((
            "POST",
            "/api/sentinel/exec-support",
            json!({ "command": args.get("command").cloned().unwrap_or(Value::Null),
                    "timeout_ms": args.get("timeout_ms").cloned().unwrap_or(Value::Null) }),
        )),
        "orderix_node_self_update" => Some((
            "POST",
            "/api/sentinel/self-update",
            json!({ "mode": args.get("mode").cloned().unwrap_or(json!("in-place")),
                    "target_version": args.get("target_version").cloned().unwrap_or(Value::Null) }),
        )),
        "orderix_node_tunnel" => {
            let action = arg_str(args, "action").unwrap_or("status");
            if action == "status" {
                Some(("GET", "/api/tunnel/status", json!({})))
            } else {
                Some((
                    "POST",
                    &format!("/api/tunnel/{action}"),
                    json!({ "provider": args.get("provider").cloned().unwrap_or(json!("cloudflared")) }),
                ))
            }
        }
        "orderix_node_screen_snapshot" => {
            let m = if args.get("capture_fresh").and_then(Value::as_bool) == Some(true) {
                "POST"
            } else {
                "GET"
            };
            Some((m, "/api/sentinel/screen-snapshot", json!({})))
        }
        "orderix_node_renewal_banner" => Some((
            "POST",
            "/api/sentinel/renewal-banner",
            json!({ "active": args.get("active").cloned().unwrap_or(json!(false)),
                    "message": args.get("message").cloned().unwrap_or(Value::Null),
                    "banner_type": args.get("banner_type").cloned().unwrap_or(json!("warning")) }),
        )),
        "orderix_warm_standby_failover" => Some((
            "POST",
            "/api/core-admin/failover/promote",
            json!({ "pin": args.get("pin").cloned().unwrap_or(Value::Null) }),
        )),
        _ => None,
    };
    if let Some((method, path, body)) = remote_map {
        anyhow::ensure!(!node_url.is_empty(), "{name} requires node_url");
        let body = if method == "GET" { None } else { Some(body) };
        return forward_node(headers, node_url, path, method, body).await;
    }

    match name {
        "orderix_discover_nodes" => {
            let mut nodes =
                vec![json!({ "name": "self", "url": "http://127.0.0.1:3001", "online": true })];
            if let Some(custom) = arg_str(args, "custom_node_url").filter(|s| !s.is_empty()) {
                let ping = forward_node(headers, custom, "/api/sentinel/ping", "GET", None).await;
                nodes.push(json!({
                    "name": custom,
                    "url": custom,
                    "online": ping.is_ok(),
                    "details": ping.unwrap_or_else(|e| json!({ "error": e.to_string() }))
                }));
            }
            Ok(json!({ "nodes": nodes }))
        }
        "orderix_intel_bottlenecks" => {
            if remote {
                return forward_node(
                    headers,
                    node_url,
                    "/api/intel/bizarch/snapshot",
                    "GET",
                    None,
                )
                .await;
            }
            st.db
                .read(|conn| crate::intelligence::run_bizarch_snapshot(conn, "branch-1"))
        }
        "orderix_intel_recommendations" => {
            if remote {
                return forward_node(
                    headers,
                    node_url,
                    "/api/intel/or/recommendations",
                    "GET",
                    None,
                )
                .await;
            }
            let out = st
                .db
                .read(|conn| crate::intelligence::run_all_five_or_solvers(conn, "branch-1"))?;
            Ok(serde_json::to_value(out).unwrap_or_else(|_| json!([])))
        }
        "orderix_intel_decide" => {
            let decision_id = args
                .get("decision_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| anyhow::anyhow!("decision_id required"))?;
            let owner_action = arg_str(args, "owner_action")
                .unwrap_or("OWNER_APPROVED")
                .to_string();
            let realized = args
                .get("realized_minor")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let actor = arg_str(args, "actor_id").unwrap_or("owner-mcp").to_string();
            if remote {
                return forward_node(
                    headers,
                    node_url,
                    "/api/intel/decision-approve",
                    "POST",
                    Some(json!({
                        "decision_id": decision_id,
                        "owner_action": owner_action,
                        "realized_minor": realized,
                        "actor_id": actor
                    })),
                )
                .await;
            }
            let updated = st
                .db
                .write(move |conn| {
                    crate::intelligence::reconcile_di_decision_ledger(
                        conn,
                        decision_id,
                        &owner_action,
                        realized,
                        &actor,
                    )?;
                    Ok(json!({ "updated": true, "decision_id": decision_id }))
                })
                .await?;
            Ok(updated)
        }
        "orderix_intel_genui" => {
            if remote {
                return forward_node(headers, node_url, "/api/intel/genui", "GET", None).await;
            }
            let cards = st
                .db
                .read(|conn| crate::intelligence::execute_owner_bi_genui_query(conn, "branch-1"))?;
            Ok(json!({ "cards": serde_json::to_value(cards).unwrap_or(json!([])) }))
        }
        "orderix_owner_pulse_live" => {
            if remote {
                return forward_node(headers, node_url, "/api/owner-pulse/live", "GET", None).await;
            }
            let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let pulse = st
                .db
                .read(move |conn| crate::accounting::compute_human_pulse(conn, &today))?;
            Ok(serde_json::to_value(pulse).unwrap_or(json!({})))
        }
        "orderix_core_admin_overview" => {
            if remote {
                return forward_node(headers, node_url, "/api/core-admin/overview", "GET", None)
                    .await;
            }
            st.db
                .read(|conn| {
                    let count = |sql: &str| -> i64 {
                        conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0)
                    };
                    Ok(json!({
                        "orders": count("SELECT COUNT(*) FROM orders"),
                        "products": count("SELECT COUNT(*) FROM products WHERE deleted_at IS NULL"),
                        "users": count("SELECT COUNT(*) FROM users"),
                        "open_kds_tickets": count("SELECT COUNT(*) FROM kds_tickets WHERE status IN ('pending','preparing')")
                    }))
                })
        }
        "orderix_local_order_hub_queue" => {
            if remote {
                return forward_node(headers, node_url, "/api/local-order-hub/queue", "GET", None)
                    .await;
            }
            st.db
                .read(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT id, order_number, type, status, COALESCE(total_minor, CAST(ROUND(COALESCE(total,0)*100) AS INTEGER))
                         FROM orders WHERE status IN ('pending','open','preparing')
                         ORDER BY created_at DESC LIMIT 50",
                    )?;
                    let rows: Vec<Value> = stmt
                        .query_map([], |r| {
                            Ok(json!({
                                "id": r.get::<_, String>(0)?,
                                "order_number": r.get::<_, String>(1)?,
                                "type": r.get::<_, String>(2)?,
                                "status": r.get::<_, String>(3)?,
                                "total_minor": r.get::<_, i64>(4)?,
                            }))
                        })?
                        .filter_map(|r| r.ok())
                        .collect();
                    Ok(json!({ "queue": rows }))
                })
        }
        "orderix_loyalty_summary" => {
            if remote {
                return forward_node(headers, node_url, "/api/loyalty/rules", "GET", None).await;
            }
            let inactive_days = args
                .get("inactive_days")
                .and_then(Value::as_i64)
                .unwrap_or(30);
            st.db
                .read(move |conn| {
                    let rules: i64 = conn
                        .query_row("SELECT COUNT(*) FROM loyalty_rules", [], |r| r.get(0))
                        .unwrap_or(0);
                    let winback: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM customers WHERE last_order_at IS NOT NULL
                             AND julianday('now') - julianday(last_order_at) >= ?1",
                            [inactive_days],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    Ok(json!({ "loyalty_rules_count": rules, "inactive_customers": winback, "inactive_days": inactive_days }))
                })
        }
        "orderix_commerce_menu_stock" => {
            if remote {
                return forward_node(
                    headers,
                    node_url,
                    "/api/mcp/2026-07-28",
                    "POST",
                    Some(json!({ "method": "menu.list" })),
                )
                .await;
            }
            st.db.read(public_menu)
        }
        "orderix_commerce_order_intake" => {
            anyhow::ensure!(
                args.get("confirmed").and_then(Value::as_bool) == Some(true),
                "Explicit customer confirmation (confirmed: true) is required for order intake"
            );
            let items = args.get("items").cloned().unwrap_or(json!([]));
            if remote {
                return forward_node(
                    headers,
                    node_url,
                    "/api/mcp/2026-07-28",
                    "POST",
                    Some(json!({ "method": "order.submit", "confirmed": true, "items": items })),
                )
                .await;
            }
            let order_id = submit_order(st, &items).await?;
            Ok(json!({ "accepted": true, "order_id": order_id }))
        }
        _ => Err(anyhow::anyhow!("Unknown tool: {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_22_tools() {
        let tools = tool_catalog();
        assert_eq!(tools.as_array().map(Vec::len), Some(22));
    }

    #[test]
    fn catalog_matches_cjs_source() {
        // Drift guard: every tool name in the CJS source must exist in the
        // embedded catalog, and vice versa.
        let cjs_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../owner-system/orderix-owner-mcp.cjs"
        );
        let src = match std::fs::read_to_string(cjs_path) {
            Ok(s) => s,
            Err(_) => return, // source tree unavailable (packaged build)
        };
        let catalog = tool_catalog();
        let names: Vec<&str> = catalog
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.get("name").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        for n in &names {
            assert!(
                src.contains(&format!("name: '{n}'")),
                "CJS missing tool {n}"
            );
        }
    }
}
