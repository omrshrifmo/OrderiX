use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post, put};
use base64::Engine as _;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::db::OrderixDb;
use crate::security::validate_outbound_url;
use crate::server::AppState;

const MICRO_SCALE: f64 = 1_000_000.0;
const MINOR_SCALE: f64 = 100.0;
const BPS_SCALE: f64 = 100.0;
const MAX_CSV_BYTES: usize = 100_000;
const MAX_NAME_LEN: usize = 200;
const MAX_ID_LEN: usize = 128;

#[derive(Debug)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub extra: Option<Value>,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
            extra: None,
        }
    }

    pub fn unprocessable(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: msg.into(),
            extra: None,
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
            extra: None,
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
            extra: None,
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
            extra: None,
        }
    }

    pub fn bad_gateway(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            message: msg.into(),
            extra: None,
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        Self::internal(err.to_string())
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(err: rusqlite::Error) -> Self {
        Self::internal(err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = if let Some(Value::Object(mut map)) = self.extra {
            map.insert("error".to_string(), json!(self.message));
            Value::Object(map)
        } else {
            json!({ "error": self.message })
        };
        (self.status, Json(body)).into_response()
    }
}

#[allow(dead_code)]
pub(crate) async fn run_read<T, F>(db: &OrderixDb, f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&Connection) -> anyhow::Result<T> + Send + 'static,
{
    let db_cloned = db.clone();
    tokio::task::spawn_blocking(move || db_cloned.read(f))
        .await
        .map_err(|e| ApiError::internal(format!("blocking read task failed: {e}")))?
        .map_err(|e| ApiError::internal(e.to_string()))
}

pub(crate) async fn run_read_api<T, F>(db: &OrderixDb, f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&Connection) -> Result<T, ApiError> + Send + 'static,
{
    let db_cloned = db.clone();
    tokio::task::spawn_blocking(move || {
        let mut inner: Option<Result<T, ApiError>> = None;
        let db_res = db_cloned.read(|conn| {
            inner = Some(f(conn));
            Ok(())
        });
        match (db_res, inner) {
            (Ok(()), Some(r)) => r,
            (Err(e), _) => Err(ApiError::internal(e.to_string())),
            (Ok(()), None) => Err(ApiError::internal("read closure produced no output")),
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("blocking read task failed: {e}")))?
}

pub(crate) async fn run_write_api<T, F>(db: &OrderixDb, f: F) -> Result<T, ApiError>
where
    T: serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
    F: FnOnce(&mut Connection) -> Result<T, ApiError> + Send + 'static,
{
    let encoded = db
        .write(move |conn| match f(conn) {
            Ok(v) => Ok(json!({ "ok": true, "data": serde_json::to_value(v)? })),
            Err(e) => Ok(json!({
                "ok": false,
                "status": e.status.as_u16(),
                "error": e.message,
                "extra": e.extra
            })),
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;

    if encoded.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        let data = encoded.get("data").cloned().unwrap_or(Value::Null);
        serde_json::from_value(data).map_err(|e| ApiError::internal(e.to_string()))
    } else {
        let code_u16 = encoded
            .get("status")
            .and_then(|v| v.as_u64())
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(500);
        let status = StatusCode::from_u16(code_u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let message = encoded
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Internal server error")
            .to_string();
        let extra = encoded.get("extra").cloned().filter(|v| !v.is_null());
        Err(ApiError {
            status,
            message,
            extra,
        })
    }
}

pub(crate) fn minor_to_major(minor: i64) -> f64 {
    (minor as f64) / MINOR_SCALE
}

pub(crate) fn micro_to_major(micro: i64) -> f64 {
    ((micro as f64) / MICRO_SCALE * 1_000_000.0).round() / 1_000_000.0
}

pub(crate) fn bps_to_pct(bps: i64) -> f64 {
    (bps as f64) / BPS_SCALE
}

pub(crate) fn to_minor_non_neg(v: f64, field: &str) -> Result<i64, ApiError> {
    if !v.is_finite() || v < 0.0 {
        return Err(ApiError::unprocessable(format!(
            "{field} must be a finite non-negative number"
        )));
    }
    Ok((v * MINOR_SCALE).round() as i64)
}

pub(crate) fn to_micro_non_neg(v: f64, field: &str) -> Result<i64, ApiError> {
    if !v.is_finite() || v < 0.0 {
        return Err(ApiError::unprocessable(format!(
            "{field} must be a finite non-negative number"
        )));
    }
    Ok((v * MICRO_SCALE).round() as i64)
}

pub(crate) fn to_micro_pos(v: f64, field: &str) -> Result<i64, ApiError> {
    if !v.is_finite() || v <= 0.0 {
        return Err(ApiError::unprocessable(format!(
            "{field} must be a finite positive number"
        )));
    }
    Ok((v * MICRO_SCALE).round() as i64)
}

pub(crate) fn to_bps_range(v: f64, field: &str, min: f64, max: f64) -> Result<i64, ApiError> {
    if !v.is_finite() || v < min || v > max {
        return Err(ApiError::unprocessable(format!(
            "{field} must be a finite number between {min} and {max}"
        )));
    }
    Ok((v * BPS_SCALE).round() as i64)
}

pub(crate) fn validate_non_empty_str(
    raw: Option<&str>,
    field: &str,
    max_len: usize,
) -> Result<String, ApiError> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Err(ApiError::bad_request(format!("{field} is required")));
    }
    if trimmed.len() > max_len {
        return Err(ApiError::unprocessable(format!(
            "{field} exceeds maximum length of {max_len} characters"
        )));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn validate_id_str(raw: &str, field: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ID_LEN {
        return Err(ApiError::bad_request(format!(
            "{field} must be a non-empty identifier"
        )));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request(format!(
            "{field} contains invalid control characters"
        )));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn json_f64(val: &Value, field: &str) -> Result<Option<f64>, ApiError> {
    if val.is_null() {
        return Ok(None);
    }
    if let Some(n) = val.as_f64() {
        if !n.is_finite() {
            return Err(ApiError::unprocessable(format!(
                "{field} must be a finite number"
            )));
        }
        return Ok(Some(n));
    }
    if let Some(s) = val.as_str() {
        let t = s.trim();
        if t.is_empty() {
            return Ok(None);
        }
        let n: f64 = t
            .parse()
            .map_err(|_| ApiError::unprocessable(format!("{field} must be a valid number")))?;
        if !n.is_finite() {
            return Err(ApiError::unprocessable(format!(
                "{field} must be a finite number"
            )));
        }
        return Ok(Some(n));
    }
    Err(ApiError::bad_request(format!("{field} must be a number")))
}

pub(crate) fn json_bool(val: Option<&Value>, default: bool) -> bool {
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => {
            let l = s.trim().to_lowercase();
            matches!(l.as_str(), "1" | "true" | "yes" | "y")
        }
        _ => default,
    }
}

fn slug_for_name(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = true;
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub fn build_catalog_router() -> Router<AppState> {
    Router::new()
        .route("/api/products", get(list_products).post(create_product))
        .route(
            "/api/products/loyalty/global-rate-candidates",
            get(loyalty_global_rate_candidates),
        )
        .route(
            "/api/products/loyalty/apply-global-rate",
            post(apply_global_loyalty_rate),
        )
        .route("/api/products/fetch-url", post(fetch_product_image_url))
        .route(
            "/api/products/{id}",
            get(get_product).put(update_product).delete(delete_product),
        )
        .route("/api/products/{id}/image", get(get_product_image))
        .route("/api/products/{id}/stock", post(adjust_product_stock_route))
        .route(
            "/api/categories",
            get(list_categories).post(create_category),
        )
        .route(
            "/api/categories/{id}",
            get(get_category)
                .put(update_category)
                .delete(delete_category),
        )
        .route(
            "/api/addon-groups",
            get(list_addon_groups).post(create_addon_group),
        )
        .route(
            "/api/addon-groups/{id}",
            get(get_addon_group)
                .put(update_addon_group)
                .delete(delete_addon_group),
        )
        .route("/api/addon-groups/{groupId}/addons", post(create_addon))
        .route(
            "/api/addon-groups/{groupId}/addons/{addonId}",
            put(update_addon).delete(delete_addon),
        )
        .route(
            "/api/menu-csv/template/{kind}",
            get(menu_csv_template_handler),
        )
        .route("/api/menu-csv/export/{kind}", get(menu_csv_export_handler))
        .route("/api/menu-csv/import/{kind}", post(menu_csv_import_handler))
        .route("/api/recipes", get(list_recipes))
        .route(
            "/api/recipes/product/{productId}",
            get(get_recipe_by_product)
                .put(upsert_recipe_by_product)
                .delete(delete_recipe_by_product),
        )
        .route(
            "/api/bom/prep-recipes",
            get(list_prep_recipes).post(create_prep_recipe),
        )
        .route(
            "/api/bom/prep-recipes/{id}/produce",
            post(produce_prep_recipe),
        )
}

// ==========================================
// Products
// ==========================================

const VALID_SALE_UNITS: &[&str] = &["each", "kg", "g", "lb", "ml", "cl", "l", "fl oz", "oz"];
const VALID_TAX_BEHAVIORS: &[&str] = &["country_default", "inclusive", "exclusive", "exempt"];

fn validate_image_data_uri(raw: Option<&Value>) -> Result<(), ApiError> {
    let Some(v) = raw else {
        return Ok(());
    };
    if v.is_null() {
        return Ok(());
    }
    let Some(s) = v.as_str() else {
        return Err(ApiError::bad_request("image_url must be a string or null"));
    };
    if s.is_empty() {
        return Ok(());
    }
    if !(s.starts_with("data:image/webp;base64,")
        || s.starts_with("data:image/png;base64,")
        || s.starts_with("data:image/jpeg;base64,")
        || s.starts_with("data:image/jpg;base64,"))
    {
        return Err(ApiError::bad_request(
            "image_url must be a Base64 data URI (webp, png, jpeg)",
        ));
    }
    if s.len() > 50_000 {
        return Err(ApiError::unprocessable(
            "Image too large (max 50,000 characters)",
        ));
    }
    Ok(())
}

fn load_product_row_json(conn: &Connection, id: &str) -> Result<Option<Value>, ApiError> {
    let mut rows = query_products_with_filter(conn, Some(id), &HashMap::new())?;
    Ok(rows.pop())
}

fn query_products_with_filter(
    conn: &Connection,
    single_id: Option<&str>,
    query: &HashMap<String, String>,
) -> Result<Vec<Value>, ApiError> {
    let mut sql = String::from(
        "SELECT p.id, p.category_id, p.name, p.name_ar, p.description,
                p.price_minor, p.cost_minor, p.sku, p.barcode,
                COALESCE(p.sale_unit, 'each') AS sale_unit,
                COALESCE(p.allow_fractional_quantity, 0) AS allow_fractional_quantity,
                COALESCE(p.weight_precision, 3) AS weight_precision,
                p.inventory_product_id, p.inventory_deduction_quantity,
                p.is_active, p.sort_order, p.track_inventory, p.quantity_micro,
                COALESCE(p.low_stock_threshold, 0.0) AS low_stock_threshold,
                COALESCE(p.low_stock_threshold_micro, 0) AS low_stock_threshold_micro,
                COALESCE(p.tax_type, 'inclusive') AS tax_type,
                COALESCE(p.tax_rate_bps, 0) AS tax_rate_bps,
                p.tax_category_id,
                COALESCE(p.tax_behavior, 'country_default') AS tax_behavior,
                p.cb_percent, p.cb_bps, p.tags,
                COALESCE(p.skip_kitchen, 0) AS skip_kitchen,
                p.deleted_at, p.created_at, p.updated_at,
                CASE WHEN p.image_url IS NULL OR p.image_url = '' THEN 0 ELSE 1 END AS has_image,
                c.name AS category_name, c.name_ar AS category_name_ar, c.is_active AS category_is_active
         FROM products p
         LEFT JOIN categories c ON c.id = p.category_id
         WHERE p.deleted_at IS NULL",
    );
    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(pid) = single_id {
        sql.push_str(" AND p.id = ?");
        params.push(rusqlite::types::Value::Text(pid.to_string()));
    }
    if let Some(cat_id) = query.get("category_id").filter(|s| !s.is_empty()) {
        sql.push_str(" AND p.category_id = ?");
        params.push(rusqlite::types::Value::Text(cat_id.clone()));
    }
    if query.get("active").is_some_and(|v| v == "true" || v == "1") {
        sql.push_str(" AND p.is_active = 1 AND (c.id IS NULL OR c.is_active = 1)");
    }
    // Arabic-aware product search: SQL LIKE cannot fold ة/ه (or أ/إ/ا,
    // tashkeel), so the term filter runs in Rust over the unfiltered rows
    // using the shared normalize_arabic (same folding as the frontend and
    // the /api/catalog/search index).
    let search_term = query
        .get("search")
        .filter(|s| !s.trim().is_empty())
        .map(|s| crate::search::normalize_arabic(s.trim()))
        .filter(|s| !s.is_empty());
    let barcode = query.get("barcode");
    if let Some(barcode) = barcode {
        let trimmed = barcode.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        sql.push_str(" AND p.barcode = ?");
        params.push(rusqlite::types::Value::Text(trimmed.to_string()));
    }
    if query
        .get("low_stock")
        .is_some_and(|v| v == "true" || v == "1")
    {
        sql.push_str(
            " AND p.track_inventory = 1 AND p.quantity_micro <= p.low_stock_threshold_micro",
        );
    }
    sql.push_str(" ORDER BY p.sort_order ASC, p.name ASC");

    let mut stmt = conn.prepare(&sql)?;
    let raw_rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
        let id: String = r.get(0)?;
        let category_id: Option<String> = r.get(1)?;
        let name: String = r.get(2)?;
        let name_ar: Option<String> = r.get(3)?;
        let description: Option<String> = r.get(4)?;
        let price_minor: i64 = r.get(5)?;
        let cost_minor: i64 = r.get(6)?;
        let sku: Option<String> = r.get(7)?;
        let barcode: Option<String> = r.get(8)?;
        let sale_unit: String = r.get(9)?;
        let allow_frac: i64 = r.get(10)?;
        let weight_prec: i64 = r.get(11)?;
        let inv_prod_id: Option<String> = r.get(12)?;
        let inv_deduct_qty: Option<f64> = r.get(13)?;
        let is_active: i64 = r.get(14)?;
        let sort_order: i64 = r.get(15)?;
        let track_inventory: i64 = r.get(16)?;
        let quantity_micro: i64 = r.get(17)?;
        let low_stock_threshold: f64 = r.get(18)?;
        let low_stock_threshold_micro: i64 = r.get(19)?;
        let tax_type: String = r.get(20)?;
        let tax_rate_bps: i64 = r.get(21)?;
        let tax_category_id: Option<String> = r.get(22)?;
        let tax_behavior: String = r.get(23)?;
        let cb_percent: Option<f64> = r.get(24)?;
        let cb_bps: Option<i64> = r.get(25)?;
        let tags_raw: Option<String> = r.get(26)?;
        let skip_kitchen: i64 = r.get(27)?;
        let deleted_at: Option<String> = r.get(28)?;
        let created_at: Option<String> = r.get(29)?;
        let updated_at: Option<String> = r.get(30)?;
        let has_image: i64 = r.get(31)?;
        let category_name: Option<String> = r.get(32)?;
        let category_name_ar: Option<String> = r.get(33)?;
        let category_is_active: Option<i64> = r.get(34)?;

        let price = minor_to_major(price_minor);
        let cost_price = minor_to_major(cost_minor);
        let stock_quantity = micro_to_major(quantity_micro);
        let low_thresh = if low_stock_threshold_micro > 0 {
            micro_to_major(low_stock_threshold_micro)
        } else {
            low_stock_threshold
        };
        let eff_cb_percent = cb_bps.map(bps_to_pct).or(cb_percent);
        let tags: Vec<String> = tags_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default();

        let category_obj = category_id.as_ref().and_then(|cid| {
            category_name.as_ref().map(|cname| {
                json!({
                    "id": cid,
                    "name": cname,
                    "name_ar": category_name_ar,
                    "is_active": category_is_active.unwrap_or(1) != 0
                })
            })
        });

        Ok((
            id.clone(),
            json!({
                "id": id,
                "category_id": category_id,
                "category_name": category_name,
                "name": name,
                "name_ar": name_ar,
                "description": description,
                "price": price,
                "cost": cost_price,
                "cost_price": cost_price,
                "price_minor": price_minor,
                "cost_minor": cost_minor,
                "sku": sku,
                "barcode": barcode,
                "sale_unit": sale_unit,
                "allow_fractional_quantity": allow_frac != 0,
                "weight_precision": weight_prec,
                "inventory_product_id": inv_prod_id,
                "inventory_deduction_quantity": inv_deduct_qty,
                "is_active": is_active != 0,
                "sort_order": sort_order,
                "track_inventory": track_inventory != 0,
                "quantity_micro": quantity_micro,
                "stock_quantity": stock_quantity,
                "low_stock_threshold": low_thresh,
                "low_stock_threshold_micro": low_stock_threshold_micro,
                "tax_type": tax_type,
                "tax_rate": bps_to_pct(tax_rate_bps),
                "tax_rate_bps": tax_rate_bps,
                "tax_category_id": tax_category_id,
                "tax_behavior": tax_behavior,
                "cb_percent": eff_cb_percent,
                "tags": tags,
                "skip_kitchen": skip_kitchen != 0,
                "has_image": has_image != 0,
                "category": category_obj,
                "deleted_at": deleted_at,
                "created_at": created_at,
                "updated_at": updated_at
            }),
        ))
    })?;

    let mut items = Vec::new();
    let mut prod_ids = Vec::new();
    for r in raw_rows {
        let (pid, obj) = r?;
        prod_ids.push(pid);
        items.push(obj);
    }

    if let Some(term) = &search_term {
        let mut matched = Vec::with_capacity(items.len());
        let mut matched_ids = Vec::with_capacity(prod_ids.len());
        for (pid, obj) in prod_ids.into_iter().zip(items) {
            let hit = ["name", "name_ar", "sku", "barcode"].iter().any(|f| {
                obj.get(*f)
                    .and_then(|v| v.as_str())
                    .map(|s| crate::search::normalize_arabic(s).contains(term.as_str()))
                    .unwrap_or(false)
            });
            if hit {
                matched_ids.push(pid);
                matched.push(obj);
            }
        }
        prod_ids = matched_ids;
        items = matched;
    }

    if !prod_ids.is_empty() {
        let mut addon_groups_by_prod = load_addon_groups_for_products(conn, &prod_ids)?;
        for item in &mut items {
            if let Some(obj) = item.as_object_mut() {
                let pid = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let groups = addon_groups_by_prod.remove(pid).unwrap_or_default();
                obj.insert("addon_groups".to_string(), Value::Array(groups));
            }
        }
    }

    Ok(items)
}

fn load_addon_groups_for_products(
    conn: &Connection,
    product_ids: &[String],
) -> Result<HashMap<String, Vec<Value>>, ApiError> {
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    if product_ids.is_empty() {
        return Ok(out);
    }
    let placeholders = vec!["?"; product_ids.len()].join(",");
    let sql = format!(
        "SELECT agp.product_id, ag.id, ag.name, ag.description,
                COALESCE(ag.is_required, 0), ag.min_selection, ag.max_selection,
                COALESCE(ag.allow_multiple_quantities, 0), ag.sort_order, ag.is_active
         FROM addon_group_product agp
         JOIN addon_groups ag ON ag.id = agp.addon_group_id
         WHERE ag.is_active = 1 AND agp.product_id IN ({placeholders})
         ORDER BY ag.sort_order ASC, ag.name ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let params: Vec<rusqlite::types::Value> = product_ids
        .iter()
        .map(|s| rusqlite::types::Value::Text(s.clone()))
        .collect();
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
            r.get::<_, i64>(8)?,
            r.get::<_, i64>(9)?,
        ))
    })?;

    let mut group_ids: HashSet<String> = HashSet::new();
    let mut links: Vec<(String, Value, String)> = Vec::new();
    for r in rows {
        let (pid, gid, name, desc, is_req, min_sel, max_sel, allow_mult, sort_order, is_active) =
            r?;
        group_ids.insert(gid.clone());
        links.push((
            pid,
            json!({
                "id": gid,
                "name": name,
                "description": desc,
                "is_required": is_req != 0,
                "min_selection": min_sel,
                "max_selection": max_sel,
                "allow_multiple_quantities": allow_mult != 0,
                "sort_order": sort_order,
                "is_active": is_active != 0
            }),
            gid,
        ));
    }

    let mut addons_by_group: HashMap<String, Vec<Value>> = HashMap::new();
    if !group_ids.is_empty() {
        let gids: Vec<String> = group_ids.into_iter().collect();
        let g_placeholders = vec!["?"; gids.len()].join(",");
        let a_sql = format!(
            "SELECT id, addon_group_id, name, COALESCE(price_minor, CAST(ROUND(COALESCE(price, 0.0) * 100.0) AS INTEGER)) AS pm,
                    tax_category_id, COALESCE(tax_behavior, 'country_default'), COALESCE(inherit_parent_tax_category, 1),
                    is_active, COALESCE(sort_order, 0)
             FROM addons
             WHERE is_active = 1 AND addon_group_id IN ({g_placeholders})
             ORDER BY sort_order ASC, name ASC"
        );
        let mut a_stmt = conn.prepare(&a_sql)?;
        let a_params: Vec<rusqlite::types::Value> = gids
            .iter()
            .map(|s| rusqlite::types::Value::Text(s.clone()))
            .collect();
        let a_rows = a_stmt.query_map(rusqlite::params_from_iter(a_params.iter()), |r| {
            let aid: String = r.get(0)?;
            let gid: String = r.get(1)?;
            let name: String = r.get(2)?;
            let price_minor: i64 = r.get(3)?;
            let tax_cat: Option<String> = r.get(4)?;
            let tax_beh: String = r.get(5)?;
            let inherit_parent: i64 = r.get(6)?;
            let active: i64 = r.get(7)?;
            let sort_order: i64 = r.get(8)?;
            Ok((
                gid,
                json!({
                    "id": aid,
                    "name": name,
                    "price": minor_to_major(price_minor),
                    "price_minor": price_minor,
                    "tax_category_id": tax_cat,
                    "tax_behavior": tax_beh,
                    "inherit_parent_tax_category": inherit_parent != 0,
                    "is_active": active != 0,
                    "sort_order": sort_order
                }),
            ))
        })?;
        for ar in a_rows {
            let (gid, val) = ar?;
            addons_by_group.entry(gid).or_default().push(val);
        }
    }

    for (pid, mut group_val, gid) in links {
        if let Some(obj) = group_val.as_object_mut() {
            let addons = addons_by_group.get(&gid).cloned().unwrap_or_default();
            obj.insert("addons".to_string(), Value::Array(addons));
        }
        out.entry(pid).or_default().push(group_val);
    }
    Ok(out)
}

async fn list_products(
    State(st): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let products = run_read_api(&st.db, move |conn| {
        query_products_with_filter(conn, None, &query)
    })
    .await?;
    Ok(Json(json!({ "products": products })))
}

async fn get_product(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    let product = run_read_api(&st.db, move |conn| load_product_row_json(conn, &pid))
        .await?
        .ok_or_else(|| ApiError::not_found("Product not found"))?;
    Ok(Json(json!({ "product": product })))
}

async fn get_product_image(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    let img_url: Option<String> = run_read_api(&st.db, move |conn| {
        conn.query_row(
            "SELECT image_url FROM products WHERE id = ?1 AND deleted_at IS NULL",
            [&pid],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)
    })
    .await?
    .flatten();

    let Some(data_uri) = img_url.filter(|s| s.starts_with("data:image/")) else {
        return Err(ApiError::not_found("No image"));
    };
    let Some((prefix, b64)) = data_uri.split_once(";base64,") else {
        return Err(ApiError::not_found("No image"));
    };
    let mime = prefix.trim_start_matches("data:");
    if !matches!(
        mime,
        "image/webp" | "image/png" | "image/jpeg" | "image/jpg"
    ) {
        return Err(ApiError::not_found("No image"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| ApiError::not_found("No image"))?;
    if bytes.is_empty() {
        return Err(ApiError::not_found("No image"));
    }
    let etag = format!("\"{}\"", hex::encode(Sha256::digest(b64.as_bytes())));
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let mut out = Response::new(axum::body::Body::from(bytes));
    *out.status_mut() = StatusCode::OK;
    if let Ok(ct) = header::HeaderValue::from_str(mime) {
        out.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(et) = header::HeaderValue::from_str(&etag) {
        out.headers_mut().insert(header::ETAG, et);
    }
    out.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    Ok(out)
}

async fn create_product(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    let name = validate_non_empty_str(
        obj.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let name_ar = obj
        .get("name_ar")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let price_val = obj
        .get("price")
        .map(|v| json_f64(v, "price"))
        .transpose()?
        .flatten()
        .ok_or_else(|| ApiError::bad_request("price is required"))?;
    let price_minor = to_minor_non_neg(price_val, "price")?;

    let cost_val = obj
        .get("cost_price")
        .or_else(|| obj.get("cost"))
        .map(|v| json_f64(v, "cost_price"))
        .transpose()?
        .flatten()
        .unwrap_or(0.0);
    let cost_minor = to_minor_non_neg(cost_val, "cost_price")?;

    let stock_val = obj
        .get("stock_quantity")
        .map(|v| json_f64(v, "stock_quantity"))
        .transpose()?
        .flatten()
        .unwrap_or(0.0);
    let stock_micro = to_micro_non_neg(stock_val, "stock_quantity")?;

    let low_thresh_val = obj
        .get("low_stock_threshold")
        .map(|v| json_f64(v, "low_stock_threshold"))
        .transpose()?
        .flatten()
        .unwrap_or(0.0);
    let low_thresh_micro = to_micro_non_neg(low_thresh_val, "low_stock_threshold")?;

    let cb_bps: Option<i64> = if let Some(v) = obj.get("cb_percent").filter(|x| !x.is_null()) {
        if let Some(n) = json_f64(v, "cb_percent")? {
            Some(to_bps_range(n, "cb_percent", 0.0, 100.0)?)
        } else {
            None
        }
    } else {
        None
    };

    let sale_unit = obj
        .get("sale_unit")
        .and_then(|v| v.as_str())
        .unwrap_or("each");
    if !VALID_SALE_UNITS.contains(&sale_unit) {
        return Err(ApiError::bad_request(format!(
            "sale_unit must be one of: {}",
            VALID_SALE_UNITS.join(", ")
        )));
    }
    let allow_fractional = json_bool(obj.get("allow_fractional_quantity"), false);
    if sale_unit == "each" && allow_fractional {
        return Err(ApiError::bad_request(
            "allow_fractional_quantity requires a weighted sale_unit",
        ));
    }
    let weight_precision = obj
        .get("weight_precision")
        .and_then(|v| v.as_i64())
        .unwrap_or(3);
    if !(0..=4).contains(&weight_precision) {
        return Err(ApiError::unprocessable(
            "weight_precision must be an integer between 0 and 4",
        ));
    }

    let tax_behavior = obj
        .get("tax_behavior")
        .and_then(|v| v.as_str())
        .unwrap_or("country_default");
    if !VALID_TAX_BEHAVIORS.contains(&tax_behavior) {
        return Err(ApiError::bad_request(format!(
            "tax_behavior must be one of: {}",
            VALID_TAX_BEHAVIORS.join(", ")
        )));
    }

    // Tax rate: canonical storage is integer tax_rate_bps. Accept explicit
    // tax_rate_bps (integer 0..=10000) or legacy tax_rate (percent, converted
    // via to_bps_range). Explicit tax_rate_bps wins. Fresh schemas have no
    // legacy `tax_rate` column, so INSERTs must never name it (6.3.0 fix).
    let tax_rate_bps: i64 = if let Some(v) = obj.get("tax_rate_bps").filter(|x| !x.is_null()) {
        let n = v
            .as_i64()
            .ok_or_else(|| ApiError::unprocessable("tax_rate_bps must be an integer"))?;
        if !(0..=10_000).contains(&n) {
            return Err(ApiError::unprocessable(
                "tax_rate_bps must be between 0 and 10000",
            ));
        }
        n
    } else if let Some(v) = obj.get("tax_rate").filter(|x| !x.is_null()) {
        match json_f64(v, "tax_rate")? {
            Some(pct) => to_bps_range(pct, "tax_rate", 0.0, 100.0)?,
            None => 0,
        }
    } else {
        0
    };

    validate_image_data_uri(obj.get("image_url"))?;

    let category_id = obj
        .get("category_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let sku = obj
        .get("sku")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let barcode = obj
        .get("barcode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let description = obj
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let tax_category_id = obj
        .get("tax_category_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let image_url = obj
        .get("image_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let inventory_product_id = obj
        .get("inventory_product_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let inv_deduct_qty = obj
        .get("inventory_deduction_quantity")
        .map(|v| json_f64(v, "inventory_deduction_quantity"))
        .transpose()?
        .flatten();
    if let Some(dq) = inv_deduct_qty
        && dq <= 0.0
    {
        return Err(ApiError::unprocessable(
            "inventory_deduction_quantity must be positive",
        ));
    }

    let addon_group_ids: Vec<String> = match obj.get("addon_group_ids") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut ids = Vec::with_capacity(arr.len());
            let mut seen = HashSet::new();
            for item in arr {
                let s = item
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request("addon_group_ids must contain non-empty strings")
                    })?;
                if !seen.insert(s.to_string()) {
                    return Err(ApiError::bad_request(
                        "addon_group_ids must not contain duplicates",
                    ));
                }
                ids.push(s.to_string());
            }
            ids
        }
        _ => {
            return Err(ApiError::bad_request("addon_group_ids must be an array"));
        }
    };

    let tags_json = match obj.get("tags") {
        Some(Value::Array(arr)) => serde_json::to_string(arr).unwrap_or_else(|_| "[]".into()),
        _ => "[]".to_string(),
    };
    let is_active = json_bool(obj.get("is_active"), true);
    let track_inventory = json_bool(obj.get("track_inventory"), false);
    let skip_kitchen = json_bool(obj.get("skip_kitchen"), false);
    let sort_order = obj.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0);
    let sale_unit_s = sale_unit.to_string();
    let tax_beh_s = tax_behavior.to_string();
    let reason = obj
        .get("reason")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 500)
        .unwrap_or("opening")
        .to_string();

    let created = run_write_api(&st.db, move |conn| {
        if let Some(ref cid) = category_id {
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM categories WHERE id = ?1 AND deleted_at IS NULL AND is_active = 1",
                    [cid],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(ApiError::bad_request("Category not found or inactive"));
            }
        }
        if let Some(ref bc) = barcode {
            let clash: Option<String> = conn
                .query_row(
                    "SELECT id FROM products WHERE barcode = ?1 AND deleted_at IS NULL LIMIT 1",
                    [bc],
                    |r| r.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(ApiError::bad_request(
                    "Another product already uses this barcode",
                ));
            }
        }
        if let Some(ref link_id) = inventory_product_id {
            let target: Option<Option<String>> = conn
                .query_row(
                    "SELECT inventory_product_id FROM products WHERE id = ?1 AND deleted_at IS NULL",
                    [link_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(target_parent) = target else {
                return Err(ApiError::bad_request(
                    "inventory_product_id must reference an existing product",
                ));
            };
            if target_parent.is_some() {
                return Err(ApiError::bad_request(
                    "inventory_product_id target cannot itself be linked to another product",
                ));
            }
        }
        for agid in &addon_group_ids {
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM addon_groups WHERE id = ?1 AND is_active = 1",
                    [agid],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(ApiError::bad_request(format!(
                    "Unknown or inactive addon_group_id: {agid}"
                )));
            }
        }

        let id = format!("prod-{}", &Uuid::new_v4().to_string()[..12]);
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO products (
                id, category_id, name, name_ar, description, sku, barcode,
                price_minor, cost_minor, sale_unit, allow_fractional_quantity, weight_precision,
                inventory_product_id, inventory_deduction_quantity,
                tax_type, tax_rate_bps, tax_category_id, tax_behavior,
                track_inventory, quantity_micro, low_stock_threshold, low_stock_threshold_micro,
                is_active, skip_kitchen, image_url, sort_order, cb_percent, cb_bps, tags,
                created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12,
                ?13, ?14,
                'none', ?28, ?15, ?16,
                ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24, ?25, ?26, ?27,
                datetime('now'), datetime('now')
             )",
            rusqlite::params![
                id,
                category_id,
                name,
                name_ar,
                description,
                sku,
                barcode,
                price_minor,
                cost_minor,
                sale_unit_s,
                if allow_fractional { 1 } else { 0 },
                weight_precision,
                inventory_product_id,
                if inventory_product_id.is_some() {
                    Some(inv_deduct_qty.unwrap_or(1.0))
                } else {
                    None
                },
                tax_category_id,
                tax_beh_s,
                if track_inventory { 1 } else { 0 },
                stock_micro,
                micro_to_major(low_thresh_micro),
                low_thresh_micro,
                if is_active { 1 } else { 0 },
                if skip_kitchen { 1 } else { 0 },
                image_url,
                sort_order,
                cb_bps.map(bps_to_pct),
                cb_bps.unwrap_or(0),
                tags_json,
                tax_rate_bps,
            ],
        )?;
        for agid in &addon_group_ids {
            tx.execute(
                "INSERT OR IGNORE INTO addon_group_product (product_id, addon_group_id) VALUES (?1, ?2)",
                rusqlite::params![id, agid],
            )?;
        }
        if stock_micro > 0 {
            let qty_major = micro_to_major(stock_micro);
            tx.execute(
                "INSERT INTO inventory_movements (product_id, quantity_delta, delta_micro, movement_type, reference_type, reference_id, reason, actor_user_id, stock_after, stock_after_micro)
                 VALUES (?1, ?2, ?3, 'adjustment', 'opening_balance', ?1, ?4, 'system', ?2, ?3)",
                rusqlite::params![id, qty_major, stock_micro, reason],
            )?;
            tx.execute(
                "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
                 VALUES (?1, 'product', ?2, ?3, 0, ?3, ?3, ?3, ?4, 0, ?4, ?5, ?6, 'opening_balance', ?2, 'system')",
                rusqlite::params![Uuid::new_v4().to_string(), id, qty_major, stock_micro, sale_unit_s, reason],
            )?;
        }
        tx.commit()?;
        let row = load_product_row_json(conn, &id)?
            .ok_or_else(|| ApiError::internal("created product missing"))?;
        Ok(row)
    })
    .await?;

    Ok((StatusCode::CREATED, Json(json!({ "product": created }))))
}

async fn update_product(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    let obj = body
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;

    if obj.contains_key("name") {
        validate_non_empty_str(
            obj.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?;
    }
    if let Some(pv) = obj.get("price") {
        let p = json_f64(pv, "price")?
            .ok_or_else(|| ApiError::unprocessable("price cannot be empty"))?;
        let _ = to_minor_non_neg(p, "price")?;
    }
    if let Some(cv) = obj.get("cost_price").or_else(|| obj.get("cost"))
        && let Some(c) = json_f64(cv, "cost_price")?
    {
        let _ = to_minor_non_neg(c, "cost_price")?;
    }
    if let Some(sv) = obj.get("stock_quantity")
        && let Some(s) = json_f64(sv, "stock_quantity")?
    {
        let _ = to_micro_non_neg(s, "stock_quantity")?;
    }
    if let Some(ltv) = obj.get("low_stock_threshold")
        && let Some(lt) = json_f64(ltv, "low_stock_threshold")?
    {
        let _ = to_micro_non_neg(lt, "low_stock_threshold")?;
    }
    if let Some(cbv) = obj.get("cb_percent")
        && let Some(cb) = json_f64(cbv, "cb_percent")?
    {
        let _ = to_bps_range(cb, "cb_percent", 0.0, 100.0)?;
    }
    if let Some(su) = obj.get("sale_unit").and_then(|v| v.as_str())
        && !VALID_SALE_UNITS.contains(&su)
    {
        return Err(ApiError::bad_request(format!(
            "sale_unit must be one of: {}",
            VALID_SALE_UNITS.join(", ")
        )));
    }
    if let Some(tb) = obj.get("tax_behavior").and_then(|v| v.as_str())
        && !VALID_TAX_BEHAVIORS.contains(&tb)
    {
        return Err(ApiError::bad_request(format!(
            "tax_behavior must be one of: {}",
            VALID_TAX_BEHAVIORS.join(", ")
        )));
    }
    // Validate tax_rate_bps/tax_rate up front (same contract as create).
    let tax_bps_update: Option<i64> =
        if let Some(v) = obj.get("tax_rate_bps").filter(|x| !x.is_null()) {
            let n = v
                .as_i64()
                .ok_or_else(|| ApiError::unprocessable("tax_rate_bps must be an integer"))?;
            if !(0..=10_000).contains(&n) {
                return Err(ApiError::unprocessable(
                    "tax_rate_bps must be between 0 and 10000",
                ));
            }
            Some(n)
        } else if let Some(v) = obj.get("tax_rate").filter(|x| !x.is_null()) {
            match json_f64(v, "tax_rate")? {
                Some(pct) => Some(to_bps_range(pct, "tax_rate", 0.0, 100.0)?),
                None => None,
            }
        } else {
            None
        };
    if obj.contains_key("image_url") {
        validate_image_data_uri(obj.get("image_url"))?;
    }

    let updated = run_write_api(&st.db, move |conn| {
        let existing: Option<(String, i64, i64)> = conn
            .query_row(
                "SELECT COALESCE(sale_unit, 'each'), COALESCE(allow_fractional_quantity, 0), quantity_micro
                 FROM products WHERE id = ?1 AND deleted_at IS NULL",
                [&pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((cur_unit, cur_frac, cur_qty_micro)) = existing else {
            return Err(ApiError::not_found("Product not found"));
        };

        let eff_unit = obj
            .get("sale_unit")
            .and_then(|v| v.as_str())
            .unwrap_or(&cur_unit);
        let eff_frac = if obj.contains_key("allow_fractional_quantity") {
            json_bool(obj.get("allow_fractional_quantity"), false)
        } else {
            cur_frac != 0
        };
        if eff_unit == "each" && eff_frac {
            return Err(ApiError::bad_request(
                "allow_fractional_quantity requires a weighted sale_unit",
            ));
        }

        if obj.contains_key("category_id")
            && let Some(cid) = obj
                .get("category_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let ok: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM categories WHERE id = ?1 AND deleted_at IS NULL AND is_active = 1",
                    [cid],
                    |r| r.get(0),
                )
                .optional()?;
            if ok.is_none() {
                return Err(ApiError::bad_request("Category not found or inactive"));
            }
        }
        if let Some(bc) = obj
            .get("barcode")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let clash: Option<String> = conn
                .query_row(
                    "SELECT id FROM products WHERE barcode = ?1 AND deleted_at IS NULL AND id != ?2 LIMIT 1",
                    rusqlite::params![bc, pid],
                    |r| r.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(ApiError::bad_request(
                    "Another product already uses this barcode",
                ));
            }
        }

        let tx = conn.transaction()?;
        if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
            tx.execute(
                "UPDATE products SET name = ?1 WHERE id = ?2",
                rusqlite::params![name.trim(), pid],
            )?;
        }
        if obj.contains_key("name_ar") {
            let nar = obj
                .get("name_ar")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET name_ar = ?1 WHERE id = ?2",
                rusqlite::params![nar, pid],
            )?;
        }
        if obj.contains_key("category_id") {
            let cid = obj
                .get("category_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET category_id = ?1 WHERE id = ?2",
                rusqlite::params![cid, pid],
            )?;
        }
        if obj.contains_key("sku") {
            let sku = obj
                .get("sku")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET sku = ?1 WHERE id = ?2",
                rusqlite::params![sku, pid],
            )?;
        }
        if obj.contains_key("barcode") {
            let bc = obj
                .get("barcode")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET barcode = ?1 WHERE id = ?2",
                rusqlite::params![bc, pid],
            )?;
        }
        if obj.contains_key("description") {
            let desc = obj
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET description = ?1 WHERE id = ?2",
                rusqlite::params![desc, pid],
            )?;
        }
        if let Some(pv) = obj.get("price")
            && let Some(p) = json_f64(pv, "price")?
        {
            let pm = to_minor_non_neg(p, "price")?;
            tx.execute(
                "UPDATE products SET price_minor = ?1 WHERE id = ?2",
                rusqlite::params![pm, pid],
            )?;
        }
        if let Some(cv) = obj.get("cost_price").or_else(|| obj.get("cost")) {
            let cm = match json_f64(cv, "cost_price")? {
                Some(c) => to_minor_non_neg(c, "cost_price")?,
                None => 0,
            };
            tx.execute(
                "UPDATE products SET cost_minor = ?1 WHERE id = ?2",
                rusqlite::params![cm, pid],
            )?;
        }
        if let Some(su) = obj.get("sale_unit").and_then(|v| v.as_str()) {
            tx.execute(
                "UPDATE products SET sale_unit = ?1 WHERE id = ?2",
                rusqlite::params![su, pid],
            )?;
        }
        if obj.contains_key("allow_fractional_quantity") {
            tx.execute(
                "UPDATE products SET allow_fractional_quantity = ?1 WHERE id = ?2",
                rusqlite::params![if eff_frac { 1 } else { 0 }, pid],
            )?;
        }
        if let Some(wp) = obj.get("weight_precision").and_then(|v| v.as_i64()) {
            tx.execute(
                "UPDATE products SET weight_precision = ?1 WHERE id = ?2",
                rusqlite::params![wp.clamp(0, 4), pid],
            )?;
        }
        if obj.contains_key("tax_category_id") {
            let tcid = obj
                .get("tax_category_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET tax_category_id = ?1 WHERE id = ?2",
                rusqlite::params![tcid, pid],
            )?;
        }
        if let Some(tb) = obj.get("tax_behavior").and_then(|v| v.as_str()) {
            tx.execute(
                "UPDATE products SET tax_behavior = ?1 WHERE id = ?2",
                rusqlite::params![tb, pid],
            )?;
        }
        if let Some(bps) = tax_bps_update {
            tx.execute(
                "UPDATE products SET tax_rate_bps = ?1 WHERE id = ?2",
                rusqlite::params![bps, pid],
            )?;
        }
        if obj.contains_key("track_inventory") {
            let ti = json_bool(obj.get("track_inventory"), false);
            tx.execute(
                "UPDATE products SET track_inventory = ?1 WHERE id = ?2",
                rusqlite::params![if ti { 1 } else { 0 }, pid],
            )?;
        }
        if let Some(ltv) = obj.get("low_stock_threshold")
            && let Some(lt) = json_f64(ltv, "low_stock_threshold")?
        {
            let ltm = to_micro_non_neg(lt, "low_stock_threshold")?;
            tx.execute(
                "UPDATE products SET low_stock_threshold = ?1, low_stock_threshold_micro = ?2 WHERE id = ?3",
                rusqlite::params![micro_to_major(ltm), ltm, pid],
            )?;
        }
        if obj.contains_key("is_active") {
            let act = json_bool(obj.get("is_active"), true);
            tx.execute(
                "UPDATE products SET is_active = ?1 WHERE id = ?2",
                rusqlite::params![if act { 1 } else { 0 }, pid],
            )?;
        }
        if obj.contains_key("skip_kitchen") {
            let sk = json_bool(obj.get("skip_kitchen"), false);
            tx.execute(
                "UPDATE products SET skip_kitchen = ?1 WHERE id = ?2",
                rusqlite::params![if sk { 1 } else { 0 }, pid],
            )?;
        }
        if obj.contains_key("image_url") {
            let iu = obj
                .get("image_url")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE products SET image_url = ?1 WHERE id = ?2",
                rusqlite::params![iu, pid],
            )?;
        }
        if let Some(so) = obj.get("sort_order").and_then(|v| v.as_i64()) {
            tx.execute(
                "UPDATE products SET sort_order = ?1 WHERE id = ?2",
                rusqlite::params![so, pid],
            )?;
        }
        if obj.contains_key("cb_percent") {
            let cbp = obj.get("cb_percent").and_then(|v| json_f64(v, "cb_percent").ok()).flatten();
            let cbps = cbp.map(|v| (v * BPS_SCALE).round() as i64);
            tx.execute(
                "UPDATE products SET cb_percent = ?1, cb_bps = ?2 WHERE id = ?3",
                rusqlite::params![cbp, cbps.unwrap_or(0), pid],
            )?;
        }
        if let Some(Value::Array(tags)) = obj.get("tags") {
            let tj = serde_json::to_string(tags).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "UPDATE products SET tags = ?1 WHERE id = ?2",
                rusqlite::params![tj, pid],
            )?;
        }
        if let Some(Value::Array(ag_ids)) = obj.get("addon_group_ids") {
            tx.execute(
                "DELETE FROM addon_group_product WHERE product_id = ?1",
                [&pid],
            )?;
            for item in ag_ids {
                if let Some(agid) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    tx.execute(
                        "INSERT OR IGNORE INTO addon_group_product (product_id, addon_group_id) VALUES (?1, ?2)",
                        rusqlite::params![pid, agid],
                    )?;
                }
            }
        }
        if let Some(sv) = obj.get("stock_quantity")
            && let Some(s) = json_f64(sv, "stock_quantity")?
        {
            let new_micro = to_micro_non_neg(s, "stock_quantity")?;
            let delta_micro = new_micro - cur_qty_micro;
            if delta_micro != 0 {
                tx.execute(
                    "UPDATE products SET quantity_micro = ?1 WHERE id = ?2",
                    rusqlite::params![new_micro, pid],
                )?;
                tx.execute(
                    "INSERT INTO inventory_movements (product_id, quantity_delta, delta_micro, movement_type, reference_type, reference_id, reason, actor_user_id, stock_after, stock_after_micro)
                     VALUES (?1, ?2, ?3, 'adjustment', 'manual_adjustment', ?1, 'Manual product stock update', 'system', ?4, ?5)",
                    rusqlite::params![pid, micro_to_major(delta_micro), delta_micro, micro_to_major(new_micro), new_micro],
                )?;
            }
        }
        tx.execute(
            "UPDATE products SET updated_at = datetime('now') WHERE id = ?1",
            [&pid],
        )?;
        tx.commit()?;
        let row = load_product_row_json(conn, &pid)?
            .ok_or_else(|| ApiError::not_found("Product not found"))?;
        Ok(row)
    })
    .await?;

    Ok(Json(json!({ "product": updated })))
}

async fn delete_product(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    run_write_api(&st.db, move |conn| {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM products WHERE id = ?1 AND deleted_at IS NULL",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found("Product not found"));
        }
        let linked_by: Option<String> = conn
            .query_row(
                "SELECT id FROM products WHERE inventory_product_id = ?1 AND deleted_at IS NULL LIMIT 1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        if linked_by.is_some() {
            return Err(ApiError::conflict(
                "Cannot delete a product that is the inventory target for another product. Remove the inventory link first.",
            ));
        }
        conn.execute(
            "UPDATE products SET deleted_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1",
            [&pid],
        )?;
        Ok(json!({ "message": "Product deleted", "id": pid }))
    })
    .await
    .map(Json)
}

async fn adjust_product_stock_route(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::bad_request("action and quantity are required"))?
        .to_string();
    if !matches!(action.as_str(), "set" | "increase" | "decrease") {
        return Err(ApiError::bad_request(
            "Invalid action. Use: set, increase, decrease",
        ));
    }
    let qty_val = body
        .get("quantity")
        .map(|v| json_f64(v, "quantity"))
        .transpose()?
        .flatten()
        .ok_or_else(|| ApiError::bad_request("action and quantity are required"))?;
    let qty_micro = to_micro_non_neg(qty_val, "quantity")?;
    let reason = body
        .get("reason")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 500)
        .unwrap_or("Manual stock adjustment")
        .to_string();

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<i64> = conn
            .query_row(
                "SELECT quantity_micro FROM products WHERE id = ?1 AND deleted_at IS NULL",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(cur_micro) = cur else {
            return Err(ApiError::not_found("Product not found"));
        };
        let new_micro = match action.as_str() {
            "set" => qty_micro,
            "increase" => cur_micro.saturating_add(qty_micro),
            "decrease" => {
                if cur_micro < qty_micro {
                    return Err(ApiError::unprocessable("Insufficient stock"));
                }
                cur_micro - qty_micro
            }
            _ => cur_micro,
        };
        let delta_micro = new_micro - cur_micro;
        if delta_micro != 0 {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE products SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![new_micro, pid],
            )?;
            tx.execute(
                "INSERT INTO inventory_movements (product_id, quantity_delta, delta_micro, movement_type, reference_type, reference_id, reason, actor_user_id, stock_after, stock_after_micro)
                 VALUES (?1, ?2, ?3, 'adjustment', 'manual_adjustment', ?1, ?4, 'system', ?5, ?6)",
                rusqlite::params![
                    pid,
                    micro_to_major(delta_micro),
                    delta_micro,
                    reason,
                    micro_to_major(new_micro),
                    new_micro
                ],
            )?;
            tx.execute(
                "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
                 VALUES (?1, 'product', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, 'each', ?9, 'manual_adjustment', ?2, 'system')",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    pid,
                    micro_to_major(delta_micro),
                    micro_to_major(cur_micro),
                    micro_to_major(new_micro),
                    delta_micro,
                    cur_micro,
                    new_micro,
                    reason
                ],
            )?;
            tx.commit()?;
        }
        let row = load_product_row_json(conn, &pid)?
            .ok_or_else(|| ApiError::not_found("Product not found"))?;
        Ok(row)
    })
    .await?;
    Ok(Json(json!({ "product": updated })))
}

async fn loyalty_global_rate_candidates(
    State(st): State<AppState>,
) -> Result<Json<Value>, ApiError> {
    let count: i64 = run_read_api(&st.db, |conn| {
        conn.query_row(
            "SELECT COUNT(*) FROM products WHERE (cb_percent = 0 OR cb_bps = 0) AND deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)
    })
    .await?;
    Ok(Json(json!({ "count": count })))
}

async fn apply_global_loyalty_rate(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let updated: i64 = run_write_api(&st.db, |conn| {
        let changed = conn.execute(
            "UPDATE products SET cb_percent = NULL, cb_bps = 0, updated_at = datetime('now')
             WHERE (cb_percent = 0 OR cb_bps = 0) AND deleted_at IS NULL",
            [],
        )?;
        Ok(changed as i64)
    })
    .await?;
    Ok(Json(json!({ "updated": updated })))
}

async fn fetch_product_image_url(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let raw_url = body
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("URL is required"))?;
    if !raw_url.starts_with("https://") {
        return Err(ApiError::bad_request("Only HTTPS URLs are supported"));
    }
    let offline = *st.offline_mode.read().await;
    let parsed = validate_outbound_url(raw_url, offline)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let resp = client
        .get(parsed)
        .header(reqwest::header::USER_AGENT, "OrderiX-ImageProxy/1.0")
        .send()
        .await
        .map_err(|_| ApiError::bad_gateway("Could not fetch the image"))?;
    if !resp.status().is_success() {
        return Err(ApiError::bad_gateway("Could not fetch the image"));
    }
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if !ct.starts_with("image/") {
        return Err(ApiError::bad_request("URL does not point to an image"));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|_| ApiError::bad_gateway("Could not read image response"))?;
    if bytes.len() > 10 * 1024 * 1024 {
        return Err(ApiError::unprocessable("Image too large (max 10 MB)"));
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Json(json!({ "data": format!("data:{ct};base64,{b64}") })))
}

// ==========================================
// Categories
// ==========================================

fn load_category_row(conn: &Connection, id: &str) -> Result<Option<Value>, ApiError> {
    conn.query_row(
        "SELECT id, name, name_ar, slug, description, parent_id, sort_order, is_active, color, icon, deleted_at, created_at, updated_at
         FROM categories WHERE id = ?1 AND deleted_at IS NULL",
        [id],
        |r| {
            let is_active: i64 = r.get(7)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "name_ar": r.get::<_, Option<String>>(2)?,
                "slug": r.get::<_, Option<String>>(3)?,
                "description": r.get::<_, Option<String>>(4)?,
                "parent_id": r.get::<_, Option<String>>(5)?,
                "sort_order": r.get::<_, i64>(6)?,
                "is_active": is_active != 0,
                "color": r.get::<_, Option<String>>(8)?,
                "icon": r.get::<_, Option<String>>(9)?,
                "deleted_at": r.get::<_, Option<String>>(10)?,
                "created_at": r.get::<_, Option<String>>(11)?,
                "updated_at": r.get::<_, Option<String>>(12)?
            }))
        },
    )
    .optional()
    .map_err(ApiError::from)
}

fn validate_parent_category(
    conn: &Connection,
    parent_id: Option<&str>,
    self_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(mut cur_id) = parent_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Ok(());
    };
    if self_id == Some(cur_id.as_str()) {
        return Err(ApiError::bad_request("Category cannot be its own parent"));
    }
    let first: Option<Option<String>> = conn
        .query_row(
            "SELECT parent_id FROM categories WHERE id = ?1 AND deleted_at IS NULL AND is_active = 1",
            [&cur_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(mut next) = first else {
        return Err(ApiError::bad_request(
            "Parent category not found or inactive",
        ));
    };
    let mut seen = HashSet::new();
    seen.insert(cur_id);
    while let Some(pid) = next {
        if self_id == Some(pid.as_str()) {
            return Err(ApiError::bad_request(
                "Category parent cannot create a cycle",
            ));
        }
        if !seen.insert(pid.clone()) {
            return Err(ApiError::bad_request(
                "Category tree already contains a cycle",
            ));
        }
        cur_id = pid;
        next = conn
            .query_row(
                "SELECT parent_id FROM categories WHERE id = ?1 AND deleted_at IS NULL",
                [&cur_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
    }
    Ok(())
}

async fn list_categories(
    State(st): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let categories = run_read_api(&st.db, move |conn| {
        let mut sql = String::from(
            "SELECT id, name, name_ar, slug, description, parent_id, sort_order, is_active, color, icon, deleted_at, created_at, updated_at
             FROM categories WHERE deleted_at IS NULL",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if query.get("active").is_some_and(|v| v == "true" || v == "1") {
            sql.push_str(" AND is_active = 1");
        }
        if query.get("root").is_some_and(|v| v == "true") {
            sql.push_str(" AND parent_id IS NULL");
        }
        if let Some(pid) = query.get("parent_id").filter(|s| !s.is_empty()) {
            sql.push_str(" AND parent_id = ?");
            params.push(rusqlite::types::Value::Text(pid.clone()));
        }
        sql.push_str(" ORDER BY sort_order ASC, name ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            let is_active: i64 = r.get(7)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "name_ar": r.get::<_, Option<String>>(2)?,
                "slug": r.get::<_, Option<String>>(3)?,
                "description": r.get::<_, Option<String>>(4)?,
                "parent_id": r.get::<_, Option<String>>(5)?,
                "sort_order": r.get::<_, i64>(6)?,
                "is_active": is_active != 0,
                "color": r.get::<_, Option<String>>(8)?,
                "icon": r.get::<_, Option<String>>(9)?,
                "deleted_at": r.get::<_, Option<String>>(10)?,
                "created_at": r.get::<_, Option<String>>(11)?,
                "updated_at": r.get::<_, Option<String>>(12)?
            }))
        })?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        let mut children_stmt = conn.prepare(
            "SELECT id, name, name_ar, slug, description, parent_id, sort_order, is_active, color, icon, deleted_at, created_at, updated_at
             FROM categories WHERE parent_id = ?1 AND deleted_at IS NULL ORDER BY sort_order ASC, name ASC",
        )?;
        for cat in &mut list {
            let cid = cat
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let children_rows = children_stmt.query_map([&cid], |r| {
                let is_active: i64 = r.get(7)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "name_ar": r.get::<_, Option<String>>(2)?,
                    "slug": r.get::<_, Option<String>>(3)?,
                    "description": r.get::<_, Option<String>>(4)?,
                    "parent_id": r.get::<_, Option<String>>(5)?,
                    "sort_order": r.get::<_, i64>(6)?,
                    "is_active": is_active != 0,
                    "color": r.get::<_, Option<String>>(8)?,
                    "icon": r.get::<_, Option<String>>(9)?,
                    "deleted_at": r.get::<_, Option<String>>(10)?,
                    "created_at": r.get::<_, Option<String>>(11)?,
                    "updated_at": r.get::<_, Option<String>>(12)?
                }))
            })?;
            let mut ch = Vec::new();
            for c in children_rows {
                ch.push(c?);
            }
            if let Some(obj) = cat.as_object_mut() {
                obj.insert("children".to_string(), Value::Array(ch));
            }
        }
        Ok(list)
    })
    .await?;
    Ok(Json(json!({ "categories": categories })))
}

async fn get_category(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let cid = validate_id_str(&id, "category id")?;
    let cat = run_read_api(&st.db, move |conn| {
        let Some(mut row) = load_category_row(conn, &cid)? else {
            return Err(ApiError::not_found("Category not found"));
        };
        let mut c_stmt = conn.prepare(
            "SELECT id, name, name_ar, slug, description, parent_id, sort_order, is_active, color, icon
             FROM categories WHERE parent_id = ?1 AND deleted_at IS NULL ORDER BY sort_order ASC, name ASC",
        )?;
        let mut children = Vec::new();
        for c in c_stmt.query_map([&cid], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "name_ar": r.get::<_, Option<String>>(2)?,
                "slug": r.get::<_, Option<String>>(3)?,
                "description": r.get::<_, Option<String>>(4)?,
                "parent_id": r.get::<_, Option<String>>(5)?,
                "sort_order": r.get::<_, i64>(6)?,
                "is_active": r.get::<_, i64>(7)? != 0,
                "color": r.get::<_, Option<String>>(8)?,
                "icon": r.get::<_, Option<String>>(9)?
            }))
        })? {
            children.push(c?);
        }
        let mut p_filter = HashMap::new();
        p_filter.insert("category_id".to_string(), cid.clone());
        let products = query_products_with_filter(conn, None, &p_filter)?;
        if let Some(obj) = row.as_object_mut() {
            obj.insert("children".to_string(), Value::Array(children));
            obj.insert("products".to_string(), Value::Array(products));
        }
        Ok(row)
    })
    .await?;
    Ok(Json(json!({ "category": cat })))
}

async fn create_category(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    let name = validate_non_empty_str(
        obj.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let name_ar = obj
        .get("name_ar")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let description = obj
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let parent_id = obj
        .get("parent_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let color = obj
        .get("color")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let icon = obj
        .get("icon")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let sort_order = obj.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0);
    let is_active = json_bool(obj.get("is_active"), true);

    let created = run_write_api(&st.db, move |conn| {
        validate_parent_category(conn, parent_id.as_deref(), None)?;
        let id = format!("cat-{}", &Uuid::new_v4().to_string()[..12]);
        let slug = slug_for_name(&name);
        conn.execute(
            "INSERT INTO categories (id, name, name_ar, slug, description, parent_id, sort_order, is_active, color, icon, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, datetime('now'), datetime('now'))",
            rusqlite::params![
                id,
                name,
                name_ar,
                slug,
                description,
                parent_id,
                sort_order,
                if is_active { 1 } else { 0 },
                color,
                icon
            ],
        )?;
        let row = load_category_row(conn, &id)?
            .ok_or_else(|| ApiError::internal("created category missing"))?;
        Ok(row)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "category": created }))))
}

async fn update_category(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let cid = validate_id_str(&id, "category id")?;
    let obj = body
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    if obj.contains_key("name") {
        validate_non_empty_str(
            obj.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?;
    }

    let updated = run_write_api(&st.db, move |conn| {
        if load_category_row(conn, &cid)?.is_none() {
            return Err(ApiError::not_found("Category not found"));
        }
        if obj.contains_key("parent_id") {
            let pid = obj.get("parent_id").and_then(|v| v.as_str());
            validate_parent_category(conn, pid, Some(&cid))?;
            let clean_pid = pid.map(str::trim).filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE categories SET parent_id = ?1 WHERE id = ?2",
                rusqlite::params![clean_pid, cid],
            )?;
        }
        if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
            let clean = name.trim();
            conn.execute(
                "UPDATE categories SET name = ?1, slug = ?2 WHERE id = ?3",
                rusqlite::params![clean, slug_for_name(clean), cid],
            )?;
        }
        if obj.contains_key("name_ar") {
            let nar = obj
                .get("name_ar")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE categories SET name_ar = ?1 WHERE id = ?2",
                rusqlite::params![nar, cid],
            )?;
        }
        if obj.contains_key("description") {
            let d = obj
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE categories SET description = ?1 WHERE id = ?2",
                rusqlite::params![d, cid],
            )?;
        }
        if obj.contains_key("color") {
            let c = obj
                .get("color")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE categories SET color = ?1 WHERE id = ?2",
                rusqlite::params![c, cid],
            )?;
        }
        if obj.contains_key("icon") {
            let ic = obj
                .get("icon")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE categories SET icon = ?1 WHERE id = ?2",
                rusqlite::params![ic, cid],
            )?;
        }
        if let Some(so) = obj.get("sort_order").and_then(|v| v.as_i64()) {
            conn.execute(
                "UPDATE categories SET sort_order = ?1 WHERE id = ?2",
                rusqlite::params![so, cid],
            )?;
        }
        if obj.contains_key("is_active") {
            let act = json_bool(obj.get("is_active"), true);
            conn.execute(
                "UPDATE categories SET is_active = ?1 WHERE id = ?2",
                rusqlite::params![if act { 1 } else { 0 }, cid],
            )?;
        }
        conn.execute(
            "UPDATE categories SET updated_at = datetime('now') WHERE id = ?1",
            [&cid],
        )?;
        let row = load_category_row(conn, &cid)?
            .ok_or_else(|| ApiError::not_found("Category not found"))?;
        Ok(row)
    })
    .await?;
    Ok(Json(json!({ "category": updated })))
}

async fn delete_category(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let cid = validate_id_str(&id, "category id")?;
    let action = query.get("action").cloned();
    let reassign_to = query.get("reassign_to").cloned();

    run_write_api(&st.db, move |conn| {
        if load_category_row(conn, &cid)?.is_none() {
            return Err(ApiError::not_found("Category not found"));
        }
        let prod_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM products WHERE category_id = ?1 AND deleted_at IS NULL",
            [&cid],
            |r| r.get(0),
        )?;
        let child_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM categories WHERE parent_id = ?1 AND deleted_at IS NULL",
            [&cid],
            |r| r.get(0),
        )?;
        if (prod_count > 0 || child_count > 0) && action.is_none() {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                message: "Category has active product(s) or child categories. Choose an action."
                    .to_string(),
                extra: Some(json!({
                    "productCount": prod_count,
                    "childCount": child_count
                })),
            });
        }
        let tx = conn.transaction()?;
        match action.as_deref() {
            Some("reassign") => {
                let target = reassign_to
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request("reassign_to is required for reassign action")
                    })?;
                if target == cid {
                    return Err(ApiError::bad_request(
                        "Cannot reassign a category to itself",
                    ));
                }
                let target_exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM categories WHERE id = ?1 AND deleted_at IS NULL",
                        [target],
                        |r| r.get(0),
                    )
                    .optional()?;
                if target_exists.is_none() {
                    return Err(ApiError::bad_request("Target category not found or deleted"));
                }
                tx.execute(
                    "UPDATE products SET category_id = ?1, updated_at = datetime('now') WHERE category_id = ?2 AND deleted_at IS NULL",
                    rusqlite::params![target, cid],
                )?;
                tx.execute(
                    "UPDATE categories SET parent_id = ?1, updated_at = datetime('now') WHERE parent_id = ?2 AND deleted_at IS NULL",
                    rusqlite::params![target, cid],
                )?;
            }
            Some("delete_all") => {
                tx.execute(
                    "UPDATE products SET deleted_at = datetime('now'), updated_at = datetime('now') WHERE category_id = ?1 AND deleted_at IS NULL",
                    [&cid],
                )?;
                tx.execute(
                    "UPDATE categories SET parent_id = NULL, updated_at = datetime('now') WHERE parent_id = ?1 AND deleted_at IS NULL",
                    [&cid],
                )?;
            }
            None if prod_count == 0 && child_count == 0 => {}
            _ => {
                return Err(ApiError::bad_request(
                    "Invalid action. Must be reassign or delete_all.",
                ));
            }
        }
        tx.execute(
            "UPDATE categories SET deleted_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1",
            [&cid],
        )?;
        tx.commit()?;
        Ok(json!({ "message": "Category deleted", "id": cid }))
    })
    .await
    .map(Json)
}

// ==========================================
// Addon Groups & Addons
// ==========================================

fn load_addons_for_group(
    conn: &Connection,
    group_id: &str,
    active_only: bool,
) -> Result<Vec<Value>, ApiError> {
    let sql = if active_only {
        "SELECT id, addon_group_id, name, COALESCE(price_minor, CAST(ROUND(COALESCE(price, 0.0) * 100.0) AS INTEGER)),
                tax_category_id, COALESCE(tax_behavior, 'country_default'), COALESCE(inherit_parent_tax_category, 1),
                is_active, COALESCE(sort_order, 0), created_at, updated_at
         FROM addons WHERE addon_group_id = ?1 AND is_active = 1 ORDER BY sort_order ASC, name ASC"
    } else {
        "SELECT id, addon_group_id, name, COALESCE(price_minor, CAST(ROUND(COALESCE(price, 0.0) * 100.0) AS INTEGER)),
                tax_category_id, COALESCE(tax_behavior, 'country_default'), COALESCE(inherit_parent_tax_category, 1),
                is_active, COALESCE(sort_order, 0), created_at, updated_at
         FROM addons WHERE addon_group_id = ?1 ORDER BY sort_order ASC, name ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([group_id], |r| {
        let pm: i64 = r.get(3)?;
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "addon_group_id": r.get::<_, String>(1)?,
            "name": r.get::<_, String>(2)?,
            "price": minor_to_major(pm),
            "price_minor": pm,
            "tax_category_id": r.get::<_, Option<String>>(4)?,
            "tax_behavior": r.get::<_, String>(5)?,
            "inherit_parent_tax_category": r.get::<_, i64>(6)? != 0,
            "is_active": r.get::<_, i64>(7)? != 0,
            "sort_order": r.get::<_, i64>(8)?,
            "created_at": r.get::<_, Option<String>>(9)?,
            "updated_at": r.get::<_, Option<String>>(10)?
        }))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn load_addon_group_row(
    conn: &Connection,
    group_id: &str,
    active_addons_only: bool,
) -> Result<Option<Value>, ApiError> {
    let row = conn
        .query_row(
            "SELECT id, name, description, COALESCE(is_required, 0), min_selection, max_selection,
                    COALESCE(allow_multiple_quantities, 0), sort_order, is_active, created_at, updated_at
             FROM addon_groups WHERE id = ?1",
            [group_id],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "description": r.get::<_, Option<String>>(2)?,
                    "is_required": r.get::<_, i64>(3)? != 0,
                    "min_selection": r.get::<_, i64>(4)?,
                    "max_selection": r.get::<_, i64>(5)?,
                    "allow_multiple_quantities": r.get::<_, i64>(6)? != 0,
                    "sort_order": r.get::<_, i64>(7)?,
                    "is_active": r.get::<_, i64>(8)? != 0,
                    "created_at": r.get::<_, Option<String>>(9)?,
                    "updated_at": r.get::<_, Option<String>>(10)?
                }))
            },
        )
        .optional()?;
    let Some(mut group) = row else {
        return Ok(None);
    };
    let addons = load_addons_for_group(conn, group_id, active_addons_only)?;
    if let Some(obj) = group.as_object_mut() {
        obj.insert("addons".to_string(), Value::Array(addons));
    }
    Ok(Some(group))
}

async fn list_addon_groups(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let groups = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id FROM addon_groups WHERE is_active = 1 ORDER BY sort_order ASC, name ASC",
        )?;
        let ids: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(ids.len());
        for gid in ids {
            if let Some(g) = load_addon_group_row(conn, &gid, true)? {
                out.push(g);
            }
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "addon_groups": groups })))
}

async fn get_addon_group(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let gid = validate_id_str(&id, "addon group id")?;
    let group = run_read_api(&st.db, move |conn| load_addon_group_row(conn, &gid, false))
        .await?
        .ok_or_else(|| ApiError::not_found("Addon group not found"))?;
    Ok(Json(json!({ "addon_group": group })))
}

struct ParsedAddonInput {
    id: Option<String>,
    name: String,
    price_minor: i64,
    tax_category_id: Option<String>,
    tax_behavior: String,
    inherit_parent: bool,
    is_active: bool,
}

fn parse_addons_array(val: Option<&Value>) -> Result<Option<Vec<ParsedAddonInput>>, ApiError> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::bad_request("addons must be an array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| ApiError::bad_request(format!("addons.{idx} must be an object")))?;
        let name = validate_non_empty_str(
            obj.get("name").and_then(|x| x.as_str()),
            &format!("addons.{idx}.name"),
            MAX_NAME_LEN,
        )?;
        let price_val = obj
            .get("price")
            .map(|x| json_f64(x, &format!("addons.{idx}.price")))
            .transpose()?
            .flatten()
            .unwrap_or(0.0);
        let price_minor = to_minor_non_neg(price_val, &format!("addons.{idx}.price"))?;
        let tax_behavior = obj
            .get("tax_behavior")
            .and_then(|x| x.as_str())
            .unwrap_or("country_default")
            .to_string();
        if !VALID_TAX_BEHAVIORS.contains(&tax_behavior.as_str()) {
            return Err(ApiError::bad_request(format!(
                "tax_behavior must be one of: {}",
                VALID_TAX_BEHAVIORS.join(", ")
            )));
        }
        let id = obj
            .get("id")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let tax_category_id = obj
            .get("tax_category_id")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push(ParsedAddonInput {
            id,
            name,
            price_minor,
            tax_category_id,
            tax_behavior,
            inherit_parent: json_bool(obj.get("inherit_parent_tax_category"), true),
            is_active: json_bool(obj.get("is_active"), true),
        });
    }
    Ok(Some(out))
}

async fn create_addon_group(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    let name = validate_non_empty_str(
        obj.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let min_sel = obj
        .get("min_selection")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let max_sel = obj
        .get("max_selection")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let sort_order = obj.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0);
    if min_sel < 0 || max_sel < 0 || sort_order < 0 {
        return Err(ApiError::unprocessable(
            "min_selection, max_selection, and sort_order must be non-negative integers",
        ));
    }
    if min_sel > max_sel {
        return Err(ApiError::bad_request(
            "Minimum selection cannot exceed maximum selection",
        ));
    }
    let addons = parse_addons_array(obj.get("addons"))?.unwrap_or_default();
    let active_count = addons.iter().filter(|a| a.is_active).count() as i64;
    if min_sel > active_count {
        return Err(ApiError::bad_request(format!(
            "Minimum selection cannot exceed the number of active add-ons ({active_count})"
        )));
    }
    let description = obj
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_required = json_bool(obj.get("is_required"), false);
    let allow_mult = json_bool(obj.get("allow_multiple_quantities"), false);

    let created = run_write_api(&st.db, move |conn| {
        let gid = Uuid::new_v4().to_string();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO addon_groups (id, name, description, is_required, min_selection, max_selection, allow_multiple_quantities, sort_order, is_active, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, datetime('now'), datetime('now'))",
            rusqlite::params![
                gid,
                name,
                description,
                if is_required { 1 } else { 0 },
                min_sel,
                max_sel,
                if allow_mult { 1 } else { 0 },
                sort_order
            ],
        )?;
        for (idx, a) in addons.iter().enumerate() {
            let aid = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO addons (id, addon_group_id, name, price, price_minor, tax_category_id, tax_behavior, inherit_parent_tax_category, is_active, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, datetime('now'), datetime('now'))",
                rusqlite::params![
                    aid,
                    gid,
                    a.name,
                    minor_to_major(a.price_minor),
                    a.price_minor,
                    a.tax_category_id,
                    a.tax_behavior,
                    if a.inherit_parent { 1 } else { 0 },
                    if a.is_active { 1 } else { 0 },
                    idx as i64
                ],
            )?;
        }
        tx.commit()?;
        let row = load_addon_group_row(conn, &gid, false)?
            .ok_or_else(|| ApiError::internal("created addon group missing"))?;
        Ok(row)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "addon_group": created }))))
}

async fn update_addon_group(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let gid = validate_id_str(&id, "addon group id")?;
    let obj = body
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    if obj.contains_key("name") {
        validate_non_empty_str(
            obj.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?;
    }
    let parsed_addons = parse_addons_array(obj.get("addons"))?;

    let updated = run_write_api(&st.db, move |conn| {
        let existing: Option<(i64, i64)> = conn
            .query_row(
                "SELECT min_selection, max_selection FROM addon_groups WHERE id = ?1",
                [&gid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((cur_min, cur_max)) = existing else {
            return Err(ApiError::not_found("Addon group not found"));
        };
        let eff_min = obj
            .get("min_selection")
            .and_then(|v| v.as_i64())
            .unwrap_or(cur_min);
        let eff_max = obj
            .get("max_selection")
            .and_then(|v| v.as_i64())
            .unwrap_or(cur_max);
        if eff_min < 0 || eff_max < 0 || eff_min > eff_max {
            return Err(ApiError::bad_request(
                "Minimum selection cannot exceed maximum selection",
            ));
        }

        let existing_addon_ids: HashSet<String> = {
            let mut stmt = conn.prepare("SELECT id FROM addons WHERE addon_group_id = ?1")?;
            let rows = stmt.query_map([&gid], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<HashSet<_>, _>>()?
        };

        if let Some(ref list) = parsed_addons {
            for a in list {
                if let Some(ref aid) = a.id
                    && !existing_addon_ids.contains(aid)
                {
                    return Err(ApiError::bad_request("addon id must belong to this group"));
                }
            }
            let active_count = list.iter().filter(|a| a.is_active).count() as i64;
            if eff_min > active_count {
                return Err(ApiError::bad_request(format!(
                    "Minimum selection cannot exceed the number of active add-ons ({active_count})"
                )));
            }
        } else {
            let active_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM addons WHERE addon_group_id = ?1 AND is_active = 1",
                [&gid],
                |r| r.get(0),
            )?;
            if eff_min > active_count {
                return Err(ApiError::bad_request(format!(
                    "Minimum selection cannot exceed the number of active add-ons ({active_count})"
                )));
            }
        }

        let tx = conn.transaction()?;
        if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
            tx.execute(
                "UPDATE addon_groups SET name = ?1 WHERE id = ?2",
                rusqlite::params![name.trim(), gid],
            )?;
        }
        if obj.contains_key("description") {
            let d = obj
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE addon_groups SET description = ?1 WHERE id = ?2",
                rusqlite::params![d, gid],
            )?;
        }
        if obj.contains_key("is_required") {
            let ir = json_bool(obj.get("is_required"), false);
            tx.execute(
                "UPDATE addon_groups SET is_required = ?1 WHERE id = ?2",
                rusqlite::params![if ir { 1 } else { 0 }, gid],
            )?;
        }
        if obj.contains_key("allow_multiple_quantities") {
            let am = json_bool(obj.get("allow_multiple_quantities"), false);
            tx.execute(
                "UPDATE addon_groups SET allow_multiple_quantities = ?1 WHERE id = ?2",
                rusqlite::params![if am { 1 } else { 0 }, gid],
            )?;
        }
        if let Some(so) = obj.get("sort_order").and_then(|v| v.as_i64()) {
            tx.execute(
                "UPDATE addon_groups SET sort_order = ?1 WHERE id = ?2",
                rusqlite::params![so, gid],
            )?;
        }
        if obj.contains_key("is_active") {
            let act = json_bool(obj.get("is_active"), true);
            tx.execute(
                "UPDATE addon_groups SET is_active = ?1 WHERE id = ?2",
                rusqlite::params![if act { 1 } else { 0 }, gid],
            )?;
        }
        tx.execute(
            "UPDATE addon_groups SET min_selection = ?1, max_selection = ?2, updated_at = datetime('now') WHERE id = ?3",
            rusqlite::params![eff_min, eff_max, gid],
        )?;

        if let Some(list) = parsed_addons {
            let mut touched = HashSet::new();
            for (idx, a) in list.iter().enumerate() {
                if let Some(ref aid) = a.id {
                    touched.insert(aid.clone());
                    tx.execute(
                        "UPDATE addons SET name = ?1, price = ?2, price_minor = ?3, tax_category_id = ?4,
                                tax_behavior = ?5, inherit_parent_tax_category = ?6, is_active = ?7, sort_order = ?8, updated_at = datetime('now')
                         WHERE id = ?9 AND addon_group_id = ?10",
                        rusqlite::params![
                            a.name,
                            minor_to_major(a.price_minor),
                            a.price_minor,
                            a.tax_category_id,
                            a.tax_behavior,
                            if a.inherit_parent { 1 } else { 0 },
                            if a.is_active { 1 } else { 0 },
                            idx as i64,
                            aid,
                            gid
                        ],
                    )?;
                } else {
                    let aid = Uuid::new_v4().to_string();
                    touched.insert(aid.clone());
                    tx.execute(
                        "INSERT INTO addons (id, addon_group_id, name, price, price_minor, tax_category_id, tax_behavior, inherit_parent_tax_category, is_active, sort_order, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, datetime('now'), datetime('now'))",
                        rusqlite::params![
                            aid,
                            gid,
                            a.name,
                            minor_to_major(a.price_minor),
                            a.price_minor,
                            a.tax_category_id,
                            a.tax_behavior,
                            if a.inherit_parent { 1 } else { 0 },
                            if a.is_active { 1 } else { 0 },
                            idx as i64
                        ],
                    )?;
                }
            }
            for old_id in existing_addon_ids {
                if !touched.contains(&old_id) {
                    tx.execute(
                        "UPDATE addons SET is_active = 0, updated_at = datetime('now') WHERE id = ?1",
                        [&old_id],
                    )?;
                }
            }
        }
        tx.commit()?;
        let row = load_addon_group_row(conn, &gid, false)?
            .ok_or_else(|| ApiError::not_found("Addon group not found"))?;
        Ok(row)
    })
    .await?;
    Ok(Json(json!({ "addon_group": updated })))
}

async fn delete_addon_group(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let gid = validate_id_str(&id, "addon group id")?;
    run_write_api(&st.db, move |conn| {
        let changed = conn.execute(
            "UPDATE addon_groups SET is_active = 0, updated_at = datetime('now') WHERE id = ?1",
            [&gid],
        )?;
        if changed == 0 {
            return Err(ApiError::not_found("Addon group not found"));
        }
        Ok(json!({ "message": "Addon group deleted", "id": gid }))
    })
    .await
    .map(Json)
}

async fn create_addon(
    State(st): State<AppState>,
    AxumPath(group_id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let gid = validate_id_str(&group_id, "groupId")?;
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    let name = validate_non_empty_str(
        obj.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let price_val = obj
        .get("price")
        .map(|v| json_f64(v, "price"))
        .transpose()?
        .flatten()
        .ok_or_else(|| ApiError::bad_request("price is required"))?;
    let price_minor = to_minor_non_neg(price_val, "price")?;
    let tax_behavior = obj
        .get("tax_behavior")
        .and_then(|v| v.as_str())
        .unwrap_or("country_default")
        .to_string();
    if !VALID_TAX_BEHAVIORS.contains(&tax_behavior.as_str()) {
        return Err(ApiError::bad_request(format!(
            "tax_behavior must be one of: {}",
            VALID_TAX_BEHAVIORS.join(", ")
        )));
    }
    let tax_category_id = obj
        .get("tax_category_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let inherit_parent = json_bool(obj.get("inherit_parent_tax_category"), true);
    let is_active = json_bool(obj.get("is_active"), true);
    let sort_order = obj.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0);

    let created = run_write_api(&st.db, move |conn| {
        let grp: Option<(i64, i64, i64)> = conn
            .query_row(
                "SELECT is_active, min_selection, max_selection FROM addon_groups WHERE id = ?1",
                [&gid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((grp_active, min_sel, max_sel)) = grp else {
            return Err(ApiError::not_found("Addon group not found"));
        };
        if grp_active == 0 {
            return Err(ApiError::bad_request(
                "Cannot add add-ons to an inactive group",
            ));
        }
        if is_active {
            let active_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM addons WHERE addon_group_id = ?1 AND is_active = 1",
                [&gid],
                |r| r.get(0),
            )?;
            if min_sel > active_count + 1 || min_sel > max_sel {
                return Err(ApiError::bad_request(
                    "Selection bounds violated by adding addon",
                ));
            }
        }
        let aid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO addons (id, addon_group_id, name, price, price_minor, tax_category_id, tax_behavior, inherit_parent_tax_category, is_active, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, datetime('now'), datetime('now'))",
            rusqlite::params![
                aid,
                gid,
                name,
                minor_to_major(price_minor),
                price_minor,
                tax_category_id,
                tax_behavior,
                if inherit_parent { 1 } else { 0 },
                if is_active { 1 } else { 0 },
                sort_order
            ],
        )?;
        let addons = load_addons_for_group(conn, &gid, false)?;
        let addon = addons
            .into_iter()
            .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(aid.as_str()))
            .ok_or_else(|| ApiError::internal("created addon missing"))?;
        Ok(addon)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "addon": created }))))
}

async fn update_addon(
    State(st): State<AppState>,
    AxumPath((group_id, addon_id)): AxumPath<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let gid = validate_id_str(&group_id, "groupId")?;
    let aid = validate_id_str(&addon_id, "addonId")?;
    let obj = body
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    if obj.contains_key("name") {
        validate_non_empty_str(
            obj.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?;
    }
    if let Some(pv) = obj.get("price") {
        let p = json_f64(pv, "price")?
            .ok_or_else(|| ApiError::unprocessable("price cannot be empty"))?;
        let _ = to_minor_non_neg(p, "price")?;
    }
    if let Some(tb) = obj.get("tax_behavior").and_then(|v| v.as_str())
        && !VALID_TAX_BEHAVIORS.contains(&tb)
    {
        return Err(ApiError::bad_request(format!(
            "tax_behavior must be one of: {}",
            VALID_TAX_BEHAVIORS.join(", ")
        )));
    }

    let updated = run_write_api(&st.db, move |conn| {
        let grp: Option<(i64, i64)> = conn
            .query_row(
                "SELECT is_active, min_selection FROM addon_groups WHERE id = ?1",
                [&gid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((grp_active, min_sel)) = grp else {
            return Err(ApiError::not_found("Addon group not found"));
        };
        if grp_active == 0 {
            return Err(ApiError::bad_request(
                "Cannot update add-ons for an inactive group",
            ));
        }
        let cur_active: Option<i64> = conn
            .query_row(
                "SELECT is_active FROM addons WHERE id = ?1 AND addon_group_id = ?2",
                rusqlite::params![aid, gid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(was_active) = cur_active else {
            return Err(ApiError::not_found("Addon not found"));
        };

        if obj.contains_key("is_active") && !json_bool(obj.get("is_active"), true) && was_active != 0
        {
            let remaining: i64 = conn.query_row(
                "SELECT COUNT(*) FROM addons WHERE addon_group_id = ?1 AND is_active = 1 AND id != ?2",
                rusqlite::params![gid, aid],
                |r| r.get(0),
            )?;
            if remaining < min_sel {
                return Err(ApiError::bad_request(format!(
                    "Cannot deactivate addon: only {remaining} would remain active, below min_selection {min_sel}"
                )));
            }
        }

        if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
            conn.execute(
                "UPDATE addons SET name = ?1 WHERE id = ?2",
                rusqlite::params![name.trim(), aid],
            )?;
        }
        if let Some(pv) = obj.get("price")
            && let Some(p) = json_f64(pv, "price")?
        {
            let pm = to_minor_non_neg(p, "price")?;
            conn.execute(
                "UPDATE addons SET price = ?1, price_minor = ?2 WHERE id = ?3",
                rusqlite::params![minor_to_major(pm), pm, aid],
            )?;
        }
        if obj.contains_key("tax_category_id") {
            let tcid = obj
                .get("tax_category_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE addons SET tax_category_id = ?1 WHERE id = ?2",
                rusqlite::params![tcid, aid],
            )?;
        }
        if let Some(tb) = obj.get("tax_behavior").and_then(|v| v.as_str()) {
            conn.execute(
                "UPDATE addons SET tax_behavior = ?1 WHERE id = ?2",
                rusqlite::params![tb, aid],
            )?;
        }
        if obj.contains_key("inherit_parent_tax_category") {
            let ip = json_bool(obj.get("inherit_parent_tax_category"), true);
            conn.execute(
                "UPDATE addons SET inherit_parent_tax_category = ?1 WHERE id = ?2",
                rusqlite::params![if ip { 1 } else { 0 }, aid],
            )?;
        }
        if obj.contains_key("is_active") {
            let act = json_bool(obj.get("is_active"), true);
            conn.execute(
                "UPDATE addons SET is_active = ?1 WHERE id = ?2",
                rusqlite::params![if act { 1 } else { 0 }, aid],
            )?;
        }
        if let Some(so) = obj.get("sort_order").and_then(|v| v.as_i64()) {
            conn.execute(
                "UPDATE addons SET sort_order = ?1 WHERE id = ?2",
                rusqlite::params![so, aid],
            )?;
        }
        conn.execute(
            "UPDATE addons SET updated_at = datetime('now') WHERE id = ?1",
            [&aid],
        )?;
        let addons = load_addons_for_group(conn, &gid, false)?;
        let addon = addons
            .into_iter()
            .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(aid.as_str()))
            .ok_or_else(|| ApiError::not_found("Addon not found"))?;
        Ok(addon)
    })
    .await?;
    Ok(Json(json!({ "addon": updated })))
}

async fn delete_addon(
    State(st): State<AppState>,
    AxumPath((group_id, addon_id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let gid = validate_id_str(&group_id, "groupId")?;
    let aid = validate_id_str(&addon_id, "addonId")?;
    run_write_api(&st.db, move |conn| {
        let grp: Option<(i64, i64)> = conn
            .query_row(
                "SELECT is_active, min_selection FROM addon_groups WHERE id = ?1",
                [&gid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((grp_active, min_sel)) = grp else {
            return Err(ApiError::not_found("Addon group not found"));
        };
        if grp_active == 0 {
            return Err(ApiError::bad_request(
                "Cannot delete add-ons from an inactive group",
            ));
        }
        let cur_active: Option<i64> = conn
            .query_row(
                "SELECT is_active FROM addons WHERE id = ?1 AND addon_group_id = ?2",
                rusqlite::params![aid, gid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(was_active) = cur_active else {
            return Err(ApiError::not_found("Addon not found"));
        };
        if was_active != 0 {
            let remaining: i64 = conn.query_row(
                "SELECT COUNT(*) FROM addons WHERE addon_group_id = ?1 AND is_active = 1 AND id != ?2",
                rusqlite::params![gid, aid],
                |r| r.get(0),
            )?;
            if remaining < min_sel {
                return Err(ApiError::bad_request(format!(
                    "Cannot remove addon: only {remaining} would remain active, below min_selection {min_sel}"
                )));
            }
        }
        conn.execute(
            "UPDATE addons SET is_active = 0, updated_at = datetime('now') WHERE id = ?1",
            [&aid],
        )?;
        Ok(json!({ "message": "Addon deleted", "id": aid }))
    })
    .await
    .map(Json)
}

// ==========================================
// Menu CSV Import / Export / Templates
// ==========================================

fn parse_csv_rows(text: &str) -> Result<Vec<Vec<String>>, ApiError> {
    if text.len() > MAX_CSV_BYTES {
        return Err(ApiError::bad_request(format!(
            "CSV exceeds the {MAX_CSV_BYTES}-byte size limit"
        )));
    }
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut after_close = false;
    let mut chars = clean.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' && chars.peek() == Some(&'"') {
                chars.next();
                field.push('"');
            } else if ch == '"' {
                in_quotes = false;
                after_close = true;
            } else {
                field.push(ch);
            }
            continue;
        }
        if after_close {
            if ch == ',' {
                fields.push(field.trim().to_string());
                field.clear();
                after_close = false;
            } else if ch == '\n' || ch == '\r' {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                fields.push(field.trim().to_string());
                field.clear();
                if fields.iter().any(|s| !s.is_empty()) {
                    rows.push(fields);
                }
                fields = Vec::new();
                after_close = false;
            } else {
                return Err(ApiError::bad_request(
                    "Malformed CSV: unexpected character after closing quote",
                ));
            }
            continue;
        }
        if ch == '"' {
            if !field.is_empty() {
                return Err(ApiError::bad_request(
                    "Malformed CSV: unexpected quote inside unquoted cell",
                ));
            }
            in_quotes = true;
        } else if ch == ',' {
            fields.push(field.trim().to_string());
            field.clear();
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            fields.push(field.trim().to_string());
            field.clear();
            if fields.iter().any(|s| !s.is_empty()) {
                rows.push(fields);
            }
            fields = Vec::new();
        } else {
            field.push(ch);
        }
    }
    if in_quotes {
        return Err(ApiError::bad_request(
            "Malformed CSV: unterminated quoted field",
        ));
    }
    if !field.is_empty() || !fields.is_empty() || after_close {
        fields.push(field.trim().to_string());
        if fields.iter().any(|s| !s.is_empty()) {
            rows.push(fields);
        }
    }
    Ok(rows)
}

fn csv_escape(cell: &str) -> String {
    if cell.contains(',') || cell.contains('"') || cell.contains('\n') || cell.contains('\r') {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

async fn menu_csv_template_handler(AxumPath(kind): AxumPath<String>) -> Result<Response, ApiError> {
    let csv = match kind.as_str() {
        "categories" => {
            "name,description,color,icon,sort_order\nBeverages,Hot and cold drinks,blue,☕,1\nFood,Snacks and meals,green,🍔,2"
        }
        "products" => {
            "id,sku,name,category,price,description,cost,tax_category,tax_behavior,cashback_percent,tags,is_active\n,,Cappuccino,Beverages,150,Rich espresso with steamed milk,50,,,,\"veg,bestseller\",yes"
        }
        "addons" => {
            "group_name,addon_name,price,group_required,group_min_select,group_max_select\nSize,Small,0,no,1,1\nSize,Regular,20,no,1,1"
        }
        _ => return Err(ApiError::not_found("Unknown template type")),
    };
    let mut resp = Response::new(axum::body::Body::from(csv));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/csv"),
    );
    if let Ok(cd) =
        header::HeaderValue::from_str(&format!("attachment; filename=\"{kind}-template.csv\""))
    {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    Ok(resp)
}

async fn menu_csv_export_handler(
    State(st): State<AppState>,
    AxumPath(kind): AxumPath<String>,
) -> Result<Response, ApiError> {
    let csv_body = run_read_api(&st.db, move |conn| match kind.as_str() {
        "categories" => {
            let mut stmt = conn.prepare(
                "SELECT name, COALESCE(description, ''), COALESCE(color, ''), COALESCE(icon, ''), sort_order
                 FROM categories WHERE deleted_at IS NULL ORDER BY sort_order ASC, name ASC",
            )?;
            let mut lines = vec!["name,description,color,icon,sort_order".to_string()];
            let rows = stmt.query_map([], |r| {
                Ok(format!(
                    "{},{},{},{},{}",
                    csv_escape(&r.get::<_, String>(0)?),
                    csv_escape(&r.get::<_, String>(1)?),
                    csv_escape(&r.get::<_, String>(2)?),
                    csv_escape(&r.get::<_, String>(3)?),
                    r.get::<_, i64>(4)?
                ))
            })?;
            for r in rows {
                lines.push(r?);
            }
            Ok(lines.join("\n"))
        }
        "products" => {
            let mut stmt = conn.prepare(
                "SELECT p.id, COALESCE(p.sku, ''), p.name, COALESCE(c.name, ''), p.price_minor,
                        COALESCE(p.description, ''), p.cost_minor, COALESCE(p.tax_category_id, ''),
                        COALESCE(p.tax_behavior, ''), p.cb_percent, COALESCE(p.tags, ''), p.is_active
                 FROM products p
                 LEFT JOIN categories c ON c.id = p.category_id
                 WHERE p.deleted_at IS NULL
                 ORDER BY c.sort_order ASC, p.sort_order ASC, p.name ASC",
            )?;
            let mut lines = vec![
                "id,sku,name,category,price,description,cost,tax_category,tax_behavior,cashback_percent,tags,is_active".to_string(),
            ];
            let rows = stmt.query_map([], |r| {
                let id: String = r.get(0)?;
                let sku: String = r.get(1)?;
                let name: String = r.get(2)?;
                let cat: String = r.get(3)?;
                let price_minor: i64 = r.get(4)?;
                let desc: String = r.get(5)?;
                let cost_minor: i64 = r.get(6)?;
                let tax_cat: String = r.get(7)?;
                let tax_beh: String = r.get(8)?;
                let cb: Option<f64> = r.get(9)?;
                let tags_raw: String = r.get(10)?;
                let active: i64 = r.get(11)?;
                let tags = serde_json::from_str::<Vec<String>>(&tags_raw)
                    .map(|v| v.join(","))
                    .unwrap_or(tags_raw);
                Ok(format!(
                    "{},{},{},{},{:.2},{},{:.2},{},{},{},{},{}",
                    csv_escape(&id),
                    csv_escape(&sku),
                    csv_escape(&name),
                    csv_escape(&cat),
                    minor_to_major(price_minor),
                    csv_escape(&desc),
                    minor_to_major(cost_minor),
                    csv_escape(&tax_cat),
                    csv_escape(&tax_beh),
                    cb.map(|x| x.to_string()).unwrap_or_default(),
                    csv_escape(&tags),
                    if active != 0 { "yes" } else { "no" }
                ))
            })?;
            for r in rows {
                lines.push(r?);
            }
            Ok(lines.join("\n"))
        }
        "addons" => {
            let mut stmt = conn.prepare(
                "SELECT ag.name, a.name, COALESCE(a.price_minor, CAST(ROUND(COALESCE(a.price, 0.0) * 100.0) AS INTEGER)),
                        COALESCE(ag.is_required, 0), ag.min_selection, ag.max_selection
                 FROM addon_groups ag
                 JOIN addons a ON a.addon_group_id = ag.id AND a.is_active = 1
                 WHERE ag.is_active = 1
                 ORDER BY ag.sort_order ASC, ag.name ASC, a.sort_order ASC, a.name ASC",
            )?;
            let mut lines = vec![
                "group_name,addon_name,price,group_required,group_min_select,group_max_select"
                    .to_string(),
            ];
            let rows = stmt.query_map([], |r| {
                let gname: String = r.get(0)?;
                let aname: String = r.get(1)?;
                let pminor: i64 = r.get(2)?;
                let req: i64 = r.get(3)?;
                let min_s: i64 = r.get(4)?;
                let max_s: i64 = r.get(5)?;
                Ok(format!(
                    "{},{},{:.2},{},{},{}",
                    csv_escape(&gname),
                    csv_escape(&aname),
                    minor_to_major(pminor),
                    if req != 0 { "yes" } else { "no" },
                    min_s,
                    max_s
                ))
            })?;
            for r in rows {
                lines.push(r?);
            }
            Ok(lines.join("\n"))
        }
        _ => Err(ApiError::not_found("Unknown export type")),
    })
    .await?;

    let mut resp = Response::new(axum::body::Body::from(csv_body));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/csv"),
    );
    Ok(resp)
}

async fn menu_csv_import_handler(
    State(st): State<AppState>,
    AxumPath(kind): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(kind.as_str(), "categories" | "products" | "addons") {
        return Err(ApiError::bad_request(format!(
            "Unsupported CSV import type: {kind}"
        )));
    }
    let csv = body
        .get("csv")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("No CSV data provided"))?
        .to_string();

    let rows = parse_csv_rows(&csv)?;
    if rows.len() < 2 {
        return Err(ApiError::bad_request("CSV has no data rows"));
    }
    let headers: Vec<String> = rows[0].iter().map(|h| h.trim().to_lowercase()).collect();
    let mut data_maps: Vec<HashMap<String, String>> = Vec::with_capacity(rows.len() - 1);
    for (idx, row) in rows[1..].iter().enumerate() {
        if row.len() > headers.len() {
            return Err(ApiError::bad_request(format!(
                "CSV row {} has {} cells; expected at most {}",
                idx + 2,
                row.len(),
                headers.len()
            )));
        }
        let mut m = HashMap::new();
        for (i, h) in headers.iter().enumerate() {
            m.insert(h.clone(), row.get(i).cloned().unwrap_or_default());
        }
        data_maps.push(m);
    }

    let result = run_write_api(&st.db, move |conn| {
        let mut created = 0i64;
        let mut updated = 0i64;
        let mut reactivated = 0i64;
        let mut skipped = 0i64;
        let mut failed = 0i64;
        let mut errors: Vec<String> = Vec::new();
        let tx = conn.transaction()?;

        match kind.as_str() {
            "categories" => {
                for (i, r) in data_maps.iter().enumerate() {
                    let name = r.get("name").map(|s| s.trim()).unwrap_or("");
                    if name.is_empty() {
                        failed += 1;
                        errors.push(format!("Row {}: missing name", i + 2));
                        continue;
                    }
                    let sort_order: i64 = match r.get("sort_order").map(|s| s.trim()) {
                        None | Some("") => 0,
                        Some(s) => match s.parse::<i64>() {
                            Ok(n) => n,
                            Err(_) => {
                                failed += 1;
                                errors.push(format!(
                                    "Row {} ({name}): invalid sort_order \"{s}\"",
                                    i + 2
                                ));
                                continue;
                            }
                        },
                    };
                    let exists: Option<String> = tx
                        .query_row(
                            "SELECT id FROM categories WHERE name = ?1 AND deleted_at IS NULL LIMIT 1",
                            [name],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if exists.is_some() {
                        skipped += 1;
                        continue;
                    }
                    let id = format!("cat-{}", &Uuid::new_v4().to_string()[..12]);
                    let desc = r.get("description").map(|s| s.trim()).filter(|s| !s.is_empty());
                    let color = r.get("color").map(|s| s.trim()).filter(|s| !s.is_empty());
                    let icon = r.get("icon").map(|s| s.trim()).filter(|s| !s.is_empty());
                    tx.execute(
                        "INSERT INTO categories (id, name, slug, description, color, icon, sort_order, is_active, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, datetime('now'), datetime('now'))",
                        rusqlite::params![id, name, slug_for_name(name), desc, color, icon, sort_order],
                    )?;
                    created += 1;
                }
            }
            "products" => {
                let mut cat_map: HashMap<String, String> = HashMap::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT id, name FROM categories WHERE deleted_at IS NULL",
                    )?;
                    let c_rows = stmt.query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?;
                    for cr in c_rows {
                        let (cid, cname) = cr?;
                        cat_map.insert(cname.to_lowercase(), cid);
                    }
                }
                for (i, r) in data_maps.iter().enumerate() {
                    let name = r.get("name").map(|s| s.trim()).unwrap_or("");
                    if name.is_empty() {
                        failed += 1;
                        errors.push(format!("Row {}: missing name", i + 2));
                        continue;
                    }
                    let price_str = r.get("price").map(|s| s.trim()).unwrap_or("");
                    let price_val: f64 = match price_str.parse::<f64>() {
                        Ok(v) if v.is_finite() && v >= 0.0 => v,
                        _ => {
                            failed += 1;
                            errors.push(format!(
                                "Row {} ({name}): invalid price \"{price_str}\"",
                                i + 2
                            ));
                            continue;
                        }
                    };
                    let price_minor = (price_val * MINOR_SCALE).round() as i64;
                    let cost_str = r.get("cost").map(|s| s.trim()).unwrap_or("");
                    let cost_minor = if cost_str.is_empty() {
                        0
                    } else {
                        match cost_str.parse::<f64>() {
                            Ok(v) if v.is_finite() && v >= 0.0 => {
                                (v * MINOR_SCALE).round() as i64
                            }
                            _ => {
                                failed += 1;
                                errors.push(format!(
                                    "Row {} ({name}): invalid cost \"{cost_str}\"",
                                    i + 2
                                ));
                                continue;
                            }
                        }
                    };
                    let cat_name = r.get("category").map(|s| s.trim()).unwrap_or("");
                    let category_id: Option<String> = if cat_name.is_empty() {
                        None
                    } else {
                        let found = cat_map.get(&cat_name.to_lowercase()).cloned();
                        if found.is_none() {
                            failed += 1;
                            errors.push(format!(
                                "Row {} ({name}): category \"{cat_name}\" not found — import categories first",
                                i + 2
                            ));
                            continue;
                        }
                        found
                    };
                    let cb_val: Option<f64> = match r.get("cashback_percent").map(|s| s.trim()) {
                        None | Some("") => None,
                        Some(s) => match s.parse::<f64>() {
                            Ok(v) if v.is_finite() && (0.0..=100.0).contains(&v) => Some(v),
                            _ => {
                                failed += 1;
                                errors.push(format!(
                                    "Row {} ({name}): invalid cashback_percent \"{s}\"",
                                    i + 2
                                ));
                                continue;
                            }
                        },
                    };
                    let cb_bps = cb_val.map(|v| (v * BPS_SCALE).round() as i64);
                    let tax_beh = r
                        .get("tax_behavior")
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("country_default");
                    if !VALID_TAX_BEHAVIORS.contains(&tax_beh) {
                        failed += 1;
                        errors.push(format!(
                            "Row {} ({name}): invalid tax_behavior \"{tax_beh}\"",
                            i + 2
                        ));
                        continue;
                    }
                    let tax_cat = r
                        .get("tax_category")
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty());
                    let sku = r.get("sku").map(|s| s.trim()).filter(|s| !s.is_empty());
                    let desc = r
                        .get("description")
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty());
                    let tags_arr: Vec<String> = r
                        .get("tags")
                        .map(|s| {
                            s.split(',')
                                .map(str::trim)
                                .filter(|t| !t.is_empty())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let tags_json = serde_json::to_string(&tags_arr).unwrap_or_else(|_| "[]".into());
                    let is_active = match r.get("is_active").map(|s| s.trim().to_lowercase()) {
                        None => 1,
                        Some(ref s) if s.is_empty() || matches!(s.as_str(), "yes" | "true" | "1") => 1,
                        _ => 0,
                    };

                    if let Some(pid) = r.get("id").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        let prev_active: Option<i64> = tx
                            .query_row(
                                "SELECT is_active FROM products WHERE id = ?1 AND deleted_at IS NULL",
                                [pid],
                                |row| row.get(0),
                            )
                            .optional()?;
                        let Some(was_active) = prev_active else {
                            failed += 1;
                            errors.push(format!("Row {} ({name}): id \"{pid}\" not found", i + 2));
                            continue;
                        };
                        tx.execute(
                            "UPDATE products SET name=?1, category_id=?2, price_minor=?3, description=?4, cost_minor=?5,
                                    tax_category_id=COALESCE(?6, tax_category_id), tax_behavior=?7,
                                    cb_percent=?8, cb_bps=?9, tags=?10, is_active=?11, sku=?12, updated_at=datetime('now')
                             WHERE id=?13",
                            rusqlite::params![
                                name, category_id, price_minor, desc, cost_minor,
                                tax_cat, tax_beh, cb_val, cb_bps.unwrap_or(0), tags_json, is_active, sku, pid
                            ],
                        )?;
                        if was_active == 0 && is_active == 1 {
                            reactivated += 1;
                        } else {
                            updated += 1;
                        }
                        continue;
                    }

                    let dup: Option<String> = tx
                        .query_row(
                            "SELECT id FROM products WHERE name = ?1 AND category_id IS ?2 AND deleted_at IS NULL LIMIT 1",
                            rusqlite::params![name, category_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if dup.is_some() {
                        skipped += 1;
                        continue;
                    }
                    let pid = format!("prod-{}", &Uuid::new_v4().to_string()[..12]);
                    tx.execute(
                        "INSERT INTO products (id, name, category_id, price_minor, description, cost_minor, tax_type, tax_rate_bps, tax_category_id, tax_behavior, cb_percent, cb_bps, tags, is_active, sku, sort_order, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'none', 0, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0, datetime('now'), datetime('now'))",
                        rusqlite::params![
                            pid, name, category_id, price_minor, desc, cost_minor,
                            tax_cat, tax_beh, cb_val, cb_bps.unwrap_or(0), tags_json, is_active, sku
                        ],
                    )?;
                    created += 1;
                }
            }
            "addons" => {
                let mut group_cache: HashMap<String, String> = HashMap::new();
                for (i, r) in data_maps.iter().enumerate() {
                    let gname = r.get("group_name").map(|s| s.trim()).unwrap_or("");
                    let aname = r.get("addon_name").map(|s| s.trim()).unwrap_or("");
                    if gname.is_empty() || aname.is_empty() {
                        failed += 1;
                        errors.push(format!(
                            "Row {}: missing group_name or addon_name",
                            i + 2
                        ));
                        continue;
                    }
                    let pstr = r.get("price").map(|s| s.trim()).unwrap_or("0");
                    let pval: f64 = match pstr.parse::<f64>() {
                        Ok(v) if v.is_finite() && v >= 0.0 => v,
                        _ => {
                            failed += 1;
                            errors.push(format!(
                                "Row {} ({gname}/{aname}): invalid price \"{pstr}\"",
                                i + 2
                            ));
                            continue;
                        }
                    };
                    let pminor = (pval * MINOR_SCALE).round() as i64;
                    let min_sel: i64 = r
                        .get("group_min_select")
                        .and_then(|s| s.trim().parse::<i64>().ok())
                        .unwrap_or(0)
                        .max(0);
                    let max_sel: i64 = r
                        .get("group_max_select")
                        .and_then(|s| s.trim().parse::<i64>().ok())
                        .unwrap_or(1)
                        .max(0);
                    if min_sel > max_sel {
                        failed += 1;
                        errors.push(format!(
                            "Row {} ({gname}/{aname}): group_min_select exceeds group_max_select",
                            i + 2
                        ));
                        continue;
                    }
                    let is_req = matches!(
                        r.get("group_required")
                            .map(|s| s.trim().to_lowercase())
                            .as_deref(),
                        Some("yes" | "true" | "1")
                    );

                    let gkey = gname.to_lowercase();
                    let gid = if let Some(existing_gid) = group_cache.get(&gkey) {
                        existing_gid.clone()
                    } else if let Some((eid, eactive)) = tx
                        .query_row(
                            "SELECT id, is_active FROM addon_groups WHERE name = ?1 LIMIT 1",
                            [gname],
                            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                        )
                        .optional()?
                    {
                        if eactive == 0 {
                            tx.execute(
                                "UPDATE addon_groups SET is_active = 1, is_required = ?1, min_selection = ?2, max_selection = ?3, updated_at = datetime('now') WHERE id = ?4",
                                rusqlite::params![if is_req { 1 } else { 0 }, min_sel, max_sel, eid],
                            )?;
                            reactivated += 1;
                        }
                        group_cache.insert(gkey, eid.clone());
                        eid
                    } else {
                        let new_gid = Uuid::new_v4().to_string();
                        tx.execute(
                            "INSERT INTO addon_groups (id, name, is_required, min_selection, max_selection, is_active, sort_order, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, datetime('now'), datetime('now'))",
                            rusqlite::params![new_gid, gname, if is_req { 1 } else { 0 }, min_sel, max_sel],
                        )?;
                        created += 1;
                        group_cache.insert(gkey, new_gid.clone());
                        new_gid
                    };

                    if let Some((aid, aactive)) = tx
                        .query_row(
                            "SELECT id, is_active FROM addons WHERE addon_group_id = ?1 AND name = ?2 LIMIT 1",
                            rusqlite::params![gid, aname],
                            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                        )
                        .optional()?
                    {
                        if aactive == 0 {
                            tx.execute(
                                "UPDATE addons SET is_active = 1, price = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                                rusqlite::params![minor_to_major(pminor), pminor, aid],
                            )?;
                            reactivated += 1;
                        } else {
                            skipped += 1;
                        }
                    } else {
                        tx.execute(
                            "INSERT INTO addons (id, addon_group_id, name, price, price_minor, is_active, sort_order, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, datetime('now'), datetime('now'))",
                            rusqlite::params![Uuid::new_v4().to_string(), gid, aname, minor_to_major(pminor), pminor],
                        )?;
                        created += 1;
                    }
                }
            }
            _ => {}
        }

        tx.commit()?;
        Ok(json!({
            "created": created,
            "updated": updated,
            "reactivated": reactivated,
            "skipped": skipped,
            "failed": failed,
            "errors": errors
        }))
    })
    .await?;

    Ok(Json(result))
}

// ==========================================
// Recipes (/api/recipes) & Prep Recipes (/api/bom/prep-recipes)
// ==========================================

const VALID_SUPPLY_UNITS: &[&str] = &["each", "g", "kg", "ml", "l"];

fn load_recipes_list(
    conn: &Connection,
    product_filter: Option<&str>,
) -> Result<Vec<Value>, ApiError> {
    let sql = if product_filter.is_some() {
        "SELECT r.id, r.product_id, p.name AS product_name, r.yield_micro, r.yield_quantity, r.is_active, r.notes, r.created_at, r.updated_at
         FROM recipes r
         LEFT JOIN products p ON p.id = r.product_id
         WHERE r.product_id = ?1 AND r.is_active = 1"
    } else {
        "SELECT r.id, r.product_id, p.name AS product_name, r.yield_micro, r.yield_quantity, r.is_active, r.notes, r.created_at, r.updated_at
         FROM recipes r
         LEFT JOIN products p ON p.id = r.product_id
         WHERE r.is_active = 1
         ORDER BY p.name ASC, r.created_at DESC"
    };
    let mut stmt = conn.prepare(sql)?;
    let params: Vec<rusqlite::types::Value> = product_filter
        .map(|pid| vec![rusqlite::types::Value::Text(pid.to_string())])
        .unwrap_or_default();
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
        let rid: String = r.get(0)?;
        let pid: String = r.get(1)?;
        let pname: Option<String> = r.get(2)?;
        let yield_micro: i64 = r.get(3)?;
        let yield_qty_f: f64 = r.get(4)?;
        let is_active: i64 = r.get(5)?;
        let notes: Option<String> = r.get(6)?;
        let created_at: String = r.get(7)?;
        let updated_at: String = r.get(8)?;
        let yield_quantity = if yield_micro > 0 {
            micro_to_major(yield_micro)
        } else {
            yield_qty_f
        };
        Ok((
            rid.clone(),
            json!({
                "id": rid,
                "product_id": pid,
                "product_name": pname,
                "yield_quantity": yield_quantity,
                "yield_micro": yield_micro,
                "is_active": is_active != 0,
                "notes": notes,
                "created_at": created_at,
                "updated_at": updated_at
            }),
        ))
    })?;

    let mut recipes = Vec::new();
    let mut item_stmt = conn.prepare(
        "SELECT ri.id, ri.supply_id, COALESCE(s.name, ''), COALESCE(s.base_unit, ri.unit), ri.quantity_micro, ri.quantity, ri.unit
         FROM recipe_items ri
         LEFT JOIN supplies s ON s.id = ri.supply_id
         WHERE ri.recipe_id = ?1",
    )?;
    for r in rows {
        let (rid, mut rec) = r?;
        let item_rows = item_stmt.query_map([&rid], |ir| {
            let iid: String = ir.get(0)?;
            let sid: String = ir.get(1)?;
            let sname: String = ir.get(2)?;
            let base_unit: String = ir.get(3)?;
            let qmicro: i64 = ir.get(4)?;
            let qf: f64 = ir.get(5)?;
            let unit: String = ir.get(6)?;
            let qty = if qmicro > 0 {
                micro_to_major(qmicro)
            } else {
                qf
            };
            Ok(json!({
                "id": iid,
                "supply_id": sid,
                "supply_name": sname,
                "base_unit": base_unit,
                "quantity": qty,
                "quantity_micro": qmicro,
                "unit": unit,
                "quantity_in_base": qty
            }))
        })?;
        let mut items = Vec::new();
        for it in item_rows {
            items.push(it?);
        }
        if let Some(obj) = rec.as_object_mut() {
            obj.insert("items".to_string(), Value::Array(items));
        }
        recipes.push(rec);
    }
    Ok(recipes)
}

async fn list_recipes(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let recipes = run_read_api(&st.db, |conn| load_recipes_list(conn, None)).await?;
    Ok(Json(json!({ "recipes": recipes })))
}

async fn get_recipe_by_product(
    State(st): State<AppState>,
    AxumPath(product_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&product_id, "productId")?;
    let recipe = run_read_api(&st.db, move |conn| {
        let mut list = load_recipes_list(conn, Some(&pid))?;
        Ok(list.pop())
    })
    .await?;
    let Some(r) = recipe else {
        return Err(ApiError::not_found("Recipe not found for product"));
    };
    Ok(Json(json!({ "recipe": r })))
}

async fn upsert_recipe_by_product(
    State(st): State<AppState>,
    AxumPath(product_id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&product_id, "productId")?;
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    let yield_val = obj
        .get("yield_quantity")
        .map(|v| json_f64(v, "yield_quantity"))
        .transpose()?
        .flatten()
        .unwrap_or(1.0);
    let yield_micro = to_micro_pos(yield_val, "yield_quantity")?;
    let notes = obj
        .get("notes")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let raw_items = obj
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::bad_request("items array is required"))?;
    if raw_items.is_empty() {
        return Err(ApiError::bad_request(
            "At least one recipe item is required",
        ));
    }

    struct ParsedRecipeItem {
        supply_id: String,
        qty_micro: i64,
        unit: String,
    }
    let mut parsed_items = Vec::with_capacity(raw_items.len());
    for (idx, it) in raw_items.iter().enumerate() {
        let iobj = it
            .as_object()
            .ok_or_else(|| ApiError::bad_request(format!("items.{idx} must be an object")))?;
        let supply_id = validate_non_empty_str(
            iobj.get("supply_id").and_then(|v| v.as_str()),
            &format!("items.{idx}.supply_id"),
            MAX_ID_LEN,
        )?;
        let qv = iobj
            .get("quantity")
            .map(|v| json_f64(v, &format!("items.{idx}.quantity")))
            .transpose()?
            .flatten()
            .ok_or_else(|| ApiError::bad_request(format!("items.{idx}.quantity is required")))?;
        let qty_micro = to_micro_pos(qv, &format!("items.{idx}.quantity"))?;
        let unit = iobj
            .get("unit")
            .and_then(|v| v.as_str())
            .unwrap_or("g")
            .trim()
            .to_string();
        if !VALID_SUPPLY_UNITS.contains(&unit.as_str()) {
            return Err(ApiError::bad_request(format!(
                "unit must be one of: {}",
                VALID_SUPPLY_UNITS.join(", ")
            )));
        }
        parsed_items.push(ParsedRecipeItem {
            supply_id,
            qty_micro,
            unit,
        });
    }

    let recipe = run_write_api(&st.db, move |conn| {
        let prod_exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM products WHERE id = ?1 AND deleted_at IS NULL",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        if prod_exists.is_none() {
            return Err(ApiError::not_found("Product not found"));
        }
        for it in &parsed_items {
            let sup_exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
                    [&it.supply_id],
                    |r| r.get(0),
                )
                .optional()?;
            if sup_exists.is_none() {
                return Err(ApiError::not_found(format!(
                    "Supply {} not found",
                    it.supply_id
                )));
            }
        }

        let tx = conn.transaction()?;
        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM recipes WHERE product_id = ?1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        let recipe_id = if let Some(eid) = existing_id {
            tx.execute(
                "UPDATE recipes SET yield_quantity = ?1, yield_micro = ?2, notes = ?3, is_active = 1, updated_at = datetime('now') WHERE id = ?4",
                rusqlite::params![micro_to_major(yield_micro), yield_micro, notes, eid],
            )?;
            tx.execute("DELETE FROM recipe_items WHERE recipe_id = ?1", [&eid])?;
            eid
        } else {
            let nid = format!("rcp-{}", Uuid::new_v4());
            tx.execute(
                "INSERT INTO recipes (id, product_id, yield_quantity, yield_micro, notes, is_active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, datetime('now'), datetime('now'))",
                rusqlite::params![nid, pid, micro_to_major(yield_micro), yield_micro, notes],
            )?;
            nid
        };
        for it in &parsed_items {
            tx.execute(
                "INSERT INTO recipe_items (id, recipe_id, supply_id, quantity, quantity_micro, unit, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'))",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    recipe_id,
                    it.supply_id,
                    micro_to_major(it.qty_micro),
                    it.qty_micro,
                    it.unit
                ],
            )?;
        }
        tx.commit()?;
        let mut list = load_recipes_list(conn, Some(&pid))?;
        list.pop()
            .ok_or_else(|| ApiError::internal("upserted recipe missing"))
    })
    .await?;

    Ok(Json(json!({ "recipe": recipe })))
}

async fn delete_recipe_by_product(
    State(st): State<AppState>,
    AxumPath(product_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&product_id, "productId")?;
    run_write_api(&st.db, move |conn| {
        let rid: Option<String> = conn
            .query_row(
                "SELECT id FROM recipes WHERE product_id = ?1 AND is_active = 1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = rid else {
            return Err(ApiError::not_found("Recipe not found"));
        };
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM recipe_items WHERE recipe_id = ?1", [&id])?;
        tx.execute("DELETE FROM recipes WHERE id = ?1", [&id])?;
        tx.commit()?;
        Ok(json!({ "success": true, "deleted_id": id }))
    })
    .await
    .map(Json)
}

pub(crate) async fn list_prep_recipes(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let recipes = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, output_target_type, output_target_id, yield_quantity, yield_micro, yield_unit,
                    prep_time_minutes, labor_rate_per_hour, labor_rate_minor, shelf_life_hours, storage_area, notes, created_at, updated_at
             FROM prep_recipes ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let id: String = r.get(0)?;
            let ymicro: i64 = r.get(5)?;
            let yflt: f64 = r.get(4)?;
            let lminor: i64 = r.get(9)?;
            let lflt: f64 = r.get(8)?;
            Ok((
                id.clone(),
                json!({
                    "id": id,
                    "name": r.get::<_, String>(1)?,
                    "output_target_type": r.get::<_, String>(2)?,
                    "output_target_id": r.get::<_, String>(3)?,
                    "yield_quantity": if ymicro > 0 { micro_to_major(ymicro) } else { yflt },
                    "yield_unit": r.get::<_, String>(6)?,
                    "prep_time_minutes": r.get::<_, f64>(7)?,
                    "labor_rate_per_hour": if lminor > 0 { minor_to_major(lminor) } else { lflt },
                    "shelf_life_hours": r.get::<_, i64>(10)?,
                    "storage_area": r.get::<_, String>(11)?,
                    "notes": r.get::<_, Option<String>>(12)?,
                    "created_at": r.get::<_, String>(13)?,
                    "updated_at": r.get::<_, String>(14)?
                }),
            ))
        })?;
        let mut out = Vec::new();
        let mut comp_stmt = conn.prepare(
            "SELECT id, prep_recipe_id, target_type, target_id, component_name, unit, net_quantity, net_quantity_micro, waste_pct, gross_quantity, gross_quantity_micro
             FROM prep_recipe_components WHERE prep_recipe_id = ?1",
        )?;
        let mut log_stmt = conn.prepare(
            "SELECT id, prep_recipe_id, batch_lot_number, batches_multiplier, produced_quantity, total_batch_cost, unit_cost, haccp_batch_id, produced_by, produced_at
             FROM prep_production_logs WHERE prep_recipe_id = ?1 ORDER BY produced_at DESC LIMIT 10",
        )?;
        for r in rows {
            let (id, mut pr) = r?;
            let comps = comp_stmt
                .query_map([&id], |cr| {
                    let nmicro: i64 = cr.get(7)?;
                    let nflt: f64 = cr.get(6)?;
                    let gmicro: i64 = cr.get(10)?;
                    let gflt: f64 = cr.get(9)?;
                    Ok(json!({
                        "id": cr.get::<_, String>(0)?,
                        "prep_recipe_id": cr.get::<_, String>(1)?,
                        "target_type": cr.get::<_, String>(2)?,
                        "target_id": cr.get::<_, String>(3)?,
                        "component_name": cr.get::<_, String>(4)?,
                        "unit": cr.get::<_, String>(5)?,
                        "net_quantity": if nmicro > 0 { micro_to_major(nmicro) } else { nflt },
                        "waste_pct": cr.get::<_, f64>(8)?,
                        "gross_quantity": if gmicro > 0 { micro_to_major(gmicro) } else { gflt }
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let logs = log_stmt
                .query_map([&id], |lr| {
                    Ok(json!({
                        "id": lr.get::<_, String>(0)?,
                        "prep_recipe_id": lr.get::<_, String>(1)?,
                        "batch_lot_number": lr.get::<_, String>(2)?,
                        "batches_multiplier": lr.get::<_, f64>(3)?,
                        "produced_quantity": lr.get::<_, f64>(4)?,
                        "total_batch_cost": lr.get::<_, f64>(5)?,
                        "unit_cost": lr.get::<_, f64>(6)?,
                        "haccp_batch_id": lr.get::<_, Option<String>>(7)?,
                        "produced_by": lr.get::<_, String>(8)?,
                        "produced_at": lr.get::<_, String>(9)?
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(obj) = pr.as_object_mut() {
                obj.insert("components".to_string(), Value::Array(comps));
                obj.insert("recent_logs".to_string(), Value::Array(logs));
            }
            out.push(pr);
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "success": true, "prep_recipes": recipes })))
}

pub(crate) async fn create_prep_recipe(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request body must be a JSON object"))?;
    let name = validate_non_empty_str(
        obj.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let output_target_id = validate_non_empty_str(
        obj.get("output_target_id").and_then(|v| v.as_str()),
        "output_target_id",
        MAX_ID_LEN,
    )?;
    let output_target_type = obj
        .get("output_target_type")
        .and_then(|v| v.as_str())
        .unwrap_or("inventory")
        .to_string();
    let yield_val = obj
        .get("yield_quantity")
        .map(|v| json_f64(v, "yield_quantity"))
        .transpose()?
        .flatten()
        .unwrap_or(1.0);
    let yield_micro = to_micro_pos(yield_val, "yield_quantity")?;
    let yield_unit = obj
        .get("yield_unit")
        .and_then(|v| v.as_str())
        .unwrap_or("kg")
        .trim()
        .to_string();
    let prep_time = obj
        .get("prep_time_minutes")
        .map(|v| json_f64(v, "prep_time_minutes"))
        .transpose()?
        .flatten()
        .unwrap_or(15.0);
    if prep_time < 0.0 {
        return Err(ApiError::unprocessable(
            "prep_time_minutes must be non-negative",
        ));
    }
    let labor_rate = obj
        .get("labor_rate_per_hour")
        .map(|v| json_f64(v, "labor_rate_per_hour"))
        .transpose()?
        .flatten()
        .unwrap_or(60.0);
    let labor_rate_minor = to_minor_non_neg(labor_rate, "labor_rate_per_hour")?;
    let shelf_life = obj
        .get("shelf_life_hours")
        .and_then(|v| v.as_i64())
        .unwrap_or(48)
        .max(1);
    let storage_area = obj
        .get("storage_area")
        .and_then(|v| v.as_str())
        .unwrap_or("Walk-In Chiller")
        .trim()
        .to_string();
    let notes = obj
        .get("notes")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    struct PrepCompInput {
        target_type: String,
        target_id: String,
        component_name: String,
        unit: String,
        net_micro: i64,
        waste_bps: i64,
        gross_micro: i64,
    }
    let mut comps = Vec::new();
    if let Some(arr) = obj.get("components").and_then(|v| v.as_array()) {
        for (idx, c) in arr.iter().enumerate() {
            let co = c.as_object().ok_or_else(|| {
                ApiError::bad_request(format!("components.{idx} must be an object"))
            })?;
            let tt = co
                .get("target_type")
                .and_then(|v| v.as_str())
                .unwrap_or("inventory")
                .to_string();
            let tid = co
                .get("target_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let cname = co
                .get("component_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let unit = co
                .get("unit")
                .and_then(|v| v.as_str())
                .unwrap_or("g")
                .trim()
                .to_string();
            let net_v = co
                .get("net_quantity")
                .map(|v| json_f64(v, &format!("components.{idx}.net_quantity")))
                .transpose()?
                .flatten()
                .unwrap_or(1.0);
            let net_micro = to_micro_pos(net_v, &format!("components.{idx}.net_quantity"))?;
            let waste_v = co
                .get("waste_pct")
                .map(|v| json_f64(v, &format!("components.{idx}.waste_pct")))
                .transpose()?
                .flatten()
                .unwrap_or(0.0);
            let waste_bps =
                to_bps_range(waste_v, &format!("components.{idx}.waste_pct"), 0.0, 99.9)?;
            let gross_micro =
                ((net_micro as f64) / (1.0 - (waste_bps as f64) / 10_000.0)).round() as i64;
            comps.push(PrepCompInput {
                target_type: tt,
                target_id: tid,
                component_name: cname,
                unit,
                net_micro,
                waste_bps,
                gross_micro,
            });
        }
    }

    let created = run_write_api(&st.db, move |conn| {
        let rid = Uuid::new_v4().to_string();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO prep_recipes (id, name, output_target_type, output_target_id, yield_quantity, yield_micro, yield_unit, prep_time_minutes, labor_rate_per_hour, labor_rate_minor, shelf_life_hours, storage_area, notes, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, datetime('now'), datetime('now'))",
            rusqlite::params![
                rid,
                name,
                output_target_type,
                output_target_id,
                micro_to_major(yield_micro),
                yield_micro,
                yield_unit,
                prep_time,
                minor_to_major(labor_rate_minor),
                labor_rate_minor,
                shelf_life,
                storage_area,
                notes
            ],
        )?;
        let mut comp_vals = Vec::new();
        for c in comps {
            let cid = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO prep_recipe_components (id, prep_recipe_id, target_type, target_id, component_name, unit, net_quantity, net_quantity_micro, waste_pct, waste_bps, gross_quantity, gross_quantity_micro)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    cid,
                    rid,
                    c.target_type,
                    c.target_id,
                    c.component_name,
                    c.unit,
                    micro_to_major(c.net_micro),
                    c.net_micro,
                    bps_to_pct(c.waste_bps),
                    c.waste_bps,
                    micro_to_major(c.gross_micro),
                    c.gross_micro
                ],
            )?;
            comp_vals.push(json!({
                "id": cid,
                "prep_recipe_id": rid,
                "target_type": c.target_type,
                "target_id": c.target_id,
                "component_name": c.component_name,
                "unit": c.unit,
                "net_quantity": micro_to_major(c.net_micro),
                "waste_pct": bps_to_pct(c.waste_bps),
                "gross_quantity": micro_to_major(c.gross_micro)
            }));
        }
        tx.commit()?;
        Ok(json!({
            "id": rid,
            "name": name,
            "output_target_type": output_target_type,
            "output_target_id": output_target_id,
            "yield_quantity": micro_to_major(yield_micro),
            "yield_unit": yield_unit,
            "prep_time_minutes": prep_time,
            "labor_rate_per_hour": minor_to_major(labor_rate_minor),
            "shelf_life_hours": shelf_life,
            "storage_area": storage_area,
            "notes": notes,
            "components": comp_vals
        }))
    })
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "prep_recipe": created })),
    ))
}

pub(crate) async fn produce_prep_recipe(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let rid = validate_id_str(&id, "prep recipe id")?;
    let mult_val = body
        .get("batches_multiplier")
        .map(|v| json_f64(v, "batches_multiplier"))
        .transpose()?
        .flatten()
        .unwrap_or(1.0);
    if !mult_val.is_finite() || mult_val <= 0.0 {
        return Err(ApiError::unprocessable(
            "batches_multiplier must be positive",
        ));
    }
    let actor = body
        .get("produced_by")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Chef")
        .to_string();

    let log = run_write_api(&st.db, move |conn| {
        #[allow(clippy::type_complexity)]
        let recipe: Option<(String, String, i64, String, f64, i64, i64, String)> = conn
            .query_row(
                "SELECT name, output_target_id, yield_micro, yield_unit, prep_time_minutes, labor_rate_minor, shelf_life_hours, storage_area
                 FROM prep_recipes WHERE id = ?1",
                [&rid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            rname,
            output_target_id,
            yield_micro,
            _yield_unit,
            prep_mins,
            labor_minor,
            shelf_hours,
            storage_area,
        )) = recipe
        else {
            return Err(ApiError::not_found("Prep recipe not found"));
        };

        let comps: Vec<(String, String, i64, Option<i64>, String)> = {
            let mut stmt = conn.prepare(
                "SELECT target_type, target_id, gross_quantity_micro, custom_unit_cost_minor, unit
                 FROM prep_recipe_components WHERE prep_recipe_id = ?1",
            )?;
            let rows = stmt.query_map([&rid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if comps.is_empty() {
            return Err(ApiError::bad_request("Prep recipe has no components"));
        }

        let tx = conn.transaction()?;
        let lot_number = format!(
            "LOT-{}-{}",
            chrono::Utc::now().format("%Y%m%d"),
            Uuid::new_v4().to_string()[..4].to_uppercase()
        );
        let mut raw_cost_minor_total: f64 = 0.0;

        for (ttype, tid, gross_micro, custom_cost_minor, cunit) in comps {
            let deduct_micro = ((gross_micro as f64) * mult_val).round() as i64;
            let deduct_qty = micro_to_major(deduct_micro);
            let mut unit_cost_minor = custom_cost_minor.unwrap_or(0);

            if ttype == "inventory" {
                if let Some((cur_micro, pm, u)) = tx
                    .query_row(
                        "SELECT quantity_micro, price_minor, unit FROM inventory_items WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
                    )
                    .optional()?
                {
                    unit_cost_minor = pm;
                    let after_micro = (cur_micro - deduct_micro).max(0);
                    tx.execute(
                        "UPDATE inventory_items SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                        rusqlite::params![after_micro, tid],
                    )?;
                    tx.execute(
                        "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
                         VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, ?10, 'prep_batch', ?11, ?12)",
                        rusqlite::params![
                            Uuid::new_v4().to_string(),
                            tid,
                            -deduct_qty,
                            micro_to_major(cur_micro),
                            micro_to_major(after_micro),
                            -deduct_micro,
                            cur_micro,
                            after_micro,
                            u,
                            format!("Prep Batch: {lot_number} ({rname})"),
                            rid,
                            actor
                        ],
                    )?;
                }
            } else if ttype == "supply"
                && let Some((cur_micro, pm, u)) = tx
                    .query_row(
                        "SELECT quantity_micro, price_minor, base_unit FROM supplies WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
                    )
                    .optional()?
            {
                unit_cost_minor = pm;
                let after_micro = (cur_micro - deduct_micro).max(0);
                tx.execute(
                    "UPDATE supplies SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                    rusqlite::params![after_micro, tid],
                )?;
                tx.execute(
                    "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
                     VALUES (?1, 'supply', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, ?10, 'prep_batch', ?11, ?12)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        tid,
                        -deduct_qty,
                        micro_to_major(cur_micro),
                        micro_to_major(after_micro),
                        -deduct_micro,
                        cur_micro,
                        after_micro,
                        u,
                        format!("Prep Batch: {lot_number} ({rname})"),
                        rid,
                        actor
                    ],
                )?;
            } else {
                let _ = cunit;
            }
            raw_cost_minor_total += deduct_qty * (unit_cost_minor as f64);
        }

        let labor_cost_minor = ((prep_mins / 60.0) * (labor_minor as f64) * mult_val).round();
        let total_batch_cost_minor = (raw_cost_minor_total + labor_cost_minor).round() as i64;
        let produced_micro = ((yield_micro as f64) * mult_val).round().max(1.0) as i64;
        let produced_qty = micro_to_major(produced_micro);
        let unit_cost_minor = ((total_batch_cost_minor as f64) / produced_qty).round() as i64;

        if let Some((prev_micro, prev_pm, u)) = tx
            .query_row(
                "SELECT quantity_micro, price_minor, unit FROM inventory_items WHERE id = ?1",
                [&output_target_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?
        {
            let new_micro = prev_micro + produced_micro;
            let new_pm = if new_micro > 0 {
                let total_val = (micro_to_major(prev_micro) * prev_pm as f64)
                    + (produced_qty * unit_cost_minor as f64);
                (total_val / micro_to_major(new_micro)).round() as i64
            } else {
                unit_cost_minor
            };
            tx.execute(
                "UPDATE inventory_items SET quantity_micro = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                rusqlite::params![new_micro, new_pm, output_target_id],
            )?;
            let _ = u;
        } else if let Some((prev_micro, prev_pm)) = tx
            .query_row(
                "SELECT quantity_micro, price_minor FROM supplies WHERE id = ?1",
                [&output_target_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
        {
            let new_micro = prev_micro + produced_micro;
            let new_pm = if new_micro > 0 {
                let total_val = (micro_to_major(prev_micro) * prev_pm as f64)
                    + (produced_qty * unit_cost_minor as f64);
                (total_val / micro_to_major(new_micro)).round() as i64
            } else {
                unit_cost_minor
            };
            tx.execute(
                "UPDATE supplies SET quantity_micro = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                rusqlite::params![new_micro, new_pm, output_target_id],
            )?;
        }

        let haccp_id = Uuid::new_v4().to_string();
        let expires_at = (chrono::Utc::now() + chrono::Duration::hours(shelf_hours)).to_rfc3339();
        tx.execute(
            "INSERT INTO haccp_batches (id, batch_code, expiry_date, quantity, item_name, lot_number, storage_area, prepared_at, expires_at, status, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?2, ?6, datetime('now'), ?3, 'active', ?7)",
            rusqlite::params![haccp_id, lot_number, expires_at, produced_qty, rname, storage_area, actor],
        )?;

        let log_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO prep_production_logs (id, prep_recipe_id, batch_lot_number, batches_multiplier, multiplier_micro, produced_quantity, produced_micro, total_batch_cost, total_batch_cost_minor, unit_cost, unit_cost_minor, haccp_batch_id, produced_by, produced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, datetime('now'))",
            rusqlite::params![
                log_id,
                rid,
                lot_number,
                mult_val,
                (mult_val * MICRO_SCALE).round() as i64,
                produced_qty,
                produced_micro,
                minor_to_major(total_batch_cost_minor),
                total_batch_cost_minor,
                minor_to_major(unit_cost_minor),
                unit_cost_minor,
                haccp_id,
                actor
            ],
        )?;
        tx.commit()?;

        Ok(json!({
            "id": log_id,
            "prep_recipe_id": rid,
            "recipe_name": rname,
            "batch_lot_number": lot_number,
            "batches_multiplier": mult_val,
            "produced_quantity": produced_qty,
            "total_batch_cost": minor_to_major(total_batch_cost_minor),
            "unit_cost": minor_to_major(unit_cost_minor),
            "haccp_batch_id": haccp_id,
            "expires_at": expires_at,
            "produced_by": actor
        }))
    })
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "production_log": log })),
    ))
}
