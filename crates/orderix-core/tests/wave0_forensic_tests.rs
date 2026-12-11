#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::time::Instant;

use ed25519_dalek::{Signer, SigningKey};
use orderix_core::backup::{verify_and_restore_encrypted_backup, write_encrypted_usb_mirror};
use orderix_core::importers::{ImporterSource, execute_competitor_import};
use orderix_core::license::{OrxLicV6Payload, sign_orxlic_v6, verify_orxlic_v6};
use orderix_core::orderix_abi::{OrxModCapabilities, OrxModManifest};
use orderix_core::orderix_db::{
    RamTier, configure_connection_pragmas, emit_event, list_recent_events, migrate_to_v6,
    rollback_from_snapshot,
};
use orderix_core::orderix_fiscal::{
    FiscalAuthority, IssueFiscalRequest, issue_terminal_fiscal_document,
};
use orderix_core::schema::init_schema;
use orderix_core::sentinel::{UpdateChannel, build_scrubbed_telemetry, search_settings};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

fn test_signing_key(seed_byte: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed_byte; 32])
}

#[test]
fn wave0_v5_to_v6_migration_snapshot_append_only_and_rollback() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("orderix.db");
    let backup_dir = tmp.path().join("backups");

    // 1. Create a v5.0.0 database with real rows
    let mut conn = Connection::open(&db_path).expect("open v5 db");
    init_schema(&conn).expect("init v5 schema");
    conn.execute(
        "INSERT INTO categories (id, name, sort_order) VALUES ('cat-1', 'Coffee', 1)",
        [],
    )
    .expect("insert category");
    conn.execute(
        "INSERT INTO products (id, category_id, name, price_minor, cost_minor) VALUES ('prod-1', 'cat-1', 'Espresso', 4500, 1200)",
        [],
    )
    .expect("insert product");
    conn.execute(
        "INSERT INTO cash_closures (id, closure_type, business_date, period_start, period_end, total_sales)
         VALUES ('z-1', 'full_z', '2026-12-04', '2026-12-04T00:00:00Z', '2026-12-04T23:59:59Z', 4500.0)",
        [],
    )
    .expect("insert cash closure");

    // 2. Migrate 500 -> 600 with VACUUM INTO pre-upgrade snapshot
    configure_connection_pragmas(&conn, false, RamTier::Tier2Full).expect("pragmas");
    let report = migrate_to_v6(&mut conn, Some(&backup_dir)).expect("migrate_to_v6");
    assert_eq!(
        report.to_version,
        orderix_core::orderix_db::LATEST_SCHEMA_VERSION
    );
    assert_eq!(report.integrity_check, "ok");
    let snap_path = report.snapshot_path.expect("snapshot created");
    assert!(snap_path.exists());

    // 3. Verify 100% row-count parity
    let prod_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))
        .expect("count products");
    assert_eq!(prod_count, 1);

    // 4. Verify append-only trigger enforcement on payments
    conn.execute(
        "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, created_at_ms)
         VALUES ('p-1', 'o-1', 's-1', 'CASH', 4500, 1700000000000)",
        [],
    )
    .expect("insert payment");
    let update_err = conn
        .execute(
            "UPDATE payments SET amount_minor = 9999 WHERE payment_uuid = 'p-1'",
            [],
        )
        .expect_err("append-only update must abort");
    assert!(update_err.to_string().contains("APPEND_ONLY_LEDGER"));

    // 5. Verify 1-click rollback restores pre-v6 snapshot cleanly
    drop(conn);
    let check = rollback_from_snapshot(&snap_path, &db_path).expect("rollback");
    assert_eq!(check, "ok");
    let restored = Connection::open(&db_path).expect("reopen restored");
    let uv: i64 = restored
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version");
    assert_eq!(uv, 500);
}

#[test]
fn wave0_cross_module_event_bus_fiscal_and_credit_note_381() {
    let tmp = TempDir::new().expect("tempdir");
    let mut conn = Connection::open(tmp.path().join("pos.db")).expect("open");
    migrate_to_v6(&mut conn, None).expect("migrate");

    // Balanced COA + GL + Payment + Inventory + Fiscal + KPI + Event Bus
    conn.execute(
        "INSERT INTO accounts (account_id, name_en, name_ar, human_label_en, human_label_ar, account_type)
         VALUES ('1101', 'Cash', 'نقدية', 'Cash on Hand', 'الكاش', 'ASSET'),
                ('4101', 'Sales', 'مبيعات', 'Daily Sales', 'المبيعات', 'REVENUE')",
        [],
    )
    .expect("insert accounts");

    let ev = emit_event(
        &conn,
        "order.paid",
        "ORDER",
        "ord-100",
        "branch-1",
        "term-1",
        &serde_json::json!({"total_minor": 10000}),
    )
    .expect("emit event");
    assert_eq!(ev.event_type, "order.paid");
    assert_eq!(list_recent_events(&conn, 10).expect("list").len(), 1);

    conn.execute(
        "INSERT INTO inventory_ledger (item_id, branch_id, station_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
         VALUES ('beans-1', 'branch-1', 'BAR', -18000, 500, 'POS_BOM', 'ord-100', 1700000001000)",
        [],
    )
    .expect("insert inventory_ledger");

    conn.execute(
        "INSERT INTO journal_entries (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, created_by, created_at_ms, prev_hash, entry_hash)
         VALUES ('je-1', 'branch-1', '2026-12-04', '2026-12', 'POS_SALE', 'ord-100', 'cashier-1', 1700000001000, '0', 'h1')",
        [],
    )
    .expect("insert je");
    conn.execute(
        "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (1, '1101', 10000, 0), (1, '4101', 0, 10000)",
        [],
    )
    .expect("insert jl");

    let doc = issue_terminal_fiscal_document(
        &conn,
        &IssueFiscalRequest {
            terminal_id: "term-1",
            authority: FiscalAuthority::EgyptEta,
            doc_type: "RECEIPT_V12",
            order_id: "ord-100",
            orig_doc_uuid: None,
            payload_blob: "{}",
            tlv_qr_b64: "QRB64",
            now_ms: 1700000002000,
        },
    )
    .expect("issue receipt");
    assert_eq!(doc.icv, 1);

    // Clock-drift protection blocks backward RTC jump
    let drift_err = issue_terminal_fiscal_document(
        &conn,
        &IssueFiscalRequest {
            terminal_id: "term-1",
            authority: FiscalAuthority::EgyptEta,
            doc_type: "RECEIPT_V12",
            order_id: "ord-101",
            orig_doc_uuid: None,
            payload_blob: "{}",
            tlv_qr_b64: "QRB64",
            now_ms: 1700000001000,
        },
    )
    .expect_err("clock drift must block");
    assert!(drift_err.to_string().contains("clock drift"));

    // Credit Note 381 requires orig_doc_uuid
    let cn_err = issue_terminal_fiscal_document(
        &conn,
        &IssueFiscalRequest {
            terminal_id: "term-1",
            authority: FiscalAuthority::EgyptEta,
            doc_type: "381_CREDIT_NOTE",
            order_id: "ord-100",
            orig_doc_uuid: None,
            payload_blob: "{}",
            tlv_qr_b64: "QRB64",
            now_ms: 1700000003000,
        },
    )
    .expect_err("missing orig_doc_uuid");
    assert!(cn_err.to_string().contains("orig_doc_uuid"));

    let cn_ok = issue_terminal_fiscal_document(
        &conn,
        &IssueFiscalRequest {
            terminal_id: "term-1",
            authority: FiscalAuthority::EgyptEta,
            doc_type: "381_CREDIT_NOTE",
            order_id: "ord-100",
            orig_doc_uuid: Some(&doc.doc_uuid),
            payload_blob: "{}",
            tlv_qr_b64: "QRB64",
            now_ms: 1700000003000,
        },
    )
    .expect("credit note 381");
    assert_eq!(cn_ok.icv, 2);
}

#[test]
fn wave0_importers_orxlic_abi_and_100k_bench_and_backup_restore() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("shop.db");
    let mut conn = Connection::open(&db_path).expect("open");
    init_schema(&conn).expect("init_schema");
    migrate_to_v6(&mut conn, None).expect("migrate_to_v6");

    // 1. Importers (Foodics + UTF-8 BOM Arabic numerals)
    let bom_csv = "\u{feff}name,name_ar,sku,category,price,cost,stock\nLatte,لاتيه,LAT-1,Coffee,٥٥٫٥٠,١٥٫٠٠,100\n";
    let report = execute_competitor_import(&mut conn, ImporterSource::Foodics, bom_csv, false)
        .expect("import foodics");
    assert_eq!(report.valid_rows, 1);
    assert_eq!(report.preview[0].price_minor, 5550);

    // 2. Ed25519 .orxlic v6.0.0 keygen + verify
    let sk = test_signing_key(7);
    let vk = sk.verifying_key();
    let payload = OrxLicV6Payload {
        schema_version: "6.0.0".to_string(),
        hwid: "HWID-TEST-01".to_string(),
        edition: "enterprise".to_string(),
        verticals: vec!["orderiX".to_string()],
        modules: vec!["orx-bizarch".to_string()],
        max_branches: 2,
        max_terminals: 8,
        expires_at_ms: None,
        offline_grace_days: 30,
        issued_at_ms: 1700000000000,
    };
    let token = sign_orxlic_v6(&payload, &sk).expect("sign orxlic");
    let verified = verify_orxlic_v6(&token, "HWID-TEST-01", &vk, 1700000005000).expect("verify");
    assert_eq!(verified.max_terminals, 8);
    assert!(verify_orxlic_v6(&token, "WRONG-HWID", &vk, 1700000005000).is_err());

    // 3. ix-abi v1 manifest signature check
    let wasm_bytes = b"\0asm\x01\0\0\0";
    let wasm_sha = hex::encode(Sha256::digest(wasm_bytes));
    let canonical = format!("1.0.0|orx-bizarch|6.0.0|mod_bizarch_|{wasm_sha}");
    let sig = hex::encode(sk.sign(canonical.as_bytes()).to_bytes());
    let manifest = OrxModManifest {
        schema_version: "1.0.0".to_string(),
        ix_abi: "1.0.0".to_string(),
        module_id: "orx-bizarch".to_string(),
        vertical: "core".to_string(),
        version: "6.0.0".to_string(),
        runtime: "wasm32-wasip2".to_string(),
        ram_ceiling_mb: 2,
        cpu_fuel_limit: 50_000_000,
        epoch_timeout_ms: 500,
        table_prefix: "mod_bizarch_".to_string(),
        subscriptions: vec!["order.paid".to_string()],
        capabilities: OrxModCapabilities {
            db_read_views: vec!["v_shift_closures".to_string()],
            db_write_prefix: "mod_bizarch_".to_string(),
            network_outbound: false,
            fs_access: "none".to_string(),
        },
        ed25519_signature: sig,
    };
    manifest
        .verify_signature(wasm_bytes, &vk)
        .expect("valid ix-abi manifest");

    // 4. 100k-order scan benchmark (< 50 ms)
    let tx = conn.transaction().expect("tx");
    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO orders (id, order_number, shift_id, business_date, status, total)
                 VALUES (?1, ?2, ?3, '2026-12-04', 'completed', 50.0)",
            )
            .expect("prep");
        for i in 0..100_000 {
            stmt.execute(rusqlite::params![
                format!("ord-b-{i}"),
                format!("#{:05}", i),
                format!("shift-{}", i % 100)
            ])
            .expect("insert bench order");
        }
    }
    tx.commit().expect("commit 100k");
    let _: i64 = conn
        .query_row("SELECT COUNT(*) FROM orders LIMIT 1", [], |r| r.get(0))
        .expect("warm");
    let t0 = Instant::now();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM orders WHERE shift_id = 'shift-42' AND business_date = '2026-12-04'",
            [],
            |r| r.get(0),
        )
        .expect("scan 100k");
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(count, 1_000);
    assert!(
        elapsed_ms < 50,
        "100k-order scan took {elapsed_ms}ms (>= 50ms)"
    );

    // 5. AES-256-GCM backup + restore to second VM path
    drop(conn);
    let bak_dir = tmp.path().join("usb-backups");
    let (bak_file, _) =
        write_encrypted_usb_mirror(&db_path, &bak_dir, "StrongPass!2026").expect("backup");
    let manifest_file = std::path::PathBuf::from(format!("{}.manifest.json", bak_file.display()));
    let vm2_db = tmp.path().join("vm2_restored.db");
    verify_and_restore_encrypted_backup(&bak_file, &manifest_file, "StrongPass!2026", &vm2_db)
        .expect("restore");
    let vm2_conn = Connection::open(&vm2_db).expect("open vm2");
    let vm2_count: i64 = vm2_conn
        .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
        .expect("vm2 orders");
    assert_eq!(vm2_count, 100_000);

    // 6. Settings search & telemetry scrubbing
    assert!(!search_settings("refund").is_empty());
    let tel = build_scrubbed_telemetry(UpdateChannel::Stable, "print_err", "E_TIMEOUT", "escpos");
    assert_eq!(tel.app_version, env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn wave0_runtime_startup_lite_pos_and_event_bus_wiring() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use orderix_core::db::OrderixDb;
    use orderix_core::replication::NodeTopologyRole;
    use orderix_core::server::{AppState, build_api_router};
    use tower::ServiceExt;

    let tmp = TempDir::new().expect("tempdir");
    let db = OrderixDb::open(tmp.path().join("runtime.db"), 4).expect("OrderixDb::open");

    // 1. Verify OrderixDb::open ran 501..600 migrations automatically
    let uv: i64 = db
        .read(|conn| Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?))
        .expect("read user_version");
    assert_eq!(uv, orderix_core::orderix_db::LATEST_SCHEMA_VERSION);

    // Seed an open order
    db.write(|conn| {
        conn.execute(
            "INSERT INTO orders (id, order_number, shift_id, business_date, status, total)
             VALUES ('ord-rt-1', '#001', 'shift-1', '2026-12-04', 'open', 75.0)",
            [],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .expect("seed order");

    let state = AppState::new(
        db.clone(),
        tmp.path().to_path_buf(),
        NodeTopologyRole::PrimaryHub,
    )
    .expect("AppState");
    let jwt_secret = state.jwt_secret;
    let db_token = {
        let now = chrono::Utc::now().timestamp();
        let claims = orderix_core::security::SessionClaims {
            user_id: "e2e-owner".to_string(),
            email: "owner@orderix.local".to_string(),
            role: "owner".to_string(),
            tenant_id: 1,
            jti: format!("wave0-test-jti-{now}"),
            iat: now,
            exp: now + 3600,
        };
        let token =
            orderix_core::security::sign_session_jwt(&jwt_secret, &claims).expect("sign test jwt");
        let token_hash = orderix_core::security::sha256_hex(&token);
        db.write(move |conn| {
            conn.execute(
                "INSERT INTO users (id, name, email, password_hash, role, is_active)
                 VALUES ('e2e-owner', 'E2E Owner', 'owner@orderix.local', 'e2e-hash', 'owner', 1)",
                [],
            )?;
            conn.execute(
                "INSERT INTO user_sessions (session_id, token_hash, user_id, role, tenant_id, expires_at_ms, created_at_ms)
                 VALUES ('wave0-test-session', ?1, 'e2e-owner', 'owner', 1, ?2, ?3)",
                rusqlite::params![token_hash, (now + 3600) * 1000, now * 1000],
            )?;
            Ok(serde_json::json!({}))
        })
        .await
        .expect("seed auth user/session");
        token
    };
    let app = build_api_router(state);

    // 2. Verify /lite is < 50 KB (51,200 bytes) ES5 POS
    let lite_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/lite")
                .body(Body::empty())
                .expect("build /lite"),
        )
        .await
        .expect("call /lite");
    assert_eq!(lite_resp.status(), StatusCode::OK);
    let lite_bytes = axum::body::to_bytes(lite_resp.into_body(), 100_000)
        .await
        .expect("read /lite");
    assert!(
        lite_bytes.len() < 51_200,
        "/lite exceeded 50KB: {} bytes",
        lite_bytes.len()
    );
    let lite_html = String::from_utf8_lossy(&lite_bytes);
    assert!(lite_html.contains("OrderiX Lite POS"));

    // 3. Verify POST /api/orders/ord-rt-1/settle emits order.paid into event_bus_log
    let settle_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/orders/ord-rt-1/settle")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {db_token}"))
                .body(Body::from(
                    r#"{"paid_amount":75.0,"payment_method":"cash","shift_id":"shift-1"}"#,
                ))
                .expect("build settle"),
        )
        .await
        .expect("call settle");
    assert_eq!(settle_resp.status(), StatusCode::OK);

    let ev_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/event-bus/recent")
                .header("authorization", format!("Bearer {db_token}"))
                .body(Body::empty())
                .expect("build events"),
        )
        .await
        .expect("call events");
    assert_eq!(ev_resp.status(), StatusCode::OK);
    let ev_bytes = axum::body::to_bytes(ev_resp.into_body(), 65_536)
        .await
        .expect("read events");
    let ev_json: serde_json::Value = serde_json::from_slice(&ev_bytes).expect("parse events");
    let events = ev_json["events"].as_array().expect("events array");
    assert!(
        events
            .iter()
            .any(|e| e["event_type"] == "order.paid" && e["aggregate_id"] == "ord-rt-1"),
        "expected order.paid event in event_bus_log"
    );
}
