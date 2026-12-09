#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use orderix_core::accounting_statutory::{
    build_cpa_vault_zip_bytes, post_intercompany_elimination, reconcile_bank_statement_csv_or_ofx,
    register_fixed_asset, register_ifrs16_lease, run_eas10_monthly_depreciation,
};
use orderix_core::card_replacement::{
    CashlessIntentRequest, CashlessLayer, crc16_ccitt_false, create_and_persist_cashless_intent,
    reconcile_cashless_webhook, settle_closed_loop_wallet_or_tab,
};
use orderix_core::intelligence::{
    execute_owner_bi_genui_query, reconcile_di_decision_ledger, run_all_five_or_solvers,
    validate_genui_card,
};
use orderix_core::messaging_omnichannel::{
    AggregatorWebhookReq, DispatchMsgReq, MessagingDriver, OpenWqPolicy, dispatch_openwq_message,
    ingest_aggregator_order, list_unified_inbox, process_outbox_events_once,
};
use orderix_core::schema::init_schema;
use orderix_core::verticals_fb_retail::{
    compute_and_record_franchise_royalty, create_layaway, create_reservation_and_autoseat,
    generate_retail_barcode_label, list_fefo_expiry_alerts, register_serial_or_rma,
    route_kds_4lane_ticket, start_entertainment_session, stop_and_bill_entertainment_session,
};
use orderix_core::workforce_cctv::{
    complete_sop_checklist, record_attendance_effort, refresh_employee_kpis_okrs,
    run_profit_autopilot_scan, trigger_lms_micro_lesson,
};
use orderix_fiscal::{
    ZatcaUblInvoiceInput, build_zatca_ubl21_xml, encode_zatca_phase2_tlv_qr_b64,
    sign_eta_with_pkcs11_token,
};
use orderix_print::{
    EscPosTransport, PrintError, PrintResult, enqueue_print_job, format_pole_display_2x20,
    normalize_rfid_tap_uid, parse_rs232_scale_reading, process_print_jobs_once,
};
use rusqlite::Connection;
use tempfile::TempDir;

struct FailThenOkTransport {
    fail: bool,
}

impl EscPosTransport for FailThenOkTransport {
    fn send_bytes(&self, _endpoint: &str, _bytes: &[u8]) -> PrintResult<()> {
        if self.fail {
            Err(PrintError::Transport("simulated offline printer".into()))
        } else {
            Ok(())
        }
    }
}

#[test]
fn deep_audit_all_v6_production_engines_end_to_end() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("deep_audit.db");
    let mut conn = Connection::open(&db_path)?;
    init_schema(&conn)?;
    orderix_db::migrations::migrate_to_v6(&mut conn, None)?;

    orderix_core::accounting::seed_eas_coa(&conn)?;
    // Seed realistic orders/products/staff so OR solvers query real SQLite data
    conn.execute_batch(
        "INSERT INTO products (id, name, price_minor, cost_minor, is_active) VALUES
           ('p1', 'Spanish Latte', 8500, 2800, 1),
           ('p2', 'Butter Croissant', 5500, 1800, 1);
         INSERT INTO hr_employee_profiles (id, name, hourly_rate, is_active) VALUES
           ('emp-1', 'Karim', 190.0, 1);
         INSERT INTO orders (id, order_number, user_id, status, total, created_at) VALUES
           ('ord-1', 'ORD-1', 'emp-1', 'completed', 140.0, datetime('now'));
         INSERT INTO tables (id, number, capacity, status) VALUES
           ('t1', 'T1', 4, 'available');",
    )?;

    // 1. EMVCo QR TLV + CRC-16 + Webhook + 0%-MDR Closed Loop
    let intent = create_and_persist_cashless_intent(
        &conn,
        &CashlessIntentRequest {
            layer: CashlessLayer::InstapayQr,
            order_id: "ord-1".into(),
            amount_minor: 14_000,
            currency: "EGP".into(),
            merchant_alias: Some("cafe@instapay".into()),
            customer_id: None,
        },
    )?;
    assert!(intent.qr_payload.starts_with("000201"));
    let payload_body = &intent.qr_payload[..intent.qr_payload.len() - 4];
    let crc_hex = &intent.qr_payload[intent.qr_payload.len() - 4..];
    assert_eq!(
        format!("{:04X}", crc16_ccitt_false(payload_body.as_bytes())),
        crc_hex
    );
    assert!(reconcile_cashless_webhook(
        &conn,
        &intent.intent_id,
        "INSTA-REF-99",
        14_000
    )?);

    conn.execute(
        "INSERT INTO stored_value_accounts (account_id, account_kind, customer_id, balance_minor, credit_limit_minor, updated_at_ms)
         VALUES ('STORED_VALUE:cust-1', 'STORED_VALUE', 'cust-1', 50000, 0, 1)",
        [],
    )?;
    let pay_id = settle_closed_loop_wallet_or_tab(
        &conn,
        "cust-1",
        "STORED_VALUE",
        "ord-1",
        10_000,
        "emp-1",
    )?;
    assert!(!pay_id.is_empty());

    // 2. ZATCA Phase 2 UBL 2.1 XML + ECDSA P-256 + PKCS#11 missing check
    let inv = ZatcaUblInvoiceInput {
        uuid: "11111111-1111-1111-1111-111111111111".into(),
        invoice_number: "INV-1".into(),
        issue_date: "2026-12-05".into(),
        issue_time: "12:00:00".into(),
        currency: "SAR".into(),
        seller_name: "OrderiX KSA".into(),
        vat_reg_no: "300000000000003".into(),
        buyer_name: "Walk-in".into(),
        net_total_minor: 10000,
        vat_total_minor: 1500,
        gross_total_minor: 11500,
        icv: 1,
        prev_hash_b64: "AAAA".into(),
    };
    let xml = build_zatca_ubl21_xml(&inv);
    assert!(xml.contains("reporting:1.0") && xml.contains("<cbc:ID>INV-1</cbc:ID>"));
    let qr_b64 = encode_zatca_phase2_tlv_qr_b64(&inv, "HASHB64", "SIGB64", b"PUBKEY");
    assert!(!qr_b64.is_empty());
    assert!(sign_eta_with_pkcs11_token("/nonexistent/libeTPkcs11.so", "{}").is_err());

    // 3. Print Jobs Retry + Failover + Peripherals
    conn.execute(
        "INSERT INTO printer_routes (printer_id, transport, endpoint, failover_printer_id)
         VALUES ('bar-1', 'TCP9100', '127.0.0.1:19100', 'kitchen-2')",
        [],
    )?;
    enqueue_print_job(&conn, "bar-1", "RECEIPT", b"TEST")?;
    let t0 = chrono::Utc::now().timestamp_millis() + 10_000;
    let fail_tx = FailThenOkTransport { fail: true };
    let st1 = process_print_jobs_once(&conn, &fail_tx, t0, 10)?;
    assert_eq!(st1.failed_requeued, 1);
    let st2 = process_print_jobs_once(&conn, &fail_tx, t0 + 10_000, 10)?;
    assert_eq!(st2.failovers_triggered, 1);
    let ok_tx = FailThenOkTransport { fail: false };
    let st3 = process_print_jobs_once(&conn, &ok_tx, t0 + 20_000, 10)?;
    assert_eq!(st3.printed, 1);
    assert_eq!(
        parse_rs232_scale_reading("ST,GS,+ 1.250 kg"),
        Some(1_250_000)
    );
    assert_eq!(format_pole_display_2x20("TOTAL", "140.00 EGP").len(), 41);
    assert_eq!(
        normalize_rfid_tap_uid("aa:bb:cc:dd").as_deref(),
        Some("AABBCCDD")
    );

    // 4. Statutory CPA Vault (EAS 10, IFRS 16, Bank Match, IC Elimination, ZIP)
    register_fixed_asset(&conn, "Oven", 600_000, 0, 12)?;
    assert_eq!(run_eas10_monthly_depreciation(&conn, "acct-1")?, 50_000);
    let lease = register_ifrs16_lease(&conn, "Mall Co", 100_000, 12, 1200)?;
    assert!(lease.lease_liability_minor > 1_000_000);
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let csv_payload = format!("date,amount,ref\n{today},100.00,WALLET-REF\n");
    let (total_lines, matched_lines) =
        reconcile_bank_statement_csv_or_ofx(&conn, "CSV", &csv_payload)?;
    assert_eq!(total_lines, 1);
    assert_eq!(matched_lines, 1);
    post_intercompany_elimination(&conn, "branch-1", "branch-2", 25_000, "IC adj", "acct-1")?;
    let zip_bytes = build_cpa_vault_zip_bytes(&conn)?;
    assert!(zip_bytes.starts_with(b"PK\x03\x04"));

    // 5. Live OR Solvers + DMN 1.5 + GenUI
    let sols = run_all_five_or_solvers(&conn, "branch-1")?;
    assert_eq!(sols.len(), 5);
    reconcile_di_decision_ledger(&conn, 1, "OWNER_APPROVED", 12_000, "owner-1")?;
    let cards = execute_owner_bi_genui_query(&conn, "branch-1")?;
    assert!(cards.iter().all(validate_genui_card));

    // 6. OpenWQ Outbox Drainer + Unified Inbox + Aggregator
    dispatch_openwq_message(
        &conn,
        &DispatchMsgReq {
            customer_id: "cust-1".into(),
            body: "Order ready".into(),
            is_transactional: true,
            driver: MessagingDriver::BaileysV7,
        },
        &OpenWqPolicy {
            hourly_cap: 30,
            whatsapp_connected: true,
            failover_channel: MessagingDriver::LocalSmsGw,
        },
    )?;
    assert_eq!(process_outbox_events_once(&conn, i64::MAX / 2, 10)?, 1);
    assert_eq!(list_unified_inbox(&conn, 10)?.len(), 1);
    let (accepted, status) = ingest_aggregator_order(
        &conn,
        &AggregatorWebhookReq {
            ext_order_id: "TLB-1".into(),
            platform: "TALABAT".into(),
            branch_id: "branch-1".into(),
            item_id: "beans".into(),
            gross_minor: 20_000,
            commission_minor: 3_000,
        },
    )?;
    assert!(accepted && status == "ACCEPTED");

    // 7. Workforce, LMS, KPIs, Attendance, Profit Autopilot
    complete_sop_checklist(&conn, "CASHIER", "OPEN", &["Count Float".into()], "emp-1")?;
    trigger_lms_micro_lesson(&conn, "emp-1", "VOID_ABUSE", 95)?;
    let kpi = refresh_employee_kpis_okrs(&conn, "emp-1", "2026-12")?;
    assert_eq!(kpi.orders_handled, 1);
    record_attendance_effort(&conn, "emp-1", "branch-1", "CLOCK_IN", 98)?;
    assert!(!run_profit_autopilot_scan(&conn)?.is_empty());

    // 8. Verticals: Entertainment, 4-Lane KDS, Reservations, Retail 3D/EAN-13, Layaways, FEFO, Serial/RMA, Franchise
    let sid = start_entertainment_session(&conn, "PS5-1", "T1", 200)?;
    assert!(
        stop_and_bill_entertainment_session(
            &conn,
            &sid,
            chrono::Utc::now().timestamp_millis() + 120_000
        )? >= 400
    );
    assert_eq!(
        route_kds_4lane_ticket("SHISHA", "HOLD", "Mint")["lane"],
        "SHISHA"
    );
    let (_rid, seated) = create_reservation_and_autoseat(&conn, "Ali", "+201012345678", 2)?;
    assert_eq!(seated.as_deref(), Some("t1"));
    let lbl = generate_retail_barcode_label("TEE", "L", "BLK", "CTN", 35_000);
    assert_eq!(lbl["ean13"].as_str().map(|s| s.len()), Some(13));
    create_layaway(&conn, "cust-1", 50_000, 10_000)?;
    let _ = list_fefo_expiry_alerts(&conn, 30)?;
    register_serial_or_rma(&conn, "IMEI-12345", "p1", Some("cust-1"), 365, "ACTIVE")?;
    assert_eq!(
        compute_and_record_franchise_royalty(&conn, "branch-1", "2026-12", 1_000_000, 500)?,
        50_000
    );

    Ok(())
}
