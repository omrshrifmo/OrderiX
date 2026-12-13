#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! §3.3.3 canary-scrubbing proof + Store Doctor probe coverage.
//! The scrubbed bundle is a fixed-field struct; this test plants secrets/PII
//! in every table it could plausibly leak from and asserts none appear in
//! the serialized bundle or the store-doctor report.
use orderix_core::security_dr::{build_scrubbed_diagnostic_bundle, build_store_doctor_report};
use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate_to_v6");
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).expect("init v6 ext");
    conn
}

#[test]
fn scrubbed_bundle_never_leaks_planted_canaries() {
    let conn = setup_db();

    // Plant canaries in tables a future bundle field might read.
    conn.execute(
        "INSERT INTO users (id, email, password_hash, role, name) \
         VALUES ('u-canary', 'canary-pii@example.com', 'CANARY_PASSWORD_HASH', 'owner', 'Canary Owner')",
        [],
    )
    .ok();
    conn.execute(
        "INSERT INTO device_registry (device_id, device_name, role_scope, token_hash, last_seen_ms) \
         VALUES ('dev-canary', 'Canary', 'owner', 'CANARY_DEVICE_TOKEN_HASH', 0)",
        [],
    )
    .ok();

    let bundle = build_scrubbed_diagnostic_bundle(&conn).expect("build bundle");
    let json = serde_json::to_string(&bundle).expect("serialize bundle");
    for canary in [
        "CANARY_PASSWORD_HASH",
        "canary-pii@example.com",
        "Canary Owner",
        "CANARY_DEVICE_TOKEN_HASH",
        "dev-canary",
    ] {
        assert!(
            !json.contains(canary),
            "bundle leaked canary {canary}: {json}"
        );
    }
    assert!(bundle.pii_stripped, "bundle must declare pii_stripped");
}

#[test]
fn store_doctor_reports_real_probes_and_no_canaries() {
    let conn = setup_db();
    conn.execute(
        "INSERT INTO users (id, email, password_hash, role, name) \
         VALUES ('u-canary2', 'canary2@example.com', 'CANARY2_HASH', 'owner', 'Canary2')",
        [],
    )
    .ok();

    let checks = build_store_doctor_report(&conn).expect("store doctor");
    let json = serde_json::to_string(&checks).expect("serialize checks");
    assert!(!json.contains("CANARY2_HASH"), "leaked hash: {json}");
    assert!(
        !json.contains("canary2@example.com"),
        "leaked email: {json}"
    );

    let keys: Vec<&str> = checks.iter().map(|c| c.key.as_str()).collect();
    for expected in ["database", "printers", "fiscal", "license"] {
        assert!(
            keys.contains(&expected),
            "missing check {expected}: {keys:?}"
        );
    }
    let db = checks
        .iter()
        .find(|c| c.key == "database")
        .expect("db check");
    assert_eq!(
        db.status, "ok",
        "fresh db integrity must be ok: {:?}",
        db.detail
    );
    assert!(db.detail.contains("integrity ok"), "detail: {}", db.detail);
}
