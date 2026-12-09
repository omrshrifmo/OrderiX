#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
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

#[tokio::test]
async fn test_openwq_omnichannel_live_token_http_dispatch() {
    use axum::{Json, Router, http::HeaderMap, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::net::TcpListener;

    let hits = Arc::new(AtomicUsize::new(0));
    let h1 = hits.clone();
    let h2 = hits.clone();
    let h3 = hits.clone();
    let h4 = hits.clone();
    let h5 = hits.clone();

    let app = Router::new()
        .route(
            "/page-1/messages",
            post(
                move |headers: HeaderMap, Json(_body): Json<serde_json::Value>| {
                    let h = h1.clone();
                    async move {
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some("Bearer meta-live-tok")
                        );
                        h.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({ "message_id": "mid-1" }))
                    }
                },
            ),
        )
        .route(
            "/wa-phone-1/messages",
            post(
                move |headers: HeaderMap, Json(_body): Json<serde_json::Value>| {
                    let h = h2.clone();
                    async move {
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some("Bearer wa-live-tok")
                        );
                        h.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({ "messages": [{ "id": "wamid-1" }] }))
                    }
                },
            ),
        )
        .route(
            "/wa-phone-1/calls",
            post(
                move |_headers: HeaderMap, Json(_body): Json<serde_json::Value>| {
                    let h = h3.clone();
                    async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({ "call_id": "call-1" }))
                    }
                },
            ),
        )
        .route(
            "/post/publish/video/init/",
            post(
                move |headers: HeaderMap, Json(_body): Json<serde_json::Value>| {
                    let h = h4.clone();
                    async move {
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some("Bearer tt-live-tok")
                        );
                        h.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({ "data": { "publish_id": "pub-1" } }))
                    }
                },
            ),
        )
        .route(
            "/locations/loc-1/localPosts",
            post(
                move |headers: HeaderMap, Json(_body): Json<serde_json::Value>| {
                    let h = h5.clone();
                    async move {
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some("Bearer gbp-live-tok")
                        );
                        h.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({ "name": "locations/loc-1/localPosts/1" }))
                    }
                },
            ),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let base = format!("http://{addr}");

    unsafe {
        std::env::set_var("ORDERIX_META_ACCESS_TOKEN", "meta-live-tok");
        std::env::set_var("ORDERIX_META_GRAPH_URL", &base);
        std::env::set_var("ORDERIX_META_PAGE_ID", "page-1");
        std::env::set_var("ORDERIX_WA_CLOUD_TOKEN", "wa-live-tok");
        std::env::set_var("ORDERIX_WA_CLOUD_URL", &base);
        std::env::set_var("ORDERIX_WA_PHONE_NUMBER_ID", "wa-phone-1");
        std::env::set_var("ORDERIX_TIKTOK_ACCESS_TOKEN", "tt-live-tok");
        std::env::set_var("ORDERIX_TIKTOK_API_URL", &base);
        std::env::set_var("ORDERIX_GBP_ACCESS_TOKEN", "gbp-live-tok");
        std::env::set_var("ORDERIX_GBP_API_URL", &base);
    }

    let tmp = tempfile::NamedTempFile::new().unwrap();
    let mut conn = rusqlite::Connection::open(tmp.path()).unwrap();
    orderix_core::schema::init_schema(&conn).unwrap();
    orderix_db::migrations::migrate_to_v6(&mut conn, None).unwrap();
    orderix_core::schema_v6_ext::ensure_v6_extended_tables(&conn).unwrap();

    handle_meta_comment_webhook(
        &conn,
        &MetaCommentWebhookReq {
            platform: "instagram".into(),
            comment_id: "c-live-1".into(),
            post_id: "p-live-1".into(),
            user_id: "u-live-1".into(),
            comment_text: "DM price please".into(),
        },
    )
    .unwrap();
    handle_wa_cloud_action(
        &conn,
        &WaCloudActionReq {
            customer_id: "cust-live-1".into(),
            action: "send_catalog_card".into(),
            catalog_sku: Some("SKU-1".into()),
            call_session_id: None,
            last_inbound_at_ms: Some(chrono::Utc::now().timestamp_millis()),
        },
    )
    .unwrap();
    handle_wa_cloud_action(
        &conn,
        &WaCloudActionReq {
            customer_id: "cust-live-1".into(),
            action: "start_call".into(),
            catalog_sku: None,
            call_session_id: Some("call-live-1".into()),
            last_inbound_at_ms: None,
        },
    )
    .unwrap();
    handle_tiktok_action(
        &conn,
        &TikTokActionReq {
            action: "direct_post".into(),
            creator_handle: "@orderix".into(),
            video_caption: Some("Fresh brew".into()),
            recipient_id: None,
            message_text: None,
        },
    )
    .unwrap();
    handle_google_local_post(
        &conn,
        &GoogleLocalPostReq {
            location_id: "loc-1".into(),
            summary: "Happy Hour".into(),
            call_to_action_url: "https://orderix.local".into(),
        },
    )
    .unwrap();

    let cmp_id = trigger_pos_lifecycle_flow(
        &conn,
        LifecycleFlowKind::Welcome2ndVisit,
        "cust-live-1",
        "Flat White",
        10,
    )
    .unwrap();
    let roi = attribute_pos_campaign_roi(&conn, &cmp_id, "ord-live-1", 12000).unwrap();
    assert_eq!(roi.attributed_revenue_minor, 12000);
    drop(conn);

    let now_ms = chrono::Utc::now().timestamp_millis() + 10_000;
    let processed =
        orderix_core::messaging_omnichannel::process_outbox_events_async(tmp.path(), now_ms, 20)
            .await
            .expect("outbox async");
    assert!(processed >= 5);
    assert_eq!(hits.load(Ordering::SeqCst), 5);
}
