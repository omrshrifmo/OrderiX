#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! §2.2 regression: reconcile_di_decision_ledger must compute DISTINCT
//! 7d/30d realized EAS P&L from the GL window after each decision, must
//! never record a horizon before it matures, and must be idempotent.
use orderix_core::intelligence::reconcile_di_decision_ledger;
use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate_to_v6");
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).expect("init v6 ext");
    conn
}

fn ms_days_ago(days: i64) -> i64 {
    chrono::Utc::now().timestamp_millis() - days * 24 * 3600 * 1000
}

fn date_days_ago(days: i64) -> String {
    (chrono::Utc::now().date_naive() - chrono::Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

/// Balanced revenue journal on a given date: Dr 1101 / Cr 4101.
fn post_revenue(conn: &Connection, date: &str, amount_minor: i64, tag: &str) {
    for (id, name, ty) in [
        ("1101", "Cash", "ASSET"),
        ("4101", "Revenue", "REVENUE"),
        ("5101", "COGS", "EXPENSE"),
        ("6101", "Overhead", "EXPENSE"),
    ] {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (account_id, name_en, name_ar, human_label_en, human_label_ar, account_type)
             VALUES (?1, ?2, ?2, ?2, ?2, ?3)",
            rusqlite::params![id, name, ty],
        )
        .expect("seed account");
    }
    conn.execute(
        "INSERT INTO journal_entries (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, memo, created_by, created_at_ms, prev_hash, entry_hash)
         VALUES (?1, 'branch-1', ?2, substr(?2,1,7), 'TEST', ?3, 'horizon fixture', 'test', 0, 'GENESIS', ?1)",
        rusqlite::params![format!("je-{tag}"), date, tag],
    )
    .expect("insert je");
    let je_id: i64 = conn
        .query_row(
            "SELECT je_id FROM journal_entries WHERE je_uuid = ?1",
            [format!("je-{tag}")],
            |r| r.get(0),
        )
        .expect("je id");
    conn.execute(
        "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (?1, '1101', ?2, 0)",
        rusqlite::params![je_id, amount_minor],
    )
    .expect("debit line");
    conn.execute(
        "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (?1, '4101', 0, ?2)",
        rusqlite::params![je_id, amount_minor],
    )
    .expect("credit line");
}

fn insert_decision(conn: &Connection, decided_at_ms: i64, projected_minor: i64) -> i64 {
    // FK parents (or_recommendations, di_policies) — seeded once per DB.
    conn.execute(
        "INSERT OR IGNORE INTO or_recommendations (rec_id, solver_name, branch_id, summary_en, summary_ar, projected_impact_minor, confidence_bps, action_json, created_at_ms)
         VALUES (1, 'test-solver', 'branch-1', 'en', 'ar', 0, 9000, '{}', 0)",
        [],
    )
    .expect("seed rec");
    conn.execute(
        "INSERT OR IGNORE INTO di_policies (policy_id, tier, rules_json) VALUES ('tier1-auto-guarded', 'TIER1', '{}')",
        [],
    )
    .expect("seed policy");
    conn.execute(
        "INSERT INTO di_decision_ledger (rec_id, policy_id, execution_tier, owner_action, actor_id, projected_minor, decided_at_ms)
         VALUES (1, 'tier1-auto-guarded', 'TIER2_OWNER_APPROVAL', 'APPROVED', 'owner-1', ?1, ?2)",
        rusqlite::params![projected_minor, decided_at_ms],
    )
    .expect("insert decision");
    conn.last_insert_rowid()
}

#[test]
fn horizon_rows_are_distinct_windowed_and_maturity_gated() {
    let conn = setup_db();

    // Decision 40 days ago: revenue inside 7d window (5d ago) = 100_000,
    // revenue in days 8..30 = 300_000, nothing before decision or after day 30.
    let mature = insert_decision(&conn, ms_days_ago(40), 999);
    post_revenue(&conn, &date_days_ago(45), 777_000, "pre-decision");
    post_revenue(&conn, &date_days_ago(35), 100_000, "in-7d");
    post_revenue(&conn, &date_days_ago(20), 300_000, "in-30d-only");
    post_revenue(&conn, &date_days_ago(2), 555_000, "after-30d");

    reconcile_di_decision_ledger(&conn, mature, "APPROVED", 12345, "owner-1")
        .expect("reconcile mature");

    let rows: Vec<(i64, i64, i64)> = {
        let mut stmt = conn
            .prepare("SELECT horizon_days, realized_minor, counterfactual_minor FROM di_decision_outcomes WHERE decision_id = ?1 ORDER BY horizon_days")
            .expect("prepare");
        let mapped = stmt
            .query_map([mature], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("query");
        mapped.filter_map(|r| r.ok()).collect()
    };
    assert_eq!(rows.len(), 2, "both mature horizons recorded: {rows:?}");
    assert_eq!(rows[0], (7, 100_000, 999), "7d window = decision..+7d only");
    assert_eq!(rows[1], (30, 400_000, 999), "30d window = decision..+30d");
    assert_ne!(
        rows[0].1, rows[1].1,
        "horizons must differ (pre-6.3.0 bug copied one value)"
    );

    // Idempotent: second reconcile adds nothing.
    reconcile_di_decision_ledger(&conn, mature, "APPROVED", 12345, "owner-1")
        .expect("reconcile again");
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM di_decision_outcomes WHERE decision_id = ?1",
            [mature],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(count, 2, "reconcile must not duplicate horizon rows");

    // Decision 10 days ago: 7d mature, 30d not yet — only 7d row.
    let mid = insert_decision(&conn, ms_days_ago(10), 50);
    post_revenue(&conn, &date_days_ago(8), 42_000, "mid-7d");
    reconcile_di_decision_ledger(&conn, mid, "APPROVED", 1, "owner-1").expect("reconcile mid");
    let mid_rows: Vec<(i64, i64)> = {
        let mut stmt = conn
            .prepare("SELECT horizon_days, realized_minor FROM di_decision_outcomes WHERE decision_id = ?1 ORDER BY horizon_days")
            .expect("prepare");
        let mapped = stmt
            .query_map([mid], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query");
        mapped.filter_map(|r| r.ok()).collect()
    };
    assert_eq!(
        mid_rows,
        vec![(7, 42_000)],
        "30d row must wait for maturity"
    );

    // Decision today: nothing matures.
    let fresh = insert_decision(&conn, ms_days_ago(0), 7);
    reconcile_di_decision_ledger(&conn, fresh, "APPROVED", 1, "owner-1").expect("reconcile fresh");
    let fresh_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM di_decision_outcomes WHERE decision_id = ?1",
            [fresh],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(fresh_count, 0, "immature decision records no horizon rows");
}
