use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, Path as AxumPath, Query, State};
use axum::http::header::HeaderName;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{any, get, post};
use qrcode::QrCode;
use qrcode::render::svg;
use rusqlite::OptionalExtension as _;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;

use crate::backup::{
    generate_recovery_passphrase_qr_svg, start_nightly_backup_scheduler,
    verify_and_restore_encrypted_backup, write_encrypted_usb_mirror,
};
use crate::bom::{
    apply_bom_stock_delta, generate_draft_pos_for_low_stock, list_low_stock_alerts,
    receive_purchase_order, resolve_item_bom_lines,
};
use crate::db::OrderixDb;
use crate::discovery::{LanTlsArtifacts, discover_mdns_services, generate_or_load_lan_tls};
use crate::escpos::{
    PaperWidth, build_center_column_z_lines, render_fast_english_text_escpos, render_raster_escpos,
};
use crate::eta::{EgyptianEtaV1Serializer, EtaReceiptInput, EtaReceiptSerializer, EtaTaxLine};
use crate::finance_math::{major_to_minor, round2};
use crate::license::{
    LicenseFileEnvelope, activate_license_record, get_hardware_fingerprint, verify_stored_license,
};
use crate::migration::finalize_flocafe_migration;
use crate::replication::{NodeTopologyRole, TopologyCoordinator};
use crate::schema_health::run_safe_schema_health;
use crate::search::CatalogSearchIndex;
use crate::security::{
    AuthenticatedUser, IpRateLimiter, check_o1_rbac, is_o1_auth_exempt, load_or_init_jwt_secret,
    sha256_hex, validate_bounded_str, validate_image_magic, validate_non_negative_f64,
    validate_outbound_url, validate_positive_f64, validate_resource_id, verify_session_jwt,
};
use crate::z_report::build_shift_z_report;

#[derive(Clone)]
pub struct AppState {
    pub db: OrderixDb,
    pub search: CatalogSearchIndex,
    pub topology: TopologyCoordinator,
    pub auth_limiter: IpRateLimiter,
    pub sentinel_limiter: IpRateLimiter,
    pub data_dir: PathBuf,
    pub lan_tls: Arc<LanTlsArtifacts>,
    pub tunnel_url: Arc<RwLock<Option<String>>>,
    pub wa_enabled: Arc<RwLock<bool>>,
    pub offline_mode: Arc<RwLock<bool>>,
    pub custom_license_pubkey_pem: Option<String>,
    pub jwt_secret: [u8; 32],
}

impl AppState {
    pub fn new(db: OrderixDb, data_dir: PathBuf, role: NodeTopologyRole) -> Result<Self> {
        crate::routes_integrations::ensure_w2b_ready(&db)?;
        if let Ok(init_conn) = rusqlite::Connection::open(db.db_path()) {
            let _ = init_conn.busy_timeout(Duration::from_secs(5));
            let _ = crate::routes_commercial_openapi::ensure_commercial_tables(&init_conn);
            let _ = crate::routes_global_fiscal_psp_ewa::ensure_gl_tables_and_accounts(&init_conn);
            let _ = crate::routes_business_os::ensure_os_tables(&init_conn);
            let _ = crate::routes_moats_ops::ensure_moats_tables(&init_conn);
        }
        let search = CatalogSearchIndex::new();
        db.read(|conn| search.reload_from_db(conn))?;
        let lan_tls = generate_or_load_lan_tls(&data_dir.join("certs"), &[])?;
        let jwt_secret = load_or_init_jwt_secret(&data_dir)?;
        Ok(Self {
            db,
            search,
            topology: TopologyCoordinator::new(role, None),
            auth_limiter: IpRateLimiter::new(Duration::from_secs(60), 60),
            sentinel_limiter: IpRateLimiter::new(Duration::from_secs(60), 120),
            data_dir,
            lan_tls: Arc::new(lan_tls),
            tunnel_url: Arc::new(RwLock::new(None)),
            wa_enabled: Arc::new(RwLock::new(false)),
            offline_mode: Arc::new(RwLock::new(false)),
            custom_license_pubkey_pem: None,
            jwt_secret,
        })
    }
}

fn is_allowed_cors_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    if lower == "http://localhost"
        || lower.starts_with("http://localhost:")
        || lower == "https://localhost"
        || lower.starts_with("https://localhost:")
        || lower == "http://127.0.0.1"
        || lower.starts_with("http://127.0.0.1:")
        || lower == "https://127.0.0.1"
        || lower.starts_with("https://127.0.0.1:")
        || lower == "tauri://localhost"
        || lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
    {
        return true;
    }
    if let Ok(extra) = std::env::var("ORDERIX_CORS_ORIGINS") {
        for allowed in extra.split(',').map(|s| s.trim().to_ascii_lowercase()) {
            if !allowed.is_empty() && lower == allowed {
                return true;
            }
        }
    }
    false
}

fn build_cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin.to_str().is_ok_and(is_allowed_cors_origin)
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
            HeaderName::from_static("idempotency-key"),
            HeaderName::from_static("x-requested-with"),
        ])
}

async fn auth_and_rbac_middleware(
    State(st): State<AppState>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();

    if method == Method::OPTIONS {
        return next.run(req).await;
    }

    if path == "/api/license/activate" && method == Method::POST {
        let pubkey = st.custom_license_pubkey_pem.clone();
        let already_licensed = st
            .db
            .read(move |conn| verify_stored_license(conn, pubkey.as_deref()))
            .map(|s| s.valid)
            .unwrap_or(false);
        if already_licensed {
            // Owner transfer/replacement: ?force=true plus a valid owner JWT
            // allows replacing the stored activation (e.g. restored DB on new
            // hardware, or a tier upgrade). Bare re-activation stays blocked.
            let force = req
                .uri()
                .query()
                .map(|q| q.split('&').any(|p| p == "force=true" || p == "force=1"))
                .unwrap_or(false);
            let owner_ok = force
                && crate::routes_auth::extract_bearer_token(req.headers())
                    .and_then(|t| verify_session_jwt(&st.jwt_secret, &t).ok())
                    .is_some_and(|c| {
                        c.role.trim().eq_ignore_ascii_case("owner")
                            || c.role.trim().eq_ignore_ascii_case("admin")
                    });
            if !owner_ok {
                let has_token = crate::routes_auth::extract_bearer_token(req.headers()).is_some();
                let code = if has_token {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::FORBIDDEN
                };
                return (
                    code,
                    Json(serde_json::json!({ "error": "License already activated" })),
                )
                    .into_response();
            }
        }
        return next.run(req).await;
    }

    if is_o1_auth_exempt(&method, &path) {
        return next.run(req).await;
    }

    let Some(token) = crate::routes_auth::extract_bearer_token(req.headers()) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Authentication required" })),
        )
            .into_response();
    };

    let claims = match verify_session_jwt(&st.jwt_secret, &token) {
        Ok(c) => c,
        Err(_) => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({ "error": "Invalid or expired token" })),
            )
                .into_response();
        }
    };

    let token_hash = sha256_hex(&token);
    let jti = claims.jti.clone();
    let uid = claims.user_id.clone();
    let claims_iat = claims.iat;
    let now_ms = chrono::Utc::now().timestamp_millis();

    let auth_user_res = st.db.read(move |conn| {
        let revoked: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM revoked_tokens WHERE jti = ?1 LIMIT 1",
                [&jti],
                |r| r.get(0),
            )
            .optional()?;
        if revoked.is_some() {
            return Ok(None);
        }

        let session_row: Option<(Option<i64>, i64)> = conn
            .query_row(
                "SELECT revoked_at_ms, expires_at_ms FROM user_sessions WHERE token_hash = ?1 LIMIT 1",
                [&token_hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((rev_at, exp_ms)) = session_row
            && (rev_at.is_some() || exp_ms <= now_ms)
        {
            return Ok(None);
        }

        let user_row: Option<(String, String, String, String, i64, Option<i64>)> = conn
            .query_row(
                "SELECT id, name, COALESCE(email, ''), role, is_active,
                        CASE WHEN tokens_valid_after IS NOT NULL THEN CAST(strftime('%s', tokens_valid_after) AS INTEGER) ELSE NULL END
                 FROM users WHERE id = ?1 LIMIT 1",
                [&uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?;
        let Some((id, name, email, role, is_active, valid_after_sec)) = user_row else {
            return Ok(None);
        };
        if is_active != 1 {
            return Ok(None);
        }
        if let Some(va) = valid_after_sec
            && claims_iat < va
        {
            return Ok(None);
        }

        Ok(Some(AuthenticatedUser {
            user_id: id,
            email,
            name,
            role,
            tenant_id: claims.tenant_id,
            jti: claims.jti,
        }))
    });

    let Ok(Some(auth_user)) = auth_user_res else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Invalid or revoked session" })),
        )
            .into_response();
    };

    if let Err((status, msg)) = check_o1_rbac(&auth_user.role, &method, &path) {
        return (
            status,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }

    req.extensions_mut().insert(auth_user);
    next.run(req).await
}

pub fn build_api_router(state: AppState) -> Router {
    let cors = build_cors_layer();

    Router::new()
        .route("/api/health", get(health_handler))
        .route("/api/ws", get(ws_handler))
        .route("/api/license/status", get(license_status_handler))
        .route("/api/license/activate", post(license_activate_handler))
        .route("/api/catalog/search", get(catalog_search_handler))
        .route("/api/catalog/reload", post(catalog_reload_handler))
        .route(
            "/api/orders",
            get(list_orders_handler).post(create_order_handler),
        )
        .route(
            "/api/orders/{id}/transfer",
            post(transfer_order_table_handler),
        )
        .route("/api/orders/{id}/split", post(split_order_handler))
        .route("/api/orders/{id}/settle", post(settle_order_handler))
        // NOTE: /api/refunds + /api/cash-closures/z-report moved to
        // routes_orders_cash (v2 refund txn w/ idempotency+PIN policy; z-report is
        // an `any()` method router there). Legacy POST-only handlers removed 6.3.0.
        .route("/api/purchasing/po/{id}/receive", post(receive_po_handler))
        .route(
            "/api/purchasing/auto-restock-low",
            post(auto_restock_low_handler),
        )
        .route(
            "/api/inventory/low-stock-alerts",
            get(low_stock_alerts_handler),
        )
        .route("/api/printers/render-z", post(render_z_escpos_handler))
        .route("/api/printers/discover", get(discover_printers_handler))
        .route("/api/owner/pulse", get(owner_pulse_handler))
        .route("/api/local-order-hub/qr", get(local_order_hub_qr_handler))
        .route(
            "/api/local-order-hub/webhook/{provider}",
            post(aggregator_webhook_handler),
        )
        .route(
            "/customer-app",
            any(|req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(
                    req,
                    Some("/customer-app"),
                    None,
                )
                .await
            }),
        )
        .route(
            "/customer-app/manifest.json",
            any(|req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(
                    req,
                    Some("/customer-app/manifest.json"),
                    None,
                )
                .await
            }),
        )
        .route(
            "/customer-app/sw.js",
            any(|req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(
                    req,
                    Some("/customer-app/sw.js"),
                    None,
                )
                .await
            }),
        )
        .route("/api/core-admin/schema-health", post(schema_health_handler))
        .route("/api/failover/status", get(failover_status_handler))
        .route("/api/failover/promote", post(failover_promote_handler))
        .route("/api/failover/configure", post(failover_configure_handler))
        .route("/api/failover/heartbeat", post(failover_heartbeat_handler))
        .route(
            "/api/failover/check-election",
            post(failover_check_election_handler),
        )
        .route(
            "/api/failover/reconcile-events",
            post(failover_reconcile_events_handler),
        )
        .route("/api/backup/usb-mirror", post(usb_mirror_handler))
        .route("/api/backup/restore", post(usb_restore_handler))
        .route("/api/backup/recovery-qr", get(backup_recovery_qr_handler))
        .route("/api/migration/finalize", post(finalize_migration_handler))
        .route("/api/lan/ca.crt", get(lan_ca_handler))
        .route("/api/lan/trust-guide", get(lan_trust_guide_handler))
        .route("/api/settings/offline-mode", post(set_offline_mode_handler))
        .route(
            "/api/settings/whatsapp-toggle",
            post(set_whatsapp_toggle_handler),
        )
        .route(
            "/api/uploads/receipt-logo",
            post(upload_receipt_logo_handler),
        )
        .route("/api/eta/preview", post(eta_preview_handler))
        .route(
            "/api/network/validate-webhook",
            post(validate_webhook_url_handler),
        )
        .route("/api/iroh/verify-ticket", post(iroh_verify_ticket_handler))
        .route("/api/event-bus/recent", get(recent_events_handler))
        .route("/api/finance/wizard", post(finance_wizard_handler))
        .route("/api/finance/pulse", get(finance_pulse_handler))
        .route("/api/finance/accrue-overhead", post(finance_accrue_handler))
        .route("/api/finance/cpa-vault", get(finance_cpa_vault_handler))
        .route("/api/pos/checkout-v6", post(pos_checkout_v6_handler))
        .route(
            "/api/pos/partial-refund-v6",
            post(pos_partial_refund_v6_handler),
        )
        .route("/api/pos/blind-z-report", post(pos_blind_z_report_handler))
        .route("/api/payments/qr-intent", post(payments_qr_intent_handler))
        .route("/api/intel/run", post(intel_run_handler))
        .route(
            "/api/supply/three-way-match",
            post(supply_three_way_match_handler),
        )
        .route("/api/cctv/event", post(cctv_event_handler))
        .route("/api/messaging/dispatch", post(messaging_dispatch_handler))
        .route(
            "/api/mcp/2026-07-28",
            post(crate::mcp_native::handle_mcp_request),
        )
        .route("/api/security/break-glass", post(break_glass_handler))
        .route(
            "/api/diagnostics/scrubbed-bundle",
            get(scrubbed_bundle_handler),
        )
        .route("/api/diagnostics/store-doctor", get(store_doctor_handler))
        .route("/lite", get(lite_pos_handler))
        .merge(crate::routes_auth::auth_router())
        .merge(crate::frontend_parity::build_parity_router())
        .merge(crate::routes_v6_ext::v6_ext_router())
        .merge(crate::routes_catalog::build_catalog_router())
        .merge(crate::routes_inventory::build_inventory_router())
        .merge(crate::routes_printers_assets::build_printers_assets_router())
        .merge(crate::routes_tax::build_tax_router())
        .merge(crate::routes_global_ops::build_global_ops_router())
        .merge(crate::routes_enterprise_suite::build_enterprise_suite_router())
        .merge(crate::routes_commercial_openapi::build_commercial_openapi_router())
        .merge(crate::routes_global_fiscal_psp_ewa::build_global_fiscal_psp_ewa_router())
        .merge(crate::routes_business_os::build_business_os_router())
        .merge(crate::routes_moats_ops::build_moats_ops_router())
        .merge(crate::routes_orders_cash::orders_cash_router())
        .merge(crate::routes_kds_public::kds_public_router())
        .fallback_service(
            tower_http::services::ServeDir::new(resolve_frontend_out_dir())
                .append_index_html_on_directories(true),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            idempotency_dedup_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_and_rbac_middleware,
        ))
        .layer(cors)
        .with_state(state)
}

async fn idempotency_dedup_middleware(
    State(st): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use rusqlite::OptionalExtension as _;
    use sha2::{Digest as _, Sha256};

    let method = req.method().clone();
    if method != Method::POST
        && method != Method::PUT
        && method != Method::PATCH
        && method != Method::DELETE
    {
        return next.run(req).await;
    }

    let path = req.uri().path().to_string();
    if path == "/api/v6/thin-client/sync" {
        return next.run(req).await;
    }

    let Some(idem_key) = req
        .headers()
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return next.run(req).await;
    };

    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, 2 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(serde_json::json!({ "error": "Payload too large" })),
            )
                .into_response();
        }
    };
    let req_hash = hex::encode(Sha256::digest(&bytes));

    if let Ok(Some((prev_hash, prev_status, prev_body))) = st.db.read(|conn| {
        Ok(conn
            .query_row(
                "SELECT request_hash, response_status, response_body
                 FROM idempotency_keys
                 WHERE idempotency_key = ?1",
                [&idem_key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?)
    }) {
        if prev_hash != req_hash {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "error": "IDEMPOTENCY_KEY_REUSE_MISMATCH",
                    "idempotency_key": idem_key
                })),
            )
                .into_response();
        }
        let status = StatusCode::from_u16(prev_status as u16).unwrap_or(StatusCode::OK);
        return axum::response::Response::builder()
            .status(status)
            .header("Content-Type", "application/json")
            .header("X-Idempotent-Replay", "true")
            .body(axum::body::Body::from(prev_body))
            .unwrap_or_else(|_| StatusCode::OK.into_response());
    }

    let rebuilt = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
    let resp = next.run(rebuilt).await;
    let status = resp.status();
    let (resp_parts, resp_body) = resp.into_parts();
    let resp_bytes = axum::body::to_bytes(resp_body, 4 * 1024 * 1024)
        .await
        .unwrap_or_default();

    if status.is_success() {
        let resp_str = String::from_utf8_lossy(&resp_bytes).to_string();
        let status_code = status.as_u16() as i64;
        let _ = st
            .db
            .write(move |conn| {
                let now_ms = chrono::Utc::now().timestamp_millis();
                conn.execute(
                    "INSERT OR IGNORE INTO idempotency_keys
                     (idempotency_key, route, request_hash, response_status, response_body, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![idem_key, path, req_hash, status_code, resp_str, now_ms],
                )?;
                Ok(serde_json::json!({}))
            })
            .await;
    }

    axum::response::Response::from_parts(resp_parts, axum::body::Body::from(resp_bytes))
}

fn resolve_frontend_out_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ORDERIX_FRONTEND_DIR") {
        let candidate = PathBuf::from(&dir);
        tracing::info!(frontend_dir = %candidate.display(), source = "ORDERIX_FRONTEND_DIR", "frontend dir resolved");
        return candidate;
    }
    // Exe-relative search: walk ancestors of the running binary so packaged
    // installs work from any cwd (dev builds, systemd units, shortcuts, bundles).
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|p| p.to_path_buf());
        while let Some(parent) = dir {
            for rel in [
                "frontend/out",
                "../frontend/out",
                "resources/frontend/out",
                "../share/orderix/frontend/out",
                "../lib/OrderiX/frontend/out",
            ] {
                let candidate = parent.join(rel);
                if candidate.exists() {
                    tracing::info!(frontend_dir = %candidate.display(), source = "exe-relative", "frontend dir resolved");
                    return candidate;
                }
            }
            dir = parent.parent().map(|p| p.to_path_buf());
        }
    }
    for system_dir in [
        "/usr/share/orderix/frontend/out",
        "/usr/lib/OrderiX/frontend/out",
        "frontend/out",
    ] {
        let candidate = PathBuf::from(system_dir);
        if candidate.exists() {
            tracing::info!(frontend_dir = %candidate.display(), source = "system-or-cwd", "frontend dir resolved");
            return candidate;
        }
    }
    tracing::warn!(
        "frontend/out not found (env ORDERIX_FRONTEND_DIR, exe-relative, system paths, cwd all missed); /pos and /dashboard will 404 — set ORDERIX_FRONTEND_DIR or pass --frontend-dir"
    );
    PathBuf::from("../frontend/out")
}

pub fn build_kds_router(state: AppState) -> Router {
    let cors = build_cors_layer();
    Router::new()
        .route("/health", get(health_handler))
        .route("/api/health", get(health_handler))
        .route("/api/license/status", get(license_status_handler))
        .route("/ws", get(ws_handler))
        .route(
            "/kds",
            get(crate::routes_kds_public::kds_upgrade_or_page_handler),
        )
        .route("/ws/kds", get(crate::routes_kds_public::kds_ws_handler))
        .route("/api/kds/tickets", get(kds_tickets_handler))
        .route("/api/kds/tickets/{id}/stage", post(kds_bump_stage_handler))
        .merge(crate::routes_auth::auth_router())
        .merge(crate::frontend_parity::build_parity_router())
        .merge(crate::routes_kds_public::kds_public_router())
        .fallback_service(
            tower_http::services::ServeDir::new(resolve_frontend_out_dir())
                .append_index_html_on_directories(true),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_and_rbac_middleware,
        ))
        .layer(cors)
        .with_state(state)
}

pub fn build_pwa_router(state: AppState) -> Router {
    build_pwa_router_with_worker_port(state, None)
}

pub fn build_pwa_router_with_worker_port(state: AppState, worker_port: Option<u16>) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route(
            "/customer",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(
                    req,
                    Some("/customer-app"),
                    worker_port,
                )
                .await
            }),
        )
        .route(
            "/customer/manifest.json",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(
                    req,
                    Some("/customer-app/manifest.json"),
                    worker_port,
                )
                .await
            }),
        )
        .route(
            "/customer/sw.js",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(
                    req,
                    Some("/customer-app/sw.js"),
                    worker_port,
                )
                .await
            }),
        )
        .route(
            "/customer-app",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(req, None, worker_port)
                    .await
            }),
        )
        .route(
            "/customer-app/manifest.json",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(req, None, worker_port)
                    .await
            }),
        )
        .route(
            "/customer-app/sw.js",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(req, None, worker_port)
                    .await
            }),
        )
        .route(
            "/qr-menu",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(req, None, worker_port)
                    .await
            }),
        )
        .route(
            "/api/{*rest}",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(req, None, worker_port)
                    .await
            }),
        )
        .route(
            "/assets/{*rest}",
            any(move |req| async move {
                crate::frontend_parity::proxy_to_api_worker_with_options(req, None, worker_port)
                    .await
            }),
        )
        .route(
            "/shift-manager",
            get(|| async { axum::response::Redirect::temporary("/server-standalone/") }),
        )
        .route(
            "/waiter",
            get(|| async { axum::response::Redirect::temporary("/server-standalone/") }),
        )
        .route(
            "/menu",
            get(|| async { axum::response::Redirect::temporary("/kiosk") }),
        )
        .fallback_service(
            tower_http::services::ServeDir::new(resolve_frontend_out_dir())
                .append_index_html_on_directories(true),
        )
        .with_state(state)
}

pub fn build_sentinel_router(state: AppState) -> Router {
    Router::new()
        .route("/sentinel/health", get(sentinel_health_handler))
        .route("/sentinel/checkpoint", post(sentinel_checkpoint_handler))
        .route(
            "/sentinel/discover-peers",
            get(sentinel_discover_peers_handler),
        )
        .with_state(state)
}

async fn health_handler(State(st): State<AppState>) -> impl IntoResponse {
    let topology = st.topology.status();
    Json(serde_json::json!({
        "status": "ok",
        "service": "orderix-core",
        "version": env!("CARGO_PKG_VERSION"),
        "hwid": get_hardware_fingerprint(),
        "topology": topology,
    }))
}

async fn ws_handler(ws: WebSocketUpgrade, State(st): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws_client(socket, st))
}

async fn handle_ws_client(mut socket: WebSocket, st: AppState) {
    let mut rx = st.db.subscribe_deltas();
    while let Ok(evt) = rx.recv().await {
        if let Ok(txt) = serde_json::to_string(&evt)
            && socket.send(Message::Text(txt.into())).await.is_err()
        {
            break;
        }
    }
}

async fn license_status_handler(State(st): State<AppState>) -> impl IntoResponse {
    let pubkey = st.custom_license_pubkey_pem.clone();
    match st
        .db
        .read(move |conn| verify_stored_license(conn, pubkey.as_deref()))
    {
        Ok(status) => (
            StatusCode::OK,
            Json(serde_json::to_value(status).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LicenseActivateRequest {
    Envelope(LicenseFileEnvelope),
    UiWrapped {
        #[serde(rename = "tierKeyContent")]
        tier_key_content: String,
    },
}

async fn license_activate_handler(
    State(st): State<AppState>,
    Json(req): Json<LicenseActivateRequest>,
) -> impl IntoResponse {
    let env = match req {
        LicenseActivateRequest::Envelope(env) => env,
        LicenseActivateRequest::UiWrapped { tier_key_content } => {
            match serde_json::from_str::<LicenseFileEnvelope>(tier_key_content.trim()) {
                Ok(parsed) => parsed,
                Err(e) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({
                            "success": false,
                            "error": format!("Invalid license file JSON: {e}"),
                        })),
                    )
                        .into_response();
                }
            }
        }
    };
    let pubkey = st.custom_license_pubkey_pem.clone();
    match st
        .db
        .write(move |conn| {
            let status = activate_license_record(conn, &env, pubkey.as_deref())?;
            let mut value = serde_json::to_value(&status)?;
            if let Some(obj) = value.as_object_mut() {
                obj.insert("success".to_string(), serde_json::json!(status.valid));
            }
            Ok(value)
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "success": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
    limit: Option<usize>,
}

async fn catalog_search_handler(
    State(st): State<AppState>,
    Query(params): Query<SearchQuery>,
) -> impl IntoResponse {
    let q = params.q.unwrap_or_default();
    let limit = params.limit.unwrap_or(50);
    let t0 = std::time::Instant::now();
    let hits = st.search.search(&q, limit);
    let elapsed_us = t0.elapsed().as_micros();
    Json(serde_json::json!({
        "items": hits,
        "elapsed_us": elapsed_us,
    }))
}

async fn catalog_reload_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| st.search.reload_from_db(conn)) {
        Ok(count) => (
            StatusCode::OK,
            Json(serde_json::json!({ "indexed": count })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct OrdersListQuery {
    start_date: Option<String>,
    end_date: Option<String>,
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list_orders_handler(
    State(st): State<AppState>,
    Query(q): Query<OrdersListQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(100).clamp(1, 5000);
    let res = st.db.read(|conn| {
        let mut sql = String::from(
            "SELECT id, order_number, daily_token, type, status, table_id, customer_id, shift_id, business_date, subtotal, tax_amount, total, payment_method, created_at
             FROM orders WHERE 1=1",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(ref sd) = q.start_date
            && !sd.trim().is_empty()
        {
            sql.push_str(" AND COALESCE(business_date, substr(created_at, 1, 10)) >= ?");
            params.push(sd.clone().into());
        }
        if let Some(ref ed) = q.end_date
            && !ed.trim().is_empty()
        {
            sql.push_str(" AND COALESCE(business_date, substr(created_at, 1, 10)) <= ?");
            params.push(ed.clone().into());
        }
        if let Some(ref s) = q.search
            && !s.trim().is_empty()
        {
            sql.push_str(" AND (order_number LIKE ? OR id LIKE ? OR COALESCE(payment_method,'') LIKE ?)");
            let pat = format!("%{}%", s.trim());
            params.push(pat.clone().into());
            params.push(pat.clone().into());
            params.push(pat.into());
        }
        if let Some(ref c) = q.cursor
            && !c.trim().is_empty()
        {
            sql.push_str(" AND created_at < ?");
            params.push(c.clone().into());
        }
        sql.push_str(" ORDER BY created_at DESC LIMIT ?");
        params.push(limit.into());

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "order_number": r.get::<_, String>(1)?,
                "daily_token": r.get::<_, Option<i64>>(2)?,
                "type": r.get::<_, String>(3)?,
                "status": r.get::<_, String>(4)?,
                "table_id": r.get::<_, Option<String>>(5)?,
                "customer_id": r.get::<_, Option<String>>(6)?,
                "shift_id": r.get::<_, Option<String>>(7)?,
                "business_date": r.get::<_, Option<String>>(8)?,
                "subtotal": r.get::<_, f64>(9)?,
                "tax_amount": r.get::<_, f64>(10)?,
                "total": r.get::<_, f64>(11)?,
                "payment_method": r.get::<_, Option<String>>(12)?,
                "created_at": r.get::<_, String>(13)?,
            }))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        let next_cursor = out.last().and_then(|v| v["created_at"].as_str().map(str::to_string));
        Ok(serde_json::json!({ "orders": out, "next_cursor": next_cursor }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct CreateOrderItemReq {
    product_id: String,
    #[serde(default)]
    product_name: String,
    variant_id: Option<String>,
    addon_ids: Option<Vec<String>>,
    quantity: f64,
    #[serde(default)]
    unit_price: f64,
}

#[derive(Deserialize)]
struct CreateOrderReq {
    #[serde(alias = "type")]
    order_type: Option<String>,
    status: Option<String>,
    table_id: Option<String>,
    shift_id: Option<String>,
    business_date: Option<String>,
    items: Vec<CreateOrderItemReq>,
    actor_user_id: Option<String>,
}

async fn create_order_handler(
    State(st): State<AppState>,
    Json(req): Json<CreateOrderReq>,
) -> impl IntoResponse {
    // ── License grace enforcement (A1-10) ────────────────────────────────
    // COMMUNITY tier has no expiry. All other tiers block order creation
    // when the license has been expired beyond the 7-day grace window.
    {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let grace_ms: i64 = 7 * 24 * 60 * 60 * 1_000;
        if let Ok(license_expired) = st.db.read(move |conn| {
            let row = conn.query_row(
                "SELECT tier, expires_at FROM license_state ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
            );
            match row {
                Ok((tier, Some(exp))) if tier != "COMMUNITY" => Ok(now_ms > exp + grace_ms),
                _ => Ok(false),
            }
        }) && license_expired
        {
            return (
                StatusCode::PAYMENT_REQUIRED,
                Json(serde_json::json!({
                    "error": "license_expired",
                    "upgrade_url": "https://orderix.app/pricing"
                })),
            )
                .into_response();
        }
    }
    // ── end license check ─────────────────────────────────────────────────
    if req.items.is_empty() || req.items.len() > 200 {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "items must contain between 1 and 200 entries" })),
        )
            .into_response();
    }
    if let Some(ref tid) = req.table_id
        && let Err(msg) = validate_resource_id(tid, "table_id")
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    if let Some(ref sid) = req.shift_id
        && let Err(msg) = validate_resource_id(sid, "shift_id")
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    for item in &req.items {
        if let Err(msg) = validate_resource_id(&item.product_id, "product_id") {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg.to_string() })),
            )
                .into_response();
        }
        // product_name/unit_price are optional on the wire: the resolver
        // below fills them from the products table. Only bound-check when
        // the client actually supplied a value.
        if !item.product_name.trim().is_empty()
            && let Err(msg) = validate_bounded_str(&item.product_name, "product_name", 256)
        {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({ "error": msg.to_string() })),
            )
                .into_response();
        }
        if let Err(msg) = validate_positive_f64(item.quantity, "quantity") {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({ "error": msg.to_string() })),
            )
                .into_response();
        }
        if let Err(msg) = validate_non_negative_f64(item.unit_price, "unit_price") {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({ "error": msg.to_string() })),
            )
                .into_response();
        }
    }
    let db_clone = st.db.clone();
    let res = st
        .db
        .write(move |conn| {
            let order_id = Uuid::new_v4().to_string();
            let bdate = req
                .business_date
                .unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
            let token: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(daily_token), 0) + 1 FROM orders WHERE business_date = ?1",
                    [&bdate],
                    |r| r.get(0),
                )
                .unwrap_or(1);
            let order_number = format!("ORD-{}-{token:04}", bdate.replace('-', ""));
            let actor = req.actor_user_id.unwrap_or_else(|| "cashier".to_string());
            let o_type = req.order_type.unwrap_or_else(|| "dine_in".to_string());

            type ResolvedOrderItem = (String, String, Option<String>, Option<Vec<String>>, f64, f64);
            let mut subtotal = 0.0;
            let mut resolved_items: Vec<ResolvedOrderItem> =
                Vec::with_capacity(req.items.len());
            for item in &req.items {
                let db_row: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT COALESCE(name, ''), COALESCE(price_minor, 0) FROM products WHERE id = ?1",
                        [&item.product_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let (name, price) = match db_row {
                    Some((db_name, db_price_minor)) => {
                        let name = if item.product_name.is_empty() {
                            db_name
                        } else {
                            item.product_name.clone()
                        };
                        (name, db_price_minor as f64 / 100.0)
                    }
                    None => {
                        let name = if item.product_name.is_empty() {
                            "Item".to_string()
                        } else {
                            item.product_name.clone()
                        };
                        (name, item.unit_price)
                    }
                };
                subtotal += item.quantity * price;
                resolved_items.push((
                    item.product_id.clone(),
                    name,
                    item.variant_id.clone(),
                    item.addon_ids.clone(),
                    item.quantity,
                    price,
                ));
            }
            let subtotal = round2(subtotal);
            let subtotal_minor = major_to_minor(subtotal);
            let (service_charge_minor, tax_minor, total_minor) =
                crate::accounting::compute_order_charges_minor(conn, &o_type, subtotal_minor);
            let tax_amount = tax_minor as f64 / 100.0;
            let service_charge = service_charge_minor as f64 / 100.0;
            let total = total_minor as f64 / 100.0;
            let bdate = crate::accounting::business_date_for_store(conn);

            let initial_status = req.status.unwrap_or_else(|| "pending".to_string());
            conn.execute(
                "INSERT INTO orders (id, order_number, daily_token, type, status, table_id, user_id, shift_id, business_date, subtotal, tax_amount, total, subtotal_minor, tax_amount_minor, service_charge_minor, total_minor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                rusqlite::params![&order_id, &order_number, token, &o_type, &initial_status, &req.table_id, &actor, &req.shift_id, &bdate, subtotal, tax_amount, total, subtotal_minor, tax_minor, service_charge_minor, total_minor],
            )?;
            let _ = service_charge;

            let mut item_rows = Vec::with_capacity(resolved_items.len());
            for (product_id, product_name, variant_id, addon_ids, quantity, unit_price) in &resolved_items {
                let line_total = round2(quantity * unit_price);
                conn.execute(
                    "INSERT INTO order_items (order_id, product_id, product_name, variant_id, quantity, unit_price, subtotal, total, status, unit_price_minor, subtotal_minor, total_minor)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10, ?10)",
                    rusqlite::params![&order_id, product_id, product_name, variant_id, quantity, unit_price, line_total, &initial_status, major_to_minor(*unit_price), major_to_minor(line_total)],
                )?;
                let item_id = conn.last_insert_rowid();
                item_rows.push(serde_json::json!({
                    "id": item_id,
                    "order_id": order_id,
                    "product_id": product_id,
                    "product_name": product_name,
                    "variant_id": variant_id,
                    "quantity": quantity,
                    "unit_price": unit_price,
                    "subtotal": line_total,
                    "total": line_total,
                    "status": initial_status,
                }));
                let bom_lines = resolve_item_bom_lines(
                    conn,
                    product_id,
                    *quantity,
                    variant_id.as_deref(),
                    addon_ids.as_deref().unwrap_or(&[]),
                )?;
                if !bom_lines.is_empty() {
                    apply_bom_stock_delta(conn, &bom_lines, -1.0, "pos_sale", &order_id, &actor)?;
                }
            }
            if let Some(ref tid) = req.table_id {
                conn.execute("UPDATE tables SET status = 'occupied' WHERE id = ?1", [tid])?;
            }
            Ok(serde_json::json!({
                "id": order_id,
                "order_number": order_number,
                "daily_token": token,
                "subtotal": subtotal,
                "tax_amount": tax_amount,
                "round_off": 0.0,
                "total": total,
                "order": {
                    "id": order_id,
                    "order_number": order_number,
                    "daily_token": token,
                    "status": initial_status,
                    "subtotal": subtotal,
                    "tax_amount": tax_amount,
                    "round_off": 0.0,
                    "total": total,
                    "items": item_rows,
                }
            }))
        })
        .await;
    match res {
        Ok(v) => {
            db_clone.emit_delta("order_created", v.clone());
            (StatusCode::CREATED, Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct TransferTableReq {
    target_table_id: String,
}

async fn transfer_order_table_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    Json(req): Json<TransferTableReq>,
) -> impl IntoResponse {
    let res = st
        .db
        .write(move |conn| {
            let old_table: Option<String> = conn
                .query_row("SELECT table_id FROM orders WHERE id = ?1", [&order_id], |r| r.get(0))
                .ok()
                .flatten();
            conn.execute(
                "UPDATE orders SET table_id = ?1, updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![&req.target_table_id, &order_id],
            )?;
            if let Some(old) = old_table {
                conn.execute("UPDATE tables SET status = 'available' WHERE id = ?1", [old])?;
            }
            conn.execute("UPDATE tables SET status = 'occupied' WHERE id = ?1", [&req.target_table_id])?;
            Ok(serde_json::json!({ "ok": true, "order_id": order_id, "table_id": req.target_table_id }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SplitOrderReq {
    ways: usize,
}

async fn split_order_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    Json(req): Json<SplitOrderReq>,
) -> impl IntoResponse {
    if let Err(msg) = validate_resource_id(&order_id, "order_id") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    if req.ways < 2 || req.ways > 20 {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "ways must be between 2 and 20" })),
        )
            .into_response();
    }
    let ways = req.ways;
    let res = st
        .db
        .write(move |conn| {
            let total: f64 =
                conn.query_row("SELECT total FROM orders WHERE id = ?1", [&order_id], |r| {
                    r.get(0)
                })?;
            let per_share = round2(total / ways as f64);
            let mut bill_ids = Vec::new();
            let prefix = order_id.get(..6).unwrap_or(order_id.as_str());
            for i in 0..ways {
                let bid = Uuid::new_v4().to_string();
                let share = if i == ways - 1 {
                    round2(total - per_share * (ways - 1) as f64)
                } else {
                    per_share
                };
                conn.execute(
                    "INSERT INTO bills (id, bill_number, order_id, total, balance, payment_status)
                     VALUES (?1, ?2, ?3, ?4, ?4, 'unpaid')",
                    rusqlite::params![&bid, format!("SPL-{prefix}-{}", i + 1), &order_id, share],
                )?;
                bill_ids.push(serde_json::json!({ "bill_id": bid, "amount": share }));
            }
            Ok(serde_json::json!({ "ok": true, "splits": bill_ids }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SettleOrderReq {
    payment_method: Option<String>,
    paid_amount: Option<f64>,
    shift_id: Option<String>,
}

async fn settle_order_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    Json(req): Json<SettleOrderReq>,
) -> impl IntoResponse {
    if let Err(msg) = validate_resource_id(&order_id, "order_id") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    if let Some(p) = req.paid_amount
        && let Err(msg) = validate_non_negative_f64(p, "paid_amount")
    {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    let res = st
        .db
        .write(move |conn| {
            let (total, subtotal, table_id): (f64, f64, Option<String>) = conn.query_row(
                "SELECT total, COALESCE(subtotal, 0.0), table_id FROM orders WHERE id = ?1",
                [&order_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let paid = req.paid_amount.unwrap_or(total);
            let method = req.payment_method.unwrap_or_else(|| "cash".to_string());
            let cash_received = if method.eq_ignore_ascii_case("cash") {
                paid
            } else {
                0.0
            };
            let bid = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO bills (id, bill_number, order_id, shift_id, subtotal, total, paid_amount, tendered_amount, balance, payment_status, payment_method, paid_at, subtotal_minor, total_minor, paid_amount_minor, tendered_amount_minor, cash_received)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 0, 'paid', ?8, datetime('now'), ?9, ?10, ?7, ?7, ?11)",
                rusqlite::params![&bid, format!("BILL-{}", &bid[..8].to_uppercase()), &order_id, &req.shift_id, subtotal, total, paid, &method, major_to_minor(subtotal), major_to_minor(total), cash_received],
            )?;
            conn.execute(
                "UPDATE orders SET status = 'completed', payment_method = ?1, settled_at = datetime('now'), updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![&method, &order_id],
            )?;
            if let Some(tid) = table_id {
                conn.execute("UPDATE tables SET status = 'available' WHERE id = ?1", [tid])?;
            }
            let _ = orderix_db::emit_event(
                conn,
                "order.paid",
                "ORDER",
                &order_id,
                "branch-1",
                "pos-1",
                &serde_json::json!({ "bill_id": bid, "paid": paid, "method": method }),
            );
            Ok(serde_json::json!({ "ok": true, "bill_id": bid, "status": "completed", "paid": paid }))
        })
        .await;
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn receive_po_handler(
    State(st): State<AppState>,
    AxumPath(po_id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| receive_purchase_order(conn, &po_id, "manager"))
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn auto_restock_low_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .write(|conn| {
            let po_ids = generate_draft_pos_for_low_stock(conn, "system")?;
            Ok(serde_json::json!({ "created_po_ids": po_ids, "count": po_ids.len() }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn low_stock_alerts_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(list_low_stock_alerts) {
        Ok(alerts) => (
            StatusCode::OK,
            Json(serde_json::json!({ "alerts": alerts })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct RenderZReq {
    shift_id: Option<String>,
    business_date: String,
    period_start: String,
    period_end: String,
    opening_cash_minor: Option<i64>,
    actual_cash_minor: Option<i64>,
    opening_cash: Option<f64>,
    actual_cash: Option<f64>,
    lang: Option<String>,
    paper_width_mm: Option<u16>,
    raster: Option<bool>,
    open_drawer: Option<bool>,
}

async fn render_z_escpos_handler(
    State(st): State<AppState>,
    Json(req): Json<RenderZReq>,
) -> impl IntoResponse {
    let opening_minor = req
        .opening_cash_minor
        .unwrap_or_else(|| (req.opening_cash.unwrap_or(0.0) * 100.0).round() as i64);
    let actual_minor = req
        .actual_cash_minor
        .unwrap_or_else(|| (req.actual_cash.unwrap_or(0.0) * 100.0).round() as i64);

    let summary = match st.db.read(|conn| {
        build_shift_z_report(
            conn,
            req.shift_id.as_deref(),
            &req.business_date,
            &req.period_start,
            &req.period_end,
            opening_minor,
            actual_minor,
        )
    }) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let width_mm = req.paper_width_mm.unwrap_or(80);
    let lang = req.lang.as_deref().unwrap_or("ar");
    let lines = build_center_column_z_lines(&(&summary).into(), lang, width_mm);
    let bytes = if req.raster.unwrap_or(true) {
        render_raster_escpos(
            &lines,
            PaperWidth::from_mm(width_mm),
            req.open_drawer.unwrap_or(false),
        )
    } else {
        render_fast_english_text_escpos(&lines, req.open_drawer.unwrap_or(false))
    };
    use base64::Engine as _;
    Json(serde_json::json!({
        "columns": PaperWidth::from_mm(width_mm).columns(),
        "dot_width": PaperWidth::from_mm(width_mm).dot_width(),
        "escpos_base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
        "byte_len": bytes.len(),
    }))
    .into_response()
}

async fn discover_printers_handler() -> impl IntoResponse {
    let peers = tokio::task::spawn_blocking(|| {
        discover_mdns_services("_pdl-datastream._tcp.local.", Duration::from_millis(600))
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    Json(serde_json::json!({ "printers": peers }))
}

async fn owner_pulse_handler(State(st): State<AppState>) -> impl IntoResponse {
    let res = st.db.read(|conn| {
        let net_sales: f64 = conn.query_row(
            "SELECT COALESCE(SUM(total), 0) FROM orders WHERE status != 'cancelled'",
            [],
            |r| r.get(0),
        )?;
        let low_stock = list_low_stock_alerts(conn)?;
        let license = verify_stored_license(conn, None)?;
        let anomalies: i64 =
            conn.query_row("SELECT COUNT(*) FROM pos_anomaly_logs", [], |r| r.get(0))?;
        let mut stmt = conn.prepare(
            "SELECT p.id, p.name, p.price, COALESCE(SUM(oi.quantity), 0) AS sold
             FROM products p
             LEFT JOIN order_items oi ON oi.product_id = p.id AND oi.status != 'refunded'
             WHERE p.deleted_at IS NULL AND p.is_active = 1
             GROUP BY p.id
             LIMIT 100",
        )?;
        let matrix: Vec<serde_json::Value> = stmt
            .query_map([], |r| {
                let price: f64 = r.get(2)?;
                let sold: f64 = r.get(3)?;
                let classification = if sold >= 5.0 && price >= 40.0 {
                    "Star"
                } else if sold >= 5.0 {
                    "Plowhorse"
                } else if price >= 40.0 {
                    "Puzzle"
                } else {
                    "Dog"
                };
                Ok(serde_json::json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "price": price,
                    "units_sold": sold,
                    "classification": classification,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({
            "net_sales": round2(net_sales),
            "low_stock_count": low_stock.len(),
            "anomalies_count": anomalies,
            "license": license,
            "matrix": matrix,
        }))
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct QrQuery {
    url: String,
}

async fn local_order_hub_qr_handler(Query(q): Query<QrQuery>) -> impl IntoResponse {
    match QrCode::new(q.url.as_bytes()) {
        Ok(code) => {
            let svg_str = code.render::<svg::Color>().min_dimensions(240, 240).build();
            Json(serde_json::json!({
                "url": q.url,
                "svg": svg_str,
            }))
            .into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn aggregator_webhook_handler(
    State(st): State<AppState>,
    AxumPath(provider): AxumPath<String>,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    let allowed = matches!(
        provider.as_str(),
        "talabat" | "elmenus" | "instashop" | "generic"
    );
    if !allowed {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "unknown aggregator provider" })),
        )
            .into_response();
    }
    let ext_id = payload
        .get("order_id")
        .or_else(|| payload.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("ext-unknown")
        .to_string();
    let payload_str = payload.to_string();
    match st
        .db
        .write(move |conn| {
            let id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO webhook_deliveries (id, provider, external_order_id, payload_json, status)
                 VALUES (?1, ?2, ?3, ?4, 'accepted')",
                rusqlite::params![&id, &provider, &ext_id, &payload_str],
            )?;
            Ok(serde_json::json!({ "ok": true, "delivery_id": id, "provider": provider }))
        })
        .await
    {
        Ok(v) => (StatusCode::ACCEPTED, Json(v)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn schema_health_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .write(|conn| Ok(serde_json::to_value(run_safe_schema_health(conn)?)?))
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn failover_status_handler(State(st): State<AppState>) -> impl IntoResponse {
    Json(st.topology.status())
}

async fn failover_promote_handler(State(st): State<AppState>) -> impl IntoResponse {
    Json(st.topology.promote_to_primary())
}

#[derive(Deserialize)]
struct FailoverConfigureReq {
    role: NodeTopologyRole,
    primary_hub_url: Option<String>,
    auto_failover_timeout_ms: Option<i64>,
}

async fn failover_configure_handler(
    State(st): State<AppState>,
    Json(req): Json<FailoverConfigureReq>,
) -> impl IntoResponse {
    Json(
        st.topology
            .configure_node(req.role, req.primary_hub_url, req.auto_failover_timeout_ms),
    )
}

#[derive(Deserialize)]
struct FailoverHeartbeatReq {
    node_id: String,
    epoch: u64,
    snapshot_sha256: Option<String>,
}

async fn failover_heartbeat_handler(
    State(st): State<AppState>,
    Json(req): Json<FailoverHeartbeatReq>,
) -> impl IntoResponse {
    let now_ms = chrono::Utc::now().timestamp_millis();
    match st
        .topology
        .receive_heartbeat(&req.node_id, req.epoch, req.snapshot_sha256, now_ms)
    {
        Ok(status) => (
            StatusCode::OK,
            Json(serde_json::json!({ "accepted": true, "status": status })),
        )
            .into_response(),
        Err(active_epoch) => (
            StatusCode::CONFLICT,
            [(
                HeaderName::from_static("x-orderix-fenced-epoch"),
                active_epoch.to_string(),
            )],
            Json(serde_json::json!({
                "accepted": false,
                "fenced": true,
                "caller_epoch": req.epoch,
                "active_epoch": active_epoch,
                "reason": "stale primary epoch fenced to prevent split-brain",
            })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct FailoverCheckReq {
    simulated_elapsed_ms: Option<i64>,
}

async fn failover_check_election_handler(
    State(st): State<AppState>,
    body: Option<Json<FailoverCheckReq>>,
) -> impl IntoResponse {
    let extra = body
        .and_then(|b| b.simulated_elapsed_ms)
        .unwrap_or(0)
        .max(0);
    let now_ms = chrono::Utc::now().timestamp_millis() + extra;
    let (promoted, status) = st.topology.check_auto_failover(now_ms);
    Json(serde_json::json!({ "auto_promoted": promoted, "status": status }))
}

#[derive(Deserialize)]
struct ReplayEventItem {
    event_id: String,
    order_number: Option<String>,
    order_type: Option<String>,
    total_minor: Option<i64>,
}

#[derive(Deserialize)]
struct ReconcileEventsReq {
    events: Vec<ReplayEventItem>,
}

async fn failover_reconcile_events_handler(
    State(st): State<AppState>,
    Json(req): Json<ReconcileEventsReq>,
) -> impl IntoResponse {
    let topo = st.topology.clone();
    match st
        .db
        .write(move |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS failover_replayed_events (
                    event_id TEXT PRIMARY KEY,
                    order_id TEXT,
                    replayed_at TEXT NOT NULL DEFAULT (datetime('now'))
                );",
            )?;
            let mut replayed = 0u64;
            let mut duplicates_skipped = 0u64;
            for ev in req.events {
                let exists: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM failover_replayed_events WHERE event_id = ?1",
                        [&ev.event_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                if exists > 0 {
                    duplicates_skipped += 1;
                    continue;
                }
                let oid = format!("replay-{}", ev.event_id);
                let num = ev.order_number.unwrap_or_else(|| format!("RPL-{}", ev.event_id));
                let otype = ev.order_type.unwrap_or_else(|| "takeaway".into());
                let tot_minor = ev.total_minor.unwrap_or(0);
                let bdate = crate::accounting::business_date_for_store(conn);
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO orders (id, order_number, type, status, business_date, subtotal, total, subtotal_minor, total_minor)
                     VALUES (?1, ?2, ?3, 'open', ?4, ?5, ?5, ?6, ?6)",
                    rusqlite::params![oid, num, otype, bdate, tot_minor as f64 / 100.0, tot_minor],
                );
                conn.execute(
                    "INSERT INTO failover_replayed_events (event_id, order_id) VALUES (?1, ?2)",
                    rusqlite::params![ev.event_id, oid],
                )?;
                replayed += 1;
            }
            Ok(serde_json::json!({
                "replayed": replayed,
                "duplicates_skipped": duplicates_skipped,
            }))
        })
        .await
    {
        Ok(val) => {
            if let Some(n) = val["replayed"].as_u64() {
                topo.record_replayed_events(n);
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct UsbMirrorReq {
    mirror_dir: String,
    passphrase: String,
}

async fn usb_mirror_handler(
    State(st): State<AppState>,
    Json(req): Json<UsbMirrorReq>,
) -> impl IntoResponse {
    let db_path = st.db.db_path().to_path_buf();
    let mirror = PathBuf::from(&req.mirror_dir);
    match tokio::task::spawn_blocking(move || {
        write_encrypted_usb_mirror(&db_path, &mirror, &req.passphrase)
    })
    .await
    {
        Ok(Ok((path, manifest))) => Json(serde_json::json!({
            "ok": true,
            "encrypted_path": path,
            "manifest": manifest,
        }))
        .into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct UsbRestoreReq {
    enc_path: String,
    manifest_path: String,
    passphrase: String,
    out_db_path: String,
}

async fn usb_restore_handler(Json(req): Json<UsbRestoreReq>) -> impl IntoResponse {
    match tokio::task::spawn_blocking(move || {
        verify_and_restore_encrypted_backup(
            &PathBuf::from(&req.enc_path),
            &PathBuf::from(&req.manifest_path),
            &req.passphrase,
            &PathBuf::from(&req.out_db_path),
        )
    })
    .await
    {
        Ok(Ok(sha)) => {
            Json(serde_json::json!({ "ok": true, "plaintext_sha256": sha })).into_response()
        }
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct RecoveryQrQuery {
    passphrase: Option<String>,
}

async fn backup_recovery_qr_handler(Query(q): Query<RecoveryQrQuery>) -> impl IntoResponse {
    let passphrase = q
        .passphrase
        .or_else(|| std::env::var("ORDERIX_RECOVERY_PASSPHRASE").ok())
        .unwrap_or_default();
    match generate_recovery_passphrase_qr_svg(&passphrase) {
        Ok(svg) => Json(serde_json::json!({ "ok": true, "svg": svg })).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct FinalizeMigrationReq {
    source_flocafe_db: String,
    target_orderix_db: Option<String>,
}

async fn finalize_migration_handler(
    State(st): State<AppState>,
    Json(req): Json<FinalizeMigrationReq>,
) -> impl IntoResponse {
    let src = PathBuf::from(&req.source_flocafe_db);
    let dst = req
        .target_orderix_db
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| st.db.db_path().to_path_buf());
    match tokio::task::spawn_blocking(move || finalize_flocafe_migration(&src, &dst)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn lan_ca_handler(State(st): State<AppState>) -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-x509-ca-cert"),
        )],
        st.lan_tls.ca_cert_pem.clone(),
    )
}

async fn lan_trust_guide_handler(State(st): State<AppState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "ca_sha256": st.lan_tls.ca_sha256,
        "windows_guide": st.lan_tls.windows_trust_guide,
    }))
}

#[derive(Deserialize)]
struct ToggleReq {
    enabled: bool,
}

async fn set_offline_mode_handler(
    State(st): State<AppState>,
    Json(req): Json<ToggleReq>,
) -> impl IntoResponse {
    *st.offline_mode.write().await = req.enabled;
    Json(serde_json::json!({ "offline_mode": req.enabled }))
}

async fn set_whatsapp_toggle_handler(
    State(st): State<AppState>,
    Json(req): Json<ToggleReq>,
) -> impl IntoResponse {
    *st.wa_enabled.write().await = req.enabled;
    crate::security::sync_whatsapp_sidecar(
        req.enabled,
        st.wa_enabled.clone(),
        3001,
        "whatsapp-auth".to_string(),
    );
    Json(serde_json::json!({ "whatsapp_enabled": req.enabled }))
}

async fn upload_receipt_logo_handler(body: axum::body::Bytes) -> impl IntoResponse {
    match validate_image_magic(&body) {
        Ok(mime) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "mime": mime, "bytes": body.len() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct EtaPreviewReq {
    receipt_number: String,
    previous_uuid: Option<String>,
    issuer_rin: String,
    issuer_branch_code: String,
    total_sales: f64,
    net_amount: f64,
    tax_total: f64,
    payment_method: Option<String>,
}

async fn eta_preview_handler(Json(req): Json<EtaPreviewReq>) -> impl IntoResponse {
    let serializer = EgyptianEtaV1Serializer;
    let input = EtaReceiptInput {
        receipt_number: req.receipt_number,
        previous_uuid: req.previous_uuid,
        issuer_rin: req.issuer_rin,
        issuer_branch_code: req.issuer_branch_code,
        issued_at_utc: chrono::Utc::now().to_rfc3339(),
        currency: "EGP".to_string(),
        total_sales: req.total_sales,
        net_amount: req.net_amount,
        tax_total: req.tax_total,
        taxes: vec![EtaTaxLine {
            tax_type: "T1".to_string(),
            sub_type: "V009".to_string(),
            rate: 14.0,
            amount: req.tax_total,
        }],
        payment_method: req.payment_method.unwrap_or_else(|| "C".to_string()),
    };
    match serializer.serialize_receipt(&input) {
        Ok(c) => (
            StatusCode::OK,
            Json(serde_json::to_value(c).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct IrohTicketReq {
    ticket: String,
}

async fn iroh_verify_ticket_handler(Json(req): Json<IrohTicketReq>) -> impl IntoResponse {
    match orderix_iroh::OrderixIrohNode::decode_ticket(&req.ticket) {
        Ok(decoded) => (
            StatusCode::OK,
            Json(serde_json::json!({ "valid": true, "ticket": decoded })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "valid": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ValidateUrlReq {
    url: String,
}

async fn validate_webhook_url_handler(
    State(st): State<AppState>,
    Json(req): Json<ValidateUrlReq>,
) -> impl IntoResponse {
    let offline = *st.offline_mode.read().await;
    match validate_outbound_url(&req.url, offline) {
        Ok(u) => (
            StatusCode::OK,
            Json(serde_json::json!({ "allowed": true, "url": u.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "allowed": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn kds_tickets_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT o.id, o.order_number, o.daily_token, o.status, o.table_id, o.created_at
             FROM orders o
             WHERE o.status IN ('open', 'pending', 'preparing', 'ready')
             ORDER BY o.created_at ASC",
        )?;
        let rows: Vec<serde_json::Value> = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "id": r.get::<_, String>(0)?,
                    "order_number": r.get::<_, String>(1)?,
                    "daily_token": r.get::<_, Option<i64>>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "table_id": r.get::<_, Option<String>>(4)?,
                    "created_at": r.get::<_, String>(5)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({ "tickets": rows }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct KdsBumpReq {
    stage: String,
}

async fn kds_bump_stage_handler(
    State(st): State<AppState>,
    AxumPath(order_id): AxumPath<String>,
    Json(req): Json<KdsBumpReq>,
) -> impl IntoResponse {
    if !matches!(req.stage.as_str(), "preparing" | "ready" | "served") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid KDS stage" })),
        )
            .into_response();
    }
    let stage = req.stage;
    let db_clone = st.db.clone();
    match st
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE orders SET status = ?1, updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![&stage, &order_id],
            )?;
            conn.execute(
                "UPDATE order_items SET status = ?1, updated_at = datetime('now') WHERE order_id = ?2",
                rusqlite::params![&stage, &order_id],
            )?;
            Ok(serde_json::json!({ "ok": true, "order_id": order_id, "stage": stage }))
        })
        .await
    {
        Ok(v) => {
            db_clone.emit_delta("kds_stage_updated", v.clone());
            (StatusCode::OK, Json(v)).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": e.to_string() }))).into_response(),
    }
}

async fn sentinel_health_handler(
    State(st): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
) -> impl IntoResponse {
    if !st.sentinel_limiter.allow(&addr.ip().to_string()) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "rate limit exceeded" })),
        )
            .into_response();
    }
    Json(serde_json::json!({
        "service": "orderix-sentinel",
        "port": 3009,
        "status": "healthy",
        "hwid": get_hardware_fingerprint(),
    }))
    .into_response()
}

async fn sentinel_checkpoint_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.checkpoint_and_verify().await {
        Ok(integrity) => (
            StatusCode::OK,
            Json(serde_json::json!({ "integrity": integrity })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn sentinel_discover_peers_handler() -> impl IntoResponse {
    let peers = tokio::task::spawn_blocking(|| {
        discover_mdns_services("_orderix._tcp.local.", Duration::from_millis(500))
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    Json(serde_json::json!({ "peers": peers }))
}

pub async fn start_unified_servers(state: AppState, bind_host: [u8; 4]) -> Result<()> {
    let db_path = state.db.db_path().to_path_buf();
    start_nightly_backup_scheduler(db_path.clone(), state.data_dir.join("backups"));
    orderix_print::spawn_print_jobs_worker(db_path.clone());
    crate::messaging_omnichannel::spawn_outbox_drainer_worker(db_path.clone());
    crate::workforce_cctv::spawn_cctv_pdpl_purge_worker(db_path);
    let watcher_topo = state.topology.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let (promoted, status) =
                watcher_topo.check_auto_failover(chrono::Utc::now().timestamp_millis());
            if promoted {
                tracing::warn!(
                    epoch = status.epoch,
                    node_id = %status.node_id,
                    "WarmStandby auto-promoted to PrimaryHub after heartbeat timeout"
                );
            }
        }
    });
    let api_addr = SocketAddr::from((bind_host, 3001));
    let kds_addr = SocketAddr::from((bind_host, 3002));
    let pwa_addr = SocketAddr::from((bind_host, 3003));
    let sentinel_addr = SocketAddr::from((bind_host, 3009));

    let api_router = build_api_router(state.clone());
    let kds_router = build_kds_router(state.clone());
    let pwa_router = build_pwa_router(state.clone());
    let sentinel_router = build_sentinel_router(state);

    let api_listener = tokio::net::TcpListener::bind(api_addr).await?;
    let kds_listener = tokio::net::TcpListener::bind(kds_addr).await?;
    let pwa_listener = tokio::net::TcpListener::bind(pwa_addr).await?;
    let sentinel_listener = tokio::net::TcpListener::bind(sentinel_addr).await?;

    tokio::spawn(async move {
        let _ = axum::serve(
            api_listener,
            api_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(kds_listener, kds_router).await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(pwa_listener, pwa_router).await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            sentinel_listener,
            sentinel_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreBootstrapConfig {
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    pub role: NodeTopologyRole,
}

const LITE_POS_HTML: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>OrderiX Lite POS</title><style>body{font-family:sans-serif;background:#090A0F;color:#F0F4FF;margin:0;padding:12px}.bar{display:flex;justify-content:space-between;align-items:center;border-bottom:1px solid #242A3D;padding-bottom:8px;margin-bottom:12px}input,button{padding:8px 12px;border-radius:6px;border:1px solid #3BA1E3;background:#121521;color:#F0F4FF}button{background:#00F0FF;color:#090A0F;font-weight:700;cursor:pointer}.grid{display:grid;grid-template-columns:1fr 320px;gap:12px}.card{background:#121521;padding:10px;border-radius:8px;border:1px solid #1E2438}.row{display:flex;justify-content:space-between;padding:6px 0;border-bottom:1px solid #1E2438}.err{color:#EF4444}.ok{color:#10B981}</style></head><body><div class="bar"><b id="brand">OrderiX Lite POS (ES5)</b><div><span id="st">Checking...</span> <button onclick="toggleDir()">AR/EN</button></div></div><div class="grid"><div class="card"><input id="q" placeholder="Search SKU / Barcode..." onkeyup="search()" style="width:94%;margin-bottom:8px"><div id="items"></div></div><div class="card"><h3 id="ticketH">Ticket</h3><div id="cart"></div><p><span id="totLabel">Total</span>: <b id="tot">0.00</b></p><button id="payBtn" onclick="pay()">Settle Cash</button><div id="msg"></div></div></div><script>
var cart=[];
var STR={en:{search:"Search SKU / Barcode...",ticket:"Ticket",total:"Total",settle:"Settle Cash",online:"ONLINE",offline:"OFFLINE",empty:"Cart is empty.",sending:"Sending order...",done:"Order created — thank you!",failed:"Order failed — check connection and retry.",denied:"Not signed in. Open Lite POS from the OrderiX app first."},ar:{search:"ابحث بالرمز أو الباركود...",ticket:"فاتورة",total:"الإجمالي",settle:"تسوية كاش",online:"متصل",offline:"غير متصل",empty:"السلة فارغة.",sending:"جاري إرسال الطلب...",done:"تم إنشاء الطلب — شكراً!",failed:"فشل الطلب — تحقق من الاتصال وحاول مجدداً.",denied:"غير مسجل — افتح نقطة البيع الخفيفة من تطبيق OrderiX أولاً."}};
function lang(){try{return localStorage.getItem("orderix:liteLang")==="ar"?"ar":"en";}catch(e){return "en";}}
function t(k){return STR[lang()][k]||STR.en[k]||k;}
function applyLang(){var l=lang(),d=document.documentElement;d.lang=l;d.dir=l==="ar"?"rtl":"ltr";document.getElementById("q").placeholder=t("search");document.getElementById("ticketH").textContent=t("ticket");document.getElementById("totLabel").textContent=t("total");document.getElementById("payBtn").textContent=t("settle");}
function setMsg(txt,ok){var m=document.getElementById("msg");m.textContent=txt;m.className=ok?"ok":"err";}
function req(m,u,b,cb){var x=new XMLHttpRequest();x.open(m,u,true);if(b){x.setRequestHeader("Content-Type","application/json");}try{var tok=localStorage.getItem("token");if(tok&&u.indexOf("/api/")===0){x.setRequestHeader("Authorization","Bearer "+tok);}}catch(e){}x.onreadystatechange=function(){if(x.readyState===4){cb(x.status,x.responseText);}};x.onerror=function(){cb(0,"");};x.send(b?JSON.stringify(b):null);}
function toggleDir(){var n=lang()==="ar"?"en":"ar";try{localStorage.setItem("orderix:liteLang",n);}catch(e){}applyLang();health();}
function search(){var q=document.getElementById("q").value||"";req("GET","/api/catalog/search?q="+encodeURIComponent(q),null,function(s,txt){if(s===200){var d=JSON.parse(txt);var arr=d.items||d||[];var box=document.getElementById("items");while(box.firstChild){box.removeChild(box.firstChild);}window._items=arr;for(var i=0;i<arr.length&&i<20;i++){(function(idx,it){var row=document.createElement("div");row.className="row";var sp=document.createElement("span");sp.textContent=(it.name||"")+" ("+(it.price||0)+")";var btn=document.createElement("button");btn.textContent="+";btn.onclick=function(){add(idx);};row.appendChild(sp);row.appendChild(btn);box.appendChild(row);})(i,arr[i]);}}});}
function add(i){var it=window._items[i];if(!it||!it.id)return;for(var j=0;j<cart.length;j++){if(cart[j].id===it.id){cart[j].qty+=1;render();return;}}cart.push({id:it.id,name:it.name,price:Number(it.price||0),qty:1});render();}
function render(){var box=document.getElementById("cart");while(box.firstChild){box.removeChild(box.firstChild);}var tot=0;for(var i=0;i<cart.length;i++){tot+=Number(cart[i].price||0)*cart[i].qty;var row=document.createElement("div");row.className="row";var s1=document.createElement("span");s1.textContent=cart[i].name+" x"+cart[i].qty;var s2=document.createElement("span");s2.textContent=(Number(cart[i].price||0)*cart[i].qty).toFixed(2);row.appendChild(s1);row.appendChild(s2);box.appendChild(row);}document.getElementById("tot").textContent=tot.toFixed(2);}
function pay(){if(!cart.length){setMsg(t("empty"),false);return;}var tok=null;try{tok=localStorage.getItem("token");}catch(e){}if(!tok){setMsg(t("denied"),false);return;}var items=[];for(var i=0;i<cart.length;i++){items.push({product_id:cart[i].id,product_name:cart[i].name,quantity:cart[i].qty});}setMsg(t("sending"),true);req("POST","/api/orders",{type:"takeaway",items:items},function(s,txt){if(s===200||s===201){cart=[];render();setMsg(t("done"),true);}else{setMsg(t("failed")+" ("+s+")",false);}});}
function health(){req("GET","/api/health",null,function(s){document.getElementById("st").textContent=s===200?t("online"):t("offline");});}
applyLang();
health();
search();
</script></body></html>"#;

async fn lite_pos_handler() -> Html<&'static str> {
    Html(LITE_POS_HTML)
}

async fn recent_events_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .read(|conn| orderix_db::list_recent_events(conn, 50).map_err(anyhow::Error::from))
    {
        Ok(events) => (
            StatusCode::OK,
            Json(serde_json::json!({ "events": events })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn finance_wizard_handler(
    State(st): State<AppState>,
    Json(req): Json<crate::accounting::WizardSetupReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| crate::accounting::run_onboarding_wizard(conn, &req))
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn finance_pulse_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(move |conn| {
        let today = crate::accounting::business_date_for_store(conn);
        crate::accounting::compute_human_pulse(conn, &today)
    }) {
        Ok(pulse) => (StatusCode::OK, Json(pulse)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct AccrueReq {
    branch_id: Option<String>,
    entry_date: Option<String>,
}

async fn finance_accrue_handler(
    State(st): State<AppState>,
    Json(req): Json<AccrueReq>,
) -> impl IntoResponse {
    let branch_id = req.branch_id.unwrap_or_else(|| "branch-1".to_string());
    let req_entry_date = req.entry_date;
    match st
        .db
        .write(move |conn| {
            let entry_date =
                req_entry_date.unwrap_or_else(|| crate::accounting::business_date_for_store(conn));
            let accrued = crate::accounting::accrue_daily_overhead(conn, &branch_id, &entry_date)?;
            Ok(serde_json::json!({ "ok": true, "accrued_minor": accrued }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn finance_cpa_vault_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(crate::accounting::export_cpa_vault) {
        Ok(vault) => (StatusCode::OK, Json(vault)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct TenderSplitInput {
    tender_type: String,
    amount_minor: i64,
    mdr_fee_minor: Option<i64>,
}

#[derive(Deserialize)]
struct BomItemInput {
    item_id: String,
    delta_micro: i64,
    unit_cost_minor: i64,
    indirect_cost_minor: Option<i64>,
}

#[derive(Deserialize)]
struct CheckoutV6Req {
    order_id: String,
    branch_id: Option<String>,
    terminal_id: Option<String>,
    shift_id: String,
    cashier_id: String,
    net_subtotal_minor: i64,
    service_bps: Option<i64>,
    vat_bps: Option<i64>,
    tenders: Vec<TenderSplitInput>,
    bom_deductions: Vec<BomItemInput>,
    printer_id: Option<String>,
    training_mode: Option<bool>,
}

async fn pos_checkout_v6_handler(
    State(st): State<AppState>,
    Json(req): Json<CheckoutV6Req>,
) -> impl IntoResponse {
    if let Err(msg) = validate_resource_id(&req.order_id, "order_id") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    if req.net_subtotal_minor < 0 || req.tenders.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "net_subtotal_minor must be >= 0 and tenders non-empty" })),
        )
            .into_response();
    }
    if req
        .tenders
        .iter()
        .any(|t| t.amount_minor <= 0 || t.mdr_fee_minor.unwrap_or(0) < 0)
    {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "each tender must have amount_minor > 0 and mdr_fee_minor >= 0" })),
        )
            .into_response();
    }
    if req.bom_deductions.iter().any(|b| b.unit_cost_minor < 0) {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "bom unit_cost_minor must be >= 0" })),
        )
            .into_response();
    }
    match st
        .db
        .write(move |conn| {
            let branch_id = req.branch_id.as_deref().unwrap_or("branch-1");
            let terminal_id = req.terminal_id.as_deref().unwrap_or("term-1");
            let entry_date = crate::accounting::business_date_for_store(conn);
            let now_ms = chrono::Utc::now().timestamp_millis();

            let (service_minor, vat_minor, grand_total_minor) =
                crate::accounting::compute_egypt_compound_tax_minor(
                    req.net_subtotal_minor,
                    req.service_bps.unwrap_or(1200),
                    req.vat_bps.unwrap_or(1400),
                );
            let tendered_sum: i64 = req.tenders.iter().map(|t| t.amount_minor).sum();
            anyhow::ensure!(
                tendered_sum == grand_total_minor,
                "tender sum {tendered_sum} != grand_total_minor {grand_total_minor}"
            );

            crate::accounting::seed_eas_coa(conn)?;

            let mut cash_debit = 0i64;
            let mut bank_debit = 0i64;
            let mut mdr_total = 0i64;
            for t in &req.tenders {
                let p_uuid = Uuid::new_v4().to_string();
                let mdr = t.mdr_fee_minor.unwrap_or(0);
                mdr_total += mdr;
                conn.execute(
                    "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, mdr_fee_minor, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    rusqlite::params![p_uuid, req.order_id, req.shift_id, t.tender_type, t.amount_minor, mdr, now_ms],
                )?;
                if t.tender_type == "CASH" {
                    cash_debit += t.amount_minor;
                } else {
                    bank_debit += t.amount_minor - mdr;
                }
            }

            let mut total_cogs_minor = 0i64;
            for b in &req.bom_deductions {
                conn.execute(
                    "INSERT INTO inventory_ledger (item_id, branch_id, station_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
                     VALUES (?1, ?2, 'BAR', ?3, ?4, 'POS_BOM', ?5, ?6)",
                    rusqlite::params![b.item_id, branch_id, -b.delta_micro.abs(), b.unit_cost_minor, req.order_id, now_ms],
                )?;
                let mat_cost = (b.delta_micro.abs() * b.unit_cost_minor) / 1_000_000;
                total_cogs_minor += mat_cost + b.indirect_cost_minor.unwrap_or(0);
            }

            let mut gl_lines: Vec<(&str, i64, i64, Option<&str>)> = Vec::new();
            if cash_debit > 0 {
                gl_lines.push(("1101", cash_debit, 0, None));
            }
            if bank_debit > 0 {
                gl_lines.push(("1102", bank_debit, 0, None));
            }
            if mdr_total > 0 {
                gl_lines.push(("6102", mdr_total, 0, None));
            }
            gl_lines.push(("4101", 0, req.net_subtotal_minor, None));
            if service_minor > 0 {
                gl_lines.push(("2103", 0, service_minor, None));
            }
            if vat_minor > 0 {
                gl_lines.push(("2102", 0, vat_minor, None));
            }
            if total_cogs_minor > 0 {
                gl_lines.push(("5101", total_cogs_minor, 0, None));
                gl_lines.push(("1103", 0, total_cogs_minor, None));
            }
            let je_id = crate::accounting::post_balanced_journal(
                conn,
                &crate::accounting::JournalPostReq {
                    branch_id,
                    entry_date: &entry_date,
                    source_type: "POS_SALE",
                    source_id: &req.order_id,
                    memo: "POS v6.2.0 Checkout",
                    created_by: &req.cashier_id,
                    lines: &gl_lines,
                },
            )?;

            let tlv_qr = orderix_fiscal::encode_zatca_tlv_qr_b64(
                "OrderiX Merchant",
                "300000000000003",
                &chrono::Utc::now().to_rfc3339(),
                &format!("{:.2}", grand_total_minor as f64 / 100.0),
                &format!("{:.2}", vat_minor as f64 / 100.0),
            );
            let fiscal_doc = orderix_fiscal::issue_terminal_fiscal_document(
                conn,
                &orderix_fiscal::IssueFiscalRequest {
                    terminal_id,
                    authority: orderix_fiscal::FiscalAuthority::EgyptEta,
                    doc_type: "RECEIPT_V12",
                    order_id: &req.order_id,
                    orig_doc_uuid: None,
                    payload_blob: &serde_json::json!({
                        "order_id": req.order_id,
                        "net_minor": req.net_subtotal_minor,
                        "service_minor": service_minor,
                        "vat_minor": vat_minor,
                        "total_minor": grand_total_minor,
                    })
                    .to_string(),
                    tlv_qr_b64: &tlv_qr,
                    now_ms,
                },
            )?;

            let receipt_txt = orderix_print::apply_training_watermark(
                &format!("OrderiX فاتورة #{}\nTotal: {:.2}", req.order_id, grand_total_minor as f64 / 100.0),
                req.training_mode.unwrap_or(false),
            );
            let receipt_lines: Vec<crate::escpos::ReceiptLine> = receipt_txt
                .lines()
                .map(|line| crate::escpos::ReceiptLine {
                    text: line.to_string(),
                    bold: false,
                    double_size: false,
                })
                .collect();
            let raster_bytes = crate::escpos::render_raster_escpos(
                &receipt_lines,
                crate::escpos::PaperWidth::Mm80,
                false,
            );
            let print_job_id = orderix_print::enqueue_print_job(
                conn,
                req.printer_id.as_deref().unwrap_or("thermal-80mm"),
                "RECEIPT",
                &raster_bytes,
            )?;

            conn.execute(
                "INSERT INTO employee_kpis_okrs (employee_id, period_key, orders_count)
                 VALUES (?1, ?2, 1)
                 ON CONFLICT(employee_id, period_key) DO UPDATE SET orders_count = orders_count + 1",
                rusqlite::params![req.cashier_id, entry_date],
            )?;
            orderix_db::emit_event(
                conn,
                "order.paid",
                "ORDER",
                &req.order_id,
                branch_id,
                terminal_id,
                &serde_json::json!({
                    "grand_total_minor": grand_total_minor,
                    "je_id": je_id,
                    "doc_uuid": fiscal_doc.doc_uuid,
                    "print_job_id": print_job_id
                }),
            )?;

            Ok(serde_json::json!({
                "ok": true,
                "grand_total_minor": grand_total_minor,
                "service_minor": service_minor,
                "vat_minor": vat_minor,
                "je_id": je_id,
                "fiscal_doc_uuid": fiscal_doc.doc_uuid,
                "fiscal_icv": fiscal_doc.icv,
                "tlv_qr_b64": fiscal_doc.tlv_qr_b64,
                "print_job_id": print_job_id
            }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct PartialRefundV6Req {
    order_id: String,
    branch_id: Option<String>,
    terminal_id: Option<String>,
    orig_doc_uuid: String,
    refund_amount_minor: i64,
    reason_code: String,
    approved_by: String,
    bom_disposition: String,
    allow_cash_for_non_cash: Option<bool>,
}

async fn pos_partial_refund_v6_handler(
    State(st): State<AppState>,
    Json(req): Json<PartialRefundV6Req>,
) -> impl IntoResponse {
    if let Err(msg) = validate_resource_id(&req.order_id, "order_id") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    if req.refund_amount_minor <= 0 {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "refund_amount_minor must be > 0" })),
        )
            .into_response();
    }
    if let Err(msg) = validate_bounded_str(&req.reason_code, "reason_code", 128) {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    match st
        .db
        .write(move |conn| {
            let branch_id = req.branch_id.as_deref().unwrap_or("branch-1");
            let terminal_id = req.terminal_id.as_deref().unwrap_or("term-1");
            let now_ms = chrono::Utc::now().timestamp_millis();

            let mut stmt = conn.prepare(
                "SELECT payment_id, tender_type, amount_minor FROM payments WHERE order_id = ?1 ORDER BY payment_id ASC",
            )?;
            let paid_rows: Vec<(i64, String, i64)> = stmt
                .query_map([&req.order_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            anyhow::ensure!(!paid_rows.is_empty(), "no payments found for order");

            let pairs: Vec<(String, i64)> = paid_rows.iter().map(|r| (r.1.clone(), r.2)).collect();
            let allocations = crate::accounting::allocate_partial_refund_tenders(
                &pairs,
                req.refund_amount_minor,
                req.allow_cash_for_non_cash.unwrap_or(false),
            )?;

            let credit_note = orderix_fiscal::issue_terminal_fiscal_document(
                conn,
                &orderix_fiscal::IssueFiscalRequest {
                    terminal_id,
                    authority: orderix_fiscal::FiscalAuthority::EgyptEta,
                    doc_type: "381_CREDIT_NOTE",
                    order_id: &req.order_id,
                    orig_doc_uuid: Some(&req.orig_doc_uuid),
                    payload_blob: &serde_json::json!({
                        "orig_doc_uuid": req.orig_doc_uuid,
                        "refund_amount_minor": req.refund_amount_minor,
                        "reason_code": req.reason_code
                    })
                    .to_string(),
                    tlv_qr_b64: "CN381",
                    now_ms,
                },
            )?;

            for (tender, amt) in &allocations {
                let payment_id = paid_rows
                    .iter()
                    .find(|p| &p.1 == tender)
                    .map(|p| p.0)
                    .unwrap_or(paid_rows[0].0);
                conn.execute(
                    "INSERT INTO payment_reversals
                     (reversal_uuid, payment_id, order_id, amount_minor, refund_tender, reason_code, approved_by, bom_disposition, credit_note_uuid, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        payment_id,
                        req.order_id,
                        amt,
                        tender,
                        req.reason_code,
                        req.approved_by,
                        req.bom_disposition,
                        credit_note.doc_uuid,
                        now_ms
                    ],
                )?;
            }

            let entry_date = crate::accounting::business_date_for_store(conn);
            let mut gl_lines = vec![("4101", req.refund_amount_minor, 0, None)];
            for (tender, amt) in &allocations {
                let acct = if tender == "CASH" { "1101" } else { "1102" };
                gl_lines.push((acct, 0, *amt, None));
            }
            crate::accounting::post_balanced_journal(
                conn,
                &crate::accounting::JournalPostReq {
                    branch_id,
                    entry_date: &entry_date,
                    source_type: "REFUND",
                    source_id: &req.order_id,
                    memo: "Partial Refund & Credit Note 381",
                    created_by: &req.approved_by,
                    lines: &gl_lines,
                },
            )?;

            orderix_db::emit_event(
                conn,
                "refund.spoiled",
                "ORDER",
                &req.order_id,
                branch_id,
                terminal_id,
                &serde_json::json!({ "credit_note_uuid": credit_note.doc_uuid, "allocations": allocations }),
            )?;

            Ok(serde_json::json!({
                "ok": true,
                "credit_note_uuid": credit_note.doc_uuid,
                "allocations": allocations
            }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct BlindZReq {
    shift_id: String,
    cashier_id: String,
    business_date: String,
    declared_cash_minor: i64,
    denominations_json: Option<serde_json::Value>,
    role: Option<String>,
}

async fn pos_blind_z_report_handler(
    State(st): State<AppState>,
    Extension(auth_user): Extension<AuthenticatedUser>,
    Json(req): Json<BlindZReq>,
) -> impl IntoResponse {
    if let Err(msg) = validate_resource_id(&req.shift_id, "shift_id") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg.to_string() })),
        )
            .into_response();
    }
    if req.declared_cash_minor < 0 {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": "declared_cash_minor must be >= 0" })),
        )
            .into_response();
    }
    let _ = &req.role;
    let role = auth_user.role;
    let expose_variance = matches!(
        role.trim().to_ascii_uppercase().as_str(),
        "MANAGER" | "OWNER" | "ADMIN"
    );
    match st
        .db
        .write(move |conn| {
            let cash_paid: i64 = conn.query_row(
                "SELECT COALESCE(SUM(amount_minor), 0) FROM payments WHERE shift_id = ?1 AND tender_type = 'CASH'",
                [&req.shift_id],
                |r| r.get(0),
            )?;
            let cash_refunded: i64 = conn.query_row(
                "SELECT COALESCE(SUM(pr.amount_minor), 0)
                 FROM payment_reversals pr JOIN payments p ON p.payment_id = pr.payment_id
                 WHERE p.shift_id = ?1 AND pr.refund_tender = 'CASH'",
                [&req.shift_id],
                |r| r.get(0),
            )?;
            let expected_cash_minor = cash_paid - cash_refunded;
            let variance_minor = req.declared_cash_minor - expected_cash_minor;
            let now_ms = chrono::Utc::now().timestamp_millis();
            let denom = req
                .denominations_json
                .unwrap_or_else(|| serde_json::json!({}))
                .to_string();

            conn.execute(
                "INSERT INTO drawer_declarations (shift_id, cashier_id, declared_cash_minor, expected_cash_minor, variance_minor, denominations_json, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    req.shift_id,
                    req.cashier_id,
                    req.declared_cash_minor,
                    expected_cash_minor,
                    variance_minor,
                    denom,
                    now_ms
                ],
            )?;

            let closure_id = Uuid::new_v4().to_string();
            let deficit = if variance_minor < 0 { (-variance_minor) as f64 / 100.0 } else { 0.0 };
            let surplus = if variance_minor > 0 { variance_minor as f64 / 100.0 } else { 0.0 };
            conn.execute(
                "INSERT INTO cash_closures
                 (id, closure_type, scope, shift_id, business_date, period_start, period_end, expected_cash, actual_cash, deficit_amount, surplus_amount, closed_by)
                 VALUES (?1, 'full_z', ?2, ?2, ?3, ?3, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(business_date, scope, closure_type) DO UPDATE SET
                   expected_cash = excluded.expected_cash,
                   actual_cash = excluded.actual_cash,
                   deficit_amount = excluded.deficit_amount,
                   surplus_amount = excluded.surplus_amount",
                rusqlite::params![
                    closure_id,
                    req.shift_id,
                    req.business_date,
                    expected_cash_minor as f64 / 100.0,
                    req.declared_cash_minor as f64 / 100.0,
                    deficit,
                    surplus,
                    req.cashier_id
                ],
            )?;

            orderix_db::emit_event(
                conn,
                "shift.closed",
                "SHIFT",
                &req.shift_id,
                "branch-1",
                "term-1",
                &serde_json::json!({ "variance_minor": variance_minor }),
            )?;

            Ok(serde_json::json!({
                "ok": true,
                "expected_cash_minor": expected_cash_minor,
                "declared_cash_minor": req.declared_cash_minor,
                "variance_minor": if expose_variance { serde_json::json!(variance_minor) } else { serde_json::Value::Null }
            }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn payments_qr_intent_handler(
    State(st): State<AppState>,
    Json(req): Json<crate::card_replacement::CashlessIntentRequest>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let resp = crate::card_replacement::create_and_persist_cashless_intent(conn, &req)?;
            Ok(serde_json::to_value(resp)?)
        })
        .await
    {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct IntelRunReq {
    branch_id: Option<String>,
}

async fn intel_run_handler(
    State(st): State<AppState>,
    Json(req): Json<IntelRunReq>,
) -> impl IntoResponse {
    let branch_id = req.branch_id.unwrap_or_else(|| "branch-1".to_string());
    match st
        .db
        .write(move |conn| {
            let biz = crate::intelligence::run_bizarch_snapshot(conn, &branch_id)?;
            let recs = crate::intelligence::run_all_five_or_solvers(conn, &branch_id)?;
            Ok(serde_json::json!({ "ok": true, "bizarch": biz, "recommendations": recs }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn supply_three_way_match_handler(
    State(st): State<AppState>,
    Json(req): Json<crate::verticals_fb_retail::ThreeWayMatchReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let res = crate::verticals_fb_retail::execute_three_way_match(conn, &req)?;
            Ok(serde_json::to_value(res)?)
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn cctv_event_handler(
    State(st): State<AppState>,
    Json(req): Json<crate::workforce_cctv::CctvEventIngestReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let link_id = crate::workforce_cctv::record_cctv_event_link(conn, &req)?;
            Ok(serde_json::json!({ "ok": true, "link_id": link_id }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn messaging_dispatch_handler(
    State(st): State<AppState>,
    Json(req): Json<crate::messaging_omnichannel::DispatchMsgReq>,
) -> impl IntoResponse {
    let policy = crate::messaging_omnichannel::OpenWqPolicy {
        hourly_cap: 60,
        whatsapp_connected: false,
        failover_channel: crate::messaging_omnichannel::MessagingDriver::LocalSmsGw,
    };
    match st
        .db
        .write(move |conn| {
            let res = crate::messaging_omnichannel::dispatch_openwq_message(conn, &req, &policy)?;
            Ok(serde_json::to_value(res)?)
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct BreakGlassReq {
    actor_id: String,
    reason: String,
    duration_minutes: Option<i64>,
}

async fn break_glass_handler(
    State(st): State<AppState>,
    Json(req): Json<BreakGlassReq>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let exp = crate::security_dr::grant_break_glass_access(
                conn,
                &req.actor_id,
                &req.reason,
                req.duration_minutes.unwrap_or(15),
            )?;
            Ok(serde_json::json!({ "ok": true, "expires_at_ms": exp }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn store_doctor_handler(
    State(st): State<AppState>,
    user_ext: Option<axum::extract::Extension<crate::security::AuthenticatedUser>>,
) -> impl IntoResponse {
    if let Some(axum::extract::Extension(user)) = user_ext
        && !matches!(
            user.role.to_ascii_lowercase().as_str(),
            "owner" | "manager" | "admin" | "auditor"
        )
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Insufficient permissions for store diagnostics" })),
        )
            .into_response();
    }
    let pubkey = st.custom_license_pubkey_pem.clone();
    match st.db.read(move |conn| {
        let mut checks = crate::security_dr::build_store_doctor_report(conn)?;
        match crate::license::verify_stored_license(conn, pubkey.as_deref()) {
            Ok(status) => {
                let (s, d) = if status.valid {
                    ("ok", format!("edition {}", status.edition))
                } else {
                    (
                        "warn",
                        format!(
                            "license invalid: {}",
                            status.reason.as_deref().unwrap_or("unknown")
                        ),
                    )
                };
                if let Some(pos) = checks.iter().position(|c| c.key == "license") {
                    checks[pos].status = s.to_string();
                    checks[pos].detail = d;
                }
            }
            Err(e) => {
                if let Some(pos) = checks.iter().position(|c| c.key == "license") {
                    checks[pos].status = "fail".to_string();
                    checks[pos].detail = format!("license check failed: {e}");
                }
            }
        }
        Ok(checks)
    }) {
        Ok(checks) => (
            StatusCode::OK,
            Json(serde_json::json!({ "checks": checks })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn scrubbed_bundle_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st
        .db
        .read(crate::security_dr::build_scrubbed_diagnostic_bundle)
    {
        Ok(b) => (StatusCode::OK, Json(b)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod license_activate_tests {
    use super::LicenseActivateRequest;

    #[test]
    fn deserializes_raw_envelope_and_ui_wrapped_payloads() {
        let envelope_json = r#"{
            "format": "orxlic",
            "tier": "forever",
            "edition": "enterprise",
            "payload": "{}",
            "signature": "00"
        }"#;
        assert!(matches!(
            serde_json::from_str::<LicenseActivateRequest>(envelope_json),
            Ok(LicenseActivateRequest::Envelope(_))
        ));

        let wrapped_json = serde_json::json!({
            "tierKeyContent": envelope_json,
            "tierKeyFilePath": "/tmp/enterprise-forever.orxlic"
        })
        .to_string();
        assert!(matches!(
            serde_json::from_str::<LicenseActivateRequest>(&wrapped_json),
            Ok(LicenseActivateRequest::UiWrapped { .. })
        ));
    }
}
