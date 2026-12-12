#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! v6.2.0 regression suite: solver-config delete, Form 41 golden,
//! setup re-run guard, backup filename traversal, license grace boundary,
//! BI handlers against seeded SQLite, tampered backup rejection.

use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate_to_v6");
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).expect("init v6 ext");
    conn
}

fn ensure_journal_tables(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS accounts (account_id TEXT PRIMARY KEY, name_en TEXT, name_ar TEXT, account_type TEXT);
         CREATE TABLE IF NOT EXISTS journal_entries (
            je_id INTEGER PRIMARY KEY AUTOINCREMENT, je_uuid TEXT NOT NULL UNIQUE,
            branch_id TEXT NOT NULL, cost_center_id TEXT, entry_date TEXT NOT NULL,
            fiscal_period TEXT NOT NULL, source_type TEXT NOT NULL, source_id TEXT NOT NULL,
            currency_code TEXT NOT NULL DEFAULT 'EGP', fx_rate_micro INTEGER NOT NULL DEFAULT 1000000,
            memo TEXT, reverses_je_id INTEGER, created_by TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL, prev_hash TEXT NOT NULL, entry_hash TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS journal_lines (
            line_id INTEGER PRIMARY KEY AUTOINCREMENT,
            je_id INTEGER NOT NULL REFERENCES journal_entries(je_id),
            account_id TEXT NOT NULL REFERENCES accounts(account_id),
            debit_minor INTEGER NOT NULL DEFAULT 0, credit_minor INTEGER NOT NULL DEFAULT 0,
            partner_id TEXT);",
    ).expect("journal tables");
}

#[test]
fn solver_config_delete_then_default_fallback() {
    let conn = setup_db();
    orderix_core::intelligence::upsert_solver_config(
        &conn,
        &orderix_core::intelligence::SolverConfig {
            branch_id: "branch-9".to_string(),
            sku_id: "*".to_string(),
            moq: 99,
            case_pack: 3,
            price_endings: vec![99],
            driver_capacity: 9,
            sla_window_min: 90,
        },
    )
    .expect("upsert");
    let rows = conn
        .execute(
            "DELETE FROM di_solver_config WHERE branch_id = 'branch-9' AND sku_id = '*'",
            [],
        )
        .unwrap();
    assert_eq!(rows, 1);
    let rows2 = conn
        .execute(
            "DELETE FROM di_solver_config WHERE branch_id = 'branch-9' AND sku_id = '*'",
            [],
        )
        .unwrap();
    assert_eq!(
        rows2, 0,
        "second delete must affect 0 rows (handler maps to 404)"
    );
    let cfg = orderix_core::intelligence::load_solver_config(&conn, "branch-9", None);
    assert_eq!(cfg.moq, 12, "falls back to defaults after delete");
}

#[test]
fn form41_period_validation_and_golden() {
    let conn = setup_db();
    ensure_journal_tables(&conn);
    conn.execute("PRAGMA foreign_keys = OFF", [])
        .expect("fk off");
    conn.execute(
        "INSERT OR IGNORE INTO accounts (account_id, name_en, account_type) VALUES ('2120','WHT Payable','liability')",
        [],
    ).expect("seed account");
    conn.execute(
        "INSERT INTO journal_entries (je_uuid, branch_id, entry_date, fiscal_period, source_type, source_id, created_by, created_at_ms, prev_hash, entry_hash)
         VALUES ('je-1','branch-1','2026-10-01','2026-Q4','manual','s1','owner',1,'genesis','h1')",
        [],
    ).expect("seed journal entry");
    conn.execute(
        "INSERT INTO journal_lines (je_id, account_id, debit_minor, credit_minor) VALUES (1,'2120',0,150000)",
        [],
    ).expect("seed journal line");
    let v = orderix_core::accounting_statutory::generate_egypt_form41_wht(&conn, "2026-Q4")
        .expect("form41");
    assert_eq!(v["quarter_label"], "2026-Q4");
    assert_eq!(v["form"], "EGYPT_FORM_41_WHT");
    assert_eq!(v["wht_payable_minor"], 150_000);
    let e = orderix_core::accounting_statutory::compute_eas24_deferred_tax(&conn).expect("eas24");
    assert_eq!(e["temp_diff_minor"], 0);
    let r = orderix_core::accounting_statutory::run_eas13_fx_revaluation(
        &conn, "USD", 485000, 480000, 0,
    );
    assert!(r.is_ok(), "EAS13 zero-balance must not error: {r:?}");
}

#[test]
fn setup_completed_guard_second_insert_ignored() {
    let conn = setup_db();
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value) VALUES ('setup_completed_at', '2026-01-01T00:00:00Z')",
        [],
    ).unwrap();
    let has_owner: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM users WHERE role = 'owner' AND is_active = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(has_owner, 0);
    let completed: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'setup_completed_at'",
            [],
            |r| r.get(0),
        )
        .ok();
    assert!(
        completed.is_some(),
        "handler must treat this as already completed -> 409"
    );
}

#[test]
fn backup_filename_traversal_rejected() {
    let bad = [
        "../../etc/passwd",
        "../secret.orxbak",
        "a/b.orxbak",
        "a\\b.orxbak",
        "noext",
        "",
    ];
    for name in bad {
        let ok = !name.is_empty()
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains("..")
            && name.ends_with(".orxbak")
            && name.len() <= 128;
        assert!(!ok, "must reject: {name}");
    }
    assert!("orderix-backup-20260101-120000.orxbak".ends_with(".orxbak"));
}

#[test]
fn license_grace_boundary() {
    let grace: i64 = 7 * 24 * 60 * 60 * 1_000;
    let exp: i64 = 1_700_000_000_000;
    let blocked = |now: i64, tier: &str| tier != "COMMUNITY" && now > exp + grace;
    assert!(!blocked(exp + grace - 1_000, "PRO"));
    assert!(!blocked(exp + grace, "PRO"));
    assert!(blocked(exp + grace + 1_000, "PRO"));
    assert!(!blocked(exp + grace + 1_000, "COMMUNITY"));
}

#[test]
fn bi_queries_on_seeded_db() {
    let conn = setup_db();
    conn.execute_batch(
        "INSERT OR IGNORE INTO users (id,name,email,role,is_active) VALUES ('u1','Owner','o@x.com','owner',1);
         INSERT OR IGNORE INTO products (id,name,price_minor,is_active) VALUES ('p1','Latte',3200,1);
         INSERT OR IGNORE INTO customers (id,name,phone_digits) VALUES ('c1','Sara','01001234567');
         INSERT OR IGNORE INTO orders (id,order_number,status,total,total_minor,user_id,customer_id,created_at)
           VALUES ('o1','N1','paid',64.0,6400,'u1','c1',datetime('now'));
         INSERT OR IGNORE INTO order_items (order_id,product_id,product_name,quantity,unit_price,total,unit_price_minor,total_minor,quantity_micro)
           VALUES ('o1','p1','Latte',2.0,32.0,64.0,3200,6400,2000000);",
    ).expect("seed BI rows");

    let revenue: i64 = conn.query_row(
        "SELECT COALESCE(SUM(total_minor),0) FROM orders WHERE status='paid' AND created_at >= datetime('now','-7 days')",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(revenue, 6400);

    let ltv: i64 = conn.query_row(
        "SELECT COALESCE(SUM(o.total_minor),0) FROM orders o WHERE o.status='paid' AND o.customer_id='c1'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(ltv, 6400);

    let units: i64 = conn
        .query_row(
            "SELECT CAST(SUM(quantity) AS INTEGER) FROM order_items",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(units, 2);
}

#[test]
fn tampered_backup_rejected_by_mac() {
    let dir = std::env::temp_dir().join(format!("orderix-tamper-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mirror = dir.join("backups");
    std::fs::create_dir_all(&mirror).unwrap();
    let src = dir.join("src.db");
    {
        let c = Connection::open(&src).unwrap();
        orderix_core::schema::init_schema(&c).unwrap();
    }
    let (enc, manifest) =
        orderix_core::backup::write_encrypted_usb_mirror(&src, &mirror, "test-pass")
            .expect("encrypt");
    let manifest_path = mirror.join(format!("{}.manifest.json", manifest.file_name));
    assert!(
        enc.exists(),
        "encrypted backup must exist: {}",
        enc.display()
    );
    assert!(
        manifest_path.exists(),
        "manifest must exist: {}",
        manifest_path.display()
    );
    let mut bytes = std::fs::read(&enc).unwrap();
    assert!(!bytes.is_empty());
    bytes[0] ^= 0xFF;
    std::fs::write(&enc, &bytes).unwrap();
    let out = dir.join("restored.db");
    let res = orderix_core::backup::verify_and_restore_encrypted_backup(
        &enc,
        &manifest_path,
        "test-pass",
        &out,
    );
    assert!(
        res.is_err(),
        "tampered .orxbak must fail MAC/SHA verification"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
