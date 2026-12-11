#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use axum::body::Body;
use axum::http::{Request, StatusCode};
use orderix_core::accounting::{allocate_partial_refund_tenders, compute_egypt_compound_tax_minor};
use orderix_core::db::OrderixDb;
use orderix_core::orderix_fiscal::{encode_zatca_tlv_qr_b64, list_expiring_fiscal_documents};
use orderix_core::orderix_print::{
    CashDrawerBrand, apply_training_watermark, cash_drawer_kick_bytes, list_due_print_jobs,
};
use orderix_core::replication::NodeTopologyRole;
use orderix_core::server::{AppState, build_api_router};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

async fn post_json(app: axum::Router, token: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .expect("build post"),
        )
        .await
        .expect("call post");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1_048_576)
        .await
        .expect("read body");
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

async fn get_json(app: axum::Router, token: &str, uri: &str) -> (StatusCode, Value) {
    let resp = app
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("build get"),
        )
        .await
        .expect("call get");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1_048_576)
        .await
        .expect("read body");
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

async fn seed_owner_token(
    db: &OrderixDb,
    jwt_secret: &[u8; 32],
    jti: String,
    session_id: String,
) -> String {
    let now = chrono::Utc::now().timestamp();
    let claims = orderix_core::security::SessionClaims {
        user_id: "e2e-owner".to_string(),
        email: "owner@orderix.local".to_string(),
        role: "owner".to_string(),
        tenant_id: 1,
        jti,
        iat: now,
        exp: now + 3600,
    };
    let token =
        orderix_core::security::sign_session_jwt(jwt_secret, &claims).expect("sign test jwt");
    let token_hash = orderix_core::security::sha256_hex(&token);
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO users (id, name, email, password_hash, role, is_active)
             VALUES ('e2e-owner', 'E2E Owner', 'owner@orderix.local', 'e2e-hash', 'owner', 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO user_sessions (session_id, token_hash, user_id, role, tenant_id, expires_at_ms, created_at_ms)
             VALUES (?1, ?2, 'e2e-owner', 'owner', 1, ?3, ?4)",
            rusqlite::params![session_id, token_hash, (now + 3600) * 1000, now * 1000],
        )?;
        Ok(Value::Null)
    })
    .await
    .expect("seed auth user/session");
    token
}

async fn seed_cashier_token(db: &OrderixDb, jwt_secret: &[u8; 32]) -> String {
    let now = chrono::Utc::now().timestamp();
    let claims = orderix_core::security::SessionClaims {
        user_id: "e2e-cashier".to_string(),
        email: "cashier@orderix.local".to_string(),
        role: "cashier".to_string(),
        tenant_id: 1,
        jti: format!("wave1-cashier-jti-{now}"),
        iat: now,
        exp: now + 3600,
    };
    let token =
        orderix_core::security::sign_session_jwt(jwt_secret, &claims).expect("sign cashier jwt");
    let token_hash = orderix_core::security::sha256_hex(&token);
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO users (id, name, email, password_hash, role, is_active)
             VALUES ('e2e-cashier', 'E2E Cashier', 'cashier@orderix.local', 'e2e-hash', 'cashier', 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO user_sessions (session_id, token_hash, user_id, role, tenant_id, expires_at_ms, created_at_ms)
             VALUES ('wave1-cashier-session', ?1, 'e2e-cashier', 'cashier', 1, ?2, ?3)",
            rusqlite::params![token_hash, (now + 3600) * 1000, now * 1000],
        )?;
        Ok(Value::Null)
    })
    .await
    .expect("seed cashier");
    token
}

#[tokio::test]
async fn wave1_zero_mock_e2e_finance_fiscal_print_refund_z_and_card_replacement() {
    let tmp = TempDir::new().expect("tempdir");
    let db = OrderixDb::open(tmp.path().join("wave1.db"), 4).expect("open db");
    let state = AppState::new(
        db.clone(),
        tmp.path().to_path_buf(),
        NodeTopologyRole::PrimaryHub,
    )
    .expect("AppState");
    let jwt_secret = state.jwt_secret;
    let token = seed_owner_token(
        &db,
        &jwt_secret,
        format!("wave1-test-jti-{}", chrono::Utc::now().timestamp()),
        "wave1-test-session".to_string(),
    )
    .await;
    let cashier_token = seed_cashier_token(&db, &jwt_secret).await;
    let app = build_api_router(state);

    // 1. 3-Minute Onboarding Wizard + 1/30th Overhead Accrual
    let (st, wiz) = post_json(
        app.clone(),
        &token,
        "/api/finance/wizard",
        serde_json::json!({
            "business_type": "cafe",
            "branch_id": "branch-1",
            "actor_id": "owner-1",
            "monthly_rent_minor": 300000,
            "monthly_utilities_minor": 60000,
            "monthly_salaries_minor": 600000,
            "equipment_depreciation_monthly_minor": 90000,
            "opening_cash_minor": 100000,
            "opening_bank_minor": 500000,
            "opening_equipment_minor": 2000000
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wiz["daily_overhead_minor"], 35000);

    let (st, acc) = post_json(
        app.clone(),
        &token,
        "/api/finance/accrue-overhead",
        serde_json::json!({ "branch_id": "branch-1" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(acc["accrued_minor"], 35000);

    // 2. Egypt 12% + 14% compound tax + Split-Tender Checkout
    let (svc, vat, total) = compute_egypt_compound_tax_minor(10_000, 1200, 1400);
    assert_eq!(svc, 1200);
    assert_eq!(vat, 1568);
    assert_eq!(total, 12768);

    let (st, chk) = post_json(
        app.clone(),
        &token,
        "/api/pos/checkout-v6",
        serde_json::json!({
            "order_id": "ORD-W1-1",
            "branch_id": "branch-1",
            "terminal_id": "term-1",
            "shift_id": "shift-w1",
            "cashier_id": "cashier-1",
            "net_subtotal_minor": 10000,
            "tenders": [
                { "tender_type": "INSTAPAY_QR", "amount_minor": 7768, "mdr_fee_minor": 0 },
                { "tender_type": "CASH", "amount_minor": 5000, "mdr_fee_minor": 0 }
            ],
            "bom_deductions": [
                { "item_id": "beans-arabica", "delta_micro": 18000, "unit_cost_minor": 50000, "indirect_cost_minor": 150 }
            ],
            "printer_id": "thermal-80mm",
            "training_mode": false
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "checkout failed: {chk}");
    let orig_doc_uuid = chk["fiscal_doc_uuid"]
        .as_str()
        .expect("doc_uuid")
        .to_string();
    assert_eq!(chk["fiscal_icv"], 1);
    assert!(!chk["tlv_qr_b64"].as_str().unwrap_or("").is_empty());

    // Verify durable print_jobs queued + ZATCA 24h window alert query
    let due_prints = db
        .read(|conn| list_due_print_jobs(conn, i64::MAX, 10).map_err(anyhow::Error::from))
        .expect("due prints");
    assert_eq!(due_prints.len(), 1);
    assert!(!due_prints[0].payload_bytes.is_empty());

    let expiring = db
        .read(|conn| {
            list_expiring_fiscal_documents(
                conn,
                chrono::Utc::now().timestamp_millis(),
                25 * 3600 * 1000,
            )
            .map_err(anyhow::Error::from)
        })
        .expect("expiring fiscal");
    assert_eq!(expiring.len(), 1);

    // 3. Mixed-Tender Partial Refund & Credit Note 381 (reverses non-cash INSTAPAY_QR first)
    let (st, ref_res) = post_json(
        app.clone(),
        &token,
        "/api/pos/partial-refund-v6",
        serde_json::json!({
            "order_id": "ORD-W1-1",
            "branch_id": "branch-1",
            "terminal_id": "term-1",
            "orig_doc_uuid": orig_doc_uuid,
            "refund_amount_minor": 6000,
            "reason_code": "CUSTOMER_CHANGED_MIND",
            "approved_by": "manager-1",
            "bom_disposition": "SPOILED_WASTE"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "refund failed: {ref_res}");
    assert_eq!(ref_res["allocations"][0][0], "INSTAPAY_QR");
    assert_eq!(ref_res["allocations"][0][1], 6000);

    // Also test non-cash -> cash guard directly
    let guard = allocate_partial_refund_tenders(&[("INSTAPAY_QR".into(), 1000)], 1500, false);
    assert!(guard.is_err());

    // 3b. Cashier cannot read expected_cash prior to submitting blind declaration
    let (st, pre_blind) = post_json(
        app.clone(),
        &cashier_token,
        "/api/cash-closures/z-report",
        serde_json::json!({
            "shift_id": "shift-w1",
            "business_date": "2026-12-04",
            "period_start": "2026-12-04 00:00:00",
            "period_end": "2026-12-04 23:59:59",
            "role": "CASHIER"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "pre-blind z-report failed: {pre_blind}");
    assert_eq!(pre_blind["blind_locked"], true);
    assert!(pre_blind["expected_cash"].is_null());
    assert!(pre_blind["expected_cash_minor"].is_null());
    assert!(pre_blind["variance_minor"].is_null());

    // 4. Blind Cash Declaration Z-Report (5000 cash paid, 0 cash refunded -> expected 5000)
    let (st, z_res) = post_json(
        app.clone(),
        &token,
        "/api/pos/blind-z-report",
        serde_json::json!({
            "shift_id": "shift-w1",
            "cashier_id": "cashier-1",
            "business_date": "2026-12-04",
            "declared_cash_minor": 4900,
            "denominations_json": { "50": 0, "20": 2, "10": 0, "9": 1 }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "z-report failed: {z_res}");
    assert_eq!(z_res["expected_cash_minor"], 5000);
    assert_eq!(z_res["variance_minor"], -100);

    // 4b. After blind declaration, cashier sees expected_cash_minor but variance remains hidden
    let (st, post_blind_cashier) = post_json(
        app.clone(),
        &cashier_token,
        "/api/cash-closures/z-report",
        serde_json::json!({
            "shift_id": "shift-w1",
            "business_date": "2026-12-04",
            "period_start": "2026-12-04 00:00:00",
            "period_end": "2026-12-04 23:59:59",
            "role": "CASHIER"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(post_blind_cashier["blind_locked"], false);
    assert_eq!(post_blind_cashier["expected_cash_minor"], 5000);
    assert!(post_blind_cashier["variance_minor"].is_null());

    // 5. Human Pulse & 1-Click CPA Vault
    let (st, pulse) = get_json(app.clone(), &token, "/api/finance/pulse").await;
    assert_eq!(st, StatusCode::OK);
    assert!(pulse["real_cash_now_minor"].as_i64().is_some());

    let (st, vault) = get_json(app.clone(), &token, "/api/finance/cpa-vault").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vault["balanced"], true);
    assert!(
        !vault["sha256_integrity_hash"]
            .as_str()
            .unwrap_or("")
            .is_empty()
    );

    // 6. 5-Layer Card-Machine Replacement
    for layer in [
        "SOFTPOS_NFC",
        "INSTAPAY_QR",
        "WALLET_QR",
        "PAY_LINK",
        "STORED_VALUE",
    ] {
        let (st, qr) = post_json(
            app.clone(),
            &token,
            "/api/payments/qr-intent",
            serde_json::json!({
                "layer": layer,
                "order_id": "ORD-W1-1",
                "amount_minor": 5000,
                "currency": "EGP"
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(!qr["qr_payload"].as_str().unwrap_or("").is_empty());
        if layer == "STORED_VALUE" {
            assert_eq!(qr["offline_capable"], true);
            assert_eq!(qr["mdr_bps"], 0);
        }
    }

    // 7. Hardware helpers: RJ11 drawer kick + ZATCA TLV QR + Training watermark
    assert_eq!(
        cash_drawer_kick_bytes(CashDrawerBrand::Epson),
        &[0x1B, 0x70, 0x00, 0x19, 0xFA]
    );
    assert!(apply_training_watermark("Test", true).contains("TRAINING — NOT FISCAL"));
    assert!(
        !encode_zatca_tlv_qr_b64(
            "OrderiX",
            "300000000000003",
            "2026-12-04T12:00:00Z",
            "127.68",
            "15.68"
        )
        .is_empty()
    );
}

#[tokio::test]
async fn test_thin_client_offline_replay_zero_duplicate_orders() {
    use tower::ServiceExt as _;

    let dir = TempDir::new().unwrap();
    let db = OrderixDb::open(dir.path().join("replay.db"), 4).unwrap();
    let state = AppState::new(
        db.clone(),
        dir.path().to_path_buf(),
        NodeTopologyRole::PrimaryHub,
    )
    .unwrap();
    let jwt_secret = state.jwt_secret;
    let token = seed_owner_token(
        &db,
        &jwt_secret,
        format!("wave1-replay-jti-{}", chrono::Utc::now().timestamp()),
        "wave1-replay-session".to_string(),
    )
    .await;
    let app = build_api_router(state);

    let idem_key = uuid::Uuid::new_v4().to_string();
    let payload = serde_json::json!({
        "order_type": "takeaway",
        "items": [{ "product_id": "prod-1", "product_name": "Espresso", "quantity": 1.0, "unit_price": 45.0 }]
    });

    // 1. First POST /api/orders with UUIDv4 Idempotency-Key
    let req1 = Request::builder()
        .method("POST")
        .uri("/api/orders")
        .header("content-type", "application/json")
        .header("Idempotency-Key", &idem_key)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::CREATED);
    let b1: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(resp1.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();

    // 2. Exact offline replay with same Idempotency-Key must return cached response & create 0 duplicate orders
    let req2 = Request::builder()
        .method("POST")
        .uri("/api/orders")
        .header("content-type", "application/json")
        .header("Idempotency-Key", &idem_key)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::CREATED);
    assert_eq!(
        resp2
            .headers()
            .get("X-Idempotent-Replay")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );
    let b2: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(resp2.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(b1["id"], b2["id"]);

    let order_count: i64 = db
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(
        order_count, 1,
        "offline replay must never create duplicate orders"
    );
}
