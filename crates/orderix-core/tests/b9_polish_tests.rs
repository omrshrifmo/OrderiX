#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use orderix_core::intelligence::{
    SolverConfig, load_solver_config, reconcile_di_decision_ledger, run_all_five_or_solvers,
    upsert_solver_config,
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
fn test_b9_di_outcomes_and_solver_config() {
    let conn = setup_db();

    // 1. Run solvers to seed di_decision_ledger
    let solvers = run_all_five_or_solvers(&conn, "branch-1").expect("run solvers");
    assert_eq!(solvers.len(), 5);
    let ledger_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM di_decision_ledger", [], |r| r.get(0))
        .unwrap();

    // 2. Reconcile writes 7d & 30d outcomes to di_decision_outcomes without duplicating di_decision_ledger
    reconcile_di_decision_ledger(&conn, 1, "OWNER_APPROVED", 19_500, "owner-1")
        .expect("reconcile outcomes");
    let ledger_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM di_decision_ledger", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        ledger_before, ledger_after,
        "must not duplicate di_decision_ledger"
    );

    let outcomes_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM di_decision_outcomes WHERE decision_id = 1 AND counterfactual_minor IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(outcomes_count, 2, "must write 7d and 30d outcome rows");

    let (live_7d, live_30d): (i64, i64) = conn
        .query_row(
            "SELECT live_realized_7d_minor, live_realized_30d_minor FROM v_di_ledger_live WHERE decision_id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(live_7d, 19_500);
    assert_eq!(live_30d, 19_500);

    // 3. Per-SKU/branch solver config with defaults fallback
    let def_cfg = load_solver_config(&conn, "branch-1", Some("SKU-1"));
    assert_eq!(def_cfg.moq, 12);
    assert_eq!(def_cfg.case_pack, 6);
    assert_eq!(def_cfg.driver_capacity, 4);
    assert_eq!(def_cfg.sla_window_min, 30);

    upsert_solver_config(
        &conn,
        &SolverConfig {
            branch_id: "branch-1".to_string(),
            sku_id: "*".to_string(),
            moq: 24,
            case_pack: 12,
            price_endings: vec![99, 95],
            driver_capacity: 6,
            sla_window_min: 45,
        },
    )
    .expect("upsert branch config");

    let custom_cfg = load_solver_config(&conn, "branch-1", Some("SKU-1"));
    assert_eq!(custom_cfg.moq, 24);
    assert_eq!(custom_cfg.case_pack, 12);
    assert_eq!(custom_cfg.price_endings, vec![99, 95]);
    assert_eq!(custom_cfg.driver_capacity, 6);
    assert_eq!(custom_cfg.sla_window_min, 45);
}
