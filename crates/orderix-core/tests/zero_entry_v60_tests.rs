#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use orderix_core::accounting_statutory::{
    compute_eas24_deferred_tax, export_ksa_wps_sif, generate_egypt_form41_wht,
    generate_egypt_vat_return, lock_fiscal_period, post_balanced_journal, post_reversing_entry,
    record_shareholder_equity_entry, run_eas13_fx_revaluation, run_mena_statutory_payroll,
};
use orderix_core::accounting_zero_entry::{
    close_shift_blind_cash_count, confirm_and_post_supplier_receipt,
    ingest_supplier_receipt_payload, run_daily_overhead_accrual,
};
use orderix_core::intelligence::{compute_budget_vs_actual_and_flash, compute_runway_whatif};
use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate_to_v6");
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).expect("init v6 ext");
    conn
}

#[test]
fn test_zero_entry_finance_egypt_tax_equity_payroll() {
    let conn = setup_db();

    // 1. Recurring overhead 1/30th accrual
    conn.execute(
        "INSERT INTO recurring_overheads (overhead_id, name, category, monthly_amount_minor, created_at_ms)
         VALUES ('OVH-RENT', 'Store Rent', 'RENT', 300000, 1700000000000)",
        [],
    )
    .expect("insert overhead");
    let ovh = run_daily_overhead_accrual(&conn, "2026-12-06").expect("run accrual");
    assert_eq!(ovh.accrued_count, 1);
    assert_eq!(ovh.total_accrued_minor, 10_000);

    // 2. Blind cash close with Over/Short GL posting
    let blind = close_shift_blind_cash_count(&conn, "SH-1", "cashier-1", 95_000, 100_000, "{}")
        .expect("blind close");
    assert_eq!(blind.variance_minor, -5_000);
    assert!(blind.journal_entry_id.is_some());

    // 3. Supplier receipt inbox + confirm & post
    let rcpt_id = ingest_supplier_receipt_payload(
        &conn,
        "WHATSAPP_OCR",
        "Cairo Roasters",
        Some("100-200-300"),
        114_000,
        14_000,
        1_000,
        "{}",
    )
    .expect("ingest receipt");
    let je_id = confirm_and_post_supplier_receipt(&conn, &rcpt_id, "2010").expect("post receipt");
    let rev_id = post_reversing_entry(&conn, &je_id).expect("reverse entry");
    assert!(rev_id.starts_with("JE-REV-"));

    // 4. Egypt Tax Pack & Hard Period Lock
    lock_fiscal_period(&conn, "2026-11", "owner-1", Some("Month closed")).expect("lock period");
    let vat = generate_egypt_vat_return(&conn, "2026-12").expect("egypt vat");
    assert_eq!(vat["form"], "EGYPT_VAT_MONTHLY");
    let f41 = generate_egypt_form41_wht(&conn, "2026-Q4").expect("form41");
    assert_eq!(f41["form"], "EGYPT_FORM_41_WHT");
    let eas24 = compute_eas24_deferred_tax(&conn).expect("eas24");
    assert_eq!(eas24["standard"], "EAS_24");
    let eas13 = run_eas13_fx_revaluation(&conn, "USD", 5050, 4950, 100_000).expect("eas13");
    assert_eq!(eas13["fx_diff_minor"], 1000);

    // 5. Shareholder Equity & MENA Payroll
    let eq_id = record_shareholder_equity_entry(
        &conn,
        "SH-OWNER-1",
        "Omar",
        6000,
        "CAPITAL_INJECTION",
        5_000_000,
        Some("2026-12"),
    )
    .expect("equity");
    assert!(eq_id.starts_with("EQ-"));

    conn.execute(
        "INSERT INTO hr_employee_profiles (id, name, role, salary_base_minor, employee_advances, is_active)
         VALUES ('EMP-1', 'Ahmed', 'BARISTA', 1000000, 50000, 1)",
        [],
    )
    .expect("insert employee");
    let pay = run_mena_statutory_payroll(&conn, "2026-12", "EG").expect("payroll");
    assert_eq!(pay["total_gross_minor"], 1_000_000);
    assert_eq!(pay["total_social_ins_minor"], 110_000);

    // 6. Promotions checkout evaluator & blind stocktake
    conn.execute(
        "INSERT INTO promotions (promo_id, name, promo_type, discount_bps, start_hour, end_hour, active, created_at_ms)
         VALUES ('PROMO-HH', 'Happy Hour', 'HAPPY_HOUR', 2000, 14, 17, 1, 1700000000000)",
        [],
    )
    .expect("insert promo");
    let disc =
        orderix_core::accounting_zero_entry::evaluate_checkout_promotions(&conn, 10_000, 2, 15)
            .expect("eval promo");
    assert_eq!(disc, 2_000);

    let var_micro = orderix_core::accounting_zero_entry::reconcile_blind_stocktake(
        &conn,
        "ITEM-BEANS",
        9_500_000,
        10_000_000,
        "bom-mgr-1",
    )
    .expect("blind stocktake");
    assert_eq!(var_micro, -500_000);

    // 7. Lazy Hotel PMS Connector (FIAS / Oracle OHIP)
    let pms_off = orderix_core::hotel_pms::HotelPmsConfig {
        enabled: false,
        protocol: "FIAS".to_string(),
        endpoint: "tcp://127.0.0.1:5000".to_string(),
    };
    assert!(orderix_core::hotel_pms::post_room_charge_folio(&pms_off, "302", 25_000).is_err());
    let pms_on = orderix_core::hotel_pms::HotelPmsConfig {
        enabled: true,
        protocol: "ORACLE_OHIP".to_string(),
        endpoint: "https://ohip.local".to_string(),
    };
    let folio = orderix_core::hotel_pms::post_room_charge_folio(&pms_on, "302", 25_000)
        .expect("post room charge");
    assert_eq!(folio.status, "POSTED_TO_FOLIO");
}

#[test]
fn test_sprint_b_statutory_payroll_wps_period_lock_budget_and_runway() {
    let conn = setup_db();

    // 1. Seed cash & budget target & overhead
    post_balanced_journal(
        &conn,
        "OPENING",
        "INIT-1",
        "Opening Cash",
        &[("1010", 5_000_000, 0), ("3100", 0, 5_000_000)],
    )
    .expect("opening cash");
    conn.execute(
        "INSERT INTO recurring_overheads (overhead_id, name, category, monthly_amount_minor, created_at_ms)
         VALUES ('OVH-1', 'Store Rent', 'RENT', 1_200_000, 1700000000000)",
        [],
    )
    .expect("insert overhead");
    let current_period = chrono::Utc::now().format("%Y-%m").to_string();
    conn.execute(
        "INSERT INTO budget_targets (budget_id, period_label, metric_key, target_minor, created_at_ms)
         VALUES ('BDG-1', ?1, 'REVENUE', 2_000_000, 1700000000000)",
        [&current_period],
    )
    .expect("insert budget");

    // 2. Statutory Payroll (Egypt NOSI + progressive tax & KSA GOSI + WPS SIF/CSV)
    conn.execute(
        "INSERT INTO hr_employee_profiles (id, name, role, salary_base_minor, employee_advances, is_active)
         VALUES ('EMP-SA-1', 'Fahad', 'MANAGER', 1_000_000, 0, 1)",
        [],
    )
    .expect("insert sa emp");
    let sa_pay = run_mena_statutory_payroll(&conn, &current_period, "SA").expect("sa payroll");
    conn.execute(
        "INSERT INTO employee_ibans (employee_id, iban, bank_code, account_holder_name, verified)
         VALUES ('EMP-SA-1', 'SA0180000000000000000123', 'RJHI', 'Fahad', 1)",
        [],
    )
    .expect("insert sa iban");
    assert_eq!(sa_pay["total_gross_minor"], 1_000_000);
    assert_eq!(sa_pay["total_social_ins_minor"], 97_500);
    assert_eq!(sa_pay["total_employer_social_ins_minor"], 117_500);
    assert_eq!(sa_pay["total_income_tax_minor"], 0);
    assert!(sa_pay["journal_entry_id"].as_str().is_some());

    let wps = export_ksa_wps_sif(&conn, &current_period, "RJHI", true).expect("wps export");
    assert_eq!(wps["format"], "SIF_CSV");
    assert_eq!(wps["employee_count"], 1);
    assert!(
        wps["sif_csv"]
            .as_str()
            .unwrap()
            .contains("Employee_ID,Employee_Name")
    );
    assert!(wps["sif_csv"].as_str().unwrap().contains("Fahad"));
    assert!(wps["journal_entry_id"].as_str().is_some());

    // Verify GL is strictly balanced across all entries
    let (dr_sum, cr_sum): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(debit_minor), 0), COALESCE(SUM(credit_minor), 0) FROM journal_lines",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("gl sums");
    assert_eq!(dr_sum, cr_sum);
    assert!(dr_sum > 0);

    // 3. Budget vs Actual & 13-week Cash Runway What-If
    let flash = compute_budget_vs_actual_and_flash(&conn, &current_period).expect("flash");
    assert_eq!(flash["budget_target_minor"], 2_000_000);
    assert!(flash["rows"].as_array().unwrap().len() >= 4);

    let runway = compute_runway_whatif(&conn, -2000, 1000).expect("runway");
    assert_eq!(runway["projection_13_weeks"].as_array().unwrap().len(), 13);
    assert!(runway["runway_weeks"].as_i64().unwrap() > 0);

    // 4. Hard fiscal period lock rejects subsequent postings in the locked period
    lock_fiscal_period(&conn, &current_period, "owner-1", Some("Month-end closed"))
        .expect("lock current period");
    let locked_err = post_balanced_journal(
        &conn,
        "MANUAL",
        "TEST-LOCK",
        "Should fail",
        &[("1010", 1000, 0), ("4101", 0, 1000)],
    );
    assert!(locked_err.is_err(), "posting into locked period must fail");
}
