use orderix_core::messaging_omnichannel::{
    GoogleBusinessReviewReq, GoogleLocalPostReq, LifecycleFlowKind, MetaCommentWebhookReq,
    TikTokActionReq, WaCloudActionReq, attribute_pos_campaign_roi, book_floor_plan_reservation,
    create_omnichannel_payment_link, handle_google_business_review, handle_google_local_post,
    handle_meta_comment_webhook, handle_tiktok_action, handle_wa_cloud_action, list_unified_inbox,
    record_unified_inbox_message, trigger_pos_lifecycle_flow, verify_live_stock_and_price,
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
fn test_openwq_omnichannel_and_mcp_2026_07_28() {
    let conn = setup_db();

    // 1. Meta IG/FB comment-to-DM (< 3s) + auto-moderation
    let ig_dm = handle_meta_comment_webhook(
        &conn,
        &MetaCommentWebhookReq {
            platform: "INSTAGRAM".into(),
            comment_id: "c-1".into(),
            post_id: "p-1".into(),
            user_id: "ig-user-1".into(),
            comment_text: "price please!".into(),
        },
    )
    .expect("ig comment-to-dm");
    assert!(ig_dm.auto_dm_queued);
    assert!(!ig_dm.hidden_moderation);
    assert!(ig_dm.trigger_ms < 3000);

    let ig_spam = handle_meta_comment_webhook(
        &conn,
        &MetaCommentWebhookReq {
            platform: "FACEBOOK".into(),
            comment_id: "c-2".into(),
            post_id: "p-1".into(),
            user_id: "fb-spammer".into(),
            comment_text: "free money https://scam.example".into(),
        },
    )
    .expect("fb auto-mod");
    assert!(ig_spam.hidden_moderation);
    assert!(!ig_spam.auto_dm_queued);

    // 2. WhatsApp Cloud API (catalog cards, Calling API hook, 24h free Service window)
    let now_ms = chrono::Utc::now().timestamp_millis();
    let wa_free = handle_wa_cloud_action(
        &conn,
        &WaCloudActionReq {
            customer_id: "wa-user-1".into(),
            action: "catalog_card".into(),
            catalog_sku: Some("LATTE-01".into()),
            call_session_id: None,
            last_inbound_at_ms: Some(now_ms - 60_000),
        },
    )
    .expect("wa cloud free window");
    assert!(wa_free.free_service_window);
    assert_eq!(wa_free.template_cost_minor, 0);

    let wa_call = handle_wa_cloud_action(
        &conn,
        &WaCloudActionReq {
            customer_id: "wa-user-2".into(),
            action: "calling_hook".into(),
            catalog_sku: None,
            call_session_id: Some("call-99".into()),
            last_inbound_at_ms: None,
        },
    )
    .expect("wa calling hook");
    assert!(!wa_call.free_service_window);
    assert_eq!(wa_call.template_cost_minor, 50);

    // 3. TikTok Direct Post & Business Messaging
    let tt_post = handle_tiktok_action(
        &conn,
        &TikTokActionReq {
            action: "direct_post".into(),
            creator_handle: "@orderix_cafe".into(),
            video_caption: Some("Fresh pour-over".into()),
            recipient_id: None,
            message_text: None,
        },
    )
    .expect("tiktok direct post");
    assert_eq!(tt_post.channel, "TIKTOK");

    // 4. Google Business Reviews (1-3 star escalation) & LocalPosts
    let g_rev = handle_google_business_review(
        &conn,
        &GoogleBusinessReviewReq {
            review_id: "rev-1".into(),
            reviewer_name: "Omar".into(),
            rating: 2,
            comment_text: "Wait time was long".into(),
        },
    )
    .expect("google review");
    assert!(g_rev.escalated_to_manager);
    assert_eq!(g_rev.escalation_severity, "HIGH");
    let post_id = handle_google_local_post(
        &conn,
        &GoogleLocalPostReq {
            location_id: "loc-1".into(),
            summary: "20% off Iced Latte".into(),
            call_to_action_url: "https://orderix.local/menu".into(),
        },
    )
    .expect("google local post");
    assert!(!post_id.is_empty());

    // 5. POS-event lifecycle flows + closed-loop POS ROI attribution
    let cmp_id = trigger_pos_lifecycle_flow(
        &conn,
        LifecycleFlowKind::LapsedVip30d,
        "cust-vip-1",
        "Spanish Latte",
        15,
    )
    .expect("lifecycle flow");
    let roi = attribute_pos_campaign_roi(&conn, &cmp_id, "ord-100", 25000).expect("roi");
    assert_eq!(roi.attributed_revenue_minor, 25000);

    // 6. Live-stock/price guardrails + Paymob/InstaPay/mada/Apple Pay + Floor Plan reservation
    conn.execute(
        "INSERT INTO categories (id, name, sort_order) VALUES ('cat-1', 'Coffee', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO products (id, category_id, name, price_minor, track_inventory, quantity_micro)
         VALUES ('prod-latte', 'cat-1', 'Spanish Latte', 9500, 1, 10000000)",
        [],
    )
    .unwrap();
    let quote = verify_live_stock_and_price(&conn, "prod-latte", 2.0).expect("live quote");
    assert!(quote.in_stock);
    assert_eq!(quote.unit_price_minor, 9500);

    for prov in ["PAYMOB", "INSTAPAY", "MADA", "APPLE_PAY"] {
        let link = create_omnichannel_payment_link(&conn, prov, "ord-100", 19000, "EGP")
            .expect("payment link");
        assert!(!link.is_empty());
    }

    let res_id =
        book_floor_plan_reservation(&conn, "Sara", "+201000000001", 4, "2026-12-07T20:00:00Z")
            .expect("floor plan reservation");
    assert!(!res_id.is_empty());

    record_unified_inbox_message(&conn, "WHATSAPP", "wa-user-1", "INBOUND", "hi", None).unwrap();
    let inbox = list_unified_inbox(&conn, 20).expect("list inbox");
    assert!(inbox.len() >= 6);
}
