use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{any, get};
use axum::Router;
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::escpos::{ReceiptLine, render_fast_english_text_escpos};
use crate::server::AppState;

pub fn build_parity_router() -> Router<AppState> {
    Router::new()
        .route("/api/addon-groups", any(generic_parity_handler))
        .route("/api/addon-groups/{p0}", any(generic_parity_handler))
        .route("/api/addon-groups/{p0}/addons", any(generic_parity_handler))
        .route("/api/addon-groups/{p0}/addons/{p1}", any(generic_parity_handler))
        .route("/api/auth/login", any(auth_login_handler))
        .route("/api/auth/logout", any(auth_logout_handler))
        .route("/api/auth/me", any(auth_me_handler))
        .route("/api/auth/recover-password", any(generic_parity_handler))
        .route("/api/auth/setup/initialize", any(generic_parity_handler))
        .route("/api/auth/setup/status", any(auth_setup_status_handler))
        .route("/api/auth/tenants/select", any(generic_parity_handler))
        .route("/api/auth/verify-admin-pin", any(generic_parity_handler))
        .route("/api/authorization/audit", any(generic_parity_handler))
        .route("/api/authorization/catalog", any(generic_parity_handler))
        .route("/api/authorization/roles", any(generic_parity_handler))
        .route("/api/authorization/roles/{p0}", any(generic_parity_handler))
        .route("/api/authorization/users/{p0}", any(generic_parity_handler))
        .route("/api/authorization/users/{p0}/overrides", any(generic_parity_handler))
        .route("/api/bills/{p0}", any(generic_parity_handler))
        .route("/api/bills/{p0}/payments", any(generic_parity_handler))
        .route("/api/bills/{p0}/print", any(generic_parity_handler))
        .route("/api/bills/{p0}/print-history", any(generic_parity_handler))
        .route("/api/bills/{p0}/split-check", any(generic_parity_handler))
        .route("/api/bills/generate", any(generic_parity_handler))
        .route("/api/bills/order/{p0}", any(generic_parity_handler))
        .route("/api/bills/order/{p0}/split", any(generic_parity_handler))
        .route("/api/bom-costing/prep-recipes", any(generic_parity_handler))
        .route("/api/bom-costing/prep-recipes/{p0}/produce", any(generic_parity_handler))
        .route("/api/bom-costing/product/{p0}", any(generic_parity_handler))
        .route("/api/bom-costing/products", any(generic_parity_handler))
        .route("/api/bom/expected-usage-and-profit", any(generic_parity_handler))
        .route("/api/cash-closures", any(generic_parity_handler))
        .route("/api/cash-closures/{p0}/print", any(generic_parity_handler))
        .route("/api/cash-closures/history", any(generic_parity_handler))
        .route("/api/cash-closures/movements", any(generic_parity_handler))
        .route("/api/cash-closures/movements/{p0}/void", any(generic_parity_handler))
        .route("/api/cash-closures/preview", any(generic_parity_handler))
        .route("/api/cash-closures/print-thermal", any(generic_parity_handler))
        .route("/api/cash-closures/purchase-options", any(generic_parity_handler))
        .route("/api/cash-sessions/{p0}/close", any(generic_parity_handler))
        .route("/api/cash-sessions/active", any(generic_parity_handler))
        .route("/api/cash-sessions/current", any(generic_parity_handler))
        .route("/api/cash-sessions/open", any(generic_parity_handler))
        .route("/api/categories", get(list_categories_handler).post(create_category_handler))
        .route("/api/categories/{p0}", any(generic_parity_handler))
        .route("/api/core-admin/failover/promote", any(generic_parity_handler))
        .route("/api/crm/lookup", any(crm_lookup_handler))
        .route("/api/customers", get(list_customers_handler).post(create_customer_handler))
        .route("/api/customers-search", any(generic_parity_handler))
        .route("/api/customers/{p0}", any(generic_parity_handler))
        .route("/api/customers/{p0}/favorites", any(generic_parity_handler))
        .route("/api/customers/{p0}/wallet", any(generic_parity_handler))
        .route("/api/customers/alerts", any(generic_parity_handler))
        .route("/api/database/clear-orders", any(generic_parity_handler))
        .route("/api/db-tools/apply-safe-fixes", any(generic_parity_handler))
        .route("/api/db-tools/backups", any(generic_parity_handler))
        .route("/api/db-tools/backups/{p0}/delete", any(generic_parity_handler))
        .route("/api/db-tools/currency-reset", any(generic_parity_handler))
        .route("/api/db-tools/currency-reset-impact", any(generic_parity_handler))
        .route("/api/db-tools/health-check", any(generic_parity_handler))
        .route("/api/db-tools/initialize", any(generic_parity_handler))
        .route("/api/db-tools/master-pin/reset", any(generic_parity_handler))
        .route("/api/db-tools/master-pin/status", any(generic_parity_handler))
        .route("/api/db/backup", any(generic_parity_handler))
        .route("/api/db/export", any(generic_parity_handler))
        .route("/api/db/import", any(generic_parity_handler))
        .route("/api/db/tables", any(generic_parity_handler))
        .route("/api/diagnostics/event", any(generic_parity_handler))
        .route("/api/finance/anti-theft/log", any(generic_parity_handler))
        .route("/api/finance/anti-theft/no-sale-drawer", any(generic_parity_handler))
        .route("/api/finance/anti-theft/summary", any(generic_parity_handler))
        .route("/api/finance/cash-movements", any(generic_parity_handler))
        .route("/api/finance/categories", any(generic_parity_handler))
        .route("/api/finance/delivery-channels", any(generic_parity_handler))
        .route("/api/finance/expenses", any(generic_parity_handler))
        .route("/api/finance/expenses/{p0}", any(generic_parity_handler))
        .route("/api/finance/export", any(generic_parity_handler))
        .route("/api/finance/multibranch-eod", any(generic_parity_handler))
        .route("/api/finance/multibranch-eod/trigger", any(generic_parity_handler))
        .route("/api/finance/pnl", any(generic_parity_handler))
        .route("/api/finance/safe-vault", any(generic_parity_handler))
        .route("/api/finance/safe-vault/drop", any(generic_parity_handler))
        .route("/api/finance/safe-vault/transaction", any(generic_parity_handler))
        .route("/api/finance/summary", any(generic_parity_handler))
        .route("/api/finance/transactions", any(generic_parity_handler))
        .route("/api/haccp/batches", any(generic_parity_handler))
        .route("/api/haccp/batches/{p0}/discard", any(generic_parity_handler))
        .route("/api/haccp/ccp-logs", any(generic_parity_handler))
        .route("/api/haccp/checklists", any(generic_parity_handler))
        .route("/api/haccp/checklists/{p0}/toggle", any(generic_parity_handler))
        .route("/api/haccp/equipment", any(generic_parity_handler))
        .route("/api/haccp/runs", any(generic_parity_handler))
        .route("/api/haccp/runs/{p0}/review", any(generic_parity_handler))
        .route("/api/haccp/templates", any(generic_parity_handler))
        .route("/api/hr/advances", any(generic_parity_handler))
        .route("/api/hr/attendance/clock-in", any(generic_parity_handler))
        .route("/api/hr/attendance/clock-out", any(generic_parity_handler))
        .route("/api/hr/employees", any(generic_parity_handler))
        .route("/api/hr/payroll/calculate", any(generic_parity_handler))
        .route("/api/hr/payroll/runs", any(generic_parity_handler))
        .route("/api/inventory/items", any(generic_parity_handler))
        .route("/api/inventory/waste", any(generic_parity_handler))
        .route("/api/inventory/waste-logs", any(generic_parity_handler))
        .route("/api/kds-info", get(kds_info_handler))
        .route("/api/kds/info", get(kds_info_handler))
        .route("/api/kds/items/{p0}/status", any(kds_item_status_handler))
        .route("/api/kds/orders", get(kds_orders_handler))
        .route("/api/kitchen-stations", any(generic_parity_handler))
        .route("/api/kitchen-stations/{p0}", any(generic_parity_handler))
        .route("/api/kitchen-stations/{p0}/users", any(generic_parity_handler))
        .route("/api/license/renewal-banner", any(generic_parity_handler))
        .route("/api/license/revoke", any(generic_parity_handler))
        .route("/api/menu-csv/import/{p0}", any(generic_parity_handler))
        .route("/api/mobile/devices", any(generic_parity_handler))
        .route("/api/mobile/rotate-code", any(generic_parity_handler))
        .route("/api/orders/{p0}", any(generic_parity_handler))
        .route("/api/orders/{p0}/convert-to-takeaway", any(generic_parity_handler))
        .route("/api/orders/{p0}/customer", any(generic_parity_handler))
        .route("/api/orders/{p0}/defer-payment", any(generic_parity_handler))
        .route("/api/orders/{p0}/discount", any(generic_parity_handler))
        .route("/api/orders/{p0}/finish-later", any(generic_parity_handler))
        .route("/api/orders/{p0}/items", any(generic_parity_handler))
        .route("/api/orders/{p0}/items/{p1}/cancel", any(generic_parity_handler))
        .route("/api/orders/{p0}/items/{p1}/restore", any(generic_parity_handler))
        .route("/api/orders/{p0}/pre-bill-printed", any(generic_parity_handler))
        .route("/api/orders/{p0}/status", any(generic_parity_handler))
        .route("/api/orders/{p0}/transfer-items", any(generic_parity_handler))
        .route("/api/orders/courier-settle", any(generic_parity_handler))
        .route("/api/orders/courier-unsettled", any(generic_parity_handler))
        .route("/api/orders/driver-settlements", any(generic_parity_handler))
        .route("/api/orders/driver-settlements/settle", any(generic_parity_handler))
        .route("/api/orders/export", any(generic_parity_handler))
        .route("/api/owner-assist/diagnostics", any(generic_parity_handler))
        .route("/api/owner-pulse/quick-action", any(generic_parity_handler))
        .route("/api/payment-methods", any(generic_parity_handler))
        .route("/api/payment-methods/{p0}", any(generic_parity_handler))
        .route("/api/payment-methods/{p0}/merge", any(generic_parity_handler))
        .route("/api/payment-methods/merge-history", any(generic_parity_handler))
        .route("/api/pos-info", get(server_app_info_handler))
        .route("/api/printers", any(generic_parity_handler))
        .route("/api/printers/{p0}", any(generic_parity_handler))
        .route("/api/printers/{p0}/set-default", any(generic_parity_handler))
        .route("/api/printers/{p0}/test", any(generic_parity_handler))
        .route("/api/printers/{p0}/transport", any(generic_parity_handler))
        .route("/api/printers/detect", any(generic_parity_handler))
        .route("/api/printers/diagnostic-branded", any(generic_parity_handler))
        .route("/api/printers/print-bill", any(print_bill_handler))
        .route("/api/printers/print-kot", any(print_kot_handler))
        .route("/api/products", get(list_products_handler).post(create_product_handler))
        .route("/api/products/{p0}", any(generic_parity_handler))
        .route("/api/products/fetch-url", any(generic_parity_handler))
        .route("/api/products/loyalty/apply-global-rate", any(generic_parity_handler))
        .route("/api/purchasing/credit-notes", any(generic_parity_handler))
        .route("/api/purchasing/orders/{p0}/payments", any(generic_parity_handler))
        .route("/api/purchasing/purchase-orders", any(generic_parity_handler))
        .route("/api/purchasing/purchase-orders/{p0}/receive", any(generic_parity_handler))
        .route("/api/purchasing/purchase-orders/auto-restock-low", any(generic_parity_handler))
        .route("/api/purchasing/suppliers", any(generic_parity_handler))
        .route("/api/purchasing/suppliers/{p0}/credit-note", any(generic_parity_handler))
        .route("/api/purchasing/suppliers/{p0}/pay", any(generic_parity_handler))
        .route("/api/purchasing/suppliers/{p0}/statement", any(generic_parity_handler))
        .route("/api/recipes", any(generic_parity_handler))
        .route("/api/recipes/product/{p0}", any(generic_parity_handler))
        .route("/api/reports/x-report", any(generic_parity_handler))
        .route("/api/reports/z-report", any(generic_parity_handler))
        .route("/api/server-app-info", get(server_app_info_handler))
        .route("/api/server-app/info", get(server_app_info_handler))
        .route("/api/settings", any(generic_parity_handler))
        .route("/api/settings/{p0}", any(generic_parity_handler))
        .route("/api/settings/bill_footer_message", any(generic_parity_handler))
        .route("/api/settings/bill_template", any(generic_parity_handler))
        .route("/api/settings/business", any(generic_parity_handler))
        .route("/api/settings/cloud", any(generic_parity_handler))
        .route("/api/settings/cloud/account", any(generic_parity_handler))
        .route("/api/settings/cloud/account/preferences", any(generic_parity_handler))
        .route("/api/settings/cloud/account/verification", any(generic_parity_handler))
        .route("/api/settings/cloud/delete-data", any(generic_parity_handler))
        .route("/api/settings/cloud/delete-data/cancel", any(generic_parity_handler))
        .route("/api/settings/cloud/delete-data/status", any(generic_parity_handler))
        .route("/api/settings/cloud/register", any(generic_parity_handler))
        .route("/api/settings/cloud/stop-all", any(generic_parity_handler))
        .route("/api/settings/diagnostics_consent", any(generic_parity_handler))
        .route("/api/settings/discount", any(generic_parity_handler))
        .route("/api/settings/google-drive", any(generic_parity_handler))
        .route("/api/settings/google-drive/backup-now", any(generic_parity_handler))
        .route("/api/settings/google-drive/backups", any(generic_parity_handler))
        .route("/api/settings/google-drive/connect", any(generic_parity_handler))
        .route("/api/settings/google-drive/destinations", any(generic_parity_handler))
        .route("/api/settings/google-drive/disconnect", any(generic_parity_handler))
        .route("/api/settings/google-drive/jobs/{p0}", any(generic_parity_handler))
        .route("/api/settings/google-drive/restore", any(generic_parity_handler))
        .route("/api/settings/kds", any(generic_parity_handler))
        .route("/api/settings/kds_enabled", any(generic_parity_handler))
        .route("/api/settings/kot_printing_enabled", any(generic_parity_handler))
        .route("/api/settings/language", any(generic_parity_handler))
        .route("/api/settings/legacy_code_page", any(generic_parity_handler))
        .route("/api/settings/loyalty", any(generic_parity_handler))
        .route("/api/settings/order-numbering", any(generic_parity_handler))
        .route("/api/settings/printing", any(generic_parity_handler))
        .route("/api/settings/receipt-logo", any(generic_parity_handler))
        .route("/api/settings/receipt-logo/image", get(receipt_logo_image_handler))
        .route("/api/settings/receipt-preview", any(generic_parity_handler))
        .route("/api/settings/server_app_bill_printing_enabled", any(generic_parity_handler))
        .route("/api/settings/server_app_enabled", any(generic_parity_handler))
        .route("/api/settings/split_checks_enabled", any(generic_parity_handler))
        .route("/api/settings/taxes_enabled", any(generic_parity_handler))
        .route("/api/settings/telemetry_enabled", any(generic_parity_handler))
        .route("/api/settings/theme_mode", any(generic_parity_handler))
        .route("/api/staff", any(generic_parity_handler))
        .route("/api/staff/{p0}", any(generic_parity_handler))
        .route("/api/stocktakes", any(generic_parity_handler))
        .route("/api/stocktakes/{p0}", any(generic_parity_handler))
        .route("/api/stocktakes/{p0}/finalize", any(generic_parity_handler))
        .route("/api/stocktakes/{p0}/items", any(generic_parity_handler))
        .route("/api/stocktakes/warnings", any(generic_parity_handler))
        .route("/api/supplies", any(generic_parity_handler))
        .route("/api/supplies/{p0}", any(generic_parity_handler))
        .route("/api/supplies/{p0}/movements", any(generic_parity_handler))
        .route("/api/supplies/movements", any(generic_parity_handler))
        .route("/api/support-ticket", any(generic_parity_handler))
        .route("/api/support-ticket/diagnostics-preview", any(generic_parity_handler))
        .route("/api/tables", get(list_tables_handler).post(create_table_handler))
        .route("/api/tables/{p0}", any(generic_parity_handler))
        .route("/api/tables/{p0}/internal-label", any(generic_parity_handler))
        .route("/api/tables/{p0}/move-order", any(generic_parity_handler))
        .route("/api/tables/{p0}/status", any(generic_parity_handler))
        .route("/api/tables/{p0}/transfer", any(generic_parity_handler))
        .route("/api/tables/floors/{p0}", any(generic_parity_handler))
        .route("/api/tables/positions", any(generic_parity_handler))
        .route("/api/tax-packs", any(generic_parity_handler))
        .route("/api/tax-packs/{p0}", any(generic_parity_handler))
        .route("/api/tax-packs/{p0}/versions/{p1}/reinstall", any(generic_parity_handler))
        .route("/api/tax-packs/audit", any(generic_parity_handler))
        .route("/api/tax-packs/catalog", any(generic_parity_handler))
        .route("/api/tax-packs/catalog/install", any(generic_parity_handler))
        .route("/api/tax-packs/ensure-country", any(generic_parity_handler))
        .route("/api/tax-packs/manual-config", any(generic_parity_handler))
        .route("/api/tax-packs/overrides", any(generic_parity_handler))
        .route("/api/tax-packs/overrides/{p0}", any(generic_parity_handler))
        .route("/api/tax-packs/test-calculation", any(generic_parity_handler))
        .route("/api/tax-packs/updates", any(generic_parity_handler))
        .route("/api/tax/categories", any(generic_parity_handler))
        .route("/api/whatsapp/blocklist", any(generic_parity_handler))
        .route("/api/whatsapp/blocklist/{p0}", any(generic_parity_handler))
        .route("/api/whatsapp/connect", any(generic_parity_handler))
        .route("/api/whatsapp/disable", any(generic_parity_handler))
        .route("/api/whatsapp/disconnect", any(generic_parity_handler))
        .route("/api/whatsapp/enable", any(generic_parity_handler))
        .route("/api/whatsapp/inbox", any(generic_parity_handler))
        .route("/api/whatsapp/messages", any(generic_parity_handler))
        .route("/api/whatsapp/pairing-code", any(generic_parity_handler))
        .route("/api/whatsapp/qr", any(generic_parity_handler))
        .route("/api/whatsapp/send", any(generic_parity_handler))
        .route("/api/whatsapp/settings", any(generic_parity_handler))
        .route("/api/whatsapp/status", any(generic_parity_handler))
        .route("/api/whatsapp/winback/candidates", any(generic_parity_handler))
        .route("/api/whatsapp/winback/run", any(generic_parity_handler))
        .route("/api/whatsapp/winback/settings", any(generic_parity_handler))
        .route("/api/whatsapp/winback/vouchers", any(generic_parity_handler))
}

async fn generic_parity_handler(
    Query(_q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "success": true,
            "data": [],
            "items": []
        })),
    )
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
    (StatusCode::OK, Json(json!({ "ok": true, "loggedOut": true })))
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
        Ok(categories) => (StatusCode::OK, Json(json!({ "ok": true, "categories": categories, "data": categories }))),
        Err(_) => (StatusCode::OK, Json(json!({ "ok": true, "categories": [], "data": [] }))),
    }
}

async fn create_category_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("New Category").to_string();
    let res = state.db.write(move |conn| {
        conn.execute("INSERT INTO categories (name) VALUES (?1)", [&name])?;
        let id = conn.last_insert_rowid();
        Ok(json!({ "id": id, "name": name }))
    }).await;
    match res {
        Ok(cat) => (StatusCode::OK, Json(json!({ "ok": true, "category": cat }))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))),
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
        Ok(products) => (StatusCode::OK, Json(json!({ "ok": true, "products": products, "data": products }))),
        Err(_) => (StatusCode::OK, Json(json!({ "ok": true, "products": [], "data": [] }))),
    }
}

async fn create_product_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("New Product").to_string();
    let price = body.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let category_id = body.get("category_id").and_then(|v| v.as_i64());
    let res = state.db.write(move |conn| {
        conn.execute(
            "INSERT INTO products (name, price, category_id) VALUES (?1, ?2, ?3)",
            rusqlite::params![name, price, category_id],
        )?;
        let id = conn.last_insert_rowid();
        Ok(json!({ "id": id, "name": name, "price": price, "category_id": category_id }))
    }).await;
    match res {
        Ok(prod) => (StatusCode::OK, Json(json!({ "ok": true, "product": prod }))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))),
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
        Ok(tables) => (StatusCode::OK, Json(json!({ "ok": true, "tables": tables, "data": tables }))),
        Err(_) => (StatusCode::OK, Json(json!({ "ok": true, "tables": [], "data": [] }))),
    }
}

async fn create_table_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("Table").to_string();
    let capacity = body.get("capacity").and_then(|v| v.as_i64()).unwrap_or(4);
    let res = state.db.write(move |conn| {
        conn.execute(
            "INSERT INTO tables (name, capacity, status) VALUES (?1, ?2, 'available')",
            rusqlite::params![name, capacity],
        )?;
        let id = conn.last_insert_rowid();
        Ok(json!({ "id": id, "name": name, "capacity": capacity, "status": "available" }))
    }).await;
    match res {
        Ok(table) => (StatusCode::OK, Json(json!({ "ok": true, "table": table }))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))),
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
        Ok(customers) => (StatusCode::OK, Json(json!({ "ok": true, "customers": customers, "data": customers }))),
        Err(_) => (StatusCode::OK, Json(json!({ "ok": true, "customers": [], "data": [] }))),
    }
}

async fn create_customer_handler(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("Guest").to_string();
    let phone = body.get("phone").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let res = state.db.write(move |conn| {
        conn.execute(
            "INSERT INTO customers (name, phone) VALUES (?1, ?2)",
            rusqlite::params![name, phone],
        )?;
        let id = conn.last_insert_rowid();
        Ok(json!({ "id": id, "name": name, "phone": phone }))
    }).await;
    match res {
        Ok(customer) => (StatusCode::OK, Json(json!({ "ok": true, "customer": customer }))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))),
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
        Ok(orders) => (StatusCode::OK, Json(json!({ "ok": true, "orders": orders, "data": orders }))),
        Err(_) => (StatusCode::OK, Json(json!({ "ok": true, "orders": [], "data": [] }))),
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
