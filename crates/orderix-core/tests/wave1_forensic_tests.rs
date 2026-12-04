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

async fn post_json(app: axum::Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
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

async fn get_json(app: axum::Router, uri: &str) -> (StatusCode, Value) {
    let resp = app
        .oneshot(
            Request::builder()
                .uri(uri)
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
    let app = build_api_router(state);

    // 1. 3-Minute Onboarding Wizard + 1/30th Overhead Accrual
    let (st, wiz) = post_json(
        app.clone(),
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

    // 4. Blind Cash Declaration Z-Report (5000 cash paid, 0 cash refunded -> expected 5000)
    let (st, z_res) = post_json(
        app.clone(),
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

    // 5. Human Pulse & 1-Click CPA Vault
    let (st, pulse) = get_json(app.clone(), "/api/finance/pulse").await;
    assert_eq!(st, StatusCode::OK);
    assert!(pulse["real_cash_now_minor"].as_i64().is_some());

    let (st, vault) = get_json(app.clone(), "/api/finance/cpa-vault").await;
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
