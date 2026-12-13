#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! §2.5 finance hardening: every GL write path must refuse to post into a
//! locked fiscal period; reversal must mirror the original without mutating
//! it, and must refuse a second reversal.
use orderix_core::accounting_statutory::{
    lock_fiscal_period, post_balanced_journal, post_reversing_entry,
};
use orderix_core::importers::{ImporterSource, execute_opening_balances_import};
use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate");
    conn
}

fn seed_accounts(conn: &Connection) {
    for (id, ty) in [("1101", "ASSET"), ("4101", "REVENUE")] {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (account_id, name_en, name_ar, human_label_en, human_label_ar, account_type)
             VALUES (?1, ?1, ?1, ?1, ?1, ?2)",
            rusqlite::params![id, ty],
        )
        .expect("seed account");
    }
}

fn journal_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM journal_entries", [], |r| r.get(0))
        .expect("count journals")
}

#[test]
fn statutory_twin_refuses_hard_locked_period_then_posts_after_manual_unlock() {
    let conn = setup_db();
    seed_accounts(&conn);
    let period = chrono::Utc::now().format("%Y-%m").to_string();
    lock_fiscal_period(&conn, &period, "owner-test", Some("audit close")).expect("lock period");

    let err = post_balanced_journal(
        &conn,
        "TEST_POST",
        "src-1",
        "locked write must fail",
        &[("1101", 100_000, 0), ("4101", 0, 100_000)],
    )
    .expect_err("locked statutory write must fail");
    assert!(
        err.to_string().contains("hard-locked"),
        "expected hard-lock error, got: {err}"
    );
    assert_eq!(
        journal_count(&conn),
        0,
        "no journal may be posted while locked"
    );

    // Manual owner unlock (DELETE from locks table is the only unlock path).
    conn.execute(
        "DELETE FROM fiscal_period_locks WHERE period_label = ?1",
        rusqlite::params![period],
    )
    .expect("manual unlock");
    let je = post_balanced_journal(
        &conn,
        "TEST_POST",
        "src-1",
        "unlocked write must succeed",
        &[("1101", 100_000, 0), ("4101", 0, 100_000)],
    )
    .expect("post after unlock");
    assert!(je.starts_with("JE-"), "returned uuid: {je}");
    assert_eq!(journal_count(&conn), 1);
}

#[test]
fn statutory_twin_refuses_fiscal_periods_locked_status() {
    let conn = setup_db();
    seed_accounts(&conn);
    let period = chrono::Utc::now().format("%Y-%m").to_string();
    conn.execute(
        "INSERT INTO fiscal_periods (period_code, status) VALUES (?1, 'LOCKED')",
        rusqlite::params![period],
    )
    .expect("seed locked fiscal period");

    let err = post_balanced_journal(
        &conn,
        "TEST_POST",
        "src-2",
        "status-locked write must fail",
        &[("1101", 100_000, 0), ("4101", 0, 100_000)],
    )
    .expect_err("status-locked write must fail");
    assert!(
        err.to_string().contains("is LOCKED"),
        "expected LOCKED error, got: {err}"
    );
    assert_eq!(journal_count(&conn), 0);
}

#[test]
fn opening_balances_import_refuses_locked_period() {
    let mut conn = setup_db();
    seed_accounts(&conn);
    let period = chrono::Utc::now().format("%Y-%m").to_string();
    lock_fiscal_period(&conn, &period, "owner-test", Some("audit close")).expect("lock period");

    let payload = r#"[{"account_id":"1101","account_name":"Cash","debit_amount":"100.00"},{"account_id":"4101","account_name":"Revenue","credit_amount":"100.00"}]"#;
    let err =
        execute_opening_balances_import(&mut conn, ImporterSource::ExcelUtf8Bom, payload, false)
            .expect_err("opening balances into locked period must fail");
    assert!(
        err.to_string().contains("hard-locked"),
        "expected hard-lock error, got: {err}"
    );
    let open_je: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM journal_entries WHERE source_type = 'OPENING_BALANCE'",
            [],
            |r| r.get(0),
        )
        .expect("count opening journals");
    assert_eq!(
        open_je, 0,
        "no opening-balance journal may post while locked"
    );
}

#[test]
fn reversal_mirrors_original_and_original_stays_untouched() {
    let conn = setup_db();
    seed_accounts(&conn);
    let je = post_balanced_journal(
        &conn,
        "TEST_POST",
        "src-3",
        "original entry",
        &[("1101", 250_000, 0), ("4101", 0, 250_000)],
    )
    .expect("post original");
    let before_lines: Vec<(String, i64, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT jl.account_id, jl.debit_minor, jl.credit_minor FROM journal_lines jl
                 JOIN journal_entries je ON je.je_id = jl.je_id WHERE je.je_uuid = ?1 ORDER BY jl.line_id",
            )
            .expect("prepare");
        stmt.query_map(rusqlite::params![je.clone()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .expect("query")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect")
    };

    let rev_display = post_reversing_entry(&conn, &je).expect("post reversal");
    assert!(
        rev_display.contains("JE-REV-"),
        "reversal display uuid: {rev_display}"
    );
    assert_eq!(journal_count(&conn), 2);
    // Stored row keeps the JE- uuid; the JE-REV- prefix is display-only. Look up by source linkage.
    let rev: String = conn
        .query_row(
            "SELECT je_uuid FROM journal_entries WHERE source_type = 'REVERSAL' AND source_id = ?1",
            rusqlite::params![je.clone()],
            |r| r.get(0),
        )
        .expect("stored reversal row");

    // Reversal lines mirror the original (debits/credits swapped).
    let mut stmt = conn
        .prepare(
            "SELECT jl.account_id, jl.debit_minor, jl.credit_minor FROM journal_lines jl
             JOIN journal_entries je ON je.je_id = jl.je_id WHERE je.je_uuid = ?1 ORDER BY jl.line_id",
        )
        .expect("prepare reversal");
    let rev_lines: Vec<(String, i64, i64)> = stmt
        .query_map(rusqlite::params![rev.clone()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .expect("query reversal")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect reversal");
    assert_eq!(
        rev_lines.len(),
        before_lines.len(),
        "rev: {rev_lines:?} orig: {before_lines:?}"
    );
    for ((acct, dr, cr), (racct, rdr, rcr)) in before_lines.iter().zip(rev_lines.iter()) {
        assert_eq!(acct, racct);
        assert_eq!(*dr, *rcr, "debit must mirror to credit");
        assert_eq!(*cr, *rdr, "credit must mirror to debit");
    }

    // Original entry untouched.
    let mut stmt2 = conn
        .prepare(
            "SELECT jl.account_id, jl.debit_minor, jl.credit_minor FROM journal_lines jl
             JOIN journal_entries je ON je.je_id = jl.je_id WHERE je.je_uuid = ?1 ORDER BY jl.line_id",
        )
        .expect("prepare original again");
    let after_lines: Vec<(String, i64, i64)> = stmt2
        .query_map(rusqlite::params![je.clone()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .expect("query original again")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect original again");
    assert_eq!(
        before_lines, after_lines,
        "original entry must be immutable"
    );
}
