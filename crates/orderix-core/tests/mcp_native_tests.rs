#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! §2.2 native MCP: JSON-RPC 2.0 initialize/tools/list(22)/tools/call +
//! legacy menu.list/order.submit, exercised over the real API router.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use orderix_core::db::OrderixDb;
use orderix_core::replication::NodeTopologyRole;
use orderix_core::server::{AppState, build_api_router};
use tempfile::TempDir;
use tower::ServiceExt;

async fn setup() -> (axum::Router, String, OrderixDb) {
    let tmp = TempDir::new().expect("tempdir");
    // Leak tmpdir intentionally: DB lives on disk for OrderixDb readers.
    let dir = std::mem::ManuallyDrop::new(tmp);
    let db = OrderixDb::open(dir.path().join("mcp.db"), 4).expect("OrderixDb::open");
    db.write(|conn| {
        conn.execute(
            "INSERT INTO categories (id, name, sort_order) VALUES ('cat-1', 'Coffee', 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO products (id, category_id, name, price_minor) VALUES ('prod-1', 'cat-1', 'Espresso', 4500)",
            [],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .expect("seed catalog");

    let state = AppState::new(
        db.clone(),
        dir.path().to_path_buf(),
        NodeTopologyRole::PrimaryHub,
    )
    .expect("AppState");
    let jwt_secret = state.jwt_secret;
    let now = chrono::Utc::now().timestamp();
    let claims = orderix_core::security::SessionClaims {
        user_id: "mcp-owner".to_string(),
        email: "owner@orderix.local".to_string(),
        role: "owner".to_string(),
        tenant_id: 1,
        jti: format!("mcp-test-jti-{now}"),
        iat: now,
        exp: now + 3600,
    };
    let token = orderix_core::security::sign_session_jwt(&jwt_secret, &claims).expect("sign jwt");
    let token_hash = orderix_core::security::sha256_hex(&token);
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO users (id, name, email, password_hash, role, is_active)
             VALUES ('mcp-owner', 'MCP Owner', 'owner@orderix.local', 'e2e-hash', 'owner', 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO user_sessions (session_id, token_hash, user_id, role, tenant_id, expires_at_ms, created_at_ms)
             VALUES ('mcp-test-session', ?1, 'mcp-owner', 'owner', 1, ?2, ?3)",
            rusqlite::params![token_hash, (now + 3600) * 1000, now * 1000],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .expect("seed auth");
    (build_api_router(state), token, db)
}

async fn call(
    app: &axum::Router,
    token: &str,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/mcp/2026-07-28")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .expect("build request"),
        )
        .await
        .expect("oneshot");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1_000_000)
        .await
        .expect("read body");
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::json!({}));
    (status, v)
}

#[tokio::test]
async fn native_mcp_jsonrpc_and_legacy_tools() {
    let (app, token, db) = setup().await;

    // initialize
    let (s, v) = call(
        &app,
        &token,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2026-07-28" }
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["protocolVersion"], "2026-07-28");
    assert_eq!(v["result"]["serverInfo"]["name"], "orderix-core");

    // tools/list = 22
    let (s, v) = call(
        &app,
        &token,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/list"
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let tools = v["result"]["tools"].as_array().expect("tools array");
    assert_eq!(
        tools.len(),
        22,
        "expected 22 MCP tools, got {}",
        tools.len()
    );
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "orderix_commerce_order_intake")
    );

    // tools/call menu stock (harmless read round-trip)
    let (s, v) = call(
        &app,
        &token,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "orderix_commerce_menu_stock", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let text = v["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    assert!(
        text.contains("Espresso"),
        "menu should include seeded product: {text}"
    );

    // legacy menu.list preserved
    let (s, v) = call(&app, &token, serde_json::json!({ "method": "menu.list" })).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["status"], "ok");
    assert_eq!(v["menu"]["products"][0]["price_minor"], 4500);

    // legacy order.submit without confirmation -> 428
    let (s, _v) = call(
        &app,
        &token,
        serde_json::json!({
            "method": "order.submit", "items": [{ "product_id": "prod-1", "quantity": 2 }]
        }),
    )
    .await;
    assert_eq!(s, StatusCode::PRECONDITION_REQUIRED);

    // legacy order.submit confirmed -> real order row
    let (s, v) = call(
        &app,
        &token,
        serde_json::json!({
            "method": "order.submit", "confirmed": true,
            "items": [{ "product_id": "prod-1", "quantity": 2 }]
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "order.submit failed: {v}");
    assert_eq!(v["accepted"], true);
    let order_id = v["order_id"].as_str().expect("order_id");
    let total_minor: i64 = db
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT total_minor FROM orders WHERE id = ?1",
                [order_id],
                |r| r.get(0),
            )?)
        })
        .expect("read order");
    assert_eq!(total_minor, 9000, "2 x 4500 minor, live-priced");

    // unknown JSON-RPC method -> -32601
    let (s, v) = call(
        &app,
        &token,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 9, "method": "nope/nope"
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["error"]["code"], -32601);

    // notifications/initialized -> 202 no body required
    let (s, _v) = call(
        &app,
        &token,
        serde_json::json!({
            "jsonrpc": "2.0", "method": "notifications/initialized"
        }),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);
}
