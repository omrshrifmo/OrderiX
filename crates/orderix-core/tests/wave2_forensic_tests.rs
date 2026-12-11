#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use axum::body::Body;
use axum::http::{Request, StatusCode};
use orderix_core::db::OrderixDb;
use orderix_core::intelligence::{SafeGenUiCard, evaluate_data_readiness, validate_genui_card};
use orderix_core::replication::NodeTopologyRole;
use orderix_core::server::{AppState, build_api_router};
use orderix_core::verticals_fb_retail::{
    MenuQuadrant, StationTransferReq, classify_menu_engineering, transfer_station_stock,
};
use orderix_core::workforce_cctv::{
    compute_egypt_statutory_payroll, compute_gcc_eosb_minor, is_role_authorized_for_route,
    purge_expired_cctv_links,
};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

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

#[tokio::test]
async fn wave2_intelligence_verticals_payroll_cctv_and_rbac_matrix() {
    let tmp = TempDir::new().expect("tempdir");
    let db = OrderixDb::open(tmp.path().join("wave2.db"), 4).expect("open db");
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
        format!("wave2-test-jti-{}", chrono::Utc::now().timestamp()),
        "wave2-test-session".to_string(),
    )
    .await;
    let app = build_api_router(state);

    // 1. Cold-start data readiness gate (<14 days -> solver_eligible = 0)
    db.write(|conn| {
        assert!(!evaluate_data_readiness(conn, "LATTE", true, true, 5)?);
        assert!(evaluate_data_readiness(conn, "LATTE", true, true, 15)?);
        Ok(Value::Null)
    })
    .await
    .expect("data readiness");

    // 2. Run all 5 OR solvers + bizarch + 14-day Shadow Mode di_decision_ledger
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/intel/run")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(r#"{"branch_id":"branch-1"}"#))
                .expect("build intel/run"),
        )
        .await
        .expect("call intel/run");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1_048_576)
            .await
            .expect("read body"),
    )
    .expect("json");
    let recs = body["recommendations"].as_array().expect("recs");
    assert_eq!(recs.len(), 5);
    for r in recs {
        assert!(r["solve_ms"].as_u64().unwrap_or(999) < 500);
    }

    // Verify immutable di_decision_ledger has 5 SHADOW_LOGGED rows
    let dl_count: i64 = db
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM di_decision_ledger WHERE owner_action = 'SHADOW_LOGGED'",
                [],
                |r| r.get(0),
            )?)
        })
        .expect("count di_decision_ledger");
    assert_eq!(dl_count, 5);

    // 3. Safe GenUI closed catalog validation
    assert!(validate_genui_card(&SafeGenUiCard {
        component: "MetricTile".to_string(),
        title: "True Net Profit".to_string(),
        props: serde_json::json!({ "value_minor": 45000 }),
    }));
    assert!(!validate_genui_card(&SafeGenUiCard {
        component: "RawHtmlScript".to_string(),
        title: "XSS".to_string(),
        props: serde_json::json!({}),
    }));

    // 4. Kasavana-Smith Menu Engineering + 3-Way Match + Station Transfer
    let matrix = classify_menu_engineering(&[
        ("1".into(), "Latte".into(), 200, 3500),
        ("2".into(), "Tea".into(), 300, 1000),
        ("3".into(), "Wagyu".into(), 20, 9000),
        ("4".into(), "Soda".into(), 10, 500),
    ]);
    assert_eq!(matrix[0].quadrant, MenuQuadrant::Star);
    assert_eq!(matrix[3].quadrant, MenuQuadrant::Dog);

    let match_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/supply/three-way-match")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(
                    r#"{"po_id":"PO-1","item_id":"beans","branch_id":"branch-1","po_qty_micro":10000000,"grn_qty_micro":10000000,"bill_qty_micro":10000000,"po_unit_cost_minor":40000,"bill_unit_cost_minor":40000,"landed_cost_minor":2000}"#,
                ))
                .expect("build 3way"),
        )
        .await
        .expect("call 3way");
    assert_eq!(match_resp.status(), StatusCode::OK);

    db.write(|conn| {
        transfer_station_stock(
            conn,
            &StationTransferReq {
                item_id: "beans",
                branch_id: "branch-1",
                from_station: "STORE",
                to_station: "BAR",
                qty_micro: 2_000_000,
                unit_cost_minor: 40_000,
                transfer_id: "TRF-1",
            },
        )?;
        Ok(Value::Null)
    })
    .await
    .expect("station transfer");

    // 5. Egypt NOSI/Tax & GCC EOSB statutory payroll vectors
    let eg = compute_egypt_statutory_payroll(1_000_000); // 10,000 EGP
    assert_eq!(eg.nosi_employee_minor, 110_000);
    assert_eq!(eg.nosi_employer_minor, 187_500);
    assert!(eg.net_pay_minor < eg.gross_monthly_minor);

    let eosb = compute_gcc_eosb_minor(1_000_000, 60_000); // 6.0 years -> 2.5 + 1.0 = 3.5 months
    assert_eq!(eosb, 3_500_000);

    // 6. Tier 0/1 CCTV event-only link + PDPL purge
    let cctv_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/cctv/event")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(
                    r#"{"camera_id":"cam-pos-1","event_kind":"DRAWER_NO_SALE","pos_entity_type":"DRAWER","pos_entity_id":"drw-1","rtsp_bookmark":"rtsp://192.168.1.50:554/ch1?t=1700000000","retention_days":7}"#,
                ))
                .expect("build cctv"),
        )
        .await
        .expect("call cctv");
    assert_eq!(cctv_resp.status(), StatusCode::OK);

    let purged = db
        .write(|conn| Ok(serde_json::json!(purge_expired_cctv_links(conn, i64::MAX)?)))
        .await
        .expect("purge cctv");
    assert_eq!(purged, 1);

    // 7. Route-Permission RBAC Matrix enforcement
    assert!(is_role_authorized_for_route("BOM_MANAGER", "/api/bom"));
    assert!(!is_role_authorized_for_route("CASHIER", "/api/bom"));
    assert!(is_role_authorized_for_route(
        "ACCOUNTANT",
        "/api/accounting"
    ));
    assert!(!is_role_authorized_for_route("CASHIER", "/api/admin"));
    assert!(is_role_authorized_for_route("OWNER", "/api/admin"));
}
