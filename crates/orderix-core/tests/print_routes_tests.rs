#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::io::Read;
use std::net::TcpListener;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use orderix_core::db::OrderixDb;
use orderix_core::replication::NodeTopologyRole;
use orderix_core::security::{SessionClaims, sha256_hex, sign_session_jwt};
use orderix_core::server::{AppState, build_api_router};
use serde_json::{Value, json};
use tempfile::tempdir;
use tower::ServiceExt;

async fn setup_test_app() -> (tempfile::TempDir, OrderixDb, axum::Router, String) {
    let dir = tempdir().unwrap();
    let db = OrderixDb::open(dir.path().join("print-test.db"), 4).unwrap();
    let state = AppState::new(
        db.clone(),
        dir.path().to_path_buf(),
        NodeTopologyRole::PrimaryHub,
    )
    .unwrap();
    let jwt_secret = state.jwt_secret;
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO users (id, name, email, password_hash, role, is_active)
             VALUES ('e2e-owner', 'E2E Owner', 'owner@orderix.local', 'e2e-hash', 'owner', 1)",
            [],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let jti = format!("print-test-jti-{now}");
    let claims = SessionClaims {
        user_id: "e2e-owner".to_string(),
        email: "owner@orderix.local".to_string(),
        role: "owner".to_string(),
        tenant_id: 1,
        jti: jti.clone(),
        iat: now,
        exp: now + 3600,
    };
    let token = sign_session_jwt(&jwt_secret, &claims).unwrap();
    let token_hash = sha256_hex(&token);
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO user_sessions (session_id, token_hash, user_id, role, tenant_id, expires_at_ms, created_at_ms)
             VALUES ('print-test-session', ?1, 'e2e-owner', 'owner', 1, ?2, ?3)",
            rusqlite::params![token_hash, (now + 3600) * 1000, now * 1000],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();
    let app = build_api_router(state);
    (dir, db, app, token)
}

async fn post_json_auth(
    app: &axum::Router,
    token: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let json_val: Value = serde_json::from_slice(&bytes).unwrap();
    (status, json_val)
}

#[tokio::test]
async fn test_print_bill_and_kot_no_printer_returns_printed_false() {
    let (_dir, _db, app, token) = setup_test_app().await;

    let (status, body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-bill",
        json!({ "text": "Hello" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["printed"], Value::Bool(false));
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["reason"], "no_printer_configured");

    let (kot_status, kot_body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-kot",
        json!({ "orderId": "o1" }),
    )
    .await;
    assert_eq!(kot_status, StatusCode::BAD_REQUEST);
    assert_eq!(kot_body["printed"], Value::Bool(false));
    assert_eq!(kot_body["reason"], "no_printer_configured");
}

#[tokio::test]
async fn test_print_bill_tcp_mock_listener_success_and_arabic_cp864() {
    let (_dir, db, app, token) = setup_test_app().await;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let mut buf = Vec::new();
        let _ = sock.read_to_end(&mut buf);
        buf
    });

    db.write(move |conn| {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('language', 'ar'), ('business_name', 'مقهى أوردركس')",
            [],
        )?;
        conn.execute(
            "INSERT INTO printers (id, name, role, transport, address, paper_width_mm, raster_mode, is_active)
             VALUES ('p-tcp', 'Receipt TCP', 'receipt', 'tcp', ?1, 80, 0, 1)",
            [addr.to_string()],
        )?;
        conn.execute(
            "INSERT INTO orders (id, order_number, type, status, subtotal, discount_amount, tax_amount, total)
             VALUES ('ord-1', 'ORD-1001', 'dine_in', 'completed', 100.0, 0.0, 14.0, 114.0)",
            [],
        )?;
        conn.execute(
            "INSERT INTO order_items (order_id, product_id, product_name, quantity, unit_price, subtotal, total, status)
             VALUES ('ord-1', 'prod-1', 'سبانش لاتيه', 2, 50.0, 100.0, 100.0, 'pending')",
            [],
        )?;
        conn.execute(
            "INSERT INTO bills (id, bill_number, order_id, subtotal, discount_amount, tax_amount, total, payment_method)
             VALUES ('bill-1', 'B-1001', 'ord-1', 100.0, 0.0, 14.0, 114.0, 'cash')",
            [],
        )?;
        Ok(json!({}))
    })
    .await
    .unwrap();

    let (status, body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-bill",
        json!({
            "billId": "bill-1",
            "codepage": "cp864",
            "raster": false
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "response body: {body}");
    let received = handle.join().unwrap();
    assert_eq!(body["printed"], Value::Bool(true));
    assert_eq!(body["ok"], Value::Bool(true));
    assert!(received.starts_with(b"\x1b\x40"));
    assert!(received.windows(3).any(|w| w == [0x1b, 0x74, 0x1c]));
    assert!(received.ends_with(b"\n\n\x1d\x56\x41\x03"));
    // Must never send raw UTF-8 Arabic bytes to CP864 printer
    let utf8_arabic = "شاورما".as_bytes();
    assert!(
        !received
            .windows(utf8_arabic.len())
            .any(|w| w == utf8_arabic)
    );
}

#[tokio::test]
async fn test_print_bill_and_kot_unreachable_tcp_returns_printed_false() {
    let (_dir, db, app, token) = setup_test_app().await;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_addr = listener.local_addr().unwrap();
    drop(listener);

    db.write(move |conn| {
        conn.execute(
            "INSERT INTO printers (id, name, role, transport, address, paper_width_mm, raster_mode, is_active)
             VALUES ('p-dead', 'Dead TCP', 'receipt', 'tcp', ?1, 80, 1, 1)",
            [dead_addr.to_string()],
        )?;
        conn.execute(
            "INSERT INTO orders (id, order_number, type, status, subtotal, discount_amount, tax_amount, total)
             VALUES ('ord-2', 'ORD-1002', 'takeaway', 'open', 50.0, 0.0, 0.0, 50.0)",
            [],
        )?;
        conn.execute(
            "INSERT INTO order_items (order_id, product_id, product_name, quantity, unit_price, subtotal, total, status)
             VALUES ('ord-2', 'prod-2', 'Espresso', 1, 50.0, 50.0, 50.0, 'pending')",
            [],
        )?;
        Ok(json!({}))
    })
    .await
    .unwrap();

    let (bill_status, bill_body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-bill",
        json!({ "orderId": "ord-2" }),
    )
    .await;
    assert_eq!(bill_status, StatusCode::BAD_GATEWAY);
    assert_eq!(bill_body["printed"], Value::Bool(false));
    assert_eq!(bill_body["ok"], Value::Bool(false));
    assert!(bill_body["error"].as_str().is_some_and(|s| !s.is_empty()));

    let (kot_status, kot_body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-kot",
        json!({ "orderId": "ord-2" }),
    )
    .await;
    assert_eq!(kot_status, StatusCode::BAD_GATEWAY);
    assert_eq!(kot_body["printed"], Value::Bool(false));
    assert_eq!(kot_body["ok"], Value::Bool(false));
    assert!(kot_body["error"].as_str().is_some_and(|s| !s.is_empty()));
}

#[tokio::test]
async fn test_print_kot_usb_device_and_disabled_setting() {
    let (dir, db, app, token) = setup_test_app().await;
    let usb_mock = dir.path().join("usb-lp0.bin");
    std::fs::write(&usb_mock, b"").unwrap();
    let usb_path = usb_mock.to_string_lossy().to_string();

    db.write(move |conn| {
        conn.execute(
            "INSERT INTO printers (id, name, role, transport, address, paper_width_mm, raster_mode, is_active)
             VALUES ('p-usb', 'USB Kitchen', 'kitchen', 'usb', ?1, 80, 1, 1)",
            [usb_path],
        )?;
        conn.execute(
            "INSERT INTO orders (id, order_number, type, status, subtotal, discount_amount, tax_amount, total)
             VALUES ('ord-3', 'ORD-1003', 'dine_in', 'open', 80.0, 0.0, 0.0, 80.0)",
            [],
        )?;
        conn.execute(
            "INSERT INTO order_items (order_id, product_id, product_name, quantity, unit_price, subtotal, total, status, special_instructions)
             VALUES ('ord-3', 'prod-3', 'كابتشينو', 2, 40.0, 80.0, 80.0, 'pending', 'بدون سكر')",
            [],
        )?;
        Ok(json!({}))
    })
    .await
    .unwrap();

    let (status, body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-kot",
        json!({ "orderId": "ord-3", "stationName": "Hot Bar" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["printed"], Value::Bool(true));
    let written = std::fs::read(&usb_mock).unwrap();
    assert!(written.starts_with(b"\x1b\x40\x1d\x76\x30"));
    assert!(written.len() > 1000);

    // Disable KOT printing -> 403 printed: false
    db.write(move |conn| {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('kot_printing_enabled', 'false')",
            [],
        )?;
        Ok(json!({}))
    })
    .await
    .unwrap();
    let (dis_status, dis_body) = post_json_auth(
        &app,
        &token,
        "/api/printers/print-kot",
        json!({ "orderId": "ord-3" }),
    )
    .await;
    assert_eq!(dis_status, StatusCode::FORBIDDEN);
    assert_eq!(dis_body["printed"], Value::Bool(false));
    assert_eq!(dis_body["reason"], "kot_disabled");
}
