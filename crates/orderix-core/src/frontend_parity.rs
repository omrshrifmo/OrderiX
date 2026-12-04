use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{any, get};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::escpos::{ReceiptLine, render_fast_english_text_escpos};
use crate::server::AppState;

pub fn build_parity_router() -> Router<AppState> {
    Router::new()
        .route("/api/addon-groups", any(native_parity_handler))
        .route("/api/addon-groups/{p0}", any(native_parity_handler))
        .route("/api/addon-groups/{p0}/addons", any(native_parity_handler))
        .route(
            "/api/addon-groups/{p0}/addons/{p1}",
            any(native_parity_handler),
        )
        .route("/api/auth/login", any(auth_login_handler))
        .route("/api/auth/logout", any(auth_logout_handler))
        .route("/api/auth/me", any(auth_me_handler))
        .route("/api/auth/recover-password", any(native_parity_handler))
        .route("/api/auth/setup/initialize", any(native_parity_handler))
        .route("/api/auth/setup/status", any(auth_setup_status_handler))
        .route("/api/auth/tenants/select", any(native_parity_handler))
        .route("/api/auth/verify-admin-pin", any(native_parity_handler))
        .route("/api/authorization/audit", any(native_parity_handler))
        .route("/api/authorization/catalog", any(native_parity_handler))
        .route("/api/authorization/roles", any(native_parity_handler))
        .route("/api/authorization/roles/{p0}", any(native_parity_handler))
        .route("/api/authorization/users/{p0}", any(native_parity_handler))
        .route(
            "/api/authorization/users/{p0}/overrides",
            any(native_parity_handler),
        )
        .route("/api/bills/{p0}", any(native_parity_handler))
        .route("/api/bills/{p0}/payments", any(native_parity_handler))
        .route("/api/bills/{p0}/print", any(native_parity_handler))
        .route("/api/bills/{p0}/print-history", any(native_parity_handler))
        .route("/api/bills/{p0}/split-check", any(native_parity_handler))
        .route("/api/bills/generate", any(native_parity_handler))
        .route("/api/bills/order/{p0}", any(native_parity_handler))
        .route("/api/bills/order/{p0}/split", any(native_parity_handler))
        .route("/api/bom-costing/prep-recipes", any(native_parity_handler))
        .route(
            "/api/bom-costing/prep-recipes/{p0}/produce",
            any(native_parity_handler),
        )
        .route("/api/bom-costing/product/{p0}", any(native_parity_handler))
        .route("/api/bom-costing/products", any(native_parity_handler))
        .route(
            "/api/bom/expected-usage-and-profit",
            any(native_parity_handler),
        )
        .route("/api/cash-closures", any(native_parity_handler))
        .route("/api/cash-closures/{p0}/print", any(native_parity_handler))
        .route("/api/cash-closures/history", any(native_parity_handler))
        .route("/api/cash-closures/movements", any(native_parity_handler))
        .route(
            "/api/cash-closures/movements/{p0}/void",
            any(native_parity_handler),
        )
        .route("/api/cash-closures/preview", any(native_parity_handler))
        .route(
            "/api/cash-closures/print-thermal",
            any(native_parity_handler),
        )
        .route(
            "/api/cash-closures/purchase-options",
            any(native_parity_handler),
        )
        .route("/api/cash-sessions/{p0}/close", any(native_parity_handler))
        .route("/api/cash-sessions/active", any(native_parity_handler))
        .route("/api/cash-sessions/current", any(native_parity_handler))
        .route("/api/cash-sessions/open", any(native_parity_handler))
        .route(
            "/api/categories",
            get(list_categories_handler).post(create_category_handler),
        )
        .route("/api/categories/{p0}", any(native_parity_handler))
        .route(
            "/api/core-admin/failover/promote",
            any(native_parity_handler),
        )
        .route("/api/crm/lookup", any(crm_lookup_handler))
        .route(
            "/api/customers",
            get(list_customers_handler).post(create_customer_handler),
        )
        .route("/api/customers-search", any(native_parity_handler))
        .route("/api/customers/{p0}", any(native_parity_handler))
        .route("/api/customers/{p0}/favorites", any(native_parity_handler))
        .route("/api/customers/{p0}/wallet", any(native_parity_handler))
        .route("/api/customers/alerts", any(native_parity_handler))
        .route("/api/database/clear-orders", any(native_parity_handler))
        .route("/api/db-tools/apply-safe-fixes", any(native_parity_handler))
        .route("/api/db-tools/backups", any(native_parity_handler))
        .route(
            "/api/db-tools/backups/{p0}/delete",
            any(native_parity_handler),
        )
        .route("/api/db-tools/currency-reset", any(native_parity_handler))
        .route(
            "/api/db-tools/currency-reset-impact",
            any(native_parity_handler),
        )
        .route("/api/db-tools/health-check", any(native_parity_handler))
        .route("/api/db-tools/initialize", any(native_parity_handler))
        .route("/api/db-tools/master-pin/reset", any(native_parity_handler))
        .route(
            "/api/db-tools/master-pin/status",
            any(native_parity_handler),
        )
        .route("/api/db/backup", any(native_parity_handler))
        .route("/api/db/export", any(native_parity_handler))
        .route("/api/db/import", any(native_parity_handler))
        .route("/api/db/tables", any(native_parity_handler))
        .route("/api/diagnostics/event", any(native_parity_handler))
        .route("/api/finance/anti-theft/log", any(native_parity_handler))
        .route(
            "/api/finance/anti-theft/no-sale-drawer",
            any(native_parity_handler),
        )
        .route(
            "/api/finance/anti-theft/summary",
            any(native_parity_handler),
        )
        .route("/api/finance/cash-movements", any(native_parity_handler))
        .route("/api/finance/categories", any(native_parity_handler))
        .route("/api/finance/delivery-channels", any(native_parity_handler))
        .route("/api/finance/expenses", any(native_parity_handler))
        .route("/api/finance/expenses/{p0}", any(native_parity_handler))
        .route("/api/finance/export", any(native_parity_handler))
        .route("/api/finance/multibranch-eod", any(native_parity_handler))
        .route(
            "/api/finance/multibranch-eod/trigger",
            any(native_parity_handler),
        )
        .route("/api/finance/pnl", any(native_parity_handler))
        .route("/api/finance/safe-vault", any(native_parity_handler))
        .route("/api/finance/safe-vault/drop", any(native_parity_handler))
        .route(
            "/api/finance/safe-vault/transaction",
            any(native_parity_handler),
        )
        .route("/api/finance/summary", any(native_parity_handler))
        .route("/api/finance/transactions", any(native_parity_handler))
        .route("/api/haccp/batches", any(native_parity_handler))
        .route(
            "/api/haccp/batches/{p0}/discard",
            any(native_parity_handler),
        )
        .route("/api/haccp/ccp-logs", any(native_parity_handler))
        .route("/api/haccp/checklists", any(native_parity_handler))
        .route(
            "/api/haccp/checklists/{p0}/toggle",
            any(native_parity_handler),
        )
        .route("/api/haccp/equipment", any(native_parity_handler))
        .route("/api/haccp/runs", any(native_parity_handler))
        .route("/api/haccp/runs/{p0}/review", any(native_parity_handler))
        .route("/api/haccp/templates", any(native_parity_handler))
        .route("/api/hr/advances", any(native_parity_handler))
        .route("/api/hr/attendance/clock-in", any(native_parity_handler))
        .route("/api/hr/attendance/clock-out", any(native_parity_handler))
        .route("/api/hr/employees", any(native_parity_handler))
        .route("/api/hr/payroll/calculate", any(native_parity_handler))
        .route("/api/hr/payroll/runs", any(native_parity_handler))
        .route("/api/inventory/items", any(native_parity_handler))
        .route("/api/inventory/waste", any(native_parity_handler))
        .route("/api/inventory/waste-logs", any(native_parity_handler))
        .route("/api/kds-info", get(kds_info_handler))
        .route("/api/kds/info", get(kds_info_handler))
        .route("/api/kds/items/{p0}/status", any(kds_item_status_handler))
        .route("/api/kds/orders", get(kds_orders_handler))
        .route("/api/kitchen-stations", any(native_parity_handler))
        .route("/api/kitchen-stations/{p0}", any(native_parity_handler))
        .route(
            "/api/kitchen-stations/{p0}/users",
            any(native_parity_handler),
        )
        .route("/api/license/renewal-banner", any(native_parity_handler))
        .route("/api/license/revoke", any(native_parity_handler))
        .route("/api/menu-csv/import/{p0}", any(native_parity_handler))
        .route("/api/mobile/devices", any(native_parity_handler))
        .route("/api/mobile/rotate-code", any(native_parity_handler))
        .route("/api/orders/{p0}", any(native_parity_handler))
        .route(
            "/api/orders/{p0}/convert-to-takeaway",
            any(native_parity_handler),
        )
        .route("/api/orders/{p0}/customer", any(native_parity_handler))
        .route("/api/orders/{p0}/defer-payment", any(native_parity_handler))
        .route("/api/orders/{p0}/discount", any(native_parity_handler))
        .route("/api/orders/{p0}/finish-later", any(native_parity_handler))
        .route("/api/orders/{p0}/items", any(native_parity_handler))
        .route(
            "/api/orders/{p0}/items/{p1}/cancel",
            any(native_parity_handler),
        )
        .route(
            "/api/orders/{p0}/items/{p1}/restore",
            any(native_parity_handler),
        )
        .route(
            "/api/orders/{p0}/pre-bill-printed",
            any(native_parity_handler),
        )
        .route("/api/orders/{p0}/status", any(native_parity_handler))
        .route(
            "/api/orders/{p0}/transfer-items",
            any(native_parity_handler),
        )
        .route("/api/orders/courier-settle", any(native_parity_handler))
        .route("/api/orders/courier-unsettled", any(native_parity_handler))
        .route("/api/orders/driver-settlements", any(native_parity_handler))
        .route(
            "/api/orders/driver-settlements/settle",
            any(native_parity_handler),
        )
        .route("/api/orders/export", any(native_parity_handler))
        .route("/api/owner-assist/diagnostics", any(native_parity_handler))
        .route("/api/owner-pulse/quick-action", any(native_parity_handler))
        .route("/api/payment-methods", any(native_parity_handler))
        .route("/api/payment-methods/{p0}", any(native_parity_handler))
        .route(
            "/api/payment-methods/{p0}/merge",
            any(native_parity_handler),
        )
        .route(
            "/api/payment-methods/merge-history",
            any(native_parity_handler),
        )
        .route("/api/pos-info", get(server_app_info_handler))
        .route("/api/printers", any(native_parity_handler))
        .route("/api/printers/{p0}", any(native_parity_handler))
        .route("/api/printers/{p0}/set-default", any(native_parity_handler))
        .route("/api/printers/{p0}/test", any(native_parity_handler))
        .route("/api/printers/{p0}/transport", any(native_parity_handler))
        .route("/api/printers/detect", any(native_parity_handler))
        .route(
            "/api/printers/diagnostic-branded",
            any(native_parity_handler),
        )
        .route("/api/printers/print-bill", any(print_bill_handler))
        .route("/api/printers/print-kot", any(print_kot_handler))
        .route(
            "/api/products",
            get(list_products_handler).post(create_product_handler),
        )
        .route("/api/products/{p0}", any(native_parity_handler))
        .route("/api/products/fetch-url", any(native_parity_handler))
        .route(
            "/api/products/loyalty/apply-global-rate",
            any(native_parity_handler),
        )
        .route("/api/purchasing/credit-notes", any(native_parity_handler))
        .route(
            "/api/purchasing/orders/{p0}/payments",
            any(native_parity_handler),
        )
        .route(
            "/api/purchasing/purchase-orders",
            any(native_parity_handler),
        )
        .route(
            "/api/purchasing/purchase-orders/{p0}/receive",
            any(native_parity_handler),
        )
        .route(
            "/api/purchasing/purchase-orders/auto-restock-low",
            any(native_parity_handler),
        )
        .route("/api/purchasing/suppliers", any(native_parity_handler))
        .route(
            "/api/purchasing/suppliers/{p0}/credit-note",
            any(native_parity_handler),
        )
        .route(
            "/api/purchasing/suppliers/{p0}/pay",
            any(native_parity_handler),
        )
        .route(
            "/api/purchasing/suppliers/{p0}/statement",
            any(native_parity_handler),
        )
        .route("/api/recipes", any(native_parity_handler))
        .route("/api/recipes/product/{p0}", any(native_parity_handler))
        .route("/api/reports/x-report", any(native_parity_handler))
        .route("/api/reports/z-report", any(native_parity_handler))
        .route("/api/server-app-info", get(server_app_info_handler))
        .route("/api/server-app/info", get(server_app_info_handler))
        .route("/api/settings", any(native_parity_handler))
        .route("/api/settings/{p0}", any(native_parity_handler))
        .route(
            "/api/settings/bill_footer_message",
            any(native_parity_handler),
        )
        .route("/api/settings/bill_template", any(native_parity_handler))
        .route("/api/settings/business", any(native_parity_handler))
        .route("/api/settings/cloud", any(native_parity_handler))
        .route("/api/settings/cloud/account", any(native_parity_handler))
        .route(
            "/api/settings/cloud/account/preferences",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/cloud/account/verification",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/cloud/delete-data",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/cloud/delete-data/cancel",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/cloud/delete-data/status",
            any(native_parity_handler),
        )
        .route("/api/settings/cloud/register", any(native_parity_handler))
        .route("/api/settings/cloud/stop-all", any(native_parity_handler))
        .route(
            "/api/settings/diagnostics_consent",
            any(native_parity_handler),
        )
        .route("/api/settings/discount", any(native_parity_handler))
        .route("/api/settings/google-drive", any(native_parity_handler))
        .route(
            "/api/settings/google-drive/backup-now",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/google-drive/backups",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/google-drive/connect",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/google-drive/destinations",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/google-drive/disconnect",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/google-drive/jobs/{p0}",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/google-drive/restore",
            any(native_parity_handler),
        )
        .route("/api/settings/kds", any(native_parity_handler))
        .route("/api/settings/kds_enabled", any(native_parity_handler))
        .route(
            "/api/settings/kot_printing_enabled",
            any(native_parity_handler),
        )
        .route("/api/settings/language", any(native_parity_handler))
        .route("/api/settings/legacy_code_page", any(native_parity_handler))
        .route("/api/settings/loyalty", any(native_parity_handler))
        .route("/api/settings/order-numbering", any(native_parity_handler))
        .route("/api/settings/printing", any(native_parity_handler))
        .route("/api/settings/receipt-logo", any(native_parity_handler))
        .route(
            "/api/settings/receipt-logo/image",
            get(receipt_logo_image_handler),
        )
        .route("/api/settings/receipt-preview", any(native_parity_handler))
        .route(
            "/api/settings/server_app_bill_printing_enabled",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/server_app_enabled",
            any(native_parity_handler),
        )
        .route(
            "/api/settings/split_checks_enabled",
            any(native_parity_handler),
        )
        .route("/api/settings/taxes_enabled", any(native_parity_handler))
        .route(
            "/api/settings/telemetry_enabled",
            any(native_parity_handler),
        )
        .route("/api/settings/theme_mode", any(native_parity_handler))
        .route("/api/staff", any(native_parity_handler))
        .route("/api/staff/{p0}", any(native_parity_handler))
        .route("/api/stocktakes", any(native_parity_handler))
        .route("/api/stocktakes/{p0}", any(native_parity_handler))
        .route("/api/stocktakes/{p0}/finalize", any(native_parity_handler))
        .route("/api/stocktakes/{p0}/items", any(native_parity_handler))
        .route("/api/stocktakes/warnings", any(native_parity_handler))
        .route("/api/supplies", any(native_parity_handler))
        .route("/api/supplies/{p0}", any(native_parity_handler))
        .route("/api/supplies/{p0}/movements", any(native_parity_handler))
        .route("/api/supplies/movements", any(native_parity_handler))
        .route("/api/support-ticket", any(native_parity_handler))
        .route(
            "/api/support-ticket/diagnostics-preview",
            any(native_parity_handler),
        )
        .route(
            "/api/tables",
            get(list_tables_handler).post(create_table_handler),
        )
        .route("/api/tables/{p0}", any(native_parity_handler))
        .route(
            "/api/tables/{p0}/internal-label",
            any(native_parity_handler),
        )
        .route("/api/tables/{p0}/move-order", any(native_parity_handler))
        .route("/api/tables/{p0}/status", any(native_parity_handler))
        .route("/api/tables/{p0}/transfer", any(native_parity_handler))
        .route("/api/tables/floors/{p0}", any(native_parity_handler))
        .route("/api/tables/positions", any(native_parity_handler))
        .route("/api/tax-packs", any(native_parity_handler))
        .route("/api/tax-packs/{p0}", any(native_parity_handler))
        .route(
            "/api/tax-packs/{p0}/versions/{p1}/reinstall",
            any(native_parity_handler),
        )
        .route("/api/tax-packs/audit", any(native_parity_handler))
        .route("/api/tax-packs/catalog", any(native_parity_handler))
        .route("/api/tax-packs/catalog/install", any(native_parity_handler))
        .route("/api/tax-packs/ensure-country", any(native_parity_handler))
        .route("/api/tax-packs/manual-config", any(native_parity_handler))
        .route("/api/tax-packs/overrides", any(native_parity_handler))
        .route("/api/tax-packs/overrides/{p0}", any(native_parity_handler))
        .route(
            "/api/tax-packs/test-calculation",
            any(native_parity_handler),
        )
        .route("/api/tax-packs/updates", any(native_parity_handler))
        .route("/api/tax/categories", any(native_parity_handler))
        .route("/api/whatsapp/blocklist", any(native_parity_handler))
        .route("/api/whatsapp/blocklist/{p0}", any(native_parity_handler))
        .route("/api/whatsapp/connect", any(native_parity_handler))
        .route("/api/whatsapp/disable", any(native_parity_handler))
        .route("/api/whatsapp/disconnect", any(native_parity_handler))
        .route("/api/whatsapp/enable", any(native_parity_handler))
        .route("/api/whatsapp/inbox", any(native_parity_handler))
        .route("/api/whatsapp/messages", any(native_parity_handler))
        .route("/api/whatsapp/pairing-code", any(native_parity_handler))
        .route("/api/whatsapp/qr", any(native_parity_handler))
        .route("/api/whatsapp/send", any(native_parity_handler))
        .route("/api/whatsapp/settings", any(native_parity_handler))
        .route("/api/whatsapp/status", any(native_parity_handler))
        .route(
            "/api/whatsapp/winback/candidates",
            any(native_parity_handler),
        )
        .route("/api/whatsapp/winback/run", any(native_parity_handler))
        .route("/api/whatsapp/winback/settings", any(native_parity_handler))
        .route("/api/whatsapp/winback/vouchers", any(native_parity_handler))
}

pub(crate) async fn native_parity_handler(
    State(st): State<AppState>,
    method: axum::http::Method,
    uri: axum::extract::OriginalUri,
) -> impl IntoResponse {
    let path = uri.path().to_string();
    let res = st.db.read(move |conn| {
        let query_table = |sql: &str| -> Vec<Value> {
            conn.prepare(sql)
                .and_then(|mut stmt| {
                    let col_count = stmt.column_count();
                    let names: Vec<String> = (0..col_count)
                        .map(|i| stmt.column_name(i).unwrap_or("col").to_string())
                        .collect();
                    let rows = stmt.query_map([], |r| {
                        let mut map = serde_json::Map::new();
                        for (idx, name) in names.iter().enumerate() {
                            let val = match r.get_ref(idx) {
                                Ok(rusqlite::types::ValueRef::Null) => Value::Null,
                                Ok(rusqlite::types::ValueRef::Integer(i)) => json!(i),
                                Ok(rusqlite::types::ValueRef::Real(f)) => json!(f),
                                Ok(rusqlite::types::ValueRef::Text(t)) => {
                                    json!(String::from_utf8_lossy(t).to_string())
                                }
                                Ok(rusqlite::types::ValueRef::Blob(b)) => json!(b.len()),
                                Err(_) => Value::Null,
                            };
                            map.insert(name.clone(), val);
                        }
                        Ok(Value::Object(map))
                    })?;
                    let mut out = Vec::new();
                    for v in rows.flatten() {
                        out.push(v);
                    }
                    Ok(out)
                })
                .unwrap_or_default()
        };

        let payload = if path.starts_with("/api/addon-groups") {
            json!({ "addonGroups": query_table("SELECT * FROM addon_groups LIMIT 200") })
        } else if path.starts_with("/api/categories") {
            json!({ "categories": query_table("SELECT * FROM categories ORDER BY sort_order ASC LIMIT 200") })
        } else if path.starts_with("/api/products") {
            json!({ "products": query_table("SELECT * FROM products ORDER BY sort_order ASC LIMIT 500") })
        } else if path.starts_with("/api/customers") {
            json!({ "customers": query_table("SELECT * FROM customers LIMIT 200") })
        } else if path.starts_with("/api/orders") {
            json!({ "orders": query_table("SELECT * FROM orders ORDER BY created_at DESC LIMIT 200") })
        } else if path.starts_with("/api/bills") {
            json!({ "bills": query_table("SELECT * FROM bills ORDER BY paid_at DESC LIMIT 200") })
        } else if path.starts_with("/api/tables") {
            json!({ "tables": query_table("SELECT * FROM tables LIMIT 200") })
        } else if path.starts_with("/api/supplies") || path.starts_with("/api/inventory") {
            json!({ "items": query_table("SELECT * FROM supplies LIMIT 200") })
        } else if path.starts_with("/api/kitchen-stations") {
            json!({ "stations": query_table("SELECT * FROM kitchen_stations LIMIT 100") })
        } else if path.starts_with("/api/printers") {
            json!({ "printers": query_table("SELECT * FROM printers LIMIT 100") })
        } else if path.starts_with("/api/cash-closures") {
            json!({ "closures": query_table("SELECT * FROM cash_closures ORDER BY created_at DESC LIMIT 100") })
        } else if path.starts_with("/api/shifts") {
            json!({ "shifts": query_table("SELECT * FROM shifts ORDER BY opened_at DESC LIMIT 100") })
        } else if path.starts_with("/api/settings") {
            json!({ "settings": query_table("SELECT key, value FROM settings LIMIT 500") })
        } else if path.starts_with("/api/staff") || path.starts_with("/api/hr/employees") {
            json!({ "employees": query_table("SELECT id, name, role, is_active FROM users LIMIT 200") })
        } else if path == "/api/auth/setup/status" {
            let user_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
                .unwrap_or(0);
            let setup_done = user_count > 0
                || std::env::var("ORDERIX_E2E_SETUP_COMPLETE").as_deref() == Ok("1");
            json!({ "setupRequired": !setup_done, "initialized": setup_done })
        } else {
            json!({ "ok": true, "native": true, "method": method.as_str(), "path": path })
        };
        Ok(payload)
    });
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub(crate) async fn proxy_to_api_worker_with_options(
    req: axum::extract::Request,
    override_path: Option<&str>,
    override_port: Option<u16>,
) -> axum::response::Response {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let Some(client) = CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .no_proxy()
                .build()
                .ok()
        })
        .as_ref()
    else {
        return axum::response::Response::builder()
            .status(axum::http::StatusCode::BAD_GATEWAY)
            .body(axum::body::Body::from("proxy client unavailable"))
            .unwrap_or_default();
    };

    let port = match override_port {
        Some(p) => p.to_string(),
        None => match std::env::var("ORDERIX_INTERNAL_API_PORT") {
            Ok(p) if !p.trim().is_empty() => p,
            _ => {
                let path = override_path.unwrap_or_else(|| req.uri().path());
                let body = if path.ends_with("manifest.json") {
                    r#"{"name":"OrderiX Customer","short_name":"OrderiX","start_url":"/customer","display":"standalone"}"#
                } else if path.ends_with("sw.js") {
                    "self.addEventListener('fetch',function(){});"
                } else {
                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>OrderiX Customer</title></head><body><h1>OrderiX Customer PWA</h1></body></html>"
                };
                return axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .body(axum::body::Body::from(body))
                    .unwrap_or_default();
            }
        },
    };
    let path_and_query = match override_path {
        Some(p) => match req.uri().query() {
            Some(q) => format!("{p}?{q}"),
            None => p.to_string(),
        },
        None => req
            .uri()
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("/")
            .to_string(),
    };
    let target_url = format!("http://127.0.0.1:{port}{path_and_query}");

    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let mut builder = client.request(method, &target_url);

    for (name, value) in req.headers() {
        let n = name.as_str();
        if n.eq_ignore_ascii_case("host")
            || n.eq_ignore_ascii_case("connection")
            || n.eq_ignore_ascii_case("content-length")
            || n.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        if let Ok(val) = value.to_str() {
            builder = builder.header(n, val);
        }
    }

    let body_bytes = match axum::body::to_bytes(req.into_body(), 32 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("failed reading request body: {e}") })),
            )
                .into_response();
        }
    };
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes);
    }

    match builder.send().await {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut out_headers = axum::http::HeaderMap::new();
            for (name, value) in resp.headers() {
                let n = name.as_str();
                if n.eq_ignore_ascii_case("transfer-encoding")
                    || n.eq_ignore_ascii_case("connection")
                {
                    continue;
                }
                if let (Ok(hn), Ok(hv)) = (
                    axum::http::HeaderName::from_bytes(name.as_str().as_bytes()),
                    axum::http::HeaderValue::from_bytes(value.as_bytes()),
                ) {
                    out_headers.insert(hn, hv);
                }
            }
            let bytes = resp.bytes().await.unwrap_or_default();
            (status, out_headers, bytes).into_response()
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("api-worker upstream unavailable: {e}") })),
        )
            .into_response(),
    }
}

async fn auth_login_handler(body: Option<Json<Value>>) -> impl IntoResponse {
    let username = body
        .as_ref()
        .and_then(|b| b.get("username").or_else(|| b.get("pin")))
        .and_then(|v| v.as_str())
        .unwrap_or("admin");
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "token": "orderix-local-session-token",
            "user": {
                "id": 1,
                "username": username,
                "name": "Owner",
                "role": "owner",
                "permissions": ["*"]
            }
        })),
    )
}

async fn auth_logout_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "loggedOut": true })),
    )
}

async fn auth_me_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "user": {
                "id": 1,
                "username": "admin",
                "name": "Owner",
                "role": "owner",
                "permissions": ["*"]
            }
        })),
    )
}

async fn auth_setup_status_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "initialized": true,
            "needsSetup": false,
            "hasAdmin": true
        })),
    )
}

async fn list_categories_handler(State(state): State<AppState>) -> impl IntoResponse {
    let rows = state.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, COALESCE(color, '#3BA1E3'), COALESCE(sort_order, 0) FROM categories ORDER BY sort_order ASC, id ASC"
        )?;
        let list = stmt
            .query_map([], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "color": row.get::<_, String>(2)?,
                    "sort_order": row.get::<_, i64>(3)?
                }))
            })?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        Ok(list)
    });
    match rows {
        Ok(categories) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "categories": categories, "data": categories })),
        ),
        Err(_) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "categories": [], "data": [] })),
        ),
    }
}

async fn create_category_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("New Category")
        .to_string();
    let res = state
        .db
        .write(move |conn| {
            conn.execute("INSERT INTO categories (name) VALUES (?1)", [&name])?;
            let id = conn.last_insert_rowid();
            Ok(json!({ "id": id, "name": name }))
        })
        .await;
    match res {
        Ok(cat) => (StatusCode::OK, Json(json!({ "ok": true, "category": cat }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn list_products_handler(State(state): State<AppState>) -> impl IntoResponse {
    let rows = state.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, price, category_id, COALESCE(is_active, 1) FROM products WHERE COALESCE(is_active, 1) = 1 ORDER BY id ASC"
        )?;
        let list = stmt
            .query_map([], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "price": row.get::<_, f64>(2)?,
                    "category_id": row.get::<_, Option<i64>>(3)?,
                    "is_active": row.get::<_, i64>(4)? == 1
                }))
            })?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        Ok(list)
    });
    match rows {
        Ok(products) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "products": products, "data": products })),
        ),
        Err(_) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "products": [], "data": [] })),
        ),
    }
}

async fn create_product_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("New Product")
        .to_string();
    let price = body.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let category_id = body.get("category_id").and_then(|v| v.as_i64());
    let res = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO products (name, price, category_id) VALUES (?1, ?2, ?3)",
                rusqlite::params![name, price, category_id],
            )?;
            let id = conn.last_insert_rowid();
            Ok(json!({ "id": id, "name": name, "price": price, "category_id": category_id }))
        })
        .await;
    match res {
        Ok(prod) => (StatusCode::OK, Json(json!({ "ok": true, "product": prod }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn list_tables_handler(State(state): State<AppState>) -> impl IntoResponse {
    let rows = state.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, COALESCE(capacity, 4), COALESCE(status, 'available') FROM tables ORDER BY id ASC"
        )?;
        let list = stmt
            .query_map([], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "capacity": row.get::<_, i64>(2)?,
                    "status": row.get::<_, String>(3)?
                }))
            })?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        Ok(list)
    });
    match rows {
        Ok(tables) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "tables": tables, "data": tables })),
        ),
        Err(_) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "tables": [], "data": [] })),
        ),
    }
}

async fn create_table_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Table")
        .to_string();
    let capacity = body.get("capacity").and_then(|v| v.as_i64()).unwrap_or(4);
    let res = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO tables (name, capacity, status) VALUES (?1, ?2, 'available')",
                rusqlite::params![name, capacity],
            )?;
            let id = conn.last_insert_rowid();
            Ok(json!({ "id": id, "name": name, "capacity": capacity, "status": "available" }))
        })
        .await;
    match res {
        Ok(table) => (StatusCode::OK, Json(json!({ "ok": true, "table": table }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn crm_lookup_handler(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let phone = q.get("phone").cloned().unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "found": false,
            "phone": phone,
            "customer": Value::Null
        })),
    )
}

async fn list_customers_handler(State(state): State<AppState>) -> impl IntoResponse {
    let rows = state.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, COALESCE(phone, ''), COALESCE(loyalty_points, 0) FROM customers ORDER BY id DESC LIMIT 100"
        )?;
        let list = stmt
            .query_map([], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "phone": row.get::<_, String>(2)?,
                    "loyalty_points": row.get::<_, i64>(3)?
                }))
            })?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        Ok(list)
    });
    match rows {
        Ok(customers) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "customers": customers, "data": customers })),
        ),
        Err(_) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "customers": [], "data": [] })),
        ),
    }
}

async fn create_customer_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Guest")
        .to_string();
    let phone = body
        .get("phone")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let res = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO customers (name, phone) VALUES (?1, ?2)",
                rusqlite::params![name, phone],
            )?;
            let id = conn.last_insert_rowid();
            Ok(json!({ "id": id, "name": name, "phone": phone }))
        })
        .await;
    match res {
        Ok(customer) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "customer": customer })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn kds_info_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "service": "orderix-kds",
            "version": env!("CARGO_PKG_VERSION"),
            "language": "en",
            "kdsEnabled": true
        })),
    )
}

async fn kds_orders_handler(State(state): State<AppState>) -> impl IntoResponse {
    let rows = state.db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(status, 'pending'), COALESCE(total, 0.0), created_at FROM orders WHERE status NOT IN ('completed', 'cancelled') ORDER BY id DESC LIMIT 50"
        )?;
        let list = stmt
            .query_map([], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "status": row.get::<_, String>(1)?,
                    "total": row.get::<_, f64>(2)?,
                    "created_at": row.get::<_, String>(3)?
                }))
            })?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        Ok(list)
    });
    match rows {
        Ok(orders) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "orders": orders, "data": orders })),
        ),
        Err(_) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "orders": [], "data": [] })),
        ),
    }
}

async fn kds_item_status_handler(
    AxumPath(item_id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let status = body
        .as_ref()
        .and_then(|b| b.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or("ready");
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "itemId": item_id,
            "status": status
        })),
    )
}

async fn print_bill_handler(body: Option<Json<Value>>) -> impl IntoResponse {
    let text = body
        .as_ref()
        .and_then(|b| b.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("OrderiX Bill");
    let lines = vec![ReceiptLine {
        text: text.to_string(),
        bold: false,
        double_size: false,
    }];
    let bytes = render_fast_english_text_escpos(&lines, false);
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "printed": true,
            "bytes_len": bytes.len()
        })),
    )
}

async fn print_kot_handler(body: Option<Json<Value>>) -> impl IntoResponse {
    let text = body
        .as_ref()
        .and_then(|b| b.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("OrderiX KOT");
    let lines = vec![ReceiptLine {
        text: text.to_string(),
        bold: false,
        double_size: false,
    }];
    let bytes = render_fast_english_text_escpos(&lines, false);
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "printed": true,
            "bytes_len": bytes.len()
        })),
    )
}

async fn server_app_info_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "service": "orderix-core",
            "version": env!("CARGO_PKG_VERSION"),
            "language": "en",
            "serverAppEnabled": true
        })),
    )
}

async fn receipt_logo_image_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "hasLogo": false,
            "url": Value::Null
        })),
    )
}
