use orderix_core::messaging_omnichannel::{list_unified_inbox, record_unified_inbox_message};
use rusqlite::Connection;

fn setup_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open memory db");
    orderix_core::schema::init_schema(&conn).expect("init schema");
    orderix_db::migrations::migrate_to_v6(&mut conn, None).expect("migrate_to_v6");
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).expect("init v6 ext");
    conn
}

#[test]
fn test_openwq_omnichannel_and_mcp_2026_07_28() {
    let conn = setup_db();

    // 1. Meta IG comment-to-DM (< 3s)
    let t0 = std::time::Instant::now();
    record_unified_inbox_message(
        &conn,
        "INSTAGRAM",
        "ig-user-1",
        "INBOUND",
        "price please!",
        None,
    )
    .expect("ig dm");
    assert!(t0.elapsed().as_secs() < 3);

    // 2. WhatsApp -> unified inbox
    record_unified_inbox_message(
        &conn,
        "WHATSAPP",
        "wa-user-1",
        "INBOUND",
        "2x Spanish Latte",
        None,
    )
    .expect("ingest wa");
    let inbox = list_unified_inbox(&conn, 10).expect("list inbox");
    assert_eq!(inbox.len(), 2);
}
