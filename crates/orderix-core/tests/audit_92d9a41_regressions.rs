#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use rusqlite::Connection;

fn setup_base_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "
        CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE shifts (id TEXT PRIMARY KEY, status TEXT NOT NULL, opened_at TEXT NOT NULL);
        CREATE TABLE outbox_events (
            event_uuid TEXT PRIMARY KEY,
            channel TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_retry_ms INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE stored_value_accounts (
            account_id TEXT PRIMARY KEY,
            account_kind TEXT NOT NULL,
            customer_id TEXT NOT NULL,
            balance_minor INTEGER NOT NULL,
            credit_limit_minor INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE cashless_intents (
            intent_id TEXT PRIMARY KEY,
            order_id TEXT NOT NULL,
            layer TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            currency TEXT NOT NULL,
            qr_payload TEXT NOT NULL,
            payment_url TEXT,
            status TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE payments (
            payment_uuid TEXT PRIMARY KEY,
            order_id TEXT NOT NULL,
            shift_id TEXT NOT NULL,
            tender_type TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            mdr_fee_minor INTEGER NOT NULL,
            external_ref TEXT,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE journal_entries (
            je_id INTEGER PRIMARY KEY AUTOINCREMENT,
            je_uuid TEXT,
            entry_id TEXT,
            branch_id TEXT NOT NULL,
            entry_date TEXT NOT NULL,
            fiscal_period TEXT NOT NULL DEFAULT '',
            source_type TEXT NOT NULL,
            source_id TEXT NOT NULL,
            memo TEXT NOT NULL,
            created_by TEXT NOT NULL,
            entry_hash TEXT NOT NULL,
            prev_hash TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE journal_lines (
            line_id INTEGER PRIMARY KEY AUTOINCREMENT,
            je_id INTEGER,
            entry_id TEXT,
            account_id TEXT,
            account_code TEXT,
            debit_minor INTEGER NOT NULL,
            credit_minor INTEGER NOT NULL,
            partner_id TEXT,
            party_ref TEXT
        );
        CREATE TABLE fiscal_periods (
            period_code TEXT PRIMARY KEY,
            status TEXT NOT NULL
        );
        CREATE TABLE lease_contracts (
            lease_id TEXT PRIMARY KEY,
            lessor_name TEXT NOT NULL,
            monthly_payment_minor INTEGER NOT NULL,
            remaining_months INTEGER NOT NULL,
            discount_rate_bps INTEGER NOT NULL,
            rou_asset_minor INTEGER NOT NULL,
            lease_liability_minor INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE TABLE bank_statement_lines (
            line_id TEXT PRIMARY KEY,
            source_format TEXT NOT NULL,
            tx_date TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            reference TEXT NOT NULL,
            matched_payment_id TEXT,
            matched_status TEXT NOT NULL
        );
        CREATE TABLE orders (
            id TEXT PRIMARY KEY,
            status TEXT NOT NULL,
            total REAL NOT NULL,
            created_at TEXT,
            updated_at TEXT
        );
        CREATE TABLE payment_reversals (id TEXT PRIMARY KEY);
        CREATE TABLE kds_tickets (id TEXT PRIMARY KEY, status TEXT NOT NULL, station TEXT);
        CREATE TABLE ba_value_streams (
            branch_id TEXT NOT NULL,
            stream_name TEXT NOT NULL,
            hour_bucket TEXT NOT NULL,
            p50_sec INTEGER NOT NULL,
            p95_sec INTEGER NOT NULL,
            bottleneck_node TEXT NOT NULL
        );
        CREATE TABLE ba_capability_scores (
            branch_id TEXT NOT NULL,
            capability TEXT NOT NULL,
            health_score INTEGER NOT NULL,
            top_leak_minor INTEGER NOT NULL,
            computed_at_ms INTEGER NOT NULL
        );
        ",
    )
    .unwrap();
    conn
}

#[test]
fn test_outbox_never_fakes_sent_when_unconfigured() {
    let conn = setup_base_db();
    // Ensure env vars are unset for this test
    unsafe {
        std::env::remove_var("ORDERIX_WA_BRIDGE_URL");
        std::env::remove_var("ORDERIX_SMS_GATEWAY_URL");
        std::env::remove_var("ORDERIX_SMS_SERIAL_DEV");
        std::env::remove_var("ORDERIX_SMTP_HOST");
    }

    conn.execute(
        "INSERT INTO outbox_events (event_uuid, channel, payload_json, status, attempts, next_retry_ms, created_at_ms)
         VALUES ('ev-wa', 'openwq_wa', '{\"to\":\"+201234567890\"}', 'PENDING', 0, 0, 1000),
                ('ev-sms', 'sms_gw', '{\"phone\":\"+201234567890\",\"body\":\"hi\"}', 'PENDING', 0, 0, 1001),
                ('ev-smtp', 'smtp', '{\"to\":\"a@b.com\",\"body\":\"hi\"}', 'PENDING', 0, 0, 1002)",
        [],
    )
    .unwrap();

    let processed =
        orderix_core::messaging_omnichannel::process_outbox_events_once(&conn, 2000, 10).unwrap();
    assert_eq!(processed, 3);

    for id in ["ev-wa", "ev-sms", "ev-smtp"] {
        let status: String = conn
            .query_row(
                "SELECT status FROM outbox_events WHERE event_uuid = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            status, "FAILED",
            "unconfigured {id} must not be marked SENT"
        );
    }
}

#[test]
fn test_closed_loop_settlement_rolls_back_on_gl_failure_and_uses_settings() {
    let conn = setup_base_db();
    conn.execute(
        "INSERT INTO stored_value_accounts (account_id, account_kind, customer_id, balance_minor, credit_limit_minor, updated_at_ms)
         VALUES ('sv-cust-1', 'STORED_VALUE', 'cust-1', 10000, 0, 1000)",
        [],
    )
    .unwrap();
    // Drop journal_entries to force GL failure
    conn.execute("DROP TABLE journal_entries", []).unwrap();

    let res = orderix_core::card_replacement::settle_closed_loop_wallet_or_tab(
        &conn,
        "ord-1",
        "cust-1",
        "STORED_VALUE",
        2500,
        "cashier-1",
    );
    assert!(res.is_err(), "GL failure must propagate, not be swallowed");

    // Wallet balance must remain 10000 and 0 payments inserted
    let bal: i64 = conn
        .query_row(
            "SELECT balance_minor FROM stored_value_accounts WHERE account_id = 'sv-cust-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bal, 10000);
    let pay_cnt: i64 = conn
        .query_row("SELECT COUNT(*) FROM payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pay_cnt, 0);
}

#[test]
fn test_ifrs16_posts_gl_and_bank_recon_dedups_identical_amounts() {
    let conn = setup_base_db();
    let lease = orderix_core::accounting_statutory::register_ifrs16_lease(
        &conn,
        "Zamalek Properties",
        100_000,
        12,
        600,
    )
    .unwrap();
    let init_journals: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM journal_entries WHERE source_type = 'IFRS16_INIT' AND source_id = ?1",
            [&lease.lease_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(init_journals, 1);

    let (interest, amort) = orderix_core::accounting_statutory::run_ifrs16_monthly_schedule(
        &conn,
        &lease.lease_id,
        "acc-1",
    )
    .unwrap();
    assert!(interest > 0 && amort > 0);

    // Two identical-amount payments on 2026-12-05
    let ts = chrono::NaiveDate::from_ymd_opt(2026, 12, 5)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    conn.execute(
        "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, mdr_fee_minor, external_ref, created_at_ms)
         VALUES ('p1', 'o1', 's1', 'CARD', 5000, 0, NULL, ?1),
                ('p2', 'o2', 's1', 'CARD', 5000, 0, NULL, ?1)",
        [ts],
    )
    .unwrap();

    let csv = "date,amount,ref\n2026-12-05,50.00,REF1\n2026-12-05,50.00,REF2\n";
    let (total, matched) =
        orderix_core::accounting_statutory::reconcile_bank_statement_csv_or_ofx(&conn, "CSV", csv)
            .unwrap();
    assert_eq!(total, 2);
    assert_eq!(matched, 2);

    let distinct_matched: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT matched_payment_id) FROM bank_statement_lines WHERE matched_payment_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        distinct_matched, 2,
        "identical amounts must never double-match the same payment"
    );
}

#[test]
fn test_bizarch_snapshot_uses_real_timings_not_hardcoded_95() {
    let conn = setup_base_db();
    orderix_core::intelligence::run_bizarch_snapshot(&conn, "branch-1").unwrap();
    let (p50, p95, bottleneck): (i64, i64, String) = conn
        .query_row(
            "SELECT p50_sec, p95_sec, bottleneck_node FROM ba_value_streams WHERE branch_id = 'branch-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(p50, 0);
    assert_eq!(p95, 0);
    assert_eq!(bottleneck, "NONE");
}
