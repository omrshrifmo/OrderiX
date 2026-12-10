#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use axum::body::Body;
use axum::http::{Request, StatusCode};
use orderix_core::db::OrderixDb;
use orderix_core::replication::NodeTopologyRole;
use orderix_core::server::{AppState, build_api_router};
use serde_json::Value;
use tempfile::tempdir;
use tower::ServiceExt;

#[tokio::test]
async fn frontend_parity_zero_404_and_valid_json() {
    let dir = tempdir().expect("tempdir");
    let db = OrderixDb::open(dir.path().join("parity.db"), 4).expect("open db");
    let state = AppState::new(db, dir.path().to_path_buf(), NodeTopologyRole::PrimaryHub)
        .expect("app state");
    let app = build_api_router(state);

    let endpoints = [
        "/api/addon-groups",
        "/api/addon-groups/1",
        "/api/addon-groups/1/addons",
        "/api/addon-groups/1/addons/1",
        "/api/auth/login",
        "/api/auth/logout",
        "/api/auth/me",
        "/api/auth/recover-password",
        "/api/auth/setup/initialize",
        "/api/auth/setup/status",
        "/api/auth/tenants/select",
        "/api/auth/verify-admin-pin",
        "/api/authorization/audit",
        "/api/authorization/catalog",
        "/api/authorization/roles",
        "/api/authorization/roles/1",
        "/api/authorization/users/1",
        "/api/authorization/users/1/overrides",
        "/api/bills/1",
        "/api/bills/1/payments",
        "/api/bills/1/print",
        "/api/bills/1/print-history",
        "/api/bills/1/split-check",
        "/api/bills/generate",
        "/api/bills/order/1",
        "/api/bills/order/1/split",
        "/api/bom-costing/prep-recipes",
        "/api/bom-costing/prep-recipes/1/produce",
        "/api/bom-costing/product/1",
        "/api/bom-costing/products",
        "/api/bom/expected-usage-and-profit",
        "/api/cash-closures",
        "/api/cash-closures/1/print",
        "/api/cash-closures/history",
        "/api/cash-closures/movements",
        "/api/cash-closures/movements/1/void",
        "/api/cash-closures/preview",
        "/api/cash-closures/print-thermal",
        "/api/cash-closures/purchase-options",
        "/api/cash-sessions/1/close",
        "/api/cash-sessions/active",
        "/api/cash-sessions/current",
        "/api/cash-sessions/open",
        "/api/catalog/search",
        "/api/categories",
        "/api/categories/1",
        "/api/core-admin/failover/promote",
        "/api/crm/lookup",
        "/api/customers",
        "/api/customers-search",
        "/api/customers/1",
        "/api/customers/1/favorites",
        "/api/customers/1/wallet",
        "/api/customers/alerts",
        "/api/database/clear-orders",
        "/api/db-tools/apply-safe-fixes",
        "/api/db-tools/backups",
        "/api/db-tools/backups/1/delete",
        "/api/db-tools/currency-reset",
        "/api/db-tools/currency-reset-impact",
        "/api/db-tools/health-check",
        "/api/db-tools/initialize",
        "/api/db-tools/master-pin/reset",
        "/api/db-tools/master-pin/status",
        "/api/db/backup",
        "/api/db/export",
        "/api/db/import",
        "/api/db/tables",
        "/api/diagnostics/event",
        "/api/finance/anti-theft/log",
        "/api/finance/anti-theft/no-sale-drawer",
        "/api/finance/anti-theft/summary",
        "/api/finance/cash-movements",
        "/api/finance/categories",
        "/api/finance/delivery-channels",
        "/api/finance/expenses",
        "/api/finance/expenses/1",
        "/api/finance/export",
        "/api/finance/multibranch-eod",
        "/api/finance/multibranch-eod/trigger",
        "/api/finance/pnl",
        "/api/finance/safe-vault",
        "/api/finance/safe-vault/drop",
        "/api/finance/safe-vault/transaction",
        "/api/finance/summary",
        "/api/finance/transactions",
        "/api/haccp/batches",
        "/api/haccp/batches/1/discard",
        "/api/haccp/ccp-logs",
        "/api/haccp/checklists",
        "/api/haccp/checklists/1/toggle",
        "/api/haccp/equipment",
        "/api/haccp/runs",
        "/api/haccp/runs/1/review",
        "/api/haccp/templates",
        "/api/health",
        "/api/hr/advances",
        "/api/hr/attendance/clock-in",
        "/api/hr/attendance/clock-out",
        "/api/hr/employees",
        "/api/hr/payroll/calculate",
        "/api/hr/payroll/runs",
        "/api/inventory/items",
        "/api/inventory/waste",
        "/api/inventory/waste-logs",
        "/api/kds-info",
        "/api/kds/info",
        "/api/kds/items/1/status",
        "/api/kds/orders",
        "/api/kitchen-stations",
        "/api/kitchen-stations/1",
        "/api/kitchen-stations/1/users",
        "/api/license/renewal-banner",
        "/api/license/revoke",
        "/api/license/status",
        "/api/menu-csv/import/1",
        "/api/mobile/devices",
        "/api/mobile/rotate-code",
        "/api/orders",
        "/api/orders/1",
        "/api/orders/1/convert-to-takeaway",
        "/api/orders/1/customer",
        "/api/orders/1/defer-payment",
        "/api/orders/1/discount",
        "/api/orders/1/finish-later",
        "/api/orders/1/items",
        "/api/orders/1/items/1/cancel",
        "/api/orders/1/items/1/restore",
        "/api/orders/1/pre-bill-printed",
        "/api/orders/1/status",
        "/api/orders/1/transfer-items",
        "/api/orders/courier-settle",
        "/api/orders/courier-unsettled",
        "/api/orders/driver-settlements",
        "/api/orders/driver-settlements/settle",
        "/api/orders/export",
        "/api/owner-assist/diagnostics",
        "/api/owner-pulse/quick-action",
        "/api/payment-methods",
        "/api/payment-methods/1",
        "/api/payment-methods/1/merge",
        "/api/payment-methods/merge-history",
        "/api/pos-info",
        "/api/printers",
        "/api/printers/1",
        "/api/printers/1/set-default",
        "/api/printers/1/test",
        "/api/printers/1/transport",
        "/api/printers/detect",
        "/api/printers/diagnostic-branded",
        "/api/printers/discover",
        "/api/printers/print-bill",
        "/api/printers/print-kot",
        "/api/products",
        "/api/products/1",
        "/api/products/fetch-url",
        "/api/products/loyalty/apply-global-rate",
        "/api/purchasing/credit-notes",
        "/api/purchasing/orders/1/payments",
        "/api/purchasing/purchase-orders",
        "/api/purchasing/purchase-orders/1/receive",
        "/api/purchasing/purchase-orders/auto-restock-low",
        "/api/purchasing/suppliers",
        "/api/purchasing/suppliers/1/credit-note",
        "/api/purchasing/suppliers/1/pay",
        "/api/purchasing/suppliers/1/statement",
        "/api/recipes",
        "/api/recipes/product/1",
        "/api/reports/x-report",
        "/api/reports/z-report",
        "/api/server-app-info",
        "/api/server-app/info",
        "/api/settings",
        "/api/settings/1",
        "/api/settings/bill_footer_message",
        "/api/settings/bill_template",
        "/api/settings/business",
        "/api/settings/cloud",
        "/api/settings/cloud/account",
        "/api/settings/cloud/account/preferences",
        "/api/settings/cloud/account/verification",
        "/api/settings/cloud/delete-data",
        "/api/settings/cloud/delete-data/cancel",
        "/api/settings/cloud/delete-data/status",
        "/api/settings/cloud/register",
        "/api/settings/cloud/stop-all",
        "/api/settings/diagnostics_consent",
        "/api/settings/discount",
        "/api/settings/google-drive",
        "/api/settings/google-drive/backup-now",
        "/api/settings/google-drive/backups",
        "/api/settings/google-drive/connect",
        "/api/settings/google-drive/destinations",
        "/api/settings/google-drive/disconnect",
        "/api/settings/google-drive/jobs/1",
        "/api/settings/google-drive/restore",
        "/api/settings/kds",
        "/api/settings/kds_enabled",
        "/api/settings/kot_printing_enabled",
        "/api/settings/language",
        "/api/settings/legacy_code_page",
        "/api/settings/loyalty",
        "/api/settings/order-numbering",
        "/api/settings/printing",
        "/api/settings/receipt-logo",
        "/api/settings/receipt-logo/image",
        "/api/settings/receipt-preview",
        "/api/settings/server_app_bill_printing_enabled",
        "/api/settings/server_app_enabled",
        "/api/settings/split_checks_enabled",
        "/api/settings/taxes_enabled",
        "/api/settings/telemetry_enabled",
        "/api/settings/theme_mode",
        "/api/staff",
        "/api/staff/1",
        "/api/stocktakes",
        "/api/stocktakes/1",
        "/api/stocktakes/1/finalize",
        "/api/stocktakes/1/items",
        "/api/stocktakes/warnings",
        "/api/supplies",
        "/api/supplies/1",
        "/api/supplies/1/movements",
        "/api/supplies/movements",
        "/api/support-ticket",
        "/api/support-ticket/diagnostics-preview",
        "/api/tables",
        "/api/tables/1",
        "/api/tables/1/internal-label",
        "/api/tables/1/move-order",
        "/api/tables/1/status",
        "/api/tables/1/transfer",
        "/api/tables/floors/1",
        "/api/tables/positions",
        "/api/tax-packs",
        "/api/tax-packs/1",
        "/api/tax-packs/1/versions/1/reinstall",
        "/api/tax-packs/audit",
        "/api/tax-packs/catalog",
        "/api/tax-packs/catalog/install",
        "/api/tax-packs/ensure-country",
        "/api/tax-packs/manual-config",
        "/api/tax-packs/overrides",
        "/api/tax-packs/overrides/1",
        "/api/tax-packs/test-calculation",
        "/api/tax-packs/updates",
        "/api/tax/categories",
        "/api/whatsapp/blocklist",
        "/api/whatsapp/blocklist/1",
        "/api/whatsapp/connect",
        "/api/whatsapp/disable",
        "/api/whatsapp/disconnect",
        "/api/whatsapp/enable",
        "/api/whatsapp/inbox",
        "/api/whatsapp/messages",
        "/api/whatsapp/pairing-code",
        "/api/whatsapp/qr",
        "/api/whatsapp/send",
        "/api/whatsapp/settings",
        "/api/whatsapp/status",
        "/api/whatsapp/winback/candidates",
        "/api/whatsapp/winback/run",
        "/api/whatsapp/winback/settings",
        "/api/whatsapp/winback/vouchers",
    ];

    for path in endpoints {
        let req = Request::builder()
            .method("GET")
            .uri(path)
            .body(Body::empty())
            .expect("build request");
        let resp = app.clone().oneshot(req).await.expect("oneshot");
        assert_ne!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "Endpoint {path} returned 404 Not Found"
        );
        if resp.status() == StatusCode::METHOD_NOT_ALLOWED {
            continue;
        }
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        let parsed: Result<Value, _> = serde_json::from_slice(&bytes);
        assert!(
            parsed.is_ok(),
            "Endpoint {path} did not return valid JSON: {:?}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

#[tokio::test]
async fn pwa_customer_proxies_real_html_and_manifest() {
    use axum::Router;
    use axum::response::Html;
    use axum::routing::get;
    use orderix_core::server::build_pwa_router_with_worker_port;

    // Spin up an in-process mock of orderix-api-worker serving customer-pwa.ts routes.
    let worker = Router::new()
        .route(
            "/customer-app",
            get(|| async {
                Html(
                    "<!DOCTYPE html><html><head><link rel=\"manifest\" href=\"/customer-app/manifest.json\" /><title>OrderiX — Menu & Loyalty</title></head><body><script>navigator.serviceWorker.register('/customer-app/sw.js')</script></body></html>",
                )
            }),
        )
        .route(
            "/customer-app/manifest.json",
            get(|| async {
                axum::Json(serde_json::json!({
                    "name": "OrderiX Menu & Loyalty",
                    "short_name": "OrderiX",
                    "start_url": "/customer-app",
                    "display": "standalone"
                }))
            }),
        )
        .route(
            "/customer-app/sw.js",
            get(|| async { "const CACHE_NAME = 'orderix-customer-pwa-v6.1.1';" }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock api worker");
    let port = listener.local_addr().expect("local addr").port();
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, worker)
            .await
            .expect("serve mock worker");
    });

    let dir = tempdir().expect("tempdir");
    let db = OrderixDb::open(dir.path().join("pwa.db"), 4).expect("open db");
    let state = AppState::new(db, dir.path().to_path_buf(), NodeTopologyRole::PrimaryHub)
        .expect("app state");
    let pwa_app = build_pwa_router_with_worker_port(state, Some(port));

    // 1. /customer must proxy the real PWA HTML (not the 1-line placeholder).
    let resp = pwa_app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/customer")
                .body(Body::empty())
                .expect("build /customer request"),
        )
        .await
        .expect("oneshot /customer");
    assert_eq!(resp.status(), StatusCode::OK);
    let html_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("read /customer body");
    let html = String::from_utf8_lossy(&html_bytes);
    assert!(
        !html.contains("<h1>OrderiX Customer Loyalty PWA</h1>"),
        "/customer still returned the placeholder HTML: {html}"
    );
    assert!(
        html.contains("OrderiX — Menu & Loyalty")
            && html.contains("/customer-app/manifest.json")
            && html.contains("/customer-app/sw.js"),
        "/customer did not return real Customer PWA HTML: {html}"
    );

    // 2. /customer-app/manifest.json and /customer/manifest.json must return the real manifest JSON.
    for manifest_uri in ["/customer-app/manifest.json", "/customer/manifest.json"] {
        let m_resp = pwa_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(manifest_uri)
                    .body(Body::empty())
                    .expect("build manifest request"),
            )
            .await
            .expect("oneshot manifest");
        assert_eq!(m_resp.status(), StatusCode::OK);
        let m_bytes = axum::body::to_bytes(m_resp.into_body(), 1024 * 1024)
            .await
            .expect("read manifest body");
        let manifest_json: Value = serde_json::from_slice(&m_bytes).expect("parse manifest JSON");
        assert_eq!(
            manifest_json.get("name").and_then(|v| v.as_str()),
            Some("OrderiX Menu & Loyalty")
        );
        assert_eq!(
            manifest_json.get("start_url").and_then(|v| v.as_str()),
            Some("/customer-app")
        );
    }

    // 3. /customer-app/sw.js must return the real service worker script.
    let sw_resp = pwa_app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/customer-app/sw.js")
                .body(Body::empty())
                .expect("build sw.js request"),
        )
        .await
        .expect("oneshot sw.js");
    assert_eq!(sw_resp.status(), StatusCode::OK);
    let sw_bytes = axum::body::to_bytes(sw_resp.into_body(), 1024 * 1024)
        .await
        .expect("read sw.js body");
    assert!(
        String::from_utf8_lossy(&sw_bytes).contains("orderix-customer-pwa-v6.1.1"),
        "/customer-app/sw.js did not return real service worker"
    );

    server_handle.abort();
}
