#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use axum::{
    Json, Router,
    extract::Path,
    routing::{get, post},
};
use orderix_core::hotel_pms::{
    HotelPmsConfig, HotelPmsTransportOptions, inquire_room_folio_async,
    post_room_charge_folio_async,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn test_hotel_pms_disabled_zero_overhead() {
    let cfg = HotelPmsConfig {
        enabled: false,
        protocol: "FIAS".to_string(),
        endpoint: "tcp://127.0.0.1:9999".to_string(),
    };
    let opts = HotelPmsTransportOptions::default();
    assert!(
        inquire_room_folio_async(&cfg, "302", &opts)
            .await
            .unwrap_err()
            .to_string()
            .contains("HOTEL_PMS_DISABLED")
    );
    assert!(
        post_room_charge_folio_async(&cfg, "302", 1500, &opts)
            .await
            .unwrap_err()
            .to_string()
            .contains("HOTEL_PMS_DISABLED")
    );
}

#[tokio::test]
async fn test_hotel_pms_live_fias_tcp_transport() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock FIAS");
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                buf[0] == 0x02 && buf[n - 1] == 0x03,
                "expected STX/ETX framing"
            );
            let resp = if req.contains("PI|") {
                "\x02PA|RN405|GNLayla Hassan|G#G-9001|BA125.50|ASOK|\x03"
            } else {
                assert!(req.contains("PS|RN405|TA45.00|"));
                "\x02PA|RN405|GNLayla Hassan|P#FIAS-771|ASOK|\x03"
            };
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let cfg = HotelPmsConfig {
        enabled: true,
        protocol: "FIAS".to_string(),
        endpoint: format!("tcp://{addr}"),
    };
    let opts = HotelPmsTransportOptions {
        workstation: Some("POS-01".to_string()),
        outlet_id: Some("MAIN".to_string()),
        ..Default::default()
    };

    let inquiry = inquire_room_folio_async(&cfg, "405", &opts)
        .await
        .expect("FIAS inquiry");
    assert!(inquiry.eligible);
    assert_eq!(inquiry.guest_name.as_deref(), Some("Layla Hassan"));
    assert_eq!(inquiry.balance_minor, 12_550);

    let posted = post_room_charge_folio_async(&cfg, "405", 4_500, &opts)
        .await
        .expect("FIAS post");
    assert_eq!(posted.status, "POSTED_TO_FOLIO");
    assert_eq!(posted.posting_ref, "FIAS-771");
}

#[tokio::test]
async fn test_hotel_pms_live_oracle_ohip_rest_transport() {
    let app = Router::new()
        .route(
            "/oauth/v1/tokens",
            post(|| async { Json(json!({ "access_token": "ohip-live-tok", "expires_in": 3600 })) }),
        )
        .route(
            "/csh/v1/hotels/{hotel_id}/rooms/{room}/folios",
            get(
                |Path((hotel_id, room)): Path<(String, String)>| async move {
                    assert_eq!(hotel_id, "CAI01");
                    Json(json!({
                        "roomNumber": room,
                        "guestName": "Karim Nabil",
                        "folioId": "FOL-882",
                        "balanceAmount": 310.25,
                        "allowRoomCharge": true
                    }))
                },
            ),
        )
        .route(
            "/csh/v1/hotels/{hotel_id}/rooms/{room}/charges",
            post(
                |Path((_hotel_id, _room)): Path<(String, String)>| async move {
                    Json(json!({
                        "postingReference": "OHIP-POST-991",
                        "guestName": "Karim Nabil"
                    }))
                },
            ),
        );

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock OHIP");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let cfg = HotelPmsConfig {
        enabled: true,
        protocol: "ORACLE_OHIP".to_string(),
        endpoint: format!("http://{addr}"),
    };
    let opts = HotelPmsTransportOptions {
        hotel_id: Some("CAI01".to_string()),
        client_id: Some("cid".to_string()),
        client_secret: Some("csec".to_string()),
        app_key: Some("app-key-1".to_string()),
        currency_code: Some("EGP".to_string()),
        ..Default::default()
    };

    let inquiry = inquire_room_folio_async(&cfg, "512", &opts)
        .await
        .expect("OHIP inquiry");
    assert!(inquiry.eligible);
    assert_eq!(inquiry.guest_name.as_deref(), Some("Karim Nabil"));
    assert_eq!(inquiry.folio_id.as_deref(), Some("FOL-882"));
    assert_eq!(inquiry.balance_minor, 31_025);

    let posted = post_room_charge_folio_async(&cfg, "512", 8_900, &opts)
        .await
        .expect("OHIP post");
    assert_eq!(posted.status, "POSTED_TO_FOLIO");
    assert_eq!(posted.posting_ref, "OHIP-POST-991");
}
