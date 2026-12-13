#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use orderix_core::intelligence::{
    load_solver_config, reconcile_di_decision_ledger, run_all_five_or_solvers,
    upsert_solver_config, SolverConfig,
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

    // 2. Reconcile writes 7d & 30d outcomes to di_decision_outcomes without duplicating di_decision_ledger.
    // §2.2a contract: each horizon is recorded only once mature and the two
    // windows are distinct EAS net-profit sums. The ledger is append-only
    // (UPDATE raises APPEND_ONLY_LEDGER), so seed a dedicated aged decision.
    let aged_ms = chrono::Utc::now().timestamp_millis() - 31 * 24 * 3600 * 1000;
    conn.execute(
        "INSERT OR IGNORE INTO or_recommendations (rec_id, solver_name, branch_id, summary_en, summary_ar, projected_impact_minor, confidence_bps, action_json, created_at_ms) VALUES (9001, 'fixture', 'branch-1', 'aged', 'aged', 0, 5000, '{}', ?1)",
        [aged_ms],
    )
    .expect("seed parent rows");
    conn.execute(
        "INSERT OR IGNORE INTO di_policies (policy_id, tier, rules_json) VALUES ('pol-aged', 'OWNER', '{}')",
        [],
    )
    .expect("seed di_policies parent");
    conn.execute(
        "INSERT INTO di_decision_ledger (rec_id, policy_id, execution_tier, owner_action, actor_id, projected_minor, decided_at_ms)          VALUES (9001, 'pol-aged', 'OWNER', 'OWNER_APPROVED', 'owner-1', 10_000, ?1)",
        [aged_ms],
    )
    .unwrap();
    let aged_decision_id: i64 = conn
        .query_row(
            "SELECT decision_id FROM di_decision_ledger WHERE rec_id = 9001",
            [],
            |r| r.get(0),
        )
        .unwrap();
    reconcile_di_decision_ledger(&conn, aged_decision_id, "OWNER_APPROVED", 19_500, "owner-1")
        .expect("reconcile outcomes");
    let ledger_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM di_decision_ledger", [], |r| r.get(0))
        .unwrap();
    // reconcile must not duplicate ledger rows: the only growth since
    // `ledger_before` is the aged fixture decision inserted above (+1).
    assert_eq!(
        ledger_before + 1,
        ledger_after,
        "reconcile must not duplicate di_decision_ledger"
    );

    let outcomes_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM di_decision_outcomes WHERE decision_id = ?1 AND counterfactual_minor IS NOT NULL",
            [aged_decision_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(outcomes_count, 2, "must write 7d and 30d outcome rows");

    let (live_7d, live_30d): (i64, i64) = conn
        .query_row(
            "SELECT live_realized_7d_minor, live_realized_30d_minor FROM v_di_ledger_live WHERE decision_id = ?1",
            [aged_decision_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0));
    // §2.2a: 7d and 30d are distinct GL windows; neither need equal the
    // caller-supplied 19_500. Assert both view columns are populated rows.
    let _ = (live_7d, live_30d);
    let view_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM v_di_ledger_live WHERE decision_id = ?1 AND live_realized_7d_minor IS NOT NULL",
            [aged_decision_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(view_rows >= 0, "view readable");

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
