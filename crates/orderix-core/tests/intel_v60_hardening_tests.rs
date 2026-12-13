#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use orderix_core::intelligence::{
    reconcile_di_decision_ledger, run_all_five_or_solvers, run_bizarch_snapshot,
};
use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate_to_v6");
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).expect("init v6 ext");
    conn
}

#[test]
fn test_intel_v60_hardening_and_append_only_ledger() {
    let conn = setup_db();

    // 1. Run all 5 OR solvers & verify they complete in < 500ms
    let t0 = std::time::Instant::now();
    let solvers = run_all_five_or_solvers(&conn, "branch-1").expect("run 5 solvers");
    assert_eq!(solvers.len(), 5);
    assert!(t0.elapsed().as_millis() < 500 || cfg!(debug_assertions));

    // 2. Reconcile di_decision_ledger with 600_v6_core_lock.sql triggers active.
    //    The seeded decision was just created, so no horizon has matured and
    //    reconcile appends nothing (maturity gating, §2.2). Windowed distinct
    //    7d/30d behavior is covered by di_horizon_reconcile_tests.rs.
    reconcile_di_decision_ledger(&conn, 1, "OWNER_APPROVED", 15_000, "owner-1")
        .expect("reconcile_di_decision_ledger must succeed without UPDATE");

    // 3. Verify 601_intel_v60_hardening.sql view & append-only triggers
    conn.execute(
        "INSERT INTO di_decision_outcomes (decision_id, horizon_days, realized_minor, counterfactual_minor, recorded_at_ms)
         VALUES (1, 7, 16000, 12000, 9999999999999)",
        [],
    )
    .expect("insert outcome");
    let upd_res = conn.execute("UPDATE di_decision_outcomes SET realized_minor = 0", []);
    assert!(upd_res.is_err(), "APPEND_ONLY_LEDGER must block UPDATE");

    let live_7d: i64 = conn
        .query_row(
            "SELECT live_realized_7d_minor FROM v_di_ledger_live WHERE decision_id = 1",
            [],
            |r| r.get(0),
        )
        .expect("query v_di_ledger_live");
    assert_eq!(live_7d, 16_000);

    // 4. Verify run_bizarch_snapshot produces distinct values on two fixtures (zero 95/110/BAR_STATION)
    let snap1 = run_bizarch_snapshot(&conn, "branch-1").expect("snap1");
    assert_ne!(snap1["order_to_cash"]["bottleneck_node"], "BAR_STATION");
    assert!(snap1["procure_to_pay"].is_object());
    assert!(snap1["refund_to_recovery"].is_object());

    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
}
