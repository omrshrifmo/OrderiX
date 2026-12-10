#![allow(
    clippy::type_complexity,
    clippy::collapsible_if,
    clippy::useless_borrows_in_formatting
)]

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post, put};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::collections::HashMap;
use uuid::Uuid;

use crate::bom::{generate_draft_pos_for_low_stock, list_low_stock_alerts};
use crate::finance_math::{
    compute_bom_expected_profit, compute_bom_gross_quantity, compute_weighted_avg_cost, round2,
};
use crate::routes_catalog::{
    ApiError, bps_to_pct, create_prep_recipe, json_bool, json_f64, list_prep_recipes,
    micro_to_major, minor_to_major, produce_prep_recipe, run_read_api, run_write_api, to_bps_range,
    to_micro_non_neg, to_micro_pos, to_minor_non_neg, validate_id_str, validate_non_empty_str,
};
use crate::server::AppState;

const MAX_NAME_LEN: usize = 200;
const MAX_NOTES_LEN: usize = 2000;

pub fn build_inventory_router() -> Router<AppState> {
    Router::new()
        // Supplies CRUD & movements
        .route("/api/supplies", get(list_supplies).post(create_supply))
        .route("/api/supplies/movements", get(list_all_supply_movements))
        .route(
            "/api/supplies/{id}",
            get(get_supply).put(update_supply).delete(delete_supply),
        )
        .route(
            "/api/supplies/{id}/movements",
            get(list_supply_movements).post(record_supply_movement),
        )
        // Inventory CRUD, movements, warnings, waste (queries inventory_items, NOT supplies)
        .route(
            "/api/inventory",
            get(list_inventory_items).post(create_inventory_item),
        )
        .route(
            "/api/inventory/items",
            get(list_inventory_items).post(create_inventory_item),
        )
        .route(
            "/api/inventory/items/{id}",
            get(get_inventory_item)
                .put(update_inventory_item)
                .delete(delete_inventory_item),
        )
        .route(
            "/api/inventory/items/{id}/adjust",
            post(adjust_inventory_item),
        )
        .route("/api/inventory/movements", get(list_inventory_movements))
        .route("/api/inventory/stock-logs", get(list_inventory_stock_logs))
        .route("/api/inventory/warnings", get(list_inventory_warnings))
        .route(
            "/api/inventory/waste",
            get(list_waste_logs).post(create_waste_log),
        )
        .route(
            "/api/inventory/waste-logs",
            get(list_waste_logs).post(create_waste_log),
        )
        // BOM & Costing
        .route("/api/bom", get(get_bom_overview))
        .route("/api/bom-costing/products", get(list_bom_products))
        .route(
            "/api/bom-costing/product/{id}",
            get(get_bom_product).put(update_bom_product),
        )
        .route(
            "/api/bom-costing/prep-recipes",
            get(list_prep_recipes).post(create_prep_recipe),
        )
        .route(
            "/api/bom-costing/prep-recipes/{id}/produce",
            post(produce_prep_recipe),
        )
        .route(
            "/api/bom/expected-usage-and-profit",
            get(get_bom_expected_usage_and_profit),
        )
        .route(
            "/api/bom-costing/expected-usage-and-profit",
            get(get_bom_expected_usage_and_profit),
        )
        // Stocktakes
        .route(
            "/api/stocktakes",
            get(list_stocktakes).post(create_stocktake),
        )
        .route(
            "/api/stocktakes/sessions",
            get(list_stocktakes).post(create_stocktake),
        )
        .route("/api/stocktakes/warnings", get(list_stocktake_warnings))
        .route("/api/stocktakes/reconcile", post(reconcile_stocktake_body))
        .route("/api/stocktakes/{id}", get(get_stocktake))
        .route("/api/stocktakes/sessions/{id}", get(get_stocktake))
        .route("/api/stocktakes/{id}/items", put(update_stocktake_items))
        .route(
            "/api/stocktakes/sessions/{id}/items",
            put(update_stocktake_items),
        )
        .route("/api/stocktakes/{id}/finalize", post(finalize_stocktake))
        .route(
            "/api/stocktakes/sessions/{id}/reconcile",
            post(finalize_stocktake),
        )
        // Purchasing
        .route(
            "/api/purchasing/suppliers",
            get(list_suppliers).post(create_supplier),
        )
        .route(
            "/api/purchasing/suppliers/{id}",
            put(update_supplier).delete(delete_supplier),
        )
        .route("/api/purchasing/suppliers/{id}/pay", post(pay_supplier))
        .route(
            "/api/purchasing/suppliers/{id}/credit-note",
            post(create_supplier_credit_note),
        )
        .route(
            "/api/purchasing/suppliers/{id}/statement",
            get(get_supplier_statement),
        )
        .route(
            "/api/purchasing/suppliers/{id}/ledger",
            get(get_supplier_statement),
        )
        .route(
            "/api/purchasing/credit-notes",
            get(list_credit_notes).post(create_credit_note_top),
        )
        .route(
            "/api/purchasing/purchase-orders",
            get(list_purchase_orders).post(create_purchase_order),
        )
        .route(
            "/api/purchasing/purchase-orders/auto-restock-low",
            post(auto_restock_low),
        )
        .route(
            "/api/purchasing/purchase-orders/{id}",
            get(get_purchase_order),
        )
        .route(
            "/api/purchasing/purchase-orders/{id}/receive",
            post(receive_purchase_order_handler),
        )
        .route(
            "/api/purchasing/orders/{id}/payments",
            post(record_po_payment),
        )
        .route(
            "/api/purchasing/purchase-orders/{id}/payments",
            post(record_po_payment),
        )
        // HACCP
        .route(
            "/api/haccp/tasks",
            get(list_haccp_tasks).post(create_haccp_task),
        )
        .route(
            "/api/haccp/logs",
            get(list_haccp_logs).post(create_haccp_log),
        )
        .route("/api/haccp/logs/{id}/verify", post(verify_haccp_log))
        .route("/api/haccp/report", get(get_haccp_report))
        .route(
            "/api/haccp/ccp-logs",
            get(list_haccp_ccp_logs).post(create_haccp_ccp_log),
        )
        .route(
            "/api/haccp/checklists",
            get(list_haccp_checklists).post(create_haccp_checklist),
        )
        .route(
            "/api/haccp/checklists/{id}/toggle",
            post(toggle_haccp_checklist),
        )
        .route(
            "/api/haccp/batches",
            get(list_haccp_batches).post(create_haccp_batch),
        )
        .route("/api/haccp/batches/{id}/discard", post(discard_haccp_batch))
        .route(
            "/api/haccp/templates",
            get(list_haccp_templates).post(create_haccp_template),
        )
        .route(
            "/api/haccp/runs",
            get(list_haccp_runs).post(create_haccp_run),
        )
        .route("/api/haccp/runs/{id}/review", post(review_haccp_run))
        .route(
            "/api/haccp/equipment",
            get(list_haccp_equipment).post(create_haccp_equipment),
        )
        .route("/api/haccp/alerts", get(list_haccp_alerts))
}

fn opt_non_empty(
    v: Option<&Value>,
    max_len: usize,
    field: &str,
) -> Result<Option<String>, ApiError> {
    match v.and_then(|val| val.as_str()) {
        None => Ok(None),
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.len() > max_len {
                Err(ApiError::unprocessable(format!(
                    "{field} exceeds maximum length of {max_len} characters"
                )))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
    }
}

fn parse_optional_f64(body: &Value, keys: &[&str], field: &str) -> Result<Option<f64>, ApiError> {
    for key in keys {
        if let Some(val) = body.get(*key) {
            return json_f64(val, field);
        }
    }
    Ok(None)
}

fn format_supply_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let base_unit: String = row.get(2)?;
    let qty_micro: i64 = row.get(3)?;
    let price_minor: i64 = row.get(4)?;
    let low_micro: i64 = row.get(5)?;
    let critical_level: f64 = row.get(6)?;
    let min_par_micro: i64 = row.get(7)?;
    let max_par_micro: i64 = row.get(8)?;
    let last_counted_micro: Option<i64> = row.get(9)?;
    let last_counted_at: Option<String> = row.get(10)?;
    let supplier_id: Option<String> = row.get(11)?;
    let is_active: i64 = row.get(12)?;
    let created_at: Option<String> = row.get(13)?;
    let updated_at: Option<String> = row.get(14)?;

    let qty = micro_to_major(qty_micro);
    let cost = round2(minor_to_major(price_minor));
    let low = micro_to_major(low_micro);

    Ok(json!({
        "id": id,
        "name": name,
        "base_unit": base_unit,
        "unit": base_unit,
        "quantity": qty,
        "current_stock": qty,
        "quantity_micro": qty_micro,
        "unit_cost": cost,
        "cost_price": cost,
        "price_minor": price_minor,
        "low_stock_threshold": low,
        "min_stock_level": low,
        "critical_level": critical_level,
        "min_par_level": micro_to_major(min_par_micro),
        "max_par_level": micro_to_major(max_par_micro),
        "last_counted_qty": last_counted_micro.map(micro_to_major),
        "last_counted_at": last_counted_at,
        "supplier_id": supplier_id,
        "is_active": is_active != 0,
        "created_at": created_at,
        "updated_at": updated_at
    }))
}

// ============================================================================
// Supplies CRUD & Movements
// ============================================================================

async fn list_supplies(
    State(st): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let search = params
        .get("search")
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let include_inactive = params
        .get("includeInactive")
        .map(|s| s == "true" || s == "1")
        .unwrap_or(false);

    let items = run_read_api(&st.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, base_unit, quantity_micro, price_minor,
                    low_stock_threshold_micro, critical_level, min_par_micro, max_par_micro,
                    last_counted_micro, last_counted_at, supplier_id, is_active, created_at, updated_at
             FROM supplies
             WHERE deleted_at IS NULL
             ORDER BY name ASC",
        )?;
        let rows = stmt
            .query_map([], format_supply_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let filtered: Vec<Value> = rows
            .into_iter()
            .filter(|v| {
                let active_ok = include_inactive
                    || v.get("is_active").and_then(|a| a.as_bool()).unwrap_or(true);
                let search_ok = search.is_empty()
                    || v.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&search);
                active_ok && search_ok
            })
            .collect();
        Ok(filtered)
    })
    .await?;

    Ok(Json(json!({ "supplies": items, "items": items })))
}

async fn get_supply(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supply id")?;
    let supply = run_read_api(&st.db, move |conn| {
        conn.query_row(
            "SELECT id, name, base_unit, quantity_micro, price_minor,
                    low_stock_threshold_micro, critical_level, min_par_micro, max_par_micro,
                    last_counted_micro, last_counted_at, supplier_id, is_active, created_at, updated_at
             FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
            [&sid],
            format_supply_row,
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Supply not found"))
    })
    .await?;
    Ok(Json(supply))
}

async fn create_supply(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = validate_non_empty_str(
        body.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let base_unit = body
        .get("base_unit")
        .or_else(|| body.get("unit"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("g")
        .to_string();
    let qty_micro = match parse_optional_f64(&body, &["current_stock", "quantity"], "quantity")? {
        Some(q) => to_micro_non_neg(q, "quantity")?,
        None => 0,
    };
    let price_minor =
        match parse_optional_f64(&body, &["unit_cost", "cost_price", "price"], "unit_cost")? {
            Some(c) => to_minor_non_neg(c, "unit_cost")?,
            None => 0,
        };
    let low_micro = match parse_optional_f64(
        &body,
        &["low_stock_threshold", "min_stock_level", "reorder_level"],
        "low_stock_threshold",
    )? {
        Some(v) => to_micro_non_neg(v, "low_stock_threshold")?,
        None => 0,
    };
    let critical_level = parse_optional_f64(&body, &["critical_level"], "critical_level")?
        .map(|v| to_micro_non_neg(v, "critical_level").map(micro_to_major))
        .transpose()?
        .unwrap_or(0.0);
    let min_par_micro = match parse_optional_f64(&body, &["min_par_level"], "min_par_level")? {
        Some(v) => to_micro_non_neg(v, "min_par_level")?,
        None => 0,
    };
    let max_par_micro = match parse_optional_f64(&body, &["max_par_level"], "max_par_level")? {
        Some(v) => to_micro_non_neg(v, "max_par_level")?,
        None => 0,
    };
    let supplier_id = opt_non_empty(body.get("supplier_id"), 128, "supplier_id")?;
    let is_active = if json_bool(body.get("is_active"), true) {
        1i64
    } else {
        0i64
    };

    let created = run_write_api(&st.db, move |conn| {
        if let Some(ref sup_id) = supplier_id {
            let exists: Option<String> = conn
                .query_row("SELECT id FROM suppliers WHERE id = ?1", [sup_id], |r| r.get(0))
                .optional()?;
            if exists.is_none() {
                return Err(ApiError::unprocessable("Referenced supplier_id does not exist"));
            }
        }
        let sid = Uuid::new_v4().to_string();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO supplies (
                id, name, base_unit, quantity_micro, price_minor,
                low_stock_threshold, low_stock_threshold_micro, critical_level,
                min_par_level, min_par_micro, max_par_level, max_par_micro,
                supplier_id, is_active, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, datetime('now'), datetime('now'))",
            rusqlite::params![
                sid,
                name,
                base_unit,
                qty_micro,
                price_minor,
                micro_to_major(low_micro),
                low_micro,
                critical_level,
                micro_to_major(min_par_micro),
                min_par_micro,
                micro_to_major(max_par_micro),
                max_par_micro,
                supplier_id,
                is_active,
            ],
        )?;
        if qty_micro > 0 {
            let qty_major = micro_to_major(qty_micro);
            tx.execute(
                "INSERT INTO supply_movements (supply_id, quantity_delta, delta_micro, movement_type, unit, stock_after, stock_after_micro, reason, actor_user_id)
                 VALUES (?1, ?2, ?3, 'initial', ?4, ?2, ?3, 'Initial stock', 'system')",
                rusqlite::params![sid, qty_major, qty_micro, base_unit],
            )?;
            tx.execute(
                "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, actor_user_id)
                 VALUES (?1, 'supply', ?2, ?3, 0.0, ?3, ?3, ?3, ?4, 0, ?4, ?5, 'Initial stock', 'initial', 'system')",
                rusqlite::params![Uuid::new_v4().to_string(), sid, qty_major, qty_micro, base_unit],
            )?;
        }
        let row = tx.query_row(
            "SELECT id, name, base_unit, quantity_micro, price_minor,
                    low_stock_threshold_micro, critical_level, min_par_micro, max_par_micro,
                    last_counted_micro, last_counted_at, supplier_id, is_active, created_at, updated_at
             FROM supplies WHERE id = ?1",
            [&sid],
            format_supply_row,
        )?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_supply(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supply id")?;
    let name_opt = if body.get("name").is_some() {
        Some(validate_non_empty_str(
            body.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?)
    } else {
        None
    };
    let unit_opt = opt_non_empty(
        body.get("base_unit").or_else(|| body.get("unit")),
        40,
        "base_unit",
    )?;
    let qty_opt = parse_optional_f64(&body, &["current_stock", "quantity"], "quantity")?
        .map(|v| to_micro_non_neg(v, "quantity"))
        .transpose()?;
    let cost_opt = parse_optional_f64(&body, &["unit_cost", "cost_price", "price"], "unit_cost")?
        .map(|v| to_minor_non_neg(v, "unit_cost"))
        .transpose()?;
    let low_opt = parse_optional_f64(
        &body,
        &["low_stock_threshold", "min_stock_level", "reorder_level"],
        "low_stock_threshold",
    )?
    .map(|v| to_micro_non_neg(v, "low_stock_threshold"))
    .transpose()?;
    let min_par_opt = parse_optional_f64(&body, &["min_par_level"], "min_par_level")?
        .map(|v| to_micro_non_neg(v, "min_par_level"))
        .transpose()?;
    let max_par_opt = parse_optional_f64(&body, &["max_par_level"], "max_par_level")?
        .map(|v| to_micro_non_neg(v, "max_par_level"))
        .transpose()?;
    let supplier_opt = if body.get("supplier_id").is_some() {
        Some(opt_non_empty(body.get("supplier_id"), 128, "supplier_id")?)
    } else {
        None
    };
    let active_opt = body
        .get("is_active")
        .map(|v| if json_bool(Some(v), true) { 1i64 } else { 0i64 });

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<(String, String, i64, i64, i64, i64, i64, Option<String>, i64)> = conn
            .query_row(
                "SELECT name, base_unit, quantity_micro, price_minor, low_stock_threshold_micro, min_par_micro, max_par_micro, supplier_id, is_active
                 FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
                [&sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )
            .optional()?;
        let Some((c_name, c_unit, c_qty, c_cost, c_low, c_min_par, c_max_par, c_sup, c_act)) = cur else {
            return Err(ApiError::not_found("Supply not found"));
        };
        let n_name = name_opt.unwrap_or(c_name);
        let n_unit = unit_opt.unwrap_or(c_unit);
        let n_qty = qty_opt.unwrap_or(c_qty);
        let n_cost = cost_opt.unwrap_or(c_cost);
        let n_low = low_opt.unwrap_or(c_low);
        let n_min_par = min_par_opt.unwrap_or(c_min_par);
        let n_max_par = max_par_opt.unwrap_or(c_max_par);
        let n_sup = supplier_opt.unwrap_or(c_sup);
        let n_act = active_opt.unwrap_or(c_act);

        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE supplies
             SET name = ?1, base_unit = ?2, quantity_micro = ?3, price_minor = ?4,
                 low_stock_threshold = ?5, low_stock_threshold_micro = ?6,
                 min_par_level = ?7, min_par_micro = ?8,
                 max_par_level = ?9, max_par_micro = ?10,
                 supplier_id = ?11, is_active = ?12, updated_at = datetime('now')
             WHERE id = ?13",
            rusqlite::params![
                n_name,
                n_unit,
                n_qty,
                n_cost,
                micro_to_major(n_low),
                n_low,
                micro_to_major(n_min_par),
                n_min_par,
                micro_to_major(n_max_par),
                n_max_par,
                n_sup,
                n_act,
                sid,
            ],
        )?;
        if n_qty != c_qty {
            let delta_micro = n_qty - c_qty;
            tx.execute(
                "INSERT INTO supply_movements (supply_id, quantity_delta, delta_micro, movement_type, unit, stock_after, stock_after_micro, reason, actor_user_id)
                 VALUES (?1, ?2, ?3, 'adjustment', ?4, ?5, ?6, 'Manual supply edit', 'system')",
                rusqlite::params![sid, micro_to_major(delta_micro), delta_micro, n_unit, micro_to_major(n_qty), n_qty],
            )?;
        }
        let row = tx.query_row(
            "SELECT id, name, base_unit, quantity_micro, price_minor,
                    low_stock_threshold_micro, critical_level, min_par_micro, max_par_micro,
                    last_counted_micro, last_counted_at, supplier_id, is_active, created_at, updated_at
             FROM supplies WHERE id = ?1",
            [&sid],
            format_supply_row,
        )?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok(Json(updated))
}

async fn delete_supply(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supply id")?;
    run_write_api(&st.db, move |conn| {
        let changed = conn.execute(
            "UPDATE supplies SET deleted_at = datetime('now'), is_active = 0, updated_at = datetime('now')
             WHERE id = ?1 AND deleted_at IS NULL",
            [&sid],
        )?;
        if changed == 0 {
            return Err(ApiError::not_found("Supply not found"));
        }
        Ok(json!({ "deleted": true, "id": sid }))
    })
    .await
    .map(Json)
}

async fn list_supply_movements(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supply id")?;
    let rows = run_read_api(&st.db, move |conn| {
        let exists: Option<String> = conn
            .query_row("SELECT id FROM supplies WHERE id = ?1 AND deleted_at IS NULL", [&sid], |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found("Supply not found"));
        }
        let mut stmt = conn.prepare(
            "SELECT id, supply_id, delta_micro, movement_type, unit, stock_after_micro, reason, actor_user_id, reference_type, reference_id, created_at
             FROM supply_movements WHERE supply_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([&sid], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "supply_id": r.get::<_, String>(1)?,
                    "quantity_delta": micro_to_major(r.get::<_, i64>(2)?),
                    "delta_micro": r.get::<_, i64>(2)?,
                    "movement_type": r.get::<_, String>(3)?,
                    "unit": r.get::<_, String>(4)?,
                    "stock_after": micro_to_major(r.get::<_, i64>(5)?),
                    "reason": r.get::<_, Option<String>>(6)?,
                    "actor_user_id": r.get::<_, String>(7)?,
                    "reference_type": r.get::<_, Option<String>>(8)?,
                    "reference_id": r.get::<_, Option<String>>(9)?,
                    "created_at": r.get::<_, String>(10)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "movements": rows })))
}

async fn list_all_supply_movements(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let rows = run_read_api(&st.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.supply_id, COALESCE(s.name, ''), m.delta_micro, m.movement_type, m.unit, m.stock_after_micro, m.reason, m.actor_user_id, m.reference_type, m.reference_id, m.created_at
             FROM supply_movements m
             LEFT JOIN supplies s ON s.id = m.supply_id
             ORDER BY m.created_at DESC, m.id DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "supply_id": r.get::<_, String>(1)?,
                    "supply_name": r.get::<_, String>(2)?,
                    "quantity_delta": micro_to_major(r.get::<_, i64>(3)?),
                    "movement_type": r.get::<_, String>(4)?,
                    "unit": r.get::<_, String>(5)?,
                    "stock_after": micro_to_major(r.get::<_, i64>(6)?),
                    "reason": r.get::<_, Option<String>>(7)?,
                    "actor_user_id": r.get::<_, String>(8)?,
                    "reference_type": r.get::<_, Option<String>>(9)?,
                    "reference_id": r.get::<_, Option<String>>(10)?,
                    "created_at": r.get::<_, String>(11)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "movements": rows })))
}

async fn record_supply_movement(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let sid = validate_id_str(&id, "supply id")?;
    let mtype = body
        .get("movement_type")
        .or_else(|| body.get("type"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_else(|| "adjustment".to_string());
    if !matches!(
        mtype.as_str(),
        "adjustment" | "restock" | "purchase" | "usage" | "waste" | "set"
    ) {
        return Err(ApiError::unprocessable("Unsupported supply movement_type"));
    }
    let raw_qty = parse_optional_f64(&body, &["quantity_delta", "quantity", "delta"], "quantity")?
        .ok_or_else(|| ApiError::bad_request("quantity or quantity_delta is required"))?;
    if !raw_qty.is_finite() {
        return Err(ApiError::unprocessable("quantity must be finite"));
    }
    if matches!(mtype.as_str(), "restock" | "purchase" | "usage" | "waste") && raw_qty <= 0.0 {
        return Err(ApiError::unprocessable(
            "quantity must be positive for restock, purchase, usage, or waste",
        ));
    }
    if mtype == "set" && raw_qty < 0.0 {
        return Err(ApiError::unprocessable(
            "target quantity cannot be negative",
        ));
    }
    let reason = opt_non_empty(
        body.get("reason").or_else(|| body.get("notes")),
        MAX_NOTES_LEN,
        "reason",
    )?;
    let actor = opt_non_empty(body.get("actor_user_id"), 128, "actor_user_id")?
        .unwrap_or_else(|| "system".to_string());

    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let cur: Option<(i64, String, String, i64)> = tx
            .query_row(
                "SELECT quantity_micro, base_unit, name, price_minor FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
                [&sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((prev_micro, unit, sname, price_minor)) = cur else {
            return Err(ApiError::not_found("Supply not found"));
        };
        let qty_micro_abs = (raw_qty * 1_000_000.0).round() as i64;
        let (delta_micro, after_micro) = match mtype.as_str() {
            "restock" | "purchase" => (qty_micro_abs, prev_micro + qty_micro_abs),
            "usage" | "waste" => {
                if qty_micro_abs > prev_micro {
                    return Err(ApiError::unprocessable(
                        "Insufficient supply stock for deduction",
                    ));
                }
                (-qty_micro_abs, prev_micro - qty_micro_abs)
            }
            "set" => (qty_micro_abs - prev_micro, qty_micro_abs),
            _ => {
                let next = prev_micro + qty_micro_abs;
                if next < 0 {
                    return Err(ApiError::unprocessable("Supply stock cannot go negative"));
                }
                (qty_micro_abs, next)
            }
        };

        tx.execute(
            "UPDATE supplies SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![after_micro, sid],
        )?;
        tx.execute(
            "INSERT INTO supply_movements (supply_id, quantity_delta, delta_micro, movement_type, unit, stock_after, stock_after_micro, reason, actor_user_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                sid,
                micro_to_major(delta_micro),
                delta_micro,
                mtype,
                unit,
                micro_to_major(after_micro),
                after_micro,
                reason,
                actor
            ],
        )?;
        let mov_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
             VALUES (?1, 'supply', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                sid,
                micro_to_major(delta_micro),
                micro_to_major(prev_micro),
                micro_to_major(after_micro),
                delta_micro,
                prev_micro,
                after_micro,
                unit,
                reason.clone().unwrap_or_else(|| format!("Supply {mtype}")),
                mtype,
                mov_id.to_string(),
                actor
            ],
        )?;
        if mtype == "waste" {
            let cost_major = round2((micro_to_major(delta_micro.abs()) * (price_minor as f64)) / 100.0);
            tx.execute(
                "INSERT INTO waste_logs (id, waste_type, source_type, source_id, item_name, quantity, unit, total_cost, reason, logged_by)
                 VALUES (?1, 'supply_waste', 'supply', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    sid,
                    sname,
                    micro_to_major(delta_micro.abs()),
                    unit,
                    cost_major,
                    reason,
                    actor
                ],
            )?;
        }
        tx.commit()?;
        Ok(json!({
            "id": mov_id,
            "supply_id": sid,
            "movement_type": mtype,
            "quantity_delta": micro_to_major(delta_micro),
            "stock_after": micro_to_major(after_micro),
            "unit": unit
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(json!(res))))
}

// ============================================================================
// Inventory Items, Movements, Warnings, Waste
// ============================================================================

fn format_inventory_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let sku: Option<String> = row.get(2)?;
    let category: Option<String> = row.get(3)?;
    let unit: String = row.get(4)?;
    let qty_micro: i64 = row.get(5)?;
    let price_minor: i64 = row.get(6)?;
    let reorder_level: f64 = row.get(7)?;
    let critical_level: f64 = row.get(8)?;
    let min_par_level: f64 = row.get(9)?;
    let max_par_level: f64 = row.get(10)?;
    let last_counted_micro: Option<i64> = row.get(11)?;
    let last_counted_at: Option<String> = row.get(12)?;
    let supplier_id: Option<String> = row.get(13)?;
    let supplier_name: Option<String> = row.get(14)?;
    let is_active: i64 = row.get(15)?;
    let created_at: Option<String> = row.get(16)?;
    let updated_at: Option<String> = row.get(17)?;

    let qty = micro_to_major(qty_micro);
    let unit_cost = round2(minor_to_major(price_minor));

    Ok(json!({
        "id": id,
        "name": name,
        "sku": sku,
        "category": category.unwrap_or_else(|| "ingredient".to_string()),
        "unit": unit,
        "quantity": qty,
        "current_stock": qty,
        "quantity_micro": qty_micro,
        "unit_cost": unit_cost,
        "cost_price": unit_cost,
        "price_minor": price_minor,
        "reorder_level": reorder_level,
        "min_stock_level": reorder_level,
        "critical_level": critical_level,
        "min_par_level": min_par_level,
        "max_par_level": max_par_level,
        "last_counted_qty": last_counted_micro.map(micro_to_major),
        "last_counted_at": last_counted_at,
        "supplier_id": supplier_id,
        "supplier_name": supplier_name,
        "is_active": is_active != 0,
        "is_low_stock": qty <= reorder_level && reorder_level > 0.0,
        "created_at": created_at,
        "updated_at": updated_at
    }))
}

async fn list_inventory_items(
    State(st): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let search = params
        .get("search")
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let category = params
        .get("category")
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let low_only = params
        .get("lowStockOnly")
        .map(|s| s == "true" || s == "1")
        .unwrap_or(false);

    let items = run_read_api(&st.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT i.id, i.name, i.sku, i.category, i.unit, i.quantity_micro, i.price_minor,
                    i.reorder_level, i.critical_level, i.min_par_level, i.max_par_level,
                    i.last_counted_micro, i.last_counted_at, i.supplier_id, s.name,
                    i.is_active, i.created_at, i.updated_at
             FROM inventory_items i
             LEFT JOIN suppliers s ON s.id = i.supplier_id
             WHERE i.is_active = 1
             ORDER BY i.name ASC",
        )?;
        let rows = stmt
            .query_map([], format_inventory_item_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let filtered: Vec<Value> = rows
            .into_iter()
            .filter(|v| {
                let name_ok = search.is_empty()
                    || v.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&search)
                    || v.get("sku")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&search);
                let cat_ok = category.is_empty()
                    || v.get("category")
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_lowercase()
                        == category;
                let low_ok = !low_only
                    || v.get("is_low_stock")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);
                name_ok && cat_ok && low_ok
            })
            .collect();
        Ok(filtered)
    })
    .await?;

    let low_count = items
        .iter()
        .filter(|v| {
            v.get("is_low_stock")
                .and_then(|b| b.as_bool())
                .unwrap_or(false)
        })
        .count();
    let total = items.len();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "low_stock_count": low_count
    })))
}

async fn get_inventory_item(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let iid = validate_id_str(&id, "inventory item id")?;
    let item = run_read_api(&st.db, move |conn| {
        conn.query_row(
            "SELECT i.id, i.name, i.sku, i.category, i.unit, i.quantity_micro, i.price_minor,
                    i.reorder_level, i.critical_level, i.min_par_level, i.max_par_level,
                    i.last_counted_micro, i.last_counted_at, i.supplier_id, s.name,
                    i.is_active, i.created_at, i.updated_at
             FROM inventory_items i
             LEFT JOIN suppliers s ON s.id = i.supplier_id
             WHERE i.id = ?1 AND i.is_active = 1",
            [&iid],
            format_inventory_item_row,
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Inventory item not found"))
    })
    .await?;
    Ok(Json(item))
}

async fn create_inventory_item(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = validate_non_empty_str(
        body.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let sku = opt_non_empty(body.get("sku"), 64, "sku")?;
    let category = opt_non_empty(body.get("category"), 80, "category")?
        .unwrap_or_else(|| "ingredient".to_string());
    let unit = opt_non_empty(body.get("unit"), 40, "unit")?.unwrap_or_else(|| "g".to_string());
    let qty_micro = match parse_optional_f64(&body, &["quantity", "current_stock"], "quantity")? {
        Some(v) => to_micro_non_neg(v, "quantity")?,
        None => 0,
    };
    let price_minor =
        match parse_optional_f64(&body, &["unit_cost", "cost_price", "price"], "unit_cost")? {
            Some(v) => to_minor_non_neg(v, "unit_cost")?,
            None => 0,
        };
    let reorder_micro = match parse_optional_f64(
        &body,
        &["reorder_level", "min_stock_level"],
        "reorder_level",
    )? {
        Some(v) => to_micro_non_neg(v, "reorder_level")?,
        None => 0,
    };
    let critical_micro = match parse_optional_f64(&body, &["critical_level"], "critical_level")? {
        Some(v) => to_micro_non_neg(v, "critical_level")?,
        None => 0,
    };
    let min_par = parse_optional_f64(&body, &["min_par_level"], "min_par_level")?
        .map(|v| to_micro_non_neg(v, "min_par_level").map(micro_to_major))
        .transpose()?
        .unwrap_or(0.0);
    let max_par = parse_optional_f64(&body, &["max_par_level"], "max_par_level")?
        .map(|v| to_micro_non_neg(v, "max_par_level").map(micro_to_major))
        .transpose()?
        .unwrap_or(0.0);
    let supplier_id = opt_non_empty(body.get("supplier_id"), 128, "supplier_id")?;

    let item = run_write_api(&st.db, move |conn| {
        if let Some(ref sup_id) = supplier_id {
            let exists: Option<String> = conn
                .query_row("SELECT id FROM suppliers WHERE id = ?1", [sup_id], |r| r.get(0))
                .optional()?;
            if exists.is_none() {
                return Err(ApiError::unprocessable("Referenced supplier_id does not exist"));
            }
        }
        let iid = Uuid::new_v4().to_string();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO inventory_items (
                id, name, sku, category, unit, quantity_micro, price_minor,
                reorder_level, reorder_level_micro, critical_level, critical_level_micro,
                min_par_level, max_par_level, supplier_id, is_active, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1, datetime('now'), datetime('now'))",
            rusqlite::params![
                iid,
                name,
                sku,
                category,
                unit,
                qty_micro,
                price_minor,
                micro_to_major(reorder_micro),
                reorder_micro,
                micro_to_major(critical_micro),
                critical_micro,
                min_par,
                max_par,
                supplier_id
            ],
        )?;
        if qty_micro > 0 {
            let qty_major = micro_to_major(qty_micro);
            tx.execute(
                "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, actor_user_id)
                 VALUES (?1, 'inventory', ?2, ?3, 0.0, ?3, ?3, ?3, ?4, 0, ?4, ?5, 'Initial stock', 'initial', 'system')",
                rusqlite::params![Uuid::new_v4().to_string(), iid, qty_major, qty_micro, unit],
            )?;
        }
        let row = tx.query_row(
            "SELECT i.id, i.name, i.sku, i.category, i.unit, i.quantity_micro, i.price_minor,
                    i.reorder_level, i.critical_level, i.min_par_level, i.max_par_level,
                    i.last_counted_micro, i.last_counted_at, i.supplier_id, s.name,
                    i.is_active, i.created_at, i.updated_at
             FROM inventory_items i
             LEFT JOIN suppliers s ON s.id = i.supplier_id
             WHERE i.id = ?1",
            [&iid],
            format_inventory_item_row,
        )?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok((StatusCode::CREATED, Json(item)))
}

async fn update_inventory_item(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let iid = validate_id_str(&id, "inventory item id")?;
    let name_opt = if body.get("name").is_some() {
        Some(validate_non_empty_str(
            body.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?)
    } else {
        None
    };
    let sku_opt = if body.get("sku").is_some() {
        Some(opt_non_empty(body.get("sku"), 64, "sku")?)
    } else {
        None
    };
    let cat_opt = opt_non_empty(body.get("category"), 80, "category")?;
    let unit_opt = opt_non_empty(body.get("unit"), 40, "unit")?;
    let qty_opt = parse_optional_f64(&body, &["quantity", "current_stock"], "quantity")?
        .map(|v| to_micro_non_neg(v, "quantity"))
        .transpose()?;
    let cost_opt = parse_optional_f64(&body, &["unit_cost", "cost_price", "price"], "unit_cost")?
        .map(|v| to_minor_non_neg(v, "unit_cost"))
        .transpose()?;
    let reorder_opt = parse_optional_f64(
        &body,
        &["reorder_level", "min_stock_level"],
        "reorder_level",
    )?
    .map(|v| to_micro_non_neg(v, "reorder_level"))
    .transpose()?;
    let crit_opt = parse_optional_f64(&body, &["critical_level"], "critical_level")?
        .map(|v| to_micro_non_neg(v, "critical_level"))
        .transpose()?;
    let supplier_opt = if body.get("supplier_id").is_some() {
        Some(opt_non_empty(body.get("supplier_id"), 128, "supplier_id")?)
    } else {
        None
    };

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<(String, Option<String>, Option<String>, String, i64, i64, f64, i64, f64, i64, Option<String>)> = conn
            .query_row(
                "SELECT name, sku, category, unit, quantity_micro, price_minor, reorder_level, reorder_level_micro, critical_level, critical_level_micro, supplier_id
                 FROM inventory_items WHERE id = ?1 AND is_active = 1",
                [&iid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?)),
            )
            .optional()?;
        let Some((c_name, c_sku, c_cat, c_unit, c_qty, c_cost, _c_rl, c_rlm, _c_cl, c_clm, c_sup)) = cur else {
            return Err(ApiError::not_found("Inventory item not found"));
        };
        let n_name = name_opt.unwrap_or(c_name);
        let n_sku = sku_opt.unwrap_or(c_sku);
        let n_cat = cat_opt.or(c_cat).unwrap_or_else(|| "ingredient".to_string());
        let n_unit = unit_opt.unwrap_or(c_unit);
        let n_qty = qty_opt.unwrap_or(c_qty);
        let n_cost = cost_opt.unwrap_or(c_cost);
        let n_rlm = reorder_opt.unwrap_or(c_rlm);
        let n_clm = crit_opt.unwrap_or(c_clm);
        let n_sup = supplier_opt.unwrap_or(c_sup);

        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE inventory_items
             SET name = ?1, sku = ?2, category = ?3, unit = ?4, quantity_micro = ?5, price_minor = ?6,
                 reorder_level = ?7, reorder_level_micro = ?8, critical_level = ?9, critical_level_micro = ?10,
                 supplier_id = ?11, updated_at = datetime('now')
             WHERE id = ?12",
            rusqlite::params![
                n_name,
                n_sku,
                n_cat,
                n_unit,
                n_qty,
                n_cost,
                micro_to_major(n_rlm),
                n_rlm,
                micro_to_major(n_clm),
                n_clm,
                n_sup,
                iid,
            ],
        )?;
        if n_qty != c_qty {
            let delta = n_qty - c_qty;
            tx.execute(
                "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, actor_user_id)
                 VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, 'Manual edit', 'adjustment', 'system')",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    iid,
                    micro_to_major(delta),
                    micro_to_major(c_qty),
                    micro_to_major(n_qty),
                    delta,
                    c_qty,
                    n_qty,
                    n_unit,
                ],
            )?;
        }
        let row = tx.query_row(
            "SELECT i.id, i.name, i.sku, i.category, i.unit, i.quantity_micro, i.price_minor,
                    i.reorder_level, i.critical_level, i.min_par_level, i.max_par_level,
                    i.last_counted_micro, i.last_counted_at, i.supplier_id, s.name,
                    i.is_active, i.created_at, i.updated_at
             FROM inventory_items i
             LEFT JOIN suppliers s ON s.id = i.supplier_id
             WHERE i.id = ?1",
            [&iid],
            format_inventory_item_row,
        )?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok(Json(updated))
}

async fn delete_inventory_item(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let iid = validate_id_str(&id, "inventory item id")?;
    run_write_api(&st.db, move |conn| {
        let changed = conn.execute(
            "UPDATE inventory_items SET is_active = 0, updated_at = datetime('now') WHERE id = ?1 AND is_active = 1",
            [&iid],
        )?;
        if changed == 0 {
            return Err(ApiError::not_found("Inventory item not found"));
        }
        Ok(json!({ "deleted": true, "id": iid }))
    })
    .await
    .map(Json)
}

async fn adjust_inventory_item(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let iid = validate_id_str(&id, "inventory item id")?;
    let raw_delta = parse_optional_f64(&body, &["delta", "quantity_delta", "quantity"], "delta")?
        .ok_or_else(|| ApiError::bad_request("delta is required"))?;
    if !raw_delta.is_finite() {
        return Err(ApiError::unprocessable("delta must be finite"));
    }
    let reason = opt_non_empty(body.get("reason"), MAX_NOTES_LEN, "reason")?
        .unwrap_or_else(|| "Manual adjustment".to_string());
    let actor = opt_non_empty(body.get("actor_user_id"), 128, "actor_user_id")?
        .unwrap_or_else(|| "system".to_string());

    let updated = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let cur: Option<(i64, String)> = tx
            .query_row(
                "SELECT quantity_micro, unit FROM inventory_items WHERE id = ?1 AND is_active = 1",
                [&iid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((prev_micro, unit)) = cur else {
            return Err(ApiError::not_found("Inventory item not found"));
        };
        let delta_micro = (raw_delta * 1_000_000.0).round() as i64;
        let next_micro = prev_micro + delta_micro;
        if next_micro < 0 {
            return Err(ApiError::unprocessable("Inventory stock cannot go negative"));
        }
        tx.execute(
            "UPDATE inventory_items SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![next_micro, iid],
        )?;
        tx.execute(
            "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, actor_user_id)
             VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, ?10, 'adjustment', ?11)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                iid,
                micro_to_major(delta_micro),
                micro_to_major(prev_micro),
                micro_to_major(next_micro),
                delta_micro,
                prev_micro,
                next_micro,
                unit,
                reason,
                actor
            ],
        )?;
        let row = tx.query_row(
            "SELECT i.id, i.name, i.sku, i.category, i.unit, i.quantity_micro, i.price_minor,
                    i.reorder_level, i.critical_level, i.min_par_level, i.max_par_level,
                    i.last_counted_micro, i.last_counted_at, i.supplier_id, s.name,
                    i.is_active, i.created_at, i.updated_at
             FROM inventory_items i
             LEFT JOIN suppliers s ON s.id = i.supplier_id
             WHERE i.id = ?1",
            [&iid],
            format_inventory_item_row,
        )?;
        tx.commit()?;
        Ok(row)
    })
    .await?;

    Ok(Json(updated))
}

async fn list_inventory_movements(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let logs = run_read_api(&st.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.product_id, COALESCE(p.name, i.name, m.product_id), m.quantity_delta, m.movement_type, m.reference_type, m.reference_id, m.reason, m.actor_user_id, m.stock_after, m.created_at
             FROM inventory_movements m
             LEFT JOIN products p ON p.id = m.product_id
             LEFT JOIN inventory_items i ON i.id = m.product_id
             ORDER BY m.created_at DESC, m.id DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "product_id": r.get::<_, String>(1)?,
                    "item_name": r.get::<_, String>(2)?,
                    "quantity_delta": r.get::<_, f64>(3)?,
                    "movement_type": r.get::<_, String>(4)?,
                    "reference_type": r.get::<_, Option<String>>(5)?,
                    "reference_id": r.get::<_, Option<String>>(6)?,
                    "reason": r.get::<_, Option<String>>(7)?,
                    "actor_user_id": r.get::<_, String>(8)?,
                    "stock_after": r.get::<_, f64>(9)?,
                    "created_at": r.get::<_, String>(10)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "movements": logs })))
}

async fn list_inventory_stock_logs(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let logs = run_read_api(&st.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.target_type, s.target_id,
                    COALESCE(i.name, sup.name, p.name, s.target_id) AS item_name,
                    s.change_qty, s.previous_qty, s.new_qty, s.unit, s.reason, s.reference_type, s.reference_id, s.actor_user_id, s.created_at
             FROM stock_logs s
             LEFT JOIN inventory_items i ON s.target_type = 'inventory' AND i.id = s.target_id
             LEFT JOIN supplies sup ON s.target_type = 'supply' AND sup.id = s.target_id
             LEFT JOIN products p ON s.target_type = 'product' AND p.id = s.target_id
             ORDER BY s.created_at DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "target_type": r.get::<_, String>(1)?,
                    "target_id": r.get::<_, String>(2)?,
                    "item_name": r.get::<_, String>(3)?,
                    "change_qty": r.get::<_, f64>(4)?,
                    "previous_qty": r.get::<_, f64>(5)?,
                    "new_qty": r.get::<_, f64>(6)?,
                    "unit": r.get::<_, Option<String>>(7)?,
                    "reason": r.get::<_, String>(8)?,
                    "reference_type": r.get::<_, Option<String>>(9)?,
                    "reference_id": r.get::<_, Option<String>>(10)?,
                    "actor_user_id": r.get::<_, Option<String>>(11)?,
                    "created_at": r.get::<_, Option<String>>(12)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "logs": logs })))
}

async fn list_inventory_warnings(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let alerts = run_read_api(&st.db, |conn| {
        list_low_stock_alerts(conn).map_err(|e| ApiError::internal(e.to_string()))
    })
    .await?;
    Ok(Json(json!({ "warnings": alerts, "count": alerts.len() })))
}

async fn list_waste_logs(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let rows = run_read_api(&st.db, move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, waste_type, source_type, source_id, item_name, quantity, unit, total_cost, shift_session_id, reason, logged_by, logged_at
             FROM waste_logs ORDER BY logged_at DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "waste_type": r.get::<_, String>(1)?,
                    "source_type": r.get::<_, String>(2)?,
                    "source_id": r.get::<_, String>(3)?,
                    "item_name": r.get::<_, String>(4)?,
                    "quantity": r.get::<_, f64>(5)?,
                    "unit": r.get::<_, String>(6)?,
                    "total_cost": round2(r.get::<_, f64>(7)?),
                    "shift_session_id": r.get::<_, Option<String>>(8)?,
                    "reason": r.get::<_, Option<String>>(9)?,
                    "logged_by": r.get::<_, String>(10)?,
                    "logged_at": r.get::<_, Option<String>>(11)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "waste_logs": rows, "logs": rows })))
}

async fn create_waste_log(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let source_type = body
        .get("source_type")
        .or_else(|| body.get("target_type"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_else(|| "inventory".to_string());
    if !matches!(source_type.as_str(), "inventory" | "supply" | "product") {
        return Err(ApiError::unprocessable(
            "source_type must be inventory, supply, or product",
        ));
    }
    let source_id = validate_id_str(
        body.get("source_id")
            .or_else(|| body.get("target_id"))
            .or_else(|| body.get("inventory_item_id"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "source_id",
    )?;
    let qty_val = parse_optional_f64(&body, &["quantity", "qty"], "quantity")?
        .ok_or_else(|| ApiError::bad_request("quantity is required"))?;
    let qty_micro = to_micro_pos(qty_val, "quantity")?;
    let waste_type = opt_non_empty(body.get("waste_type"), 64, "waste_type")?
        .unwrap_or_else(|| "spoilage".to_string());
    let reason = opt_non_empty(body.get("reason"), MAX_NOTES_LEN, "reason")?;
    let logged_by = opt_non_empty(
        body.get("logged_by").or_else(|| body.get("actor_user_id")),
        128,
        "logged_by",
    )?
    .unwrap_or_else(|| "system".to_string());
    let shift_id = opt_non_empty(body.get("shift_session_id"), 128, "shift_session_id")?;

    let created = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let (item_name, unit, unit_cost_minor, prev_micro): (String, String, i64, i64) = match source_type.as_str() {
            "inventory" => tx
                .query_row(
                    "SELECT name, unit, price_minor, quantity_micro FROM inventory_items WHERE id = ?1 AND is_active = 1",
                    [&source_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("Inventory item not found"))?,
            "supply" => tx
                .query_row(
                    "SELECT name, base_unit, price_minor, quantity_micro FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
                    [&source_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("Supply not found"))?,
            _ => tx
                .query_row(
                    "SELECT name, COALESCE(unit, 'each'), cost_minor, quantity_micro FROM products WHERE id = ?1 AND deleted_at IS NULL",
                    [&source_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .ok_or_else(|| ApiError::not_found("Product not found"))?,
        };
        if qty_micro > prev_micro {
            return Err(ApiError::unprocessable("Waste quantity exceeds available stock"));
        }
        let next_micro = prev_micro - qty_micro;
        match source_type.as_str() {
            "inventory" => {
                tx.execute(
                    "UPDATE inventory_items SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                    rusqlite::params![next_micro, source_id],
                )?;
            }
            "supply" => {
                tx.execute(
                    "UPDATE supplies SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                    rusqlite::params![next_micro, source_id],
                )?;
                tx.execute(
                    "INSERT INTO supply_movements (supply_id, quantity_delta, delta_micro, movement_type, unit, stock_after, stock_after_micro, reason, actor_user_id)
                     VALUES (?1, ?2, ?3, 'waste', ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        source_id,
                        -micro_to_major(qty_micro),
                        -qty_micro,
                        unit,
                        micro_to_major(next_micro),
                        next_micro,
                        reason,
                        logged_by
                    ],
                )?;
            }
            _ => {
                tx.execute(
                    "UPDATE products SET quantity_micro = ?1, stock_quantity = ?2, updated_at = datetime('now') WHERE id = ?3",
                    rusqlite::params![next_micro, micro_to_major(next_micro), source_id],
                )?;
                tx.execute(
                    "INSERT INTO inventory_movements (product_id, quantity_delta, delta_micro, movement_type, reason, actor_user_id, stock_after, stock_after_micro)
                     VALUES (?1, ?2, ?3, 'waste', ?4, ?5, ?6, ?7)",
                    rusqlite::params![
                        source_id,
                        -micro_to_major(qty_micro),
                        -qty_micro,
                        reason,
                        logged_by,
                        micro_to_major(next_micro),
                        next_micro
                    ],
                )?;
            }
        }

        let wid = Uuid::new_v4().to_string();
        let qty_major = micro_to_major(qty_micro);
        let total_cost_minor = ((qty_micro as i128 * unit_cost_minor as i128) + 500_000) / 1_000_000;
        let total_cost = minor_to_major(total_cost_minor as i64);

        tx.execute(
            "INSERT INTO waste_logs (id, waste_type, source_type, source_id, item_name, quantity, unit, total_cost, shift_session_id, reason, logged_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                wid,
                waste_type,
                source_type,
                source_id,
                item_name,
                qty_major,
                unit,
                total_cost,
                shift_id,
                reason,
                logged_by
            ],
        )?;
        tx.execute(
            "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?4, ?6, ?7, ?8, ?9, ?10, ?11, 'waste', ?12, ?13)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                source_type,
                source_id,
                -qty_major,
                micro_to_major(prev_micro),
                micro_to_major(next_micro),
                -qty_micro,
                prev_micro,
                next_micro,
                unit,
                reason.clone().unwrap_or_else(|| "Waste logged".to_string()),
                wid,
                logged_by
            ],
        )?;
        tx.commit()?;
        Ok(json!({
            "id": wid,
            "waste_type": waste_type,
            "source_type": source_type,
            "source_id": source_id,
            "item_name": item_name,
            "quantity": qty_major,
            "unit": unit,
            "total_cost": round2(total_cost),
            "stock_after": micro_to_major(next_micro)
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

// ============================================================================
// BOM & Costing
// ============================================================================

fn compute_product_bom_detail(
    conn: &Connection,
    product_id: &str,
) -> Result<Option<Value>, ApiError> {
    let prod: Option<(String, String, i64, i64, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT p.id, p.name, p.price_minor, p.cost_minor, p.category_id, c.name
             FROM products p
             LEFT JOIN categories c ON c.id = p.category_id
             WHERE p.id = ?1 AND p.deleted_at IS NULL",
            [product_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((pid, pname, price_minor, cost_minor, category_id, category_name)) = prod else {
        return Ok(None);
    };

    let header: Option<(String, f64, f64, f64, f64, Option<f64>, Option<String>)> = conn
        .query_row(
            "SELECT id, yield_portions, prep_time_minutes, direct_labor_rate_per_hour, target_food_cost_pct, indirect_overhead_override, notes
             FROM bom_headers WHERE product_id = ?1",
            [&pid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?;

    let mut components = Vec::new();
    let mut material_cost_minor: i64 = 0;

    if let Some((ref bom_id, _, _, _, _, _, _)) = header {
        let mut stmt = conn.prepare(
            "SELECT id, target_type, target_id, component_name, unit, net_quantity, waste_pct, gross_quantity, custom_unit_cost_minor, custom_unit_cost
             FROM bom_components WHERE bom_id = ?1",
        )?;
        let rows = stmt
            .query_map([bom_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                    r.get::<_, f64>(6)?,
                    r.get::<_, f64>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, Option<f64>>(9)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for (
            cid,
            ttype,
            tid,
            cname,
            unit,
            net_qty,
            waste_pct,
            gross_qty,
            custom_minor,
            custom_major,
        ) in rows
        {
            let (live_name, live_unit, live_cost_minor): (String, String, i64) = match ttype.as_str() {
                "inventory" => conn
                    .query_row(
                        "SELECT name, unit, price_minor FROM inventory_items WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .unwrap_or_else(|| (cname.clone().unwrap_or_default(), unit.clone(), 0)),
                "supply" => conn
                    .query_row(
                        "SELECT name, base_unit, price_minor FROM supplies WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .unwrap_or_else(|| (cname.clone().unwrap_or_default(), unit.clone(), 0)),
                _ => conn
                    .query_row(
                        "SELECT name, COALESCE(unit, 'each'), cost_minor FROM products WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .unwrap_or_else(|| (cname.clone().unwrap_or_default(), unit.clone(), 0)),
            };
            let eff_cost_minor = custom_minor
                .or_else(|| custom_major.map(|v| (v * 100.0).round() as i64))
                .unwrap_or(live_cost_minor);
            let eff_gross = if gross_qty > 0.0 {
                gross_qty
            } else {
                compute_bom_gross_quantity(net_qty, waste_pct, 1.0, 1.0)
            };
            let line_cost_minor = (eff_gross * (eff_cost_minor as f64)).round() as i64;
            material_cost_minor += line_cost_minor;
            components.push(json!({
                "id": cid,
                "target_type": ttype,
                "target_id": tid,
                "component_name": if cname.as_deref().unwrap_or("").is_empty() { live_name } else { cname.unwrap_or_default() },
                "unit": if unit.is_empty() { live_unit } else { unit },
                "net_quantity": net_qty,
                "waste_pct": waste_pct,
                "gross_quantity": eff_gross,
                "unit_cost": round2(minor_to_major(eff_cost_minor)),
                "unit_cost_minor": eff_cost_minor,
                "line_cost": round2(minor_to_major(line_cost_minor)),
                "line_cost_minor": line_cost_minor
            }));
        }
    } else if let Some((recipe_id, _)) = conn
        .query_row(
            "SELECT id, yield_micro FROM recipes WHERE product_id = ?1 AND is_active = 1",
            [&pid],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
    {
        let mut stmt = conn.prepare(
            "SELECT ri.id, ri.supply_id, COALESCE(s.name, i.name, ri.supply_id), ri.quantity_micro, ri.unit, COALESCE(s.price_minor, i.price_minor, 0)
             FROM recipe_items ri
             LEFT JOIN supplies s ON s.id = ri.supply_id
             LEFT JOIN inventory_items i ON i.id = ri.supply_id
             WHERE ri.recipe_id = ?1",
        )?;
        let rows = stmt
            .query_map([&recipe_id], |r| {
                let q = micro_to_major(r.get::<_, i64>(3)?);
                let u_cost_minor = r.get::<_, i64>(5)?;
                let line_minor = (q * (u_cost_minor as f64)).round() as i64;
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    q,
                    r.get::<_, String>(4)?,
                    u_cost_minor,
                    line_minor,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (rid_item, tid, tname, q, unit, uc_minor, lc_minor) in rows {
            material_cost_minor += lc_minor;
            components.push(json!({
                "id": rid_item,
                "target_type": "supply",
                "target_id": tid,
                "component_name": tname,
                "unit": unit,
                "net_quantity": q,
                "waste_pct": 0.0,
                "gross_quantity": q,
                "unit_cost": round2(minor_to_major(uc_minor)),
                "line_cost": round2(minor_to_major(lc_minor))
            }));
        }
    }

    let (yield_portions, prep_mins, labor_rate, target_fc_pct, indirect_override, notes) = header
        .as_ref()
        .map(|h| (h.1.max(0.0001), h.2, h.3, h.4, h.5, h.6.clone()))
        .unwrap_or((1.0, 0.0, 60.0, 30.0, None, None));
    let labor_cost_minor = ((prep_mins / 60.0) * labor_rate * 100.0).round() as i64;
    let total_cost_minor =
        (((material_cost_minor + labor_cost_minor) as f64) / yield_portions).round() as i64;
    let effective_cost_minor = if !components.is_empty() || header.is_some() {
        total_cost_minor
    } else {
        cost_minor
    };
    let price = round2(minor_to_major(price_minor));
    let bom_cost = round2(minor_to_major(effective_cost_minor));
    let margin = round2(price - bom_cost);
    let margin_pct = if price > 0.0 {
        round2((margin / price) * 100.0)
    } else {
        0.0
    };

    Ok(Some(json!({
        "id": pid,
        "product_id": pid,
        "name": pname,
        "category_id": category_id,
        "category_name": category_name,
        "price": price,
        "price_minor": price_minor,
        "cost_price": round2(minor_to_major(cost_minor)),
        "cost_minor": cost_minor,
        "bom_cost": bom_cost,
        "bom_cost_minor": effective_cost_minor,
        "material_cost": round2(minor_to_major(material_cost_minor)),
        "labor_cost": round2(minor_to_major(labor_cost_minor)),
        "margin": margin,
        "margin_pct": margin_pct,
        "yield_portions": yield_portions,
        "prep_time_minutes": prep_mins,
        "direct_labor_rate_per_hour": labor_rate,
        "target_food_cost_pct": target_fc_pct,
        "indirect_overhead_override": indirect_override,
        "notes": notes,
        "component_count": components.len(),
        "components": components,
        "bom_items": components
    })))
}

async fn get_bom_overview(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let payload = run_read_api(&st.db, |conn| {
        let mut p_stmt = conn.prepare(
            "SELECT id FROM products WHERE deleted_at IS NULL ORDER BY name ASC",
        )?;
        let pids: Vec<String> = p_stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut products = Vec::new();
        for pid in pids {
            if let Some(detail) = compute_product_bom_detail(conn, &pid)? {
                products.push(detail);
            }
        }
        let mut i_stmt = conn.prepare(
            "SELECT id, name, unit, quantity_micro, price_minor FROM inventory_items WHERE is_active = 1 ORDER BY name ASC",
        )?;
        let inventory_items: Vec<Value> = i_stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "unit": r.get::<_, String>(2)?,
                    "quantity": micro_to_major(r.get::<_, i64>(3)?),
                    "unit_cost": round2(minor_to_major(r.get::<_, i64>(4)?)),
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut s_stmt = conn.prepare(
            "SELECT id, name, base_unit, quantity_micro, price_minor FROM supplies WHERE deleted_at IS NULL AND is_active = 1 ORDER BY name ASC",
        )?;
        let supplies: Vec<Value> = s_stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "unit": r.get::<_, String>(2)?,
                    "quantity": micro_to_major(r.get::<_, i64>(3)?),
                    "unit_cost": round2(minor_to_major(r.get::<_, i64>(4)?)),
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({
            "products": products,
            "inventory_items": inventory_items,
            "supplies": supplies
        }))
    })
    .await?;

    Ok(Json(payload))
}

async fn list_bom_products(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let products = run_read_api(&st.db, |conn| {
        let mut p_stmt =
            conn.prepare("SELECT id FROM products WHERE deleted_at IS NULL ORDER BY name ASC")?;
        let pids: Vec<String> = p_stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for pid in pids {
            if let Some(detail) = compute_product_bom_detail(conn, &pid)? {
                out.push(detail);
            }
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "products": products })))
}

async fn get_bom_product(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    let detail = run_read_api(&st.db, move |conn| {
        compute_product_bom_detail(conn, &pid)?
            .ok_or_else(|| ApiError::not_found("Product not found"))
    })
    .await?;
    Ok(Json(detail))
}

#[derive(Debug)]
struct BomLineInput {
    target_type: String,
    target_id: String,
    component_name: Option<String>,
    unit: String,
    net_micro: i64,
    waste_bps: i64,
    gross_micro: i64,
    custom_unit_cost_minor: Option<i64>,
}

async fn update_bom_product(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let pid = validate_id_str(&id, "product id")?;
    let yield_portions =
        parse_optional_f64(&body, &["yield_portions"], "yield_portions")?.unwrap_or(1.0);
    if !yield_portions.is_finite() || yield_portions <= 0.0 {
        return Err(ApiError::unprocessable("yield_portions must be positive"));
    }
    let prep_mins =
        parse_optional_f64(&body, &["prep_time_minutes"], "prep_time_minutes")?.unwrap_or(0.0);
    if !prep_mins.is_finite() || prep_mins < 0.0 {
        return Err(ApiError::unprocessable(
            "prep_time_minutes cannot be negative",
        ));
    }
    let labor_rate_minor = match parse_optional_f64(
        &body,
        &["direct_labor_rate_per_hour"],
        "direct_labor_rate_per_hour",
    )? {
        Some(v) => to_minor_non_neg(v, "direct_labor_rate_per_hour")?,
        None => 6000,
    };
    let target_fc_pct =
        parse_optional_f64(&body, &["target_food_cost_pct"], "target_food_cost_pct")?
            .unwrap_or(30.0);
    if !target_fc_pct.is_finite() || target_fc_pct < 0.0 || target_fc_pct > 100.0 {
        return Err(ApiError::unprocessable(
            "target_food_cost_pct must be between 0 and 100",
        ));
    }
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;

    let raw_lines = body
        .get("components")
        .or_else(|| body.get("bom_items"))
        .or_else(|| body.get("items"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::bad_request("components array is required"))?;

    let mut lines = Vec::with_capacity(raw_lines.len());
    for entry in raw_lines {
        let ttype = entry
            .get("target_type")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_else(|| "inventory".to_string());
        if !matches!(ttype.as_str(), "inventory" | "supply" | "product") {
            return Err(ApiError::unprocessable("Invalid BOM component target_type"));
        }
        let tid = validate_id_str(
            entry
                .get("target_id")
                .or_else(|| entry.get("supply_id"))
                .or_else(|| entry.get("inventory_item_id"))
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "target_id",
        )?;
        let net_val = parse_optional_f64(entry, &["net_quantity", "quantity"], "net_quantity")?
            .ok_or_else(|| ApiError::bad_request("net_quantity is required"))?;
        let net_micro = to_micro_pos(net_val, "net_quantity")?;
        let waste_val = parse_optional_f64(entry, &["waste_pct"], "waste_pct")?.unwrap_or(0.0);
        let waste_bps = to_bps_range(waste_val, "waste_pct", 0.0, 99.0)?;
        let gross_qty =
            compute_bom_gross_quantity(micro_to_major(net_micro), bps_to_pct(waste_bps), 1.0, 1.0);
        let gross_micro = to_micro_pos(gross_qty, "gross_quantity")?;
        let unit = opt_non_empty(entry.get("unit"), 40, "unit")?.unwrap_or_else(|| "g".to_string());
        let cname = opt_non_empty(entry.get("component_name"), MAX_NAME_LEN, "component_name")?;
        let custom_cost_minor =
            parse_optional_f64(entry, &["custom_unit_cost"], "custom_unit_cost")?
                .map(|v| to_minor_non_neg(v, "custom_unit_cost"))
                .transpose()?;

        lines.push(BomLineInput {
            target_type: ttype,
            target_id: tid,
            component_name: cname,
            unit,
            net_micro,
            waste_bps,
            gross_micro,
            custom_unit_cost_minor: custom_cost_minor,
        });
    }

    let updated = run_write_api(&st.db, move |conn| {
        let p_exists: Option<String> = conn
            .query_row(
                "SELECT id FROM products WHERE id = ?1 AND deleted_at IS NULL",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        if p_exists.is_none() {
            return Err(ApiError::not_found("Product not found"));
        }

        let tx = conn.transaction()?;
        let existing_bom: Option<String> = tx
            .query_row(
                "SELECT id FROM bom_headers WHERE product_id = ?1",
                [&pid],
                |r| r.get(0),
            )
            .optional()?;
        let bom_id = if let Some(bid) = existing_bom {
            tx.execute(
                "UPDATE bom_headers SET yield_portions = ?1, prep_time_minutes = ?2, direct_labor_rate_per_hour = ?3, target_food_cost_pct = ?4, notes = ?5, updated_at = datetime('now') WHERE id = ?6",
                rusqlite::params![yield_portions, prep_mins, minor_to_major(labor_rate_minor), target_fc_pct, notes, bid],
            )?;
            tx.execute("DELETE FROM bom_components WHERE bom_id = ?1", [&bid])?;
            bid
        } else {
            let bid = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO bom_headers (id, product_id, yield_portions, prep_time_minutes, direct_labor_rate_per_hour, target_food_cost_pct, notes, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'))",
                rusqlite::params![bid, pid, yield_portions, prep_mins, minor_to_major(labor_rate_minor), target_fc_pct, notes],
            )?;
            bid
        };

        let mut material_cost_minor: i64 = 0;
        for line in lines {
            let (resolved_name, live_cost_minor): (String, i64) = match line.target_type.as_str() {
                "inventory" => tx
                    .query_row(
                        "SELECT name, price_minor FROM inventory_items WHERE id = ?1 AND is_active = 1",
                        [&line.target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::unprocessable(format!("Inventory item {} not found", line.target_id)))?,
                "supply" => tx
                    .query_row(
                        "SELECT name, price_minor FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
                        [&line.target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::unprocessable(format!("Supply {} not found", line.target_id)))?,
                _ => tx
                    .query_row(
                        "SELECT name, cost_minor FROM products WHERE id = ?1 AND deleted_at IS NULL",
                        [&line.target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::unprocessable(format!("Product {} not found", line.target_id)))?,
            };
            let eff_cost_minor = line.custom_unit_cost_minor.unwrap_or(live_cost_minor);
            material_cost_minor +=
                (micro_to_major(line.gross_micro) * (eff_cost_minor as f64)).round() as i64;
            tx.execute(
                "INSERT INTO bom_components (
                    id, bom_id, target_type, target_id, component_name, unit,
                    net_quantity, net_quantity_micro, waste_pct, waste_bps,
                    gross_quantity, gross_quantity_micro, custom_unit_cost_minor, custom_unit_cost,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, datetime('now'), datetime('now'))",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    bom_id,
                    line.target_type,
                    line.target_id,
                    line.component_name.unwrap_or(resolved_name),
                    line.unit,
                    micro_to_major(line.net_micro),
                    line.net_micro,
                    bps_to_pct(line.waste_bps),
                    line.waste_bps,
                    micro_to_major(line.gross_micro),
                    line.gross_micro,
                    line.custom_unit_cost_minor,
                    line.custom_unit_cost_minor.map(minor_to_major),
                ],
            )?;
        }

        let labor_minor = ((prep_mins / 60.0) * (labor_rate_minor as f64)).round() as i64;
        let per_portion_minor =
            (((material_cost_minor + labor_minor) as f64) / yield_portions).round() as i64;
        tx.execute(
            "UPDATE products SET cost_minor = ?1, cost_price = ?2, updated_at = datetime('now') WHERE id = ?3",
            rusqlite::params![per_portion_minor, minor_to_major(per_portion_minor), pid],
        )?;
        tx.commit()?;

        compute_product_bom_detail(conn, &pid)?
            .ok_or_else(|| ApiError::not_found("Product not found"))
    })
    .await?;

    Ok(Json(updated))
}

async fn get_bom_expected_usage_and_profit(
    State(st): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let start_date = params.get("startDate").cloned().unwrap_or_default();
    let end_date = params.get("endDate").cloned().unwrap_or_default();

    let report = run_read_api(&st.db, move |conn| {
        let mut sql = "SELECT oi.product_id, oi.quantity, oi.total_price, o.created_at
                       FROM order_items oi
                       JOIN orders o ON o.id = oi.order_id
                       WHERE o.status IN ('paid', 'completed', 'served')"
            .to_string();
        let mut binds: Vec<String> = Vec::new();
        if !start_date.trim().is_empty() {
            sql.push_str(" AND date(o.created_at) >= date(?)");
            binds.push(start_date.trim().to_string());
        }
        if !end_date.trim().is_empty() {
            sql.push_str(" AND date(o.created_at) <= date(?)");
            binds.push(end_date.trim().to_string());
        }

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut total_revenue = 0.0_f64;
        let mut total_bom_cost = 0.0_f64;
        let mut usage_map: HashMap<(String, String), (String, String, f64, f64)> = HashMap::new();

        for (pid, qty, line_rev) in rows {
            total_revenue += line_rev;
            if let Some(detail) = compute_product_bom_detail(conn, &pid)? {
                let unit_bom_cost = detail
                    .get("bom_cost")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                total_bom_cost += unit_bom_cost * qty;
                if let Some(comps) = detail.get("components").and_then(|v| v.as_array()) {
                    for c in comps {
                        let ttype = c
                            .get("target_type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("inventory")
                            .to_string();
                        let tid = c
                            .get("target_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let cname = c
                            .get("component_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let unit = c
                            .get("unit")
                            .and_then(|v| v.as_str())
                            .unwrap_or("g")
                            .to_string();
                        let gross = c
                            .get("gross_quantity")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0);
                        let lcost = c.get("line_cost").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let entry = usage_map
                            .entry((ttype, tid))
                            .or_insert((cname, unit, 0.0, 0.0));
                        entry.2 += gross * qty;
                        entry.3 += lcost * qty;
                    }
                }
            }
        }

        let profit_summary =
            compute_bom_expected_profit(total_revenue, total_bom_cost, 0.0, 0.0, 1.0, 0.0);
        let profit = profit_summary.net_contribution_margin;
        let margin_pct = profit_summary.net_contribution_margin_pct;
        let expected_usage: Vec<Value> = usage_map
            .into_iter()
            .map(|((ttype, tid), (name, unit, q, c))| {
                json!({
                    "target_type": ttype,
                    "target_id": tid,
                    "name": name,
                    "unit": unit,
                    "expected_qty": round2(q),
                    "expected_cost": round2(c)
                })
            })
            .collect();

        Ok(json!({
            "total_revenue": round2(total_revenue),
            "total_bom_cost": round2(total_bom_cost),
            "expected_profit": profit,
            "margin_pct": margin_pct,
            "expected_usage": expected_usage
        }))
    })
    .await?;

    Ok(Json(report))
}

// ============================================================================
// Stocktakes (5+ routes)
// ============================================================================

async fn list_stocktakes(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let sessions = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.reference_code, s.status, s.scope, s.counter_name, s.variance_threshold,
                    s.total_expected_minor, s.total_actual_minor, s.total_variance_minor,
                    s.notes, s.started_by, s.started_at, s.reconciled_by, s.reconciled_at, s.created_at,
                    (SELECT COUNT(*) FROM stocktake_lines l WHERE l.stocktake_id = s.id)
             FROM stocktake_sessions s
             ORDER BY s.created_at DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "reference_code": r.get::<_, String>(1)?,
                    "status": r.get::<_, String>(2)?,
                    "scope": r.get::<_, String>(3)?,
                    "counter_name": r.get::<_, Option<String>>(4)?,
                    "variance_threshold": r.get::<_, f64>(5)?,
                    "total_expected_value": round2(minor_to_major(r.get::<_, i64>(6)?)),
                    "total_actual_value": round2(minor_to_major(r.get::<_, i64>(7)?)),
                    "total_variance_value": round2(minor_to_major(r.get::<_, i64>(8)?)),
                    "notes": r.get::<_, Option<String>>(9)?,
                    "started_by": r.get::<_, String>(10)?,
                    "started_at": r.get::<_, String>(11)?,
                    "reconciled_by": r.get::<_, Option<String>>(12)?,
                    "reconciled_at": r.get::<_, Option<String>>(13)?,
                    "created_at": r.get::<_, String>(14)?,
                    "line_count": r.get::<_, i64>(15)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(
        json!({ "sessions": sessions, "stocktakes": sessions }),
    ))
}

async fn create_stocktake(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let scope = body
        .get("scope")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_else(|| "all".to_string());
    if !matches!(
        scope.as_str(),
        "all" | "inventory" | "supplies" | "products"
    ) {
        return Err(ApiError::unprocessable("Invalid stocktake scope"));
    }
    let counter_name = opt_non_empty(body.get("counter_name"), MAX_NAME_LEN, "counter_name")?;
    let started_by = opt_non_empty(body.get("started_by"), 128, "started_by")?
        .unwrap_or_else(|| "system".to_string());
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;
    let threshold =
        parse_optional_f64(&body, &["variance_threshold"], "variance_threshold")?.unwrap_or(50.0);
    if !threshold.is_finite() || threshold < 0.0 {
        return Err(ApiError::unprocessable(
            "variance_threshold must be non-negative",
        ));
    }

    let created = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let sid = Uuid::new_v4().to_string();
        let ref_code = format!(
            "STK-{}",
            &sid.replace('-', "").to_uppercase()[..8]
        );

        let mut lines: Vec<(String, String, String, String, i64, i64)> = Vec::new();
        if matches!(scope.as_str(), "all" | "inventory") {
            let mut stmt = tx.prepare(
                "SELECT id, name, unit, quantity_micro, price_minor FROM inventory_items WHERE is_active = 1 ORDER BY name ASC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        "inventory".to_string(),
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            lines.extend(rows);
        }
        if matches!(scope.as_str(), "all" | "supplies") {
            let mut stmt = tx.prepare(
                "SELECT id, name, base_unit, quantity_micro, price_minor FROM supplies WHERE deleted_at IS NULL AND is_active = 1 ORDER BY name ASC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        "supply".to_string(),
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            lines.extend(rows);
        }
        if matches!(scope.as_str(), "products") {
            let mut stmt = tx.prepare(
                "SELECT id, name, COALESCE(unit, 'each'), quantity_micro, cost_minor FROM products WHERE deleted_at IS NULL AND track_inventory = 1 ORDER BY name ASC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        "product".to_string(),
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            lines.extend(rows);
        }

        let mut total_expected_minor: i64 = 0;
        for (_, _, _, _, qty_micro, cost_minor) in &lines {
            total_expected_minor +=
                ((*qty_micro as i128 * *cost_minor as i128) + 500_000) as i64 / 1_000_000;
        }

        tx.execute(
            "INSERT INTO stocktake_sessions (
                id, reference_code, status, scope, counter_name, variance_threshold,
                total_expected_value, total_actual_value, total_variance_value,
                total_expected_minor, total_actual_minor, total_variance_minor,
                notes, started_by, created_by
             ) VALUES (?1, ?2, 'in_progress', ?3, ?4, ?5, ?6, ?6, 0, ?7, ?7, 0, ?8, ?9, ?9)",
            rusqlite::params![
                sid,
                ref_code,
                scope,
                counter_name,
                threshold,
                minor_to_major(total_expected_minor),
                total_expected_minor,
                notes,
                started_by,
            ],
        )?;

        let mut out_lines = Vec::with_capacity(lines.len());
        for (ttype, tid, name, unit, qty_micro, cost_minor) in lines {
            let lid = Uuid::new_v4().to_string();
            let qty_major = micro_to_major(qty_micro);
            let cost_major = round2(minor_to_major(cost_minor));
            tx.execute(
                "INSERT INTO stocktake_lines (
                    id, stocktake_id, target_type, target_id, item_name, unit,
                    expected_qty, actual_qty, variance_qty, unit_cost, variance_value,
                    expected_qty_micro, actual_qty_micro, variance_qty_micro, unit_cost_minor, variance_value_minor
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 0, ?8, 0, ?9, ?9, 0, ?10, 0)",
                rusqlite::params![
                    lid,
                    sid,
                    ttype,
                    tid,
                    name,
                    unit,
                    qty_major,
                    cost_major,
                    qty_micro,
                    cost_minor,
                ],
            )?;
            out_lines.push(json!({
                "id": lid,
                "stocktake_id": sid,
                "target_type": ttype,
                "target_id": tid,
                "item_name": name,
                "unit": unit,
                "expected_qty": qty_major,
                "actual_qty": qty_major,
                "variance_qty": 0.0,
                "unit_cost": cost_major,
                "variance_value": 0.0
            }));
        }

        tx.commit()?;
        Ok(json!({
            "id": sid,
            "reference_code": ref_code,
            "status": "in_progress",
            "scope": scope,
            "total_expected_value": round2(minor_to_major(total_expected_minor)),
            "total_actual_value": round2(minor_to_major(total_expected_minor)),
            "total_variance_value": 0.0,
            "lines": out_lines
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_stocktake_warnings(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let warnings = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT l.stocktake_id, s.reference_code, l.item_name, l.variance_qty, l.variance_value, s.variance_threshold
             FROM stocktake_lines l
             JOIN stocktake_sessions s ON s.id = l.stocktake_id
             WHERE s.status = 'in_progress' AND ABS(l.variance_value) >= s.variance_threshold
             ORDER BY ABS(l.variance_value) DESC LIMIT 100",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "stocktake_id": r.get::<_, String>(0)?,
                    "reference_code": r.get::<_, String>(1)?,
                    "item_name": r.get::<_, String>(2)?,
                    "variance_qty": r.get::<_, f64>(3)?,
                    "variance_value": round2(r.get::<_, f64>(4)?),
                    "threshold": r.get::<_, f64>(5)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(
        json!({ "warnings": warnings, "count": warnings.len() }),
    ))
}

async fn get_stocktake(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "stocktake id")?;
    let res = run_read_api(&st.db, move |conn| {
        let session: Option<Value> = conn
            .query_row(
                "SELECT id, reference_code, status, scope, counter_name, variance_threshold,
                        total_expected_minor, total_actual_minor, total_variance_minor,
                        notes, started_by, started_at, reconciled_by, reconciled_at, created_at
                 FROM stocktake_sessions WHERE id = ?1",
                [&sid],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "reference_code": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "scope": r.get::<_, String>(3)?,
                        "counter_name": r.get::<_, Option<String>>(4)?,
                        "variance_threshold": r.get::<_, f64>(5)?,
                        "total_expected_value": round2(minor_to_major(r.get::<_, i64>(6)?)),
                        "total_actual_value": round2(minor_to_major(r.get::<_, i64>(7)?)),
                        "total_variance_value": round2(minor_to_major(r.get::<_, i64>(8)?)),
                        "notes": r.get::<_, Option<String>>(9)?,
                        "started_by": r.get::<_, String>(10)?,
                        "started_at": r.get::<_, String>(11)?,
                        "reconciled_by": r.get::<_, Option<String>>(12)?,
                        "reconciled_at": r.get::<_, Option<String>>(13)?,
                        "created_at": r.get::<_, String>(14)?
                    }))
                },
            )
            .optional()?;
        let Some(mut sess) = session else {
            return Err(ApiError::not_found("Stocktake session not found"));
        };
        let mut stmt = conn.prepare(
            "SELECT id, stocktake_id, target_type, target_id, item_name, unit,
                    expected_qty_micro, actual_qty_micro, variance_qty_micro, unit_cost_minor, variance_value_minor, variance_reason
             FROM stocktake_lines WHERE stocktake_id = ?1 ORDER BY item_name ASC",
        )?;
        let lines: Vec<Value> = stmt
            .query_map([&sid], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "stocktake_id": r.get::<_, String>(1)?,
                    "target_type": r.get::<_, String>(2)?,
                    "target_id": r.get::<_, String>(3)?,
                    "item_name": r.get::<_, String>(4)?,
                    "unit": r.get::<_, String>(5)?,
                    "expected_qty": micro_to_major(r.get::<_, i64>(6)?),
                    "actual_qty": micro_to_major(r.get::<_, i64>(7)?),
                    "variance_qty": micro_to_major(r.get::<_, i64>(8)?),
                    "unit_cost": round2(minor_to_major(r.get::<_, i64>(9)?)),
                    "variance_value": round2(minor_to_major(r.get::<_, i64>(10)?)),
                    "variance_reason": r.get::<_, Option<String>>(11)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(obj) = sess.as_object_mut() {
            obj.insert("lines".to_string(), Value::Array(lines));
        }
        Ok(sess)
    })
    .await?;

    Ok(Json(res))
}

async fn update_stocktake_items(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "stocktake id")?;
    let raw_items = body
        .get("items")
        .or_else(|| body.get("lines"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::bad_request("items array is required"))?;

    let mut updates = Vec::with_capacity(raw_items.len());
    for entry in raw_items {
        let lid = validate_id_str(
            entry
                .get("id")
                .or_else(|| entry.get("line_id"))
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "line id",
        )?;
        let actual_val = parse_optional_f64(entry, &["actual_qty", "counted_qty"], "actual_qty")?
            .ok_or_else(|| ApiError::bad_request("actual_qty is required"))?;
        let actual_micro = to_micro_non_neg(actual_val, "actual_qty")?;
        let reason = opt_non_empty(
            entry.get("variance_reason"),
            MAX_NOTES_LEN,
            "variance_reason",
        )?;
        updates.push((lid, actual_micro, reason));
    }

    let result = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM stocktake_sessions WHERE id = ?1",
                [&sid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(status) = status else {
            return Err(ApiError::not_found("Stocktake session not found"));
        };
        if status != "in_progress" {
            return Err(ApiError::conflict("Stocktake session is already finalized"));
        }

        for (lid, actual_micro, reason) in updates {
            let cur: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT expected_qty_micro, unit_cost_minor FROM stocktake_lines WHERE id = ?1 AND stocktake_id = ?2",
                    rusqlite::params![lid, sid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((exp_micro, cost_minor)) = cur else {
                return Err(ApiError::not_found(format!("Stocktake line {lid} not found")));
            };
            let var_micro = actual_micro - exp_micro;
            let var_val_minor = ((var_micro as i128 * cost_minor as i128) / 1_000_000) as i64;
            tx.execute(
                "UPDATE stocktake_lines
                 SET actual_qty = ?1, actual_qty_micro = ?2, variance_qty = ?3, variance_qty_micro = ?4,
                     variance_value = ?5, variance_value_minor = ?6, variance_reason = ?7
                 WHERE id = ?8",
                rusqlite::params![
                    micro_to_major(actual_micro),
                    actual_micro,
                    micro_to_major(var_micro),
                    var_micro,
                    minor_to_major(var_val_minor),
                    var_val_minor,
                    reason,
                    lid,
                ],
            )?;
        }

        let (tot_exp_minor, tot_act_minor, tot_var_minor): (i64, i64, i64) = tx.query_row(
            "SELECT
                COALESCE(SUM(CAST(ROUND((expected_qty_micro * 1.0 * unit_cost_minor) / 1000000.0) AS INTEGER)), 0),
                COALESCE(SUM(CAST(ROUND((actual_qty_micro * 1.0 * unit_cost_minor) / 1000000.0) AS INTEGER)), 0),
                COALESCE(SUM(variance_value_minor), 0)
             FROM stocktake_lines WHERE stocktake_id = ?1",
            [&sid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        tx.execute(
            "UPDATE stocktake_sessions
             SET total_expected_value = ?1, total_expected_minor = ?2,
                 total_actual_value = ?3, total_actual_minor = ?4,
                 total_variance_value = ?5, total_variance_minor = ?6
             WHERE id = ?7",
            rusqlite::params![
                minor_to_major(tot_exp_minor),
                tot_exp_minor,
                minor_to_major(tot_act_minor),
                tot_act_minor,
                minor_to_major(tot_var_minor),
                tot_var_minor,
                sid
            ],
        )?;
        tx.commit()?;
        Ok(json!({
            "id": sid,
            "total_expected_value": round2(minor_to_major(tot_exp_minor)),
            "total_actual_value": round2(minor_to_major(tot_act_minor)),
            "total_variance_value": round2(minor_to_major(tot_var_minor))
        }))
    })
    .await?;

    Ok(Json(result))
}

async fn do_finalize_stocktake(
    st: &AppState,
    sid: String,
    actor: String,
) -> Result<Json<Value>, ApiError> {
    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let sess: Option<(String, String)> = tx
            .query_row(
                "SELECT status, reference_code FROM stocktake_sessions WHERE id = ?1",
                [&sid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((status, ref_code)) = sess else {
            return Err(ApiError::not_found("Stocktake session not found"));
        };
        if status != "in_progress" {
            return Err(ApiError::conflict("Stocktake session is already finalized"));
        }

        let mut stmt = tx.prepare(
            "SELECT target_type, target_id, unit, actual_qty_micro, variance_qty_micro
             FROM stocktake_lines WHERE stocktake_id = ?1",
        )?;
        let lines = stmt
            .query_map([&sid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let mut adjusted = 0usize;
        for (ttype, tid, unit, actual_micro, var_micro) in lines {
            let actual_major = micro_to_major(actual_micro);
            match ttype.as_str() {
                "inventory" => {
                    let prev_micro: i64 = tx
                        .query_row(
                            "SELECT quantity_micro FROM inventory_items WHERE id = ?1",
                            [&tid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or(0);
                    tx.execute(
                        "UPDATE inventory_items SET quantity_micro = ?1, last_counted_qty = ?2, last_counted_micro = ?1, last_counted_at = datetime('now'), updated_at = datetime('now') WHERE id = ?3",
                        rusqlite::params![actual_micro, actual_major, tid],
                    )?;
                    if var_micro != 0 {
                        let delta = actual_micro - prev_micro;
                        tx.execute(
                            "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
                             VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, ?10, 'stocktake', ?11, ?12)",
                            rusqlite::params![
                                Uuid::new_v4().to_string(),
                                tid,
                                micro_to_major(delta),
                                micro_to_major(prev_micro),
                                actual_major,
                                delta,
                                prev_micro,
                                actual_micro,
                                unit,
                                format!("Stocktake {ref_code}"),
                                sid,
                                actor
                            ],
                        )?;
                        adjusted += 1;
                    }
                }
                "supply" => {
                    let prev_micro: i64 = tx
                        .query_row(
                            "SELECT quantity_micro FROM supplies WHERE id = ?1",
                            [&tid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or(0);
                    tx.execute(
                        "UPDATE supplies SET quantity_micro = ?1, last_counted_qty = ?2, last_counted_micro = ?1, last_counted_at = datetime('now'), updated_at = datetime('now') WHERE id = ?3",
                        rusqlite::params![actual_micro, actual_major, tid],
                    )?;
                    if var_micro != 0 {
                        let delta = actual_micro - prev_micro;
                        tx.execute(
                            "INSERT INTO supply_movements (supply_id, quantity_delta, delta_micro, movement_type, unit, stock_after, stock_after_micro, reason, actor_user_id, reference_type, reference_id)
                             VALUES (?1, ?2, ?3, 'stocktake', ?4, ?5, ?6, ?7, ?8, 'stocktake', ?9)",
                            rusqlite::params![
                                tid,
                                micro_to_major(delta),
                                delta,
                                unit,
                                actual_major,
                                actual_micro,
                                format!("Stocktake {ref_code}"),
                                actor,
                                sid
                            ],
                        )?;
                        adjusted += 1;
                    }
                }
                _ => {
                    let prev_micro: i64 = tx
                        .query_row(
                            "SELECT quantity_micro FROM products WHERE id = ?1",
                            [&tid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or(0);
                    tx.execute(
                        "UPDATE products SET quantity_micro = ?1, stock_quantity = ?2, updated_at = datetime('now') WHERE id = ?3",
                        rusqlite::params![actual_micro, actual_major, tid],
                    )?;
                    if var_micro != 0 {
                        let delta = actual_micro - prev_micro;
                        tx.execute(
                            "INSERT INTO inventory_movements (product_id, quantity_delta, delta_micro, movement_type, reference_type, reference_id, reason, actor_user_id, stock_after, stock_after_micro)
                             VALUES (?1, ?2, ?3, 'stocktake', 'stocktake', ?4, ?5, ?6, ?7, ?8)",
                            rusqlite::params![
                                tid,
                                micro_to_major(delta),
                                delta,
                                sid,
                                format!("Stocktake {ref_code}"),
                                actor,
                                actual_major,
                                actual_micro
                            ],
                        )?;
                        adjusted += 1;
                    }
                }
            }
        }

        tx.execute(
            "UPDATE stocktake_sessions SET status = 'reconciled', reconciled_by = ?1, reconciled_at = datetime('now') WHERE id = ?2",
            rusqlite::params![actor, sid],
        )?;
        tx.commit()?;
        Ok(json!({
            "id": sid,
            "status": "reconciled",
            "adjusted_items": adjusted
        }))
    })
    .await?;
    Ok(Json(res))
}

async fn finalize_stocktake(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "stocktake id")?;
    let actor = body
        .as_ref()
        .and_then(|b| b.get("reconciled_by").or_else(|| b.get("actor_user_id")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("system")
        .to_string();
    do_finalize_stocktake(&st, sid, actor).await
}

async fn reconcile_stocktake_body(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(
        body.get("stocktake_id")
            .or_else(|| body.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "stocktake_id",
    )?;
    let actor = opt_non_empty(body.get("reconciled_by"), 128, "reconciled_by")?
        .unwrap_or_else(|| "system".to_string());
    do_finalize_stocktake(&st, sid, actor).await
}

// ============================================================================
// Purchasing (Suppliers, POs, Receive, Payments, Credit Notes, Ledger)
// ============================================================================

async fn list_suppliers(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let suppliers = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, s.contact_person, s.phone, s.email, s.category, s.payment_terms,
                    s.lead_time_days, s.balance_due, s.is_active, s.created_at, s.updated_at,
                    COALESCE((SELECT SUM(CASE WHEN entry_type = 'invoice' THEN amount_minor ELSE -amount_minor END) FROM supplier_ledger_entries l WHERE l.supplier_id = s.id), 0)
             FROM suppliers s WHERE s.is_active = 1 ORDER BY s.name ASC",
        )?;
        let out = stmt
            .query_map([], |r| {
                let ledger_bal_minor: i64 = r.get(12)?;
                let bal_due = round2(minor_to_major(ledger_bal_minor));
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "contact_person": r.get::<_, Option<String>>(2)?,
                    "phone": r.get::<_, Option<String>>(3)?,
                    "email": r.get::<_, Option<String>>(4)?,
                    "category": r.get::<_, Option<String>>(5)?,
                    "payment_terms": r.get::<_, Option<String>>(6)?,
                    "lead_time_days": r.get::<_, Option<i64>>(7)?,
                    "balance_due": bal_due,
                    "is_active": r.get::<_, i64>(9)? != 0,
                    "created_at": r.get::<_, Option<String>>(10)?,
                    "updated_at": r.get::<_, Option<String>>(11)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "suppliers": suppliers })))
}

async fn create_supplier(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = validate_non_empty_str(
        body.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let contact = opt_non_empty(body.get("contact_person"), MAX_NAME_LEN, "contact_person")?;
    let phone = opt_non_empty(body.get("phone"), 64, "phone")?;
    let email = opt_non_empty(body.get("email"), 128, "email")?;
    let category = opt_non_empty(body.get("category"), 80, "category")?;
    let terms = opt_non_empty(body.get("payment_terms"), 64, "payment_terms")?
        .unwrap_or_else(|| "COD".to_string());
    let lead_days = body
        .get("lead_time_days")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    if lead_days < 0 {
        return Err(ApiError::unprocessable("lead_time_days cannot be negative"));
    }

    let created = run_write_api(&st.db, move |conn| {
        let sid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO suppliers (id, name, contact_person, phone, email, category, payment_terms, lead_time_days, balance_due, is_active, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 1, datetime('now'), datetime('now'))",
            rusqlite::params![sid, name, contact, phone, email, category, terms, lead_days],
        )?;
        Ok(json!({
            "id": sid,
            "name": name,
            "contact_person": contact,
            "phone": phone,
            "email": email,
            "category": category,
            "payment_terms": terms,
            "lead_time_days": lead_days,
            "balance_due": 0.0,
            "is_active": true
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_supplier(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supplier id")?;
    let name_opt = if body.get("name").is_some() {
        Some(validate_non_empty_str(
            body.get("name").and_then(|v| v.as_str()),
            "name",
            MAX_NAME_LEN,
        )?)
    } else {
        None
    };
    let contact_opt = opt_non_empty(body.get("contact_person"), MAX_NAME_LEN, "contact_person")?;
    let phone_opt = opt_non_empty(body.get("phone"), 64, "phone")?;
    let email_opt = opt_non_empty(body.get("email"), 128, "email")?;
    let cat_opt = opt_non_empty(body.get("category"), 80, "category")?;
    let terms_opt = opt_non_empty(body.get("payment_terms"), 64, "payment_terms")?;
    let lead_opt = body.get("lead_time_days").and_then(|v| v.as_i64());
    if let Some(d) = lead_opt
        && d < 0
    {
        return Err(ApiError::unprocessable("lead_time_days cannot be negative"));
    }

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<(String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, i64)> = conn
            .query_row(
                "SELECT name, contact_person, phone, email, category, payment_terms, lead_time_days FROM suppliers WHERE id = ?1 AND is_active = 1",
                [&sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?;
        let Some((c_name, c_contact, c_phone, c_email, c_cat, c_terms, c_lead)) = cur else {
            return Err(ApiError::not_found("Supplier not found"));
        };
        let n_name = name_opt.unwrap_or(c_name);
        let n_contact = contact_opt.or(c_contact);
        let n_phone = phone_opt.or(c_phone);
        let n_email = email_opt.or(c_email);
        let n_cat = cat_opt.or(c_cat);
        let n_terms = terms_opt.or(c_terms).unwrap_or_else(|| "COD".to_string());
        let n_lead = lead_opt.unwrap_or(c_lead);
        conn.execute(
            "UPDATE suppliers SET name = ?1, contact_person = ?2, phone = ?3, email = ?4, category = ?5, payment_terms = ?6, lead_time_days = ?7, updated_at = datetime('now') WHERE id = ?8",
            rusqlite::params![n_name, n_contact, n_phone, n_email, n_cat, n_terms, n_lead, sid],
        )?;
        Ok(json!({
            "id": sid,
            "name": n_name,
            "contact_person": n_contact,
            "phone": n_phone,
            "email": n_email,
            "category": n_cat,
            "payment_terms": n_terms,
            "lead_time_days": n_lead
        }))
    })
    .await?;

    Ok(Json(updated))
}

async fn delete_supplier(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supplier id")?;
    run_write_api(&st.db, move |conn| {
        let changed = conn.execute(
            "UPDATE suppliers SET is_active = 0, updated_at = datetime('now') WHERE id = ?1 AND is_active = 1",
            [&sid],
        )?;
        if changed == 0 {
            return Err(ApiError::not_found("Supplier not found"));
        }
        Ok(json!({ "deleted": true, "id": sid }))
    })
    .await
    .map(Json)
}

async fn pay_supplier(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let sid = validate_id_str(&id, "supplier id")?;
    let amount = parse_optional_f64(&body, &["amount"], "amount")?
        .ok_or_else(|| ApiError::bad_request("amount is required"))?;
    let amount_minor = to_minor_non_neg(amount, "amount")?;
    if amount_minor <= 0 {
        return Err(ApiError::unprocessable("Payment amount must be positive"));
    }
    let method = opt_non_empty(body.get("payment_method"), 64, "payment_method")?
        .unwrap_or_else(|| "cash".to_string());
    let shift_id = opt_non_empty(body.get("shift_session_id"), 128, "shift_session_id")?;
    let po_id_opt = opt_non_empty(
        body.get("po_id").or_else(|| body.get("purchase_order_id")),
        128,
        "po_id",
    )?;
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;
    let actor = opt_non_empty(body.get("actor_user_id"), 128, "actor_user_id")?
        .unwrap_or_else(|| "system".to_string());

    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let exists: Option<String> = tx
            .query_row("SELECT id FROM suppliers WHERE id = ?1", [&sid], |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found("Supplier not found"));
        }

        let mut remaining_minor = amount_minor;
        if let Some(ref pid) = po_id_opt {
            let po_row: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT total_amount_minor, paid_amount_minor FROM purchase_orders WHERE id = ?1 AND supplier_id = ?2",
                    rusqlite::params![pid, sid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((tot_m, paid_m)) = po_row {
                let due_m = (tot_m - paid_m).max(0);
                let apply_m = remaining_minor.min(due_m);
                let next_paid = paid_m + apply_m;
                let pay_status = if next_paid >= tot_m { "paid" } else if next_paid > 0 { "partial" } else { "unpaid" };
                tx.execute(
                    "UPDATE purchase_orders SET paid_amount_minor = ?1, paid_amount = ?2, payment_status = ?3, updated_at = datetime('now') WHERE id = ?4",
                    rusqlite::params![next_paid, minor_to_major(next_paid), pay_status, pid],
                )?;
            }
        } else {
            let mut stmt = tx.prepare(
                "SELECT id, total_amount_minor, paid_amount_minor
                 FROM purchase_orders
                 WHERE supplier_id = ?1 AND payment_status != 'paid'
                 ORDER BY created_at ASC",
            )?;
            let pos = stmt
                .query_map([&sid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            for (pid, tot_m, paid_m) in pos {
                if remaining_minor <= 0 {
                    break;
                }
                let due_m = (tot_m - paid_m).max(0);
                let apply_m = remaining_minor.min(due_m);
                if apply_m > 0 {
                    let next_paid = paid_m + apply_m;
                    let pay_status = if next_paid >= tot_m { "paid" } else { "partial" };
                    tx.execute(
                        "UPDATE purchase_orders SET paid_amount_minor = ?1, paid_amount = ?2, payment_status = ?3, updated_at = datetime('now') WHERE id = ?4",
                        rusqlite::params![next_paid, minor_to_major(next_paid), pay_status, pid],
                    )?;
                    remaining_minor -= apply_m;
                }
            }
        }

        let lid = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO supplier_ledger_entries (id, supplier_id, entry_type, reference_id, amount, amount_minor, payment_method, shift_session_id, notes, created_by)
             VALUES (?1, ?2, 'payment', ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                lid,
                sid,
                po_id_opt,
                minor_to_major(amount_minor),
                amount_minor,
                method,
                shift_id,
                notes,
                actor
            ],
        )?;
        let bal_minor: i64 = tx.query_row(
            "SELECT COALESCE(SUM(CASE WHEN entry_type = 'invoice' THEN amount_minor ELSE -amount_minor END), 0)
             FROM supplier_ledger_entries WHERE supplier_id = ?1",
            [&sid],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE suppliers SET balance_due = ?1, updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![minor_to_major(bal_minor), sid],
        )?;
        tx.commit()?;
        Ok(json!({
            "ledger_entry_id": lid,
            "supplier_id": sid,
            "amount": round2(minor_to_major(amount_minor)),
            "payment_method": method,
            "balance_due": round2(minor_to_major(bal_minor))
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(json!(res))))
}

fn insert_credit_note_sync(
    conn: &mut Connection,
    supplier_id: String,
    po_id: Option<String>,
    haccp_log_id: Option<String>,
    amount_minor: i64,
    reason: String,
    actor: String,
) -> Result<Value, ApiError> {
    let tx = conn.transaction()?;
    let exists: Option<String> = tx
        .query_row(
            "SELECT id FROM suppliers WHERE id = ?1",
            [&supplier_id],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(ApiError::not_found("Supplier not found"));
    }
    let cid = Uuid::new_v4().to_string();
    let amount_major = minor_to_major(amount_minor);
    tx.execute(
        "INSERT INTO supplier_credit_notes (id, supplier_id, po_id, haccp_log_id, amount, amount_minor, reason, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'applied')",
        rusqlite::params![cid, supplier_id, po_id, haccp_log_id, amount_major, amount_minor, reason],
    )?;
    tx.execute(
        "INSERT INTO supplier_ledger_entries (id, supplier_id, entry_type, reference_id, amount, amount_minor, notes, created_by)
         VALUES (?1, ?2, 'credit_note', ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![Uuid::new_v4().to_string(), supplier_id, cid, amount_major, amount_minor, reason, actor],
    )?;
    let bal_minor: i64 = tx.query_row(
        "SELECT COALESCE(SUM(CASE WHEN entry_type = 'invoice' THEN amount_minor ELSE -amount_minor END), 0)
         FROM supplier_ledger_entries WHERE supplier_id = ?1",
        [&supplier_id],
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE suppliers SET balance_due = ?1, updated_at = datetime('now') WHERE id = ?2",
        rusqlite::params![minor_to_major(bal_minor), supplier_id],
    )?;
    tx.commit()?;
    Ok(json!({
        "id": cid,
        "supplier_id": supplier_id,
        "po_id": po_id,
        "amount": round2(amount_major),
        "reason": reason,
        "status": "applied",
        "balance_due": round2(minor_to_major(bal_minor))
    }))
}

async fn create_supplier_credit_note(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let sid = validate_id_str(&id, "supplier id")?;
    let amount = parse_optional_f64(&body, &["amount"], "amount")?
        .ok_or_else(|| ApiError::bad_request("amount is required"))?;
    let amount_minor = to_minor_non_neg(amount, "amount")?;
    if amount_minor <= 0 {
        return Err(ApiError::unprocessable(
            "Credit note amount must be positive",
        ));
    }
    let reason = validate_non_empty_str(
        body.get("reason").and_then(|v| v.as_str()),
        "reason",
        MAX_NOTES_LEN,
    )?;
    let po_id = opt_non_empty(body.get("po_id"), 128, "po_id")?;
    let haccp_log_id = opt_non_empty(body.get("haccp_log_id"), 128, "haccp_log_id")?;
    let actor = opt_non_empty(body.get("actor_user_id"), 128, "actor_user_id")?
        .unwrap_or_else(|| "system".to_string());

    let res = run_write_api(&st.db, move |conn| {
        insert_credit_note_sync(conn, sid, po_id, haccp_log_id, amount_minor, reason, actor)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(json!(res))))
}

async fn list_credit_notes(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let notes = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT c.id, c.supplier_id, COALESCE(s.name, ''), c.po_id, c.haccp_log_id, c.amount_minor, c.reason, c.status, c.created_at
             FROM supplier_credit_notes c
             LEFT JOIN suppliers s ON s.id = c.supplier_id
             ORDER BY c.created_at DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "supplier_id": r.get::<_, String>(1)?,
                    "supplier_name": r.get::<_, String>(2)?,
                    "po_id": r.get::<_, Option<String>>(3)?,
                    "haccp_log_id": r.get::<_, Option<String>>(4)?,
                    "amount": round2(minor_to_major(r.get::<_, i64>(5)?)),
                    "reason": r.get::<_, String>(6)?,
                    "status": r.get::<_, String>(7)?,
                    "created_at": r.get::<_, String>(8)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "credit_notes": notes })))
}

async fn create_credit_note_top(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let sid = validate_id_str(
        body.get("supplier_id")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "supplier_id",
    )?;
    let amount = parse_optional_f64(&body, &["amount"], "amount")?
        .ok_or_else(|| ApiError::bad_request("amount is required"))?;
    let amount_minor = to_minor_non_neg(amount, "amount")?;
    if amount_minor <= 0 {
        return Err(ApiError::unprocessable(
            "Credit note amount must be positive",
        ));
    }
    let reason = validate_non_empty_str(
        body.get("reason").and_then(|v| v.as_str()),
        "reason",
        MAX_NOTES_LEN,
    )?;
    let po_id = opt_non_empty(body.get("po_id"), 128, "po_id")?;
    let haccp_log_id = opt_non_empty(body.get("haccp_log_id"), 128, "haccp_log_id")?;
    let actor = opt_non_empty(body.get("actor_user_id"), 128, "actor_user_id")?
        .unwrap_or_else(|| "system".to_string());

    let res = run_write_api(&st.db, move |conn| {
        insert_credit_note_sync(conn, sid, po_id, haccp_log_id, amount_minor, reason, actor)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(json!(res))))
}

async fn get_supplier_statement(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = validate_id_str(&id, "supplier id")?;
    let stmt_res = run_read_api(&st.db, move |conn| {
        let sup: Option<Value> = conn
            .query_row(
                "SELECT id, name, contact_person, phone, email, payment_terms, balance_due FROM suppliers WHERE id = ?1",
                [&sid],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "contact_person": r.get::<_, Option<String>>(2)?,
                        "phone": r.get::<_, Option<String>>(3)?,
                        "email": r.get::<_, Option<String>>(4)?,
                        "payment_terms": r.get::<_, Option<String>>(5)?,
                        "balance_due": r.get::<_, f64>(6)?
                    }))
                },
            )
            .optional()?;
        let Some(supplier) = sup else {
            return Err(ApiError::not_found("Supplier not found"));
        };
        let mut stmt = conn.prepare(
            "SELECT id, entry_type, reference_id, amount_minor, payment_method, notes, created_by, created_at
             FROM supplier_ledger_entries WHERE supplier_id = ?1 ORDER BY created_at ASC",
        )?;
        let mut running_minor: i64 = 0;
        let mut total_invoiced_minor: i64 = 0;
        let mut total_paid_minor: i64 = 0;
        let mut total_credits_minor: i64 = 0;
        let raw_entries = stmt
            .query_map([&sid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut entries = Vec::with_capacity(raw_entries.len());
        for (eid, etype, ref_id, amt_m, method, notes, actor, cat) in raw_entries {
            match etype.as_str() {
                "invoice" => {
                    running_minor += amt_m;
                    total_invoiced_minor += amt_m;
                }
                "credit_note" => {
                    running_minor -= amt_m;
                    total_credits_minor += amt_m;
                }
                _ => {
                    running_minor -= amt_m;
                    total_paid_minor += amt_m;
                }
            }
            entries.push(json!({
                "id": eid,
                "entry_type": etype,
                "reference_id": ref_id,
                "amount": round2(minor_to_major(amt_m)),
                "payment_method": method,
                "notes": notes,
                "created_by": actor,
                "created_at": cat,
                "running_balance": round2(minor_to_major(running_minor))
            }));
        }
        Ok(json!({
            "supplier": supplier,
            "entries": entries,
            "ledger": entries,
            "summary": {
                "total_invoiced": round2(minor_to_major(total_invoiced_minor)),
                "total_paid": round2(minor_to_major(total_paid_minor)),
                "total_credits": round2(minor_to_major(total_credits_minor)),
                "balance_due": round2(minor_to_major(running_minor))
            }
        }))
    })
    .await?;

    Ok(Json(stmt_res))
}

async fn list_purchase_orders(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let pos = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT po.id, po.po_number, po.supplier_id, COALESCE(s.name, ''), po.status, po.payment_status,
                    po.subtotal_minor, po.tax_amount_minor, po.shipping_cost_minor, po.total_amount_minor, po.paid_amount_minor,
                    po.credit_terms, po.expected_date, po.notes, po.received_at, po.created_at,
                    (SELECT COUNT(*) FROM purchase_order_items i WHERE i.purchase_order_id = po.id)
             FROM purchase_orders po
             LEFT JOIN suppliers s ON s.id = po.supplier_id
             ORDER BY po.created_at DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                let tot_m: i64 = r.get(9)?;
                let paid_m: i64 = r.get(10)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "po_number": r.get::<_, String>(1)?,
                    "supplier_id": r.get::<_, String>(2)?,
                    "supplier_name": r.get::<_, String>(3)?,
                    "status": r.get::<_, String>(4)?,
                    "payment_status": r.get::<_, String>(5)?,
                    "subtotal": round2(minor_to_major(r.get::<_, i64>(6)?)),
                    "tax_amount": round2(minor_to_major(r.get::<_, i64>(7)?)),
                    "shipping_cost": round2(minor_to_major(r.get::<_, i64>(8)?)),
                    "total_amount": round2(minor_to_major(tot_m)),
                    "paid_amount": round2(minor_to_major(paid_m)),
                    "balance_due": round2(minor_to_major((tot_m - paid_m).max(0))),
                    "credit_terms": r.get::<_, Option<String>>(11)?,
                    "expected_date": r.get::<_, Option<String>>(12)?,
                    "notes": r.get::<_, Option<String>>(13)?,
                    "received_at": r.get::<_, Option<String>>(14)?,
                    "created_at": r.get::<_, Option<String>>(15)?,
                    "item_count": r.get::<_, i64>(16)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "purchase_orders": pos, "orders": pos })))
}

#[derive(Debug)]
struct PoItemInput {
    target_type: String,
    target_id: String,
    item_name: Option<String>,
    unit: Option<String>,
    qty_micro: i64,
    unit_cost_minor: i64,
    batch_lot_number: Option<String>,
    expiry_date: Option<String>,
}

async fn create_purchase_order(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let supplier_id = validate_id_str(
        body.get("supplier_id")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "supplier_id",
    )?;
    let raw_items = body
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::bad_request("items array is required"))?;
    if raw_items.is_empty() {
        return Err(ApiError::unprocessable(
            "Purchase order must contain at least one item",
        ));
    }

    let tax_minor = match parse_optional_f64(&body, &["tax_amount"], "tax_amount")? {
        Some(v) => to_minor_non_neg(v, "tax_amount")?,
        None => 0,
    };
    let shipping_minor = match parse_optional_f64(&body, &["shipping_cost"], "shipping_cost")? {
        Some(v) => to_minor_non_neg(v, "shipping_cost")?,
        None => 0,
    };
    let terms = opt_non_empty(body.get("credit_terms"), 64, "credit_terms")?
        .unwrap_or_else(|| "COD".to_string());
    let expected_date = opt_non_empty(body.get("expected_date"), 64, "expected_date")?;
    let due_date = opt_non_empty(body.get("due_date"), 64, "due_date")?;
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;
    let actor = opt_non_empty(body.get("created_by"), 128, "created_by")?
        .unwrap_or_else(|| "system".to_string());

    let mut items = Vec::with_capacity(raw_items.len());
    for entry in raw_items {
        let ttype = entry
            .get("target_type")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_else(|| "inventory".to_string());
        if !matches!(ttype.as_str(), "inventory" | "supply" | "product") {
            return Err(ApiError::unprocessable("Invalid PO item target_type"));
        }
        let tid = validate_id_str(
            entry
                .get("target_id")
                .or_else(|| entry.get("inventory_item_id"))
                .or_else(|| entry.get("supply_id"))
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "target_id",
        )?;
        let qty = parse_optional_f64(entry, &["ordered_qty", "quantity"], "ordered_qty")?
            .ok_or_else(|| ApiError::bad_request("ordered_qty is required"))?;
        let qty_micro = to_micro_pos(qty, "ordered_qty")?;
        let unit_cost = parse_optional_f64(entry, &["unit_cost", "cost_price"], "unit_cost")?
            .ok_or_else(|| ApiError::bad_request("unit_cost is required"))?;
        let unit_cost_minor = to_minor_non_neg(unit_cost, "unit_cost")?;
        let item_name = opt_non_empty(entry.get("item_name"), MAX_NAME_LEN, "item_name")?;
        let unit = opt_non_empty(entry.get("unit"), 40, "unit")?;
        let batch_lot_number =
            opt_non_empty(entry.get("batch_lot_number"), 128, "batch_lot_number")?;
        let expiry_date = opt_non_empty(entry.get("expiry_date"), 64, "expiry_date")?;

        items.push(PoItemInput {
            target_type: ttype,
            target_id: tid,
            item_name,
            unit,
            qty_micro,
            unit_cost_minor,
            batch_lot_number,
            expiry_date,
        });
    }

    let created = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let sup_exists: Option<String> = tx
            .query_row("SELECT name FROM suppliers WHERE id = ?1", [&supplier_id], |r| r.get(0))
            .optional()?;
        let Some(supplier_name) = sup_exists else {
            return Err(ApiError::not_found("Supplier not found"));
        };

        let po_id = Uuid::new_v4().to_string();
        let po_number = format!("PO-{}", &po_id.replace('-', "").to_uppercase()[..8]);

        let mut subtotal_minor: i64 = 0;
        let mut resolved_items = Vec::with_capacity(items.len());
        for item in items {
            let (db_name, db_unit): (String, String) = match item.target_type.as_str() {
                "inventory" => tx
                    .query_row(
                        "SELECT name, unit FROM inventory_items WHERE id = ?1",
                        [&item.target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::unprocessable(format!("Inventory item {} not found", item.target_id)))?,
                "supply" => tx
                    .query_row(
                        "SELECT name, base_unit FROM supplies WHERE id = ?1 AND deleted_at IS NULL",
                        [&item.target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::unprocessable(format!("Supply {} not found", item.target_id)))?,
                _ => tx
                    .query_row(
                        "SELECT name, COALESCE(unit, 'each') FROM products WHERE id = ?1 AND deleted_at IS NULL",
                        [&item.target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| ApiError::unprocessable(format!("Product {} not found", item.target_id)))?,
            };
            let line_total_minor =
                ((item.qty_micro as i128 * item.unit_cost_minor as i128) + 500_000) as i64 / 1_000_000;
            subtotal_minor += line_total_minor;
            resolved_items.push((
                Uuid::new_v4().to_string(),
                item.target_type,
                item.target_id,
                item.item_name.unwrap_or(db_name),
                item.unit.unwrap_or(db_unit),
                item.qty_micro,
                item.unit_cost_minor,
                line_total_minor,
                item.batch_lot_number,
                item.expiry_date,
            ));
        }

        let total_minor = subtotal_minor + tax_minor + shipping_minor;
        tx.execute(
            "INSERT INTO purchase_orders (
                id, po_number, supplier_id, status, payment_status,
                subtotal, subtotal_minor, tax_amount, tax_amount_minor, shipping_cost, shipping_cost_minor,
                total_amount, total_amount_minor, paid_amount, paid_amount_minor,
                credit_terms, expected_date, due_date, notes, created_by, created_at, updated_at
             ) VALUES (?1, ?2, ?3, 'ordered', 'unpaid', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, 0, ?12, ?13, ?14, ?15, ?16, datetime('now'), datetime('now'))",
            rusqlite::params![
                po_id,
                po_number,
                supplier_id,
                minor_to_major(subtotal_minor),
                subtotal_minor,
                minor_to_major(tax_minor),
                tax_minor,
                minor_to_major(shipping_minor),
                shipping_minor,
                minor_to_major(total_minor),
                total_minor,
                terms,
                expected_date,
                due_date,
                notes,
                actor,
            ],
        )?;

        let mut out_items = Vec::with_capacity(resolved_items.len());
        for (lid, ttype, tid, iname, unit, qty_micro, ucost_minor, ltot_minor, lot, exp) in resolved_items {
            tx.execute(
                "INSERT INTO purchase_order_items (
                    id, purchase_order_id, target_type, target_id, item_name, unit,
                    ordered_qty, ordered_qty_micro, received_qty, received_qty_micro,
                    unit_cost, unit_cost_minor, line_total, line_total_minor,
                    batch_lot_number, expiry_date
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 0, ?9, ?10, ?11, ?12, ?13, ?14)",
                rusqlite::params![
                    lid,
                    po_id,
                    ttype,
                    tid,
                    iname,
                    unit,
                    micro_to_major(qty_micro),
                    qty_micro,
                    minor_to_major(ucost_minor),
                    ucost_minor,
                    minor_to_major(ltot_minor),
                    ltot_minor,
                    lot,
                    exp,
                ],
            )?;
            out_items.push(json!({
                "id": lid,
                "target_type": ttype,
                "target_id": tid,
                "item_name": iname,
                "unit": unit,
                "ordered_qty": micro_to_major(qty_micro),
                "received_qty": 0.0,
                "unit_cost": round2(minor_to_major(ucost_minor)),
                "line_total": round2(minor_to_major(ltot_minor))
            }));
        }

        tx.commit()?;
        Ok(json!({
            "id": po_id,
            "po_number": po_number,
            "supplier_id": supplier_id,
            "supplier_name": supplier_name,
            "status": "ordered",
            "payment_status": "unpaid",
            "subtotal": round2(minor_to_major(subtotal_minor)),
            "tax_amount": round2(minor_to_major(tax_minor)),
            "shipping_cost": round2(minor_to_major(shipping_minor)),
            "total_amount": round2(minor_to_major(total_minor)),
            "items": out_items
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn get_purchase_order(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let po_id = validate_id_str(&id, "purchase order id")?;
    let res = run_read_api(&st.db, move |conn| {
        let po: Option<Value> = conn
            .query_row(
                "SELECT po.id, po.po_number, po.supplier_id, COALESCE(s.name, ''), po.status, po.payment_status,
                        po.subtotal_minor, po.tax_amount_minor, po.shipping_cost_minor, po.total_amount_minor, po.paid_amount_minor,
                        po.credit_terms, po.expected_date, po.notes, po.received_at, po.created_at
                 FROM purchase_orders po
                 LEFT JOIN suppliers s ON s.id = po.supplier_id
                 WHERE po.id = ?1",
                [&po_id],
                |r| {
                    let tot_m: i64 = r.get(9)?;
                    let paid_m: i64 = r.get(10)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "po_number": r.get::<_, String>(1)?,
                        "supplier_id": r.get::<_, String>(2)?,
                        "supplier_name": r.get::<_, String>(3)?,
                        "status": r.get::<_, String>(4)?,
                        "payment_status": r.get::<_, String>(5)?,
                        "subtotal": round2(minor_to_major(r.get::<_, i64>(6)?)),
                        "tax_amount": round2(minor_to_major(r.get::<_, i64>(7)?)),
                        "shipping_cost": round2(minor_to_major(r.get::<_, i64>(8)?)),
                        "total_amount": round2(minor_to_major(tot_m)),
                        "paid_amount": round2(minor_to_major(paid_m)),
                        "balance_due": round2(minor_to_major((tot_m - paid_m).max(0))),
                        "credit_terms": r.get::<_, Option<String>>(11)?,
                        "expected_date": r.get::<_, Option<String>>(12)?,
                        "notes": r.get::<_, Option<String>>(13)?,
                        "received_at": r.get::<_, Option<String>>(14)?,
                        "created_at": r.get::<_, Option<String>>(15)?
                    }))
                },
            )
            .optional()?;
        let Some(mut po_val) = po else {
            return Err(ApiError::not_found("Purchase order not found"));
        };
        let mut stmt = conn.prepare(
            "SELECT id, target_type, target_id, item_name, unit, ordered_qty, received_qty, unit_cost_minor, line_total_minor, batch_lot_number, expiry_date
             FROM purchase_order_items WHERE purchase_order_id = ?1",
        )?;
        let items: Vec<Value> = stmt
            .query_map([&po_id], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "target_type": r.get::<_, String>(1)?,
                    "target_id": r.get::<_, String>(2)?,
                    "item_name": r.get::<_, String>(3)?,
                    "unit": r.get::<_, String>(4)?,
                    "ordered_qty": r.get::<_, f64>(5)?,
                    "received_qty": r.get::<_, f64>(6)?,
                    "unit_cost": round2(minor_to_major(r.get::<_, i64>(7)?)),
                    "line_total": round2(minor_to_major(r.get::<_, i64>(8)?)),
                    "batch_lot_number": r.get::<_, Option<String>>(9)?,
                    "expiry_date": r.get::<_, Option<String>>(10)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(obj) = po_val.as_object_mut() {
            obj.insert("items".to_string(), Value::Array(items));
        }
        Ok(po_val)
    })
    .await?;

    Ok(Json(res))
}

async fn receive_purchase_order_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let po_id = validate_id_str(&id, "purchase order id")?;
    let actor = body
        .as_ref()
        .and_then(|b| b.get("received_by").or_else(|| b.get("actor_user_id")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("system")
        .to_string();

    let mut overrides: HashMap<String, f64> = HashMap::new();
    if let Some(Json(ref v)) = body
        && let Some(arr) = v.get("items").and_then(|x| x.as_array())
    {
        for entry in arr {
            if let Some(lid) = entry.get("id").and_then(|x| x.as_str()) {
                let q = parse_optional_f64(entry, &["received_qty", "quantity"], "received_qty")?;
                if let Some(val) = q {
                    if !val.is_finite() || val < 0.0 {
                        return Err(ApiError::unprocessable("received_qty cannot be negative"));
                    }
                    overrides.insert(lid.to_string(), val);
                }
            }
        }
    }

    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let po_row: Option<(String, String, i64, String)> = tx
            .query_row(
                "SELECT status, supplier_id, total_amount_minor, po_number FROM purchase_orders WHERE id = ?1",
                [&po_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((status, supplier_id, total_amount_minor, po_number)) = po_row else {
            return Err(ApiError::not_found("Purchase order not found"));
        };
        if status == "received" {
            return Err(ApiError::conflict("Purchase order is already received"));
        }

        let mut stmt = tx.prepare(
            "SELECT id, target_type, target_id, item_name, unit, ordered_qty, received_qty, unit_cost_minor, batch_lot_number, expiry_date
             FROM purchase_order_items WHERE purchase_order_id = ?1",
        )?;
        let items = stmt
            .query_map([&po_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                    r.get::<_, f64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let mut all_received = true;
        let mut updated_costs = Vec::new();
        for (lid, ttype, tid, iname, unit, ord_qty, prev_rec_qty, ucost_minor, lot, exp) in items {
            let receive_qty = overrides
                .get(&lid)
                .copied()
                .unwrap_or_else(|| (ord_qty - prev_rec_qty).max(0.0));
            let new_rec_qty = prev_rec_qty + receive_qty;
            if new_rec_qty + 1e-6 < ord_qty {
                all_received = false;
            }
            let receive_micro = (receive_qty * 1_000_000.0).round() as i64;
            let ucost_major = minor_to_major(ucost_minor);

            if receive_micro > 0 {
                match ttype.as_str() {
                    "inventory" => {
                        let (old_micro, old_cost_minor): (i64, i64) = tx.query_row(
                            "SELECT quantity_micro, price_minor FROM inventory_items WHERE id = ?1",
                            [&tid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        let old_qty = micro_to_major(old_micro);
                        let new_avg = compute_weighted_avg_cost(
                            old_qty,
                            minor_to_major(old_cost_minor),
                            receive_qty,
                            ucost_major,
                        );
                        let new_micro = old_micro + receive_micro;
                        let new_price_minor = (new_avg * 100.0).round() as i64;
                        tx.execute(
                            "UPDATE inventory_items SET quantity_micro = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                            rusqlite::params![new_micro, new_price_minor, tid],
                        )?;
                        tx.execute(
                            "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, quantity_delta, stock_after, delta_micro, prev_micro, new_micro, unit, reason, reference_type, reference_id, actor_user_id)
                             VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, ?3, ?5, ?6, ?7, ?8, ?9, ?10, 'po_received', ?11, ?12)",
                            rusqlite::params![
                                Uuid::new_v4().to_string(),
                                tid,
                                receive_qty,
                                old_qty,
                                micro_to_major(new_micro),
                                receive_micro,
                                old_micro,
                                new_micro,
                                unit,
                                format!("Received PO {po_number}"),
                                po_id,
                                actor
                            ],
                        )?;
                        if let Some(ref lot_code) = lot {
                            tx.execute(
                                "INSERT INTO haccp_batches (id, inventory_item_id, item_name, batch_code, lot_number, expiry_date, expires_at, quantity, status, created_by)
                                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?5, ?6, 'active', ?7)",
                                rusqlite::params![
                                    Uuid::new_v4().to_string(),
                                    tid,
                                    iname,
                                    lot_code,
                                    exp.clone().unwrap_or_else(|| "2099-12-31".to_string()),
                                    receive_qty,
                                    actor
                                ],
                            )?;
                        }
                        updated_costs.push(json!({
                            "target_id": tid,
                            "new_weighted_cost": round2(new_avg),
                            "new_qty": micro_to_major(new_micro)
                        }));
                    }
                    "supply" => {
                        let (old_micro, old_cost_minor): (i64, i64) = tx.query_row(
                            "SELECT quantity_micro, price_minor FROM supplies WHERE id = ?1",
                            [&tid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        let old_qty = micro_to_major(old_micro);
                        let new_avg = compute_weighted_avg_cost(
                            old_qty,
                            minor_to_major(old_cost_minor),
                            receive_qty,
                            ucost_major,
                        );
                        let new_micro = old_micro + receive_micro;
                        let new_price_minor = (new_avg * 100.0).round() as i64;
                        tx.execute(
                            "UPDATE supplies SET quantity_micro = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                            rusqlite::params![new_micro, new_price_minor, tid],
                        )?;
                        tx.execute(
                            "INSERT INTO supply_movements (supply_id, quantity_delta, delta_micro, movement_type, unit, stock_after, stock_after_micro, reason, actor_user_id, reference_type, reference_id)
                             VALUES (?1, ?2, ?3, 'purchase', ?4, ?5, ?6, ?7, ?8, 'purchase_order', ?9)",
                            rusqlite::params![
                                tid,
                                receive_qty,
                                receive_micro,
                                unit,
                                micro_to_major(new_micro),
                                new_micro,
                                format!("Received PO {po_number}"),
                                actor,
                                po_id
                            ],
                        )?;
                        updated_costs.push(json!({
                            "target_id": tid,
                            "new_weighted_cost": round2(new_avg),
                            "new_qty": micro_to_major(new_micro)
                        }));
                    }
                    _ => {
                        let old_micro: i64 = tx.query_row(
                            "SELECT quantity_micro FROM products WHERE id = ?1",
                            [&tid],
                            |r| r.get(0),
                        )?;
                        let new_micro = old_micro + receive_micro;
                        tx.execute(
                            "UPDATE products SET quantity_micro = ?1, stock_quantity = ?2, updated_at = datetime('now') WHERE id = ?3",
                            rusqlite::params![new_micro, micro_to_major(new_micro), tid],
                        )?;
                    }
                }
            }

            tx.execute(
                "UPDATE purchase_order_items SET received_qty = ?1, received_qty_micro = ?2 WHERE id = ?3",
                rusqlite::params![new_rec_qty, (new_rec_qty * 1_000_000.0).round() as i64, lid],
            )?;
        }

        let next_status = if all_received { "received" } else { "partially_received" };
        tx.execute(
            "UPDATE purchase_orders SET status = ?1, received_at = datetime('now'), received_by = ?2, updated_at = datetime('now') WHERE id = ?3",
            rusqlite::params![next_status, actor, po_id],
        )?;

        let invoice_exists: Option<String> = tx
            .query_row(
                "SELECT id FROM supplier_ledger_entries WHERE supplier_id = ?1 AND entry_type = 'invoice' AND reference_id = ?2",
                rusqlite::params![supplier_id, po_id],
                |r| r.get(0),
            )
            .optional()?;
        if invoice_exists.is_none() && total_amount_minor > 0 {
            tx.execute(
                "INSERT INTO supplier_ledger_entries (id, supplier_id, entry_type, reference_id, amount, amount_minor, notes, created_by)
                 VALUES (?1, ?2, 'invoice', ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    supplier_id,
                    po_id,
                    minor_to_major(total_amount_minor),
                    total_amount_minor,
                    format!("PO {po_number} received"),
                    actor
                ],
            )?;
            let bal_minor: i64 = tx.query_row(
                "SELECT COALESCE(SUM(CASE WHEN entry_type = 'invoice' THEN amount_minor ELSE -amount_minor END), 0)
                 FROM supplier_ledger_entries WHERE supplier_id = ?1",
                [&supplier_id],
                |r| r.get(0),
            )?;
            tx.execute(
                "UPDATE suppliers SET balance_due = ?1, updated_at = datetime('now') WHERE id = ?2",
                rusqlite::params![minor_to_major(bal_minor), supplier_id],
            )?;
        }

        tx.commit()?;
        Ok(json!({
            "ok": true,
            "po_id": po_id,
            "status": next_status,
            "updated_costs": updated_costs
        }))
    })
    .await?;

    Ok(Json(res))
}

async fn auto_restock_low(
    State(st): State<AppState>,
    body: Option<Json<Value>>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let actor = body
        .as_ref()
        .and_then(|b| b.get("actor_user_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("system")
        .to_string();
    let res = run_write_api(&st.db, move |conn| {
        generate_draft_pos_for_low_stock(conn, &actor)
            .map_err(|e| ApiError::internal(e.to_string()))
    })
    .await?;
    Ok((StatusCode::CREATED, Json(json!(res))))
}

async fn record_po_payment(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let po_id = validate_id_str(&id, "purchase order id")?;
    let amount = parse_optional_f64(&body, &["amount"], "amount")?
        .ok_or_else(|| ApiError::bad_request("amount is required"))?;
    let amount_minor = to_minor_non_neg(amount, "amount")?;
    if amount_minor <= 0 {
        return Err(ApiError::unprocessable("Payment amount must be positive"));
    }
    let method = opt_non_empty(body.get("payment_method"), 64, "payment_method")?
        .unwrap_or_else(|| "cash".to_string());
    let shift_id = opt_non_empty(body.get("shift_session_id"), 128, "shift_session_id")?;
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;
    let actor = opt_non_empty(body.get("actor_user_id"), 128, "actor_user_id")?
        .unwrap_or_else(|| "system".to_string());

    let res = run_write_api(&st.db, move |conn| {
        let tx = conn.transaction()?;
        let po_row: Option<(String, i64, i64, String)> = tx
            .query_row(
                "SELECT supplier_id, total_amount_minor, paid_amount_minor, po_number FROM purchase_orders WHERE id = ?1",
                [&po_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((supplier_id, tot_m, paid_m, po_num)) = po_row else {
            return Err(ApiError::not_found("Purchase order not found"));
        };
        let remaining_due = (tot_m - paid_m).max(0);
        if amount_minor > remaining_due && tot_m > 0 {
            return Err(ApiError::unprocessable(
                "Payment amount exceeds remaining purchase order balance",
            ));
        }
        let next_paid = paid_m + amount_minor;
        let pay_status = if next_paid >= tot_m {
            "paid"
        } else if next_paid > 0 {
            "partial"
        } else {
            "unpaid"
        };
        tx.execute(
            "UPDATE purchase_orders SET paid_amount_minor = ?1, paid_amount = ?2, payment_status = ?3, updated_at = datetime('now') WHERE id = ?4",
            rusqlite::params![next_paid, minor_to_major(next_paid), pay_status, po_id],
        )?;
        let lid = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO supplier_ledger_entries (id, supplier_id, entry_type, reference_id, amount, amount_minor, payment_method, shift_session_id, notes, created_by)
             VALUES (?1, ?2, 'payment', ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                lid,
                supplier_id,
                po_id,
                minor_to_major(amount_minor),
                amount_minor,
                method,
                shift_id,
                notes.unwrap_or_else(|| format!("Payment for {po_num}")),
                actor
            ],
        )?;
        let bal_minor: i64 = tx.query_row(
            "SELECT COALESCE(SUM(CASE WHEN entry_type = 'invoice' THEN amount_minor ELSE -amount_minor END), 0)
             FROM supplier_ledger_entries WHERE supplier_id = ?1",
            [&supplier_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE suppliers SET balance_due = ?1, updated_at = datetime('now') WHERE id = ?2",
            rusqlite::params![minor_to_major(bal_minor), supplier_id],
        )?;
        tx.commit()?;
        Ok(json!({
            "po_id": po_id,
            "payment_status": pay_status,
            "paid_amount": round2(minor_to_major(next_paid)),
            "balance_due": round2(minor_to_major((tot_m - next_paid).max(0))),
            "ledger_entry_id": lid
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(json!(res))))
}

// ============================================================================
// HACCP (Tasks, Logs, CCP Logs, Checklists, Batches, Templates, Runs, Equipment, Alerts)
// ============================================================================

async fn list_haccp_tasks(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let tasks = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, category, station_id, frequency, target_value, is_active, created_at
             FROM haccp_tasks WHERE is_active = 1 ORDER BY created_at DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "category": r.get::<_, String>(2)?,
                    "station_id": r.get::<_, Option<String>>(3)?,
                    "frequency": r.get::<_, String>(4)?,
                    "target_value": r.get::<_, Option<String>>(5)?,
                    "is_active": r.get::<_, i64>(6)? != 0,
                    "created_at": r.get::<_, String>(7)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "tasks": tasks })))
}

async fn create_haccp_task(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let title = validate_non_empty_str(
        body.get("title").and_then(|v| v.as_str()),
        "title",
        MAX_NAME_LEN,
    )?;
    let category = opt_non_empty(body.get("category"), 80, "category")?
        .unwrap_or_else(|| "sanitation".to_string());
    let station_id = opt_non_empty(body.get("station_id"), 128, "station_id")?;
    let frequency = opt_non_empty(body.get("frequency"), 40, "frequency")?
        .unwrap_or_else(|| "daily".to_string());
    let target_value = opt_non_empty(body.get("target_value"), 128, "target_value")?;

    let created = run_write_api(&st.db, move |conn| {
        let tid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO haccp_tasks (id, title, category, station_id, frequency, target_value, is_active)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
            rusqlite::params![tid, title, category, station_id, frequency, target_value],
        )?;
        Ok(json!({
            "id": tid,
            "title": title,
            "category": category,
            "station_id": station_id,
            "frequency": frequency,
            "target_value": target_value,
            "is_active": true
        }))
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_haccp_logs(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let logs = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT l.id, l.task_id, COALESCE(t.title, ''), l.business_date, l.shift_id, l.status, l.measured_value,
                    l.completed_by, l.verified_by, l.verified_at, l.corrective_action, l.notes, l.created_at
             FROM haccp_logs l
             LEFT JOIN haccp_tasks t ON t.id = l.task_id
             ORDER BY l.created_at DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "task_id": r.get::<_, String>(1)?,
                    "task_title": r.get::<_, String>(2)?,
                    "business_date": r.get::<_, String>(3)?,
                    "shift_id": r.get::<_, Option<i64>>(4)?,
                    "status": r.get::<_, String>(5)?,
                    "measured_value": r.get::<_, Option<String>>(6)?,
                    "completed_by": r.get::<_, String>(7)?,
                    "verified_by": r.get::<_, Option<String>>(8)?,
                    "verified_at": r.get::<_, Option<String>>(9)?,
                    "corrective_action": r.get::<_, Option<String>>(10)?,
                    "notes": r.get::<_, Option<String>>(11)?,
                    "created_at": r.get::<_, String>(12)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "logs": logs })))
}

async fn create_haccp_log(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let task_id = validate_id_str(
        body.get("task_id").and_then(|v| v.as_str()).unwrap_or(""),
        "task_id",
    )?;
    let status = body
        .get("status")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_else(|| "pass".to_string());
    if !matches!(
        status.as_str(),
        "pass" | "fail" | "warning" | "corrected" | "ok"
    ) {
        return Err(ApiError::unprocessable("Invalid HACCP log status"));
    }
    let bdate = opt_non_empty(body.get("business_date"), 32, "business_date")?
        .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
    let shift_id = body.get("shift_id").and_then(|v| v.as_i64());
    let measured = opt_non_empty(body.get("measured_value"), 128, "measured_value")?;
    let completed_by = opt_non_empty(body.get("completed_by"), 128, "completed_by")?
        .unwrap_or_else(|| "system".to_string());
    let corrective = opt_non_empty(
        body.get("corrective_action"),
        MAX_NOTES_LEN,
        "corrective_action",
    )?;
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;

    let created = run_write_api(&st.db, move |conn| {
        let task_exists: Option<String> = conn
            .query_row("SELECT id FROM haccp_tasks WHERE id = ?1", [&task_id], |r| r.get(0))
            .optional()?;
        if task_exists.is_none() {
            return Err(ApiError::not_found("HACCP task not found"));
        }
        let lid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO haccp_logs (id, task_id, business_date, shift_id, status, measured_value, completed_by, corrective_action, notes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![lid, task_id, bdate, shift_id, status, measured, completed_by, corrective, notes],
        )?;
        Ok(json!({
            "id": lid,
            "task_id": task_id,
            "business_date": bdate,
            "status": status,
            "measured_value": measured,
            "completed_by": completed_by,
            "corrective_action": corrective,
            "notes": notes
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn verify_haccp_log(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let lid = validate_id_str(&id, "haccp log id")?;
    let verifier = body
        .as_ref()
        .and_then(|b| b.get("verified_by"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Manager")
        .to_string();
    let res = run_write_api(&st.db, move |conn| {
        let changed = conn.execute(
            "UPDATE haccp_logs SET verified_by = ?1, verified_at = datetime('now') WHERE id = ?2",
            rusqlite::params![verifier, lid],
        )?;
        if changed == 0 {
            return Err(ApiError::not_found("HACCP log not found"));
        }
        Ok(json!({ "id": lid, "verified_by": verifier }))
    })
    .await?;
    Ok(Json(res))
}

async fn get_haccp_report(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let report = run_read_api(&st.db, |conn| {
        let total_logs: i64 = conn.query_row("SELECT COUNT(*) FROM haccp_logs", [], |r| r.get(0))?;
        let failed_logs: i64 = conn.query_row(
            "SELECT COUNT(*) FROM haccp_logs WHERE status IN ('fail', 'warning')",
            [],
            |r| r.get(0),
        )?;
        let ccp_total: i64 = conn.query_row("SELECT COUNT(*) FROM haccp_ccp_logs", [], |r| r.get(0))?;
        let ccp_alerts: i64 = conn.query_row(
            "SELECT COUNT(*) FROM haccp_ccp_logs WHERE status != 'ok' AND status != 'pass'",
            [],
            |r| r.get(0),
        )?;
        let active_batches: i64 = conn.query_row(
            "SELECT COUNT(*) FROM haccp_batches WHERE status = 'active'",
            [],
            |r| r.get(0),
        )?;
        let expired_batches: i64 = conn.query_row(
            "SELECT COUNT(*) FROM haccp_batches WHERE status = 'active' AND date(expiry_date) < date('now')",
            [],
            |r| r.get(0),
        )?;
        let total_checks = total_logs + ccp_total;
        let total_issues = failed_logs + ccp_alerts;
        let compliance_pct = if total_checks > 0 {
            round2(((total_checks - total_issues) as f64 / total_checks as f64) * 100.0)
        } else {
            100.0
        };
        Ok(json!({
            "total_logs": total_logs,
            "failed_logs": failed_logs,
            "ccp_total": ccp_total,
            "ccp_alerts": ccp_alerts,
            "active_batches": active_batches,
            "expired_batches": expired_batches,
            "compliance_score": compliance_pct
        }))
    })
    .await?;
    Ok(Json(report))
}

async fn list_haccp_ccp_logs(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let logs = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT l.id, l.equipment_id, COALESCE(e.name, l.station_name, 'Station'), l.batch_id,
                    l.measured_temp_c, l.recorded_value, l.target_min, l.target_max, l.unit, l.status,
                    l.ccp_category, l.corrective_action, l.notes, l.recorded_by, l.recorded_at
             FROM haccp_ccp_logs l
             LEFT JOIN haccp_equipment e ON e.id = l.equipment_id
             ORDER BY l.recorded_at DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                let measured: Option<f64> = r.get(4)?;
                let rec: Option<f64> = r.get(5)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "equipment_id": r.get::<_, Option<String>>(1)?,
                    "station_name": r.get::<_, String>(2)?,
                    "batch_id": r.get::<_, Option<String>>(3)?,
                    "measured_temp_c": measured.or(rec),
                    "recorded_value": rec.or(measured),
                    "target_min": r.get::<_, Option<f64>>(6)?,
                    "target_max": r.get::<_, Option<f64>>(7)?,
                    "unit": r.get::<_, String>(8)?,
                    "status": r.get::<_, String>(9)?,
                    "ccp_category": r.get::<_, Option<String>>(10)?,
                    "corrective_action": r.get::<_, Option<String>>(11)?,
                    "notes": r.get::<_, Option<String>>(12)?,
                    "recorded_by": r.get::<_, Option<String>>(13)?,
                    "recorded_at": r.get::<_, Option<String>>(14)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "logs": logs, "ccp_logs": logs })))
}

async fn create_haccp_ccp_log(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let equipment_id = opt_non_empty(body.get("equipment_id"), 128, "equipment_id")?;
    let station_name = opt_non_empty(body.get("station_name"), MAX_NAME_LEN, "station_name")?;
    let batch_id = opt_non_empty(body.get("batch_id"), 128, "batch_id")?;
    let measured = parse_optional_f64(
        &body,
        &["measured_temp_c", "recorded_value", "temperature"],
        "measured_temp_c",
    )?
    .ok_or_else(|| ApiError::bad_request("measured_temp_c is required"))?;
    if !measured.is_finite() {
        return Err(ApiError::unprocessable("measured_temp_c must be finite"));
    }
    let target_min = parse_optional_f64(&body, &["target_min", "min_temp_c"], "target_min")?;
    let target_max = parse_optional_f64(&body, &["target_max", "max_temp_c"], "target_max")?;
    let unit = opt_non_empty(body.get("unit"), 16, "unit")?.unwrap_or_else(|| "C".to_string());
    let category = opt_non_empty(body.get("ccp_category"), 64, "ccp_category")?
        .unwrap_or_else(|| "cold_holding".to_string());
    let corrective = opt_non_empty(
        body.get("corrective_action"),
        MAX_NOTES_LEN,
        "corrective_action",
    )?;
    let notes = opt_non_empty(body.get("notes"), MAX_NOTES_LEN, "notes")?;
    let actor = opt_non_empty(
        body.get("recorded_by")
            .or_else(|| body.get("actor_user_id")),
        128,
        "recorded_by",
    )?
    .unwrap_or_else(|| "system".to_string());
    let supplier_id = opt_non_empty(body.get("supplier_id"), 128, "supplier_id")?;
    let po_id = opt_non_empty(body.get("po_id"), 128, "po_id")?;
    let rejected_minor = match parse_optional_f64(&body, &["rejected_amount"], "rejected_amount")? {
        Some(v) => to_minor_non_neg(v, "rejected_amount")?,
        None => 0,
    };

    let created = run_write_api(&st.db, move |conn| {
        let (eff_min, eff_max, eq_name): (Option<f64>, Option<f64>, Option<String>) = if let Some(ref eq_id) = equipment_id {
            conn.query_row(
                "SELECT min_temp_c, max_temp_c, name FROM haccp_equipment WHERE id = ?1",
                [eq_id],
                |r| Ok((Some(r.get(0)?), Some(r.get(1)?), Some(r.get(2)?))),
            )
            .optional()?
            .ok_or_else(|| ApiError::not_found("HACCP equipment not found"))?
        } else {
            (target_min, target_max, None)
        };
        let min_v = target_min.or(eff_min);
        let max_v = target_max.or(eff_max);
        let out_of_range = min_v.is_some_and(|m| measured < m) || max_v.is_some_and(|m| measured > m);
        let status = body
            .get("status")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_else(|| if out_of_range { "alert".to_string() } else { "ok".to_string() });

        let lid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO haccp_ccp_logs (
                id, equipment_id, station_name, batch_id, ccp_category,
                measured_temp_c, recorded_value, target_min, target_max, unit,
                status, corrective_action, notes, actor_user_id, recorded_by,
                supplier_id, po_id, rejected_amount, rejected_amount_minor
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15, ?16, ?17)",
            rusqlite::params![
                lid,
                equipment_id,
                station_name.clone().or(eq_name),
                batch_id,
                category,
                measured,
                min_v,
                max_v,
                unit,
                status,
                corrective,
                notes,
                actor,
                supplier_id,
                po_id,
                minor_to_major(rejected_minor),
                rejected_minor
            ],
        )?;
        Ok(json!({
            "id": lid,
            "equipment_id": equipment_id,
            "station_name": station_name,
            "measured_temp_c": measured,
            "target_min": min_v,
            "target_max": max_v,
            "unit": unit,
            "status": status,
            "out_of_range": out_of_range
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_haccp_checklists(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let rows = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, COALESCE(task_title, title), business_date, shift_type, area, is_completed, completed_by, completed_at, verified_by, notes
             FROM haccp_checklists ORDER BY business_date DESC, id DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "task_title": r.get::<_, String>(2)?,
                    "business_date": r.get::<_, String>(3)?,
                    "shift_type": r.get::<_, String>(4)?,
                    "area": r.get::<_, String>(5)?,
                    "is_completed": r.get::<_, i64>(6)? != 0,
                    "completed_by": r.get::<_, Option<String>>(7)?,
                    "completed_at": r.get::<_, Option<String>>(8)?,
                    "verified_by": r.get::<_, Option<String>>(9)?,
                    "notes": r.get::<_, Option<String>>(10)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "checklists": rows })))
}

async fn create_haccp_checklist(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let title = validate_non_empty_str(
        body.get("title")
            .or_else(|| body.get("task_title"))
            .and_then(|v| v.as_str()),
        "title",
        MAX_NAME_LEN,
    )?;
    let bdate = opt_non_empty(body.get("business_date"), 32, "business_date")?
        .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
    let shift_type = opt_non_empty(body.get("shift_type"), 40, "shift_type")?
        .unwrap_or_else(|| "opening".to_string());
    let area =
        opt_non_empty(body.get("area"), 80, "area")?.unwrap_or_else(|| "Kitchen".to_string());

    let created = run_write_api(&st.db, move |conn| {
        let cid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO haccp_checklists (id, title, task_title, business_date, shift_type, area, is_completed)
             VALUES (?1, ?2, ?2, ?3, ?4, ?5, 0)",
            rusqlite::params![cid, title, bdate, shift_type, area],
        )?;
        Ok(json!({
            "id": cid,
            "title": title,
            "task_title": title,
            "business_date": bdate,
            "shift_type": shift_type,
            "area": area,
            "is_completed": false
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn toggle_haccp_checklist(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let cid = validate_id_str(&id, "checklist id")?;
    let actor = body
        .as_ref()
        .and_then(|b| b.get("completed_by"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("system")
        .to_string();

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<i64> = conn
            .query_row(
                "SELECT is_completed FROM haccp_checklists WHERE id = ?1",
                [&cid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(cur_flag) = cur else {
            return Err(ApiError::not_found("Checklist item not found"));
        };
        let next_flag = if cur_flag == 0 { 1i64 } else { 0i64 };
        if next_flag == 1 {
            conn.execute(
                "UPDATE haccp_checklists SET is_completed = 1, completed_by = ?1, completed_at = datetime('now') WHERE id = ?2",
                rusqlite::params![actor, cid],
            )?;
        } else {
            conn.execute(
                "UPDATE haccp_checklists SET is_completed = 0, completed_by = NULL, completed_at = NULL WHERE id = ?1",
                [&cid],
            )?;
        }
        Ok(json!({ "id": cid, "is_completed": next_flag == 1 }))
    })
    .await?;

    Ok(Json(updated))
}

async fn list_haccp_batches(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let batches = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT b.id, b.inventory_item_id, COALESCE(b.item_name, i.name, ''), b.batch_code, COALESCE(b.lot_number, b.batch_code),
                    b.expiry_date, b.storage_area, b.quantity, b.status, b.discard_reason, b.created_at
             FROM haccp_batches b
             LEFT JOIN inventory_items i ON i.id = b.inventory_item_id
             ORDER BY b.created_at DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "inventory_item_id": r.get::<_, Option<String>>(1)?,
                    "item_name": r.get::<_, String>(2)?,
                    "batch_code": r.get::<_, String>(3)?,
                    "lot_number": r.get::<_, String>(4)?,
                    "expiry_date": r.get::<_, String>(5)?,
                    "storage_area": r.get::<_, Option<String>>(6)?,
                    "quantity": r.get::<_, f64>(7)?,
                    "status": r.get::<_, String>(8)?,
                    "discard_reason": r.get::<_, Option<String>>(9)?,
                    "created_at": r.get::<_, Option<String>>(10)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "batches": batches })))
}

async fn create_haccp_batch(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let item_name = validate_non_empty_str(
        body.get("item_name").and_then(|v| v.as_str()),
        "item_name",
        MAX_NAME_LEN,
    )?;
    let batch_code = opt_non_empty(
        body.get("batch_code").or_else(|| body.get("lot_number")),
        128,
        "batch_code",
    )?
    .unwrap_or_else(|| format!("LOT-{}", &Uuid::new_v4().to_string()[..8].to_uppercase()));
    let expiry_date = validate_non_empty_str(
        body.get("expiry_date")
            .or_else(|| body.get("expires_at"))
            .and_then(|v| v.as_str()),
        "expiry_date",
        64,
    )?;
    let qty = parse_optional_f64(&body, &["quantity"], "quantity")?.unwrap_or(1.0);
    if !qty.is_finite() || qty <= 0.0 {
        return Err(ApiError::unprocessable("quantity must be positive"));
    }
    let inv_id = opt_non_empty(body.get("inventory_item_id"), 128, "inventory_item_id")?;
    let storage = opt_non_empty(body.get("storage_area"), 80, "storage_area")?;
    let actor = opt_non_empty(body.get("created_by"), 128, "created_by")?
        .unwrap_or_else(|| "system".to_string());

    let created = run_write_api(&st.db, move |conn| {
        let bid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO haccp_batches (
                id, inventory_item_id, item_name, batch_code, lot_number,
                expiry_date, expires_at, storage_area, quantity, status, prepared_at, created_by
             ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?5, ?6, ?7, 'active', datetime('now'), ?8)",
            rusqlite::params![
                bid,
                inv_id,
                item_name,
                batch_code,
                expiry_date,
                storage,
                qty,
                actor
            ],
        )?;
        Ok(json!({
            "id": bid,
            "inventory_item_id": inv_id,
            "item_name": item_name,
            "batch_code": batch_code,
            "lot_number": batch_code,
            "expiry_date": expiry_date,
            "storage_area": storage,
            "quantity": qty,
            "status": "active"
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn discard_haccp_batch(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let bid = validate_id_str(&id, "batch id")?;
    let reason = body
        .as_ref()
        .and_then(|b| b.get("reason").or_else(|| b.get("discard_reason")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Expired / discarded")
        .to_string();

    let updated = run_write_api(&st.db, move |conn| {
        let cur: Option<String> = conn
            .query_row(
                "SELECT status FROM haccp_batches WHERE id = ?1",
                [&bid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(status) = cur else {
            return Err(ApiError::not_found("HACCP batch not found"));
        };
        if status == "discarded" {
            return Err(ApiError::conflict("Batch is already discarded"));
        }
        conn.execute(
            "UPDATE haccp_batches SET status = 'discarded', discard_reason = ?1 WHERE id = ?2",
            rusqlite::params![reason, bid],
        )?;
        Ok(json!({ "id": bid, "status": "discarded", "discard_reason": reason }))
    })
    .await?;

    Ok(Json(updated))
}

async fn list_haccp_templates(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let templates = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, category, frequency, is_active, items_json, created_at
             FROM haccp_templates WHERE is_active = 1 ORDER BY id DESC",
        )?;
        let out = stmt
            .query_map([], |r| {
                let items_str: String = r.get(5)?;
                let items: Value = serde_json::from_str(&items_str).unwrap_or_else(|_| json!([]));
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "category": r.get::<_, String>(2)?,
                    "frequency": r.get::<_, String>(3)?,
                    "is_active": r.get::<_, i64>(4)? != 0,
                    "items": items,
                    "created_at": r.get::<_, String>(6)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "templates": templates })))
}

async fn create_haccp_template(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let title = validate_non_empty_str(
        body.get("title").and_then(|v| v.as_str()),
        "title",
        MAX_NAME_LEN,
    )?;
    let category = opt_non_empty(body.get("category"), 64, "category")?
        .unwrap_or_else(|| "daily_audit".to_string());
    let frequency = opt_non_empty(body.get("frequency"), 40, "frequency")?
        .unwrap_or_else(|| "daily".to_string());
    let items_json = body
        .get("items")
        .map(Value::to_string)
        .unwrap_or_else(|| "[]".to_string());

    let created = run_write_api(&st.db, move |conn| {
        conn.execute(
            "INSERT INTO haccp_templates (title, category, frequency, is_active, items_json)
             VALUES (?1, ?2, ?3, 1, ?4)",
            rusqlite::params![title, category, frequency, items_json],
        )?;
        let tid = conn.last_insert_rowid();
        Ok(json!({
            "id": tid,
            "title": title,
            "category": category,
            "frequency": frequency,
            "is_active": true
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_haccp_runs(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let runs = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT r.id, r.template_id, COALESCE(t.title, ''), r.status, r.score_percent, r.has_critical_failure, r.answers_json, r.submitted_by, r.reviewed_by, r.created_at
             FROM haccp_runs r
             LEFT JOIN haccp_templates t ON t.id = r.template_id
             ORDER BY r.id DESC LIMIT 200",
        )?;
        let out = stmt
            .query_map([], |r| {
                let ans_str: String = r.get(6)?;
                let ans: Value = serde_json::from_str(&ans_str).unwrap_or_else(|_| json!({}));
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "template_id": r.get::<_, i64>(1)?,
                    "template_title": r.get::<_, String>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "score_percent": round2(r.get::<_, f64>(4)?),
                    "has_critical_failure": r.get::<_, i64>(5)? != 0,
                    "answers": ans,
                    "submitted_by": r.get::<_, Option<String>>(7)?,
                    "reviewed_by": r.get::<_, Option<String>>(8)?,
                    "created_at": r.get::<_, String>(9)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "runs": runs })))
}

async fn create_haccp_run(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let template_id = body
        .get("template_id")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| ApiError::bad_request("template_id (integer) is required"))?;
    let score = parse_optional_f64(&body, &["score_percent"], "score_percent")?.unwrap_or(100.0);
    if !score.is_finite() || score < 0.0 || score > 100.0 {
        return Err(ApiError::unprocessable(
            "score_percent must be between 0 and 100",
        ));
    }
    let has_critical = if json_bool(body.get("has_critical_failure"), false) {
        1i64
    } else {
        0i64
    };
    let answers_json = body
        .get("answers")
        .map(Value::to_string)
        .unwrap_or_else(|| "{}".to_string());
    let submitted_by = opt_non_empty(body.get("submitted_by"), 128, "submitted_by")?
        .unwrap_or_else(|| "system".to_string());

    let created = run_write_api(&st.db, move |conn| {
        let exists: Option<i64> = conn
            .query_row("SELECT id FROM haccp_templates WHERE id = ?1", [template_id], |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::not_found("HACCP template not found"));
        }
        conn.execute(
            "INSERT INTO haccp_runs (template_id, status, score_percent, has_critical_failure, answers_json, submitted_by)
             VALUES (?1, 'submitted', ?2, ?3, ?4, ?5)",
            rusqlite::params![template_id, score, has_critical, answers_json, submitted_by],
        )?;
        let rid = conn.last_insert_rowid();
        Ok(json!({
            "id": rid,
            "template_id": template_id,
            "status": "submitted",
            "score_percent": round2(score),
            "has_critical_failure": has_critical != 0,
            "submitted_by": submitted_by
        }))
    })
    .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

async fn review_haccp_run(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let reviewer = body
        .as_ref()
        .and_then(|b| b.get("reviewed_by"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Manager")
        .to_string();
    let res = run_write_api(&st.db, move |conn| {
        let changed = conn.execute(
            "UPDATE haccp_runs SET status = 'reviewed', reviewed_by = ?1 WHERE id = ?2",
            rusqlite::params![reviewer, id],
        )?;
        if changed == 0 {
            return Err(ApiError::not_found("HACCP run not found"));
        }
        Ok(json!({ "id": id, "status": "reviewed", "reviewed_by": reviewer }))
    })
    .await?;
    Ok(Json(res))
}

async fn list_haccp_equipment(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let equipment = run_read_api(&st.db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, equipment_type, min_temp_c, max_temp_c, location, is_active
             FROM haccp_equipment WHERE is_active = 1 ORDER BY name ASC",
        )?;
        let out = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "equipment_type": r.get::<_, String>(2)?,
                    "min_temp_c": r.get::<_, f64>(3)?,
                    "max_temp_c": r.get::<_, f64>(4)?,
                    "location": r.get::<_, Option<String>>(5)?,
                    "is_active": r.get::<_, i64>(6)? != 0
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "equipment": equipment })))
}

async fn create_haccp_equipment(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = validate_non_empty_str(
        body.get("name").and_then(|v| v.as_str()),
        "name",
        MAX_NAME_LEN,
    )?;
    let etype = opt_non_empty(body.get("equipment_type"), 64, "equipment_type")?
        .unwrap_or_else(|| "fridge".to_string());
    let min_temp =
        parse_optional_f64(&body, &["min_temp_c", "target_min_c"], "min_temp_c")?.unwrap_or(0.0);
    let max_temp =
        parse_optional_f64(&body, &["max_temp_c", "target_max_c"], "max_temp_c")?.unwrap_or(4.0);
    if !min_temp.is_finite() || !max_temp.is_finite() || min_temp > max_temp {
        return Err(ApiError::unprocessable("min_temp_c must be <= max_temp_c"));
    }
    let location = opt_non_empty(body.get("location"), 80, "location")?
        .unwrap_or_else(|| "Kitchen".to_string());

    let created = run_write_api(&st.db, move |conn| {
        let eid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO haccp_equipment (id, name, equipment_type, min_temp_c, max_temp_c, target_min_c, target_max_c, location, is_active)
             VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?5, ?6, 1)",
            rusqlite::params![eid, name, etype, min_temp, max_temp, location],
        )?;
        Ok(json!({
            "id": eid,
            "name": name,
            "equipment_type": etype,
            "min_temp_c": min_temp,
            "max_temp_c": max_temp,
            "location": location,
            "is_active": true
        }))
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_haccp_alerts(State(st): State<AppState>) -> Result<Json<Value>, ApiError> {
    let alerts = run_read_api(&st.db, |conn| {
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(station_name, 'CCP'), measured_temp_c, status, recorded_at
             FROM haccp_ccp_logs WHERE status != 'ok' AND status != 'pass'
             ORDER BY recorded_at DESC LIMIT 50",
        )?;
        let ccp_rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "type": "ccp_deviation",
                    "id": r.get::<_, String>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "measured_temp_c": r.get::<_, Option<f64>>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "recorded_at": r.get::<_, Option<String>>(4)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        out.extend(ccp_rows);

        let mut b_stmt = conn.prepare(
            "SELECT id, COALESCE(item_name, batch_code), batch_code, expiry_date
             FROM haccp_batches
             WHERE status = 'active' AND date(expiry_date) <= date('now', '+1 day')
             ORDER BY expiry_date ASC LIMIT 50",
        )?;
        let batch_rows = b_stmt
            .query_map([], |r| {
                Ok(json!({
                    "type": "expiring_batch",
                    "id": r.get::<_, String>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "batch_code": r.get::<_, String>(2)?,
                    "expiry_date": r.get::<_, String>(3)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        out.extend(batch_rows);
        Ok(out)
    })
    .await?;

    Ok(Json(json!({ "alerts": alerts, "count": alerts.len() })))
}
