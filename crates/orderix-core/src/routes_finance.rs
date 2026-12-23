use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, post, put};
use base64::Engine as _;
use qrcode::QrCode;
use qrcode::render::svg;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::backup::create_sqlite_snapshot;
use crate::bom::list_low_stock_alerts;
use crate::license::verify_stored_license;
use crate::routes_integrations::{db_read, ensure_w2b_tables, hash_matches};
use crate::server::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/finance/summary", get(finance_summary_handler))
        .route("/api/finance/pnl", get(finance_pnl_handler))
        .route("/api/finance/reports/pnl", get(finance_pnl_handler))
        .route(
            "/api/finance/transactions",
            get(list_transactions_handler).post(create_transaction_handler),
        )
        .route(
            "/api/finance/movements",
            get(list_movements_handler).post(create_movement_handler),
        )
        .route(
            "/api/finance/cash-movements",
            get(list_cash_movements_handler).post(create_cash_movement_handler),
        )
        .route(
            "/api/finance/movements/{id}/reverse",
            post(reverse_movement_handler),
        )
        .route("/api/finance/categories", get(finance_categories_handler))
        .route(
            "/api/finance/delivery-channels",
            get(list_delivery_channels_handler).post(upsert_delivery_channel_handler),
        )
        .route(
            "/api/finance/expenses",
            get(list_expenses_handler).post(create_expense_handler),
        )
        .route("/api/finance/expenses/{id}", delete(delete_expense_handler))
        .route("/api/finance/export", get(export_finance_csv_handler))
        .route(
            "/api/finance/multibranch-eod",
            get(list_multibranch_eod_handler),
        )
        .route(
            "/api/finance/multibranch-eod/trigger",
            post(trigger_multibranch_eod_handler),
        )
        .route("/api/finance/safe-vault", get(safe_vault_summary_handler))
        .route(
            "/api/finance/safe-vault/drop",
            post(safe_vault_drop_handler),
        )
        .route(
            "/api/finance/safe-vault/transaction",
            post(safe_vault_tx_handler),
        )
        .route(
            "/api/finance/anti-theft/summary",
            get(anti_theft_summary_handler),
        )
        .route("/api/finance/anti-theft/log", post(anti_theft_log_handler))
        .route(
            "/api/finance/anti-theft/no-sale-drawer",
            post(anti_theft_no_sale_handler),
        )
        .route("/api/owner-pulse/live", get(owner_pulse_live_handler))
        .route("/api/owner-pulse/stats", get(owner_pulse_live_handler))
        .route(
            "/api/owner-pulse/quick-action",
            post(owner_pulse_quick_action_handler),
        )
        .route(
            "/api/local-order-hub/status",
            get(local_order_hub_status_handler),
        )
        .route(
            "/api/local-order-hub/qr-codes",
            get(local_order_hub_status_handler),
        )
        .route("/api/core-admin/overview", get(core_admin_overview_handler))
        .route("/api/core-admin/stats", get(core_admin_overview_handler))
        .route(
            "/api/core-admin/failover/promote",
            post(core_admin_failover_promote_handler),
        )
        .route(
            "/api/reports/price-exceptions",
            get(price_exceptions_handler),
        )
        .route(
            "/api/payment-methods",
            get(list_payment_methods_handler).post(create_payment_method_handler),
        )
        .route(
            "/api/payment-methods/merge-history",
            get(payment_method_merge_history_handler),
        )
        .route(
            "/api/payment-methods/{id}",
            put(update_payment_method_handler).delete(delete_payment_method_handler),
        )
        .route(
            "/api/payment-methods/{id}/merge",
            post(merge_payment_method_handler),
        )
        .method_not_allowed_fallback(method_not_allowed_json)
}

async fn method_not_allowed_json() -> impl IntoResponse {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({ "error": "Method not allowed" })),
    )
}

fn minor_to_major(minor: i64) -> f64 {
    (minor as f64) / 100.0
}

fn parse_positive_minor(v: Option<&Value>) -> Option<i64> {
    let f = v?.as_f64()?;
    if !f.is_finite() || f <= 0.0 {
        return None;
    }
    let minor = (f * 100.0).round() as i64;
    if minor <= 0 { None } else { Some(minor) }
}

fn parse_non_negative_minor(v: Option<&Value>) -> Option<i64> {
    let f = v?.as_f64()?;
    if !f.is_finite() || f < 0.0 {
        return None;
    }
    Some((f * 100.0).round() as i64)
}

fn default_direction_for_type(movement_type: &str) -> &'static str {
    match movement_type {
        "sale_cash" | "card_payment" | "digital_payment" | "cash_in" | "opening_float"
        | "loan_repayment" | "income" => "in",
        _ => "out",
    }
}

fn err_500(e: anyhow::Error) -> axum::response::Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
        .into_response()
}

fn err_400(msg: impl Into<String>) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": msg.into() })),
    )
        .into_response()
}

fn today_ymd() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

fn month_ago_ymd() -> String {
    (chrono::Utc::now() - chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string()
}

fn has_column(conn: &Connection, table: &str, col: &str) -> bool {
    let sql = format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\""));
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
        return false;
    };
    rows.flatten().any(|c| c == col)
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |_| Ok(()),
    )
    .is_ok()
}

// ── 1. Finance Summary & P&L ──────────────────────────────────────────────────

async fn finance_summary_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let business_date = q.get("business_date").cloned();
    let start_date = q.get("start_date").cloned();
    let end_date = q.get("end_date").cloned();

    match db_read(&st.db, move |conn| {
        if !table_exists(conn, "finance_movements") {
            return Ok(json!({
                "total_in_cents": 0, "total_out_cents": 0,
                "expense_cents": 0, "purchase_cents": 0,
                "salary_cents": 0, "advance_cents": 0,
                "withdrawal_cents": 0, "net_flow_cents": 0,
                "income": 0.0, "expenses": 0.0, "purchases": 0.0,
                "salaries": 0.0, "owner_draw": 0.0, "net_profit": 0.0
            }));
        }

        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref b) = business_date {
            conds.push(format!("business_date = ?{}", params.len() + 1));
            params.push(b.clone());
        }
        if let Some(ref s) = start_date {
            conds.push(format!("business_date >= ?{}", params.len() + 1));
            params.push(s.clone());
        }
        if let Some(ref e) = end_date {
            conds.push(format!("business_date <= ?{}", params.len() + 1));
            params.push(e.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT
                COALESCE(SUM(CASE WHEN direction = 'in' THEN amount_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN direction = 'out' THEN amount_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN movement_type = 'expense' THEN amount_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN movement_type IN ('purchase', 'supplier_payment') THEN amount_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN movement_type = 'employee_salary' THEN amount_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN movement_type = 'employee_advance' THEN amount_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN movement_type = 'profit_withdrawal' THEN amount_cents ELSE 0 END), 0)
             FROM finance_movements {where_clause}"
        );
        let p_refs: Vec<&dyn rusqlite::ToSql> =
            params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let (mut in_c, mut out_c, mut exp_c, mut pur_c, mut sal_c, adv_c, wd_c): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = conn.query_row(&sql, p_refs.as_slice(), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;

        // Include paid bills / operating expenses / received POs / paid payroll not mirrored in finance_movements
        let mut bill_conds = vec![
            "o.status != 'cancelled'".to_string(),
            "b.payment_status IN ('paid', 'partially_refunded', 'refunded')".to_string(),
            "NOT EXISTS (SELECT 1 FROM finance_movements fm WHERE fm.source_transaction_type = 'bill' AND fm.source_transaction_id = CAST(b.id AS TEXT))".to_string(),
        ];
        let mut bill_params: Vec<String> = Vec::new();
        if let Some(ref b) = business_date {
            bill_conds.push(format!(
                "date(COALESCE(b.paid_at, b.created_at)) = date(?{})",
                bill_params.len() + 1
            ));
            bill_params.push(b.clone());
        }
        if let Some(ref s) = start_date {
            bill_conds.push(format!(
                "date(COALESCE(b.paid_at, b.created_at)) >= date(?{})",
                bill_params.len() + 1
            ));
            bill_params.push(s.clone());
        }
        if let Some(ref e) = end_date {
            bill_conds.push(format!(
                "date(COALESCE(b.paid_at, b.created_at)) <= date(?{})",
                bill_params.len() + 1
            ));
            bill_params.push(e.clone());
        }
        let bill_sql = format!(
            "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(b.total, 0.0) * 100.0) AS INTEGER)), 0)
             FROM bills b JOIN orders o ON o.id = b.order_id
             WHERE {}",
            bill_conds.join(" AND ")
        );
        let bp_refs: Vec<&dyn rusqlite::ToSql> = bill_params
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let unmirrored_bill_cents: i64 = conn
            .query_row(&bill_sql, bp_refs.as_slice(), |r| r.get(0))
            .unwrap_or(0);
        in_c += unmirrored_bill_cents;

        // Also include direct orders paid without bills if bills table has no rows for completed orders
        if unmirrored_bill_cents == 0 {
            let mut ord_conds = vec![
                "o.status = 'completed'".to_string(),
                "NOT EXISTS (SELECT 1 FROM bills b WHERE b.order_id = o.id)".to_string(),
            ];
            let mut ord_params: Vec<String> = Vec::new();
            if let Some(ref b) = business_date {
                ord_conds.push(format!(
                    "COALESCE(o.business_date, date(o.created_at)) = date(?{})",
                    ord_params.len() + 1
                ));
                ord_params.push(b.clone());
            }
            if let Some(ref s) = start_date {
                ord_conds.push(format!(
                    "COALESCE(o.business_date, date(o.created_at)) >= date(?{})",
                    ord_params.len() + 1
                ));
                ord_params.push(s.clone());
            }
            if let Some(ref e) = end_date {
                ord_conds.push(format!(
                    "COALESCE(o.business_date, date(o.created_at)) <= date(?{})",
                    ord_params.len() + 1
                ));
                ord_params.push(e.clone());
            }
            let ord_sql = format!(
                "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(o.total, 0.0) * 100.0) AS INTEGER)), 0) FROM orders o WHERE {}",
                ord_conds.join(" AND ")
            );
            let op_refs: Vec<&dyn rusqlite::ToSql> = ord_params
                .iter()
                .map(|s| s as &dyn rusqlite::ToSql)
                .collect();
            let direct_order_cents: i64 = conn
                .query_row(&ord_sql, op_refs.as_slice(), |r| r.get(0))
                .unwrap_or(0);
            in_c += direct_order_cents;
        }

        // Unmirrored operating expenses
        let mut exp_conds = vec![
            "NOT EXISTS (SELECT 1 FROM finance_movements fm WHERE fm.source_transaction_type = 'operating_expense' AND fm.source_transaction_id = oe.id)".to_string(),
        ];
        let mut exp_params: Vec<String> = Vec::new();
        if let Some(ref b) = business_date {
            exp_conds.push(format!(
                "COALESCE(oe.business_date, date(oe.created_at)) = date(?{})",
                exp_params.len() + 1
            ));
            exp_params.push(b.clone());
        }
        if let Some(ref s) = start_date {
            exp_conds.push(format!(
                "COALESCE(oe.business_date, date(oe.created_at)) >= date(?{})",
                exp_params.len() + 1
            ));
            exp_params.push(s.clone());
        }
        if let Some(ref e) = end_date {
            exp_conds.push(format!(
                "COALESCE(oe.business_date, date(oe.created_at)) <= date(?{})",
                exp_params.len() + 1
            ));
            exp_params.push(e.clone());
        }
        let exp_sql = format!(
            "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(oe.amount, 0.0) * 100.0) AS INTEGER)), 0)
             FROM operating_expenses oe WHERE {}",
            exp_conds.join(" AND ")
        );
        let ep_refs: Vec<&dyn rusqlite::ToSql> = exp_params
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let unmirrored_exp_cents: i64 = conn
            .query_row(&exp_sql, ep_refs.as_slice(), |r| r.get(0))
            .unwrap_or(0);
        exp_c += unmirrored_exp_cents;
        out_c += unmirrored_exp_cents;

        // Unmirrored received purchase orders
        let po_cents: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(total_amount, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM purchase_orders WHERE status = 'received'
                   AND NOT EXISTS (SELECT 1 FROM finance_movements fm WHERE fm.source_transaction_type = 'purchase_order' AND fm.source_transaction_id = purchase_orders.id)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        pur_c += po_cents;
        out_c += po_cents;

        // Unmirrored payroll runs
        let pay_cents: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(net_payable, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM hr_payroll_runs
                 WHERE NOT EXISTS (SELECT 1 FROM finance_movements fm WHERE fm.source_transaction_type = 'payroll_run' AND fm.source_transaction_id = hr_payroll_runs.id)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        sal_c += pay_cents;
        out_c += pay_cents;

        let net_c = in_c - out_c;

        Ok(json!({
            "total_in_cents": in_c,
            "total_out_cents": out_c,
            "expense_cents": exp_c,
            "purchase_cents": pur_c,
            "salary_cents": sal_c,
            "advance_cents": adv_c,
            "withdrawal_cents": wd_c,
            "net_flow_cents": net_c,
            "income": minor_to_major(in_c),
            "expenses": minor_to_major(exp_c),
            "purchases": minor_to_major(pur_c),
            "salaries": minor_to_major(sal_c),
            "owner_draw": minor_to_major(wd_c),
            "net_profit": minor_to_major(net_c),
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

fn compute_bom_cogs_minor(
    conn: &Connection,
    start_date: &str,
    end_date: &str,
) -> anyhow::Result<(i64, Vec<Value>)> {
    let mut stmt = conn.prepare(
        "SELECT oi.product_id, CAST(ROUND(COALESCE(oi.quantity, 1.0) * 1000000.0) AS INTEGER)
         FROM order_items oi
         JOIN orders o ON o.id = oi.order_id
         WHERE o.status != 'cancelled'
           AND oi.status NOT IN ('refunded', 'cancelled', 'voided')
           AND date(COALESCE(oi.created_at, o.created_at)) >= date(?1)
           AND date(COALESCE(oi.created_at, o.created_at)) <= date(?2)",
    )?;
    let items: Vec<(String, i64)> = stmt
        .query_map([start_date, end_date], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut total_cogs_minor: i64 = 0;
    let mut mat_map: HashMap<String, (String, String, i64, i64, String)> = HashMap::new();

    for (pid, qty_micro) in items {
        let bom: Option<(String, i64, i64, i64)> = conn
            .query_row(
                "SELECT id,
                        CAST(ROUND(COALESCE(prep_time_minutes, 0.0)) AS INTEGER),
                        CAST(ROUND(COALESCE(direct_labor_rate_per_hour, 0.0) * 100.0) AS INTEGER),
                        MAX(1, CAST(ROUND(COALESCE(yield_portions, 1.0) * 1000.0) AS INTEGER))
                 FROM bom_headers WHERE product_id = ?1",
                [&pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((bom_id, prep_mins, labor_rate_minor, yield_milli)) = bom else {
            continue;
        };

        let mut cstmt = conn.prepare(
            "SELECT target_type, target_id,
                    CAST(ROUND(COALESCE(net_quantity, 0.0) * 1000000.0) AS INTEGER),
                    CAST(ROUND(COALESCE(waste_pct, 0.0) * 100.0) AS INTEGER),
                    COALESCE(cost_source, 'auto'),
                    CAST(ROUND(COALESCE(custom_unit_cost, 0.0) * 100.0) AS INTEGER),
                    COALESCE(custom_material_name, component_name, 'Material'),
                    COALESCE(custom_unit, unit, 'g')
             FROM bom_components WHERE bom_id = ?1",
        )?;
        type BomCompRow = (String, String, i64, i64, String, i64, String, String);
        let comps: Vec<BomCompRow> = cstmt
            .query_map([&bom_id], |r| {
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
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        for (ttype, tid, net_micro, waste_bps, cost_src, custom_cost_minor, mut mname, mut munit) in
            comps
        {
            let mut unit_cost_minor = custom_cost_minor;
            if cost_src != "manual" || custom_cost_minor == 0 {
                if ttype == "inventory" {
                    if let Ok((name, unit, pm)) = conn.query_row::<(String, String, i64), _, _>(
                        "SELECT COALESCE(name, 'Material'), COALESCE(unit, 'g'), COALESCE(price_minor, 0)
                         FROM inventory_items WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    ) {
                        mname = name;
                        munit = unit;
                        if pm > 0 {
                            unit_cost_minor = pm;
                        }
                    }
                } else if ttype == "supply"
                    && let Ok((name, unit, pm)) = conn.query_row::<(String, String, i64), _, _>(
                        "SELECT COALESCE(name, 'Supply'), COALESCE(base_unit, 'g'), COALESCE(price_minor, 0)
                         FROM supplies WHERE id = ?1",
                        [&tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    ) {
                        mname = name;
                        munit = unit;
                        if pm > 0 {
                            unit_cost_minor = pm;
                        }
                    }
            }
            let clamped_waste_bps = waste_bps.clamp(0, 9_900);
            let denom = 10_000 - clamped_waste_bps;
            let gross_micro = (net_micro * 10_000) / denom.max(1);
            // usage = (gross_micro / (yield_milli / 1000)) * (qty_micro / 1_000_000)
            let usage_micro = (gross_micro * 1_000 / yield_milli) * qty_micro / 1_000_000;
            let usage_cost_minor = (usage_micro * unit_cost_minor) / 1_000_000;
            total_cogs_minor += usage_cost_minor;

            let key = format!("{mname}__{munit}");
            let entry = mat_map
                .entry(key)
                .or_insert_with(|| (mname, munit, 0, 0, cost_src));
            entry.2 += usage_micro;
            entry.3 += usage_cost_minor;
        }

        let labor_per_portion_minor = ((prep_mins * labor_rate_minor) / 60) * 1_000 / yield_milli;
        total_cogs_minor += (labor_per_portion_minor * qty_micro) / 1_000_000;
    }

    let mut summary: Vec<Value> = mat_map
        .into_values()
        .map(|(name, unit, q_micro, cost_minor, src)| {
            json!({
                "material_name": name,
                "unit": unit,
                "total_quantity": (q_micro as f64) / 1_000_000.0,
                "total_cost": minor_to_major(cost_minor),
                "cost_source": src,
            })
        })
        .collect();
    summary.sort_by(|a, b| {
        b["total_cost"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["total_cost"].as_f64().unwrap_or(0.0))
    });
    summary.truncate(20);
    Ok((total_cogs_minor, summary))
}

async fn finance_pnl_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let start_date = q.get("start_date").cloned().unwrap_or_else(month_ago_ymd);
    let end_date = q.get("end_date").cloned().unwrap_or_else(today_ymd);

    match db_read(&st.db, move |conn| {
        let (gross_sales_minor, discounts_minor, _net_collected_minor): (i64, i64, i64) = conn
            .query_row(
                "SELECT
                    COALESCE(SUM(CAST(ROUND(COALESCE(b.subtotal, 0.0) * 100.0) AS INTEGER)), 0),
                    COALESCE(SUM(CAST(ROUND(COALESCE(b.discount_amount, 0.0) * 100.0) AS INTEGER)), 0),
                    COALESCE(SUM(CAST(ROUND(COALESCE(b.total, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM bills b
                 JOIN orders o ON o.id = b.order_id
                 WHERE o.status != 'cancelled'
                   AND b.payment_status IN ('paid', 'partially_refunded', 'refunded')
                   AND date(COALESCE(b.created_at, o.created_at)) >= date(?1)
                   AND date(COALESCE(b.created_at, o.created_at)) <= date(?2)",
                [&start_date, &end_date],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));

        // Also count completed orders without bills
        let (ord_gross_minor, ord_disc_minor): (i64, i64) = conn
            .query_row(
                "SELECT
                    COALESCE(SUM(CAST(ROUND(COALESCE(o.subtotal, o.total, 0.0) * 100.0) AS INTEGER)), 0),
                    COALESCE(SUM(CAST(ROUND(COALESCE(o.discount_amount, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM orders o
                 WHERE o.status = 'completed'
                   AND NOT EXISTS (SELECT 1 FROM bills b WHERE b.order_id = o.id)
                   AND date(COALESCE(o.business_date, o.created_at)) >= date(?1)
                   AND date(COALESCE(o.business_date, o.created_at)) <= date(?2)",
                [&start_date, &end_date],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));

        let gross_sales_minor = gross_sales_minor + ord_gross_minor;
        let discounts_minor = discounts_minor + ord_disc_minor;

        let refunds_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(amount, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM refunds
                 WHERE date(created_at) >= date(?1) AND date(created_at) <= date(?2)",
                [&start_date, &end_date],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let net_revenue_minor = (gross_sales_minor - discounts_minor - refunds_minor).max(0);
        let (mut direct_cogs_minor, materials_summary) =
            compute_bom_cogs_minor(conn, &start_date, &end_date).unwrap_or((0, Vec::new()));
        let expected_materials_cost_minor = direct_cogs_minor;
        if direct_cogs_minor == 0 && net_revenue_minor > 0 {
            direct_cogs_minor = (net_revenue_minor * 30) / 100;
        }

        let gross_profit_minor = net_revenue_minor - direct_cogs_minor;
        let gross_margin_bps = if net_revenue_minor > 0 {
            (gross_profit_minor * 10_000) / net_revenue_minor
        } else {
            0
        };
        let standalone_bom_profit_minor = (net_revenue_minor - expected_materials_cost_minor).max(0);
        let standalone_bom_margin_bps = if net_revenue_minor > 0 {
            (standalone_bom_profit_minor * 10_000) / net_revenue_minor
        } else {
            0
        };

        let mut exp_stmt = conn.prepare(
            "SELECT category, cost_type,
                    COALESCE(SUM(CAST(ROUND(COALESCE(amount, 0.0) * 100.0) AS INTEGER)), 0)
             FROM operating_expenses
             WHERE COALESCE(business_date, date(created_at)) >= date(?1)
               AND COALESCE(business_date, date(created_at)) <= date(?2)
             GROUP BY category, cost_type",
        )?;
        let exp_rows: Vec<(String, String, i64)> = exp_stmt
            .query_map([&start_date, &end_date], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut direct_exp_minor: i64 = 0;
        let mut indirect_exp_minor: i64 = 0;
        let mut exp_breakdown = serde_json::Map::new();
        for (cat, ctype, amt_minor) in exp_rows {
            if ctype == "direct" {
                direct_exp_minor += amt_minor;
            } else {
                indirect_exp_minor += amt_minor;
            }
            let prev = exp_breakdown
                .get(&cat)
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            exp_breakdown.insert(cat, json!(prev + minor_to_major(amt_minor)));
        }
        let total_opex_minor = direct_exp_minor + indirect_exp_minor;

        let payroll_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(net_payable, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM hr_payroll_runs
                 WHERE substr(COALESCE(paid_at, ''), 1, 7) >= substr(?1, 1, 7)
                   AND substr(COALESCE(paid_at, ''), 1, 7) <= substr(?2, 1, 7)",
                [&start_date, &end_date],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let (gross_agg_minor, agg_comm_minor): (i64, i64) = conn
            .query_row(
                "SELECT
                    COALESCE(SUM(CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)), 0),
                    COALESCE(SUM(CAST(ROUND(COALESCE(total, 0.0) * COALESCE(aggregator_commission_rate, 0.0)) AS INTEGER)), 0)
                 FROM orders
                 WHERE status != 'cancelled'
                   AND delivery_channel_id IS NOT NULL
                   AND date(created_at) >= date(?1) AND date(created_at) <= date(?2)",
                [&start_date, &end_date],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let net_agg_minor = (gross_agg_minor - agg_comm_minor).max(0);

        let (auth_waste_minor, cal_waste_minor, staff_meal_minor): (i64, i64, i64) = conn
            .query_row(
                "SELECT
                    COALESCE(SUM(CASE WHEN LOWER(waste_type) IN ('waste', 'spoilage', 'remake', 'spoiled_refund')
                        THEN CAST(ROUND(COALESCE(total_cost, 0.0) * 100.0) AS INTEGER) ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN LOWER(waste_type) IN ('calibration', 'dial_in', 'dial-in')
                        THEN CAST(ROUND(COALESCE(total_cost, 0.0) * 100.0) AS INTEGER) ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN LOWER(waste_type) IN ('staff_meal', 'staff_drink')
                        THEN CAST(ROUND(COALESCE(total_cost, 0.0) * 100.0) AS INTEGER) ELSE 0 END), 0)
                 FROM waste_logs
                 WHERE date(logged_at) >= date(?1) AND date(logged_at) <= date(?2)",
                [&start_date, &end_date],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));

        let ebitda_minor = gross_profit_minor - total_opex_minor - payroll_minor;
        let ebitda_margin_bps = if net_revenue_minor > 0 {
            (ebitda_minor * 10_000) / net_revenue_minor
        } else {
            0
        };
        let full_net_profit_minor = net_revenue_minor
            - expected_materials_cost_minor
            - auth_waste_minor
            - cal_waste_minor
            - staff_meal_minor
            - agg_comm_minor
            - total_opex_minor
            - payroll_minor;

        let pnl = json!({
            "gross_sales": minor_to_major(gross_sales_minor),
            "discounts": minor_to_major(discounts_minor),
            "refunds": minor_to_major(refunds_minor),
            "net_revenue": minor_to_major(net_revenue_minor),
            "direct_cogs": minor_to_major(direct_cogs_minor),
            "gross_profit": minor_to_major(gross_profit_minor),
            "gross_margin_pct": minor_to_major(gross_margin_bps),
            "expected_materials_cost": minor_to_major(expected_materials_cost_minor),
            "standalone_bom_profit": minor_to_major(standalone_bom_profit_minor),
            "standalone_bom_margin_pct": minor_to_major(standalone_bom_margin_bps),
            "full_net_profit": minor_to_major(full_net_profit_minor),
            "expected_materials_used_summary": materials_summary,
            "direct_operating_expenses": minor_to_major(direct_exp_minor),
            "indirect_operating_expenses": minor_to_major(indirect_exp_minor),
            "total_operating_expenses": minor_to_major(total_opex_minor),
            "expense_breakdown": Value::Object(exp_breakdown),
            "payroll_expense": minor_to_major(payroll_minor),
            "gross_aggregator_revenue": minor_to_major(gross_agg_minor),
            "aggregator_commissions": minor_to_major(agg_comm_minor),
            "aggregator_commissions_cost": minor_to_major(agg_comm_minor),
            "net_aggregator_receivable": minor_to_major(net_agg_minor),
            "aggregator_receivables_total": minor_to_major(net_agg_minor),
            "authorized_waste_cost": minor_to_major(auth_waste_minor),
            "barista_calibration_cost": minor_to_major(cal_waste_minor),
            "staff_meals_cost": minor_to_major(staff_meal_minor),
            "unexplained_shrinkage_cost": 0.0,
            "net_operating_profit_ebitda": minor_to_major(ebitda_minor),
            "ebitda_margin_pct": minor_to_major(ebitda_margin_bps),
        });

        let mut resp = pnl.as_object().cloned().unwrap_or_default();
        resp.insert(
            "period".to_string(),
            json!({ "start_date": start_date, "end_date": end_date }),
        );
        resp.insert("pnl".to_string(), pnl);
        Ok(Value::Object(resp))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

// ── 2. Finance Transactions & Movements ───────────────────────────────────────

async fn list_transactions_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let start_date = q.get("start_date").cloned();
    let end_date = q.get("end_date").cloned();
    let mtype = q.get("type").filter(|s| *s != "all").cloned();
    let limit = q
        .get("limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(1, 500);

    match db_read(&st.db, move |conn| {
        if !table_exists(conn, "finance_movements") {
            return Ok(json!({ "transactions": [] }));
        }
        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref s) = start_date {
            conds.push(format!("fm.business_date >= ?{}", params.len() + 1));
            params.push(s.clone());
        }
        if let Some(ref e) = end_date {
            conds.push(format!("fm.business_date <= ?{}", params.len() + 1));
            params.push(e.clone());
        }
        if let Some(ref t) = mtype {
            conds.push(format!("fm.movement_type = ?{}", params.len() + 1));
            params.push(t.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let limit_idx = params.len() + 1;
        let sql = format!(
            "SELECT fm.id, fm.movement_type, fm.category, fm.amount_cents, fm.payment_method,
                    fm.source_transaction_id, fm.description, COALESCE(u.name, fm.created_by), fm.created_at
             FROM finance_movements fm
             LEFT JOIN users u ON u.id = fm.created_by
             {where_clause}
             ORDER BY fm.created_at DESC, fm.id DESC LIMIT ?{limit_idx}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut boxed_params: Vec<rusqlite::types::Value> = params
            .into_iter()
            .map(rusqlite::types::Value::Text)
            .collect();
        boxed_params.push(rusqlite::types::Value::Integer(limit));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(boxed_params), |r| {
                let amt_cents: i64 = r.get(3)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "type": r.get::<_, String>(1)?,
                    "category": r.get::<_, String>(2)?,
                    "amount": minor_to_major(amt_cents),
                    "amount_minor": amt_cents,
                    "tax_amount": 0.0,
                    "payment_method": r.get::<_, String>(4)?,
                    "reference_no": r.get::<_, Option<String>>(5)?,
                    "description": r.get::<_, Option<String>>(6)?,
                    "actor_name": r.get::<_, Option<String>>(7)?,
                    "created_at": r.get::<_, String>(8)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "transactions": rows }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn create_transaction_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(amount_cents) = parse_positive_minor(body.get("amount")) else {
        return err_400("Positive amount is required");
    };
    let movement_type = body
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("expense")
        .trim()
        .to_string();
    let direction = body
        .get("direction")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| default_direction_for_type(&movement_type).to_string());
    if direction != "in" && direction != "out" {
        return err_400("direction must be 'in' or 'out'");
    }
    let category = body
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("General")
        .to_string();
    let payment_method = body
        .get("payment_method")
        .and_then(|v| v.as_str())
        .unwrap_or("cash")
        .to_string();
    let description = body
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let reference_no = body
        .get("reference_no")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let bdate = body
        .get("business_date")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(today_ymd);

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let id = format!("fin_{}", Uuid::new_v4());
            let currency: String = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'currency'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_else(|_| "EGP".to_string());
            conn.execute(
                "INSERT INTO finance_movements
                 (id, business_date, movement_type, amount_cents, currency, direction,
                  category, payment_method, description, created_by, source_transaction_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'system', ?10)",
                rusqlite::params![
                    id,
                    bdate,
                    movement_type,
                    amount_cents,
                    currency,
                    direction,
                    category,
                    payment_method,
                    description,
                    reference_no,
                ],
            )?;
            Ok(json!({
                "success": true,
                "transaction": {
                    "id": id,
                    "business_date": bdate,
                    "movement_type": movement_type,
                    "amount_cents": amount_cents,
                    "amount": minor_to_major(amount_cents),
                    "direction": direction,
                    "category": category,
                    "payment_method": payment_method,
                    "description": description,
                    "reference_no": reference_no,
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::CREATED, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn list_movements_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let business_date = q.get("business_date").cloned();
    let movement_type = q.get("movement_type").cloned();
    let direction = q.get("direction").cloned();
    let limit = q
        .get("limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let offset = q
        .get("offset")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);

    match db_read(&st.db, move |conn| {
        if !table_exists(conn, "finance_movements") {
            return Ok(json!({ "movements": [], "total": 0, "limit": limit, "offset": offset }));
        }
        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref b) = business_date {
            conds.push(format!("business_date = ?{}", params.len() + 1));
            params.push(b.clone());
        }
        if let Some(ref m) = movement_type {
            conds.push(format!("movement_type = ?{}", params.len() + 1));
            params.push(m.clone());
        }
        if let Some(ref d) = direction {
            conds.push(format!("direction = ?{}", params.len() + 1));
            params.push(d.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let count_sql = format!("SELECT COUNT(*) FROM finance_movements {where_clause}");
        let p_refs: Vec<&dyn rusqlite::ToSql> =
            params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let total: i64 = conn.query_row(&count_sql, p_refs.as_slice(), |r| r.get(0))?;

        let lim_idx = params.len() + 1;
        let off_idx = params.len() + 2;
        let sql = format!(
            "SELECT id, business_date, movement_type, amount_cents, currency, direction, category,
                    payment_method, description, created_by, is_reversal, reversal_of_id, created_at
             FROM finance_movements {where_clause}
             ORDER BY created_at DESC, id DESC LIMIT ?{lim_idx} OFFSET ?{off_idx}"
        );
        let mut boxed: Vec<rusqlite::types::Value> = params
            .into_iter()
            .map(rusqlite::types::Value::Text)
            .collect();
        boxed.push(rusqlite::types::Value::Integer(limit));
        boxed.push(rusqlite::types::Value::Integer(offset));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(boxed), |r| {
                let cents: i64 = r.get(3)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_date": r.get::<_, String>(1)?,
                    "movement_type": r.get::<_, String>(2)?,
                    "amount_cents": cents,
                    "amount": minor_to_major(cents),
                    "currency": r.get::<_, String>(4)?,
                    "direction": r.get::<_, String>(5)?,
                    "category": r.get::<_, String>(6)?,
                    "payment_method": r.get::<_, String>(7)?,
                    "description": r.get::<_, Option<String>>(8)?,
                    "created_by": r.get::<_, String>(9)?,
                    "is_reversal": r.get::<_, i64>(10)? != 0,
                    "reversal_of_id": r.get::<_, Option<String>>(11)?,
                    "created_at": r.get::<_, String>(12)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "movements": rows, "total": total, "limit": limit, "offset": offset }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn create_movement_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let amount_cents = body
        .get("amount_cents")
        .and_then(|v| v.as_i64())
        .filter(|&c| c > 0)
        .or_else(|| parse_positive_minor(body.get("amount")));
    let Some(amount_cents) = amount_cents else {
        return err_400("amount_cents must be a positive integer");
    };
    let Some(movement_type) = body
        .get("movement_type")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return err_400("movement_type is required");
    };
    let Some(category) = body
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return err_400("category is required");
    };
    let direction = body
        .get("direction")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| default_direction_for_type(&movement_type).to_string());
    if direction != "in" && direction != "out" {
        return err_400("direction must be 'in' or 'out'");
    }
    let bdate = body
        .get("business_date")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(today_ymd);
    let payment_method = body
        .get("payment_method")
        .and_then(|v| v.as_str())
        .unwrap_or("cash")
        .to_string();
    let description = body
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let id = format!("fin_{}", Uuid::new_v4());
            let currency: String = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'currency'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_else(|_| "EGP".to_string());
            conn.execute(
                "INSERT INTO finance_movements
                 (id, business_date, movement_type, amount_cents, currency, direction,
                  category, payment_method, description, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'system')",
                rusqlite::params![
                    id,
                    bdate,
                    movement_type,
                    amount_cents,
                    currency,
                    direction,
                    category,
                    payment_method,
                    description,
                ],
            )?;
            Ok(json!({
                "success": true,
                "movement": {
                    "id": id,
                    "business_date": bdate,
                    "movement_type": movement_type,
                    "amount_cents": amount_cents,
                    "direction": direction,
                    "category": category,
                    "payment_method": payment_method,
                    "description": description,
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::CREATED, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn reverse_movement_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let reason = body
        .as_ref()
        .and_then(|b| b.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let orig: Option<(String, i64, String, String, String, String, i64)> = conn
                .query_row(
                    "SELECT business_date, amount_cents, currency, direction, category, payment_method, is_reversal
                     FROM finance_movements WHERE id = ?1",
                    [&id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()?;
            let Some((bdate, amt_cents, currency, dir, cat, pm, is_rev)) = orig else {
                return Ok(json!({ "_status": 404, "error": "Finance movement not found" }));
            };
            if is_rev != 0 {
                return Ok(json!({ "_status": 400, "error": "Cannot reverse an existing reversal" }));
            }
            let already: bool = conn
                .query_row(
                    "SELECT 1 FROM finance_movements WHERE reversal_of_id = ?1 LIMIT 1",
                    [&id],
                    |_| Ok(true),
                )
                .unwrap_or(false);
            if already {
                return Ok(json!({ "_status": 409, "error": "This movement has already been reversed" }));
            }
            let rev_id = format!("rev_{}", Uuid::new_v4());
            let inv_dir = if dir == "in" { "out" } else { "in" };
            let rev_cat = format!("Reversal: {cat}");
            let desc = if reason.is_empty() {
                format!("Reversal of {id}")
            } else {
                reason
            };
            conn.execute(
                "INSERT INTO finance_movements
                 (id, business_date, movement_type, amount_cents, currency, direction,
                  category, payment_method, description, created_by, is_reversal, reversal_of_id)
                 VALUES (?1, ?2, 'reversal', ?3, ?4, ?5, ?6, ?7, ?8, 'system', 1, ?9)",
                rusqlite::params![rev_id, bdate, amt_cents, currency, inv_dir, rev_cat, pm, desc, id],
            )?;
            Ok(json!({
                "success": true,
                "reversal": {
                    "id": rev_id,
                    "reversal_of_id": id,
                    "direction": inv_dir,
                    "amount_cents": amt_cents,
                }
            }))
        })
        .await
    {
        Ok(val) => {
            if let Some(code) = val.get("_status").and_then(|v| v.as_u64()) {
                let status = StatusCode::from_u16(code as u16).unwrap_or(StatusCode::BAD_REQUEST);
                return (status, Json(json!({ "error": val["error"] }))).into_response();
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}

async fn finance_categories_handler(State(st): State<AppState>) -> impl IntoResponse {
    match db_read(&st.db, |conn| {
        if !table_exists(conn, "finance_movements") {
            return Ok(json!({ "categories": [] }));
        }
        let mut stmt = conn.prepare(
            "SELECT category, COUNT(*), COALESCE(SUM(amount_cents), 0)
             FROM finance_movements
             GROUP BY category
             ORDER BY 3 DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let cents: i64 = r.get(2)?;
                Ok(json!({
                    "category": r.get::<_, String>(0)?,
                    "count": r.get::<_, i64>(1)?,
                    "total": minor_to_major(cents),
                    "total_minor": cents,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "categories": rows }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

// ── 3. Delivery Channels ──────────────────────────────────────────────────────

async fn list_delivery_channels_handler(State(st): State<AppState>) -> impl IntoResponse {
    match db_read(&st.db, |conn| {
        if !table_exists(conn, "delivery_channels") {
            return Ok(json!({ "delivery_channels": [], "channels": [] }));
        }
        let mut stmt = conn.prepare(
            "SELECT id, name, channel_type, commission_pct, commission_bps, settlement_account, is_active
             FROM delivery_channels ORDER BY channel_type ASC, name ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "channel_type": r.get::<_, String>(2)?,
                    "commission_pct": r.get::<_, f64>(3)?,
                    "commission_bps": r.get::<_, i64>(4)?,
                    "settlement_account": r.get::<_, String>(5)?,
                    "is_active": r.get::<_, i64>(6)? != 0,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "delivery_channels": rows, "channels": rows }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn upsert_delivery_channel_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(name) = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return err_400("Channel name is required");
    };
    let comm_pct = body
        .get("commission_pct")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if !comm_pct.is_finite() || !(0.0..=100.0).contains(&comm_pct) {
        return err_400("commission_pct must be between 0 and 100");
    }
    let comm_bps = (comm_pct * 100.0).round() as i64;
    let channel_type = body
        .get("channel_type")
        .and_then(|v| v.as_str())
        .unwrap_or("aggregator")
        .to_string();
    let settlement_account = body
        .get("settlement_account")
        .and_then(|v| v.as_str())
        .unwrap_or("aggregator_receivable")
        .to_string();
    let is_active = if body
        .get("is_active")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
    {
        1i64
    } else {
        0i64
    };
    let channel_id = body
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let slug: String = name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            format!("chan_{}", slug.trim_matches('-'))
        });

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            conn.execute(
                "INSERT INTO delivery_channels (id, name, channel_type, commission_pct, commission_bps, settlement_account, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   channel_type = excluded.channel_type,
                   commission_pct = excluded.commission_pct,
                   commission_bps = excluded.commission_bps,
                   settlement_account = excluded.settlement_account,
                   is_active = excluded.is_active",
                rusqlite::params![
                    channel_id,
                    name,
                    channel_type,
                    minor_to_major(comm_bps),
                    comm_bps,
                    settlement_account,
                    is_active
                ],
            )?;
            Ok(json!({
                "success": true,
                "delivery_channel": {
                    "id": channel_id,
                    "name": name,
                    "channel_type": channel_type,
                    "commission_pct": minor_to_major(comm_bps),
                    "commission_bps": comm_bps,
                    "settlement_account": settlement_account,
                    "is_active": is_active != 0,
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::CREATED, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

// ── 4. Cash Movements & Operating Expenses ────────────────────────────────────

async fn list_cash_movements_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let session_id = q.get("session_id").cloned();
    let movement_type = q.get("movement_type").cloned();

    match db_read(&st.db, move |conn| {
        let has_mtype = has_column(conn, "cash_movements", "movement_type");
        let type_col = if has_mtype {
            "cm.movement_type"
        } else {
            "cm.type"
        };
        let notes_col = if has_column(conn, "cash_movements", "notes") {
            "COALESCE(cm.notes, '')"
        } else {
            "COALESCE(cm.reason, '')"
        };
        let actor_col = if has_column(conn, "cash_movements", "created_by") {
            "cm.created_by"
        } else {
            "cm.actor_user_id"
        };
        let sess_col = if has_column(conn, "cash_movements", "session_id") {
            "cm.session_id"
        } else {
            "cm.shift_id"
        };

        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref s) = session_id {
            conds.push(format!("{sess_col} = ?{}", params.len() + 1));
            params.push(s.clone());
        }
        if let Some(ref mt) = movement_type {
            conds.push(format!("{type_col} = ?{}", params.len() + 1));
            params.push(mt.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT cm.id, {sess_col}, {type_col},
                    CAST(ROUND(COALESCE(cm.amount, 0.0) * 100.0) AS INTEGER),
                    {notes_col}, COALESCE(u.name, {actor_col}), cm.created_at
             FROM cash_movements cm
             LEFT JOIN users u ON u.id = {actor_col}
             {where_clause}
             ORDER BY cm.created_at DESC LIMIT 200"
        );
        let p_refs: Vec<&dyn rusqlite::ToSql> =
            params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(p_refs.as_slice(), |r| {
                let cents: i64 = r.get(3)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "session_id": r.get::<_, Option<String>>(1)?,
                    "movement_type": r.get::<_, String>(2)?,
                    "amount": minor_to_major(cents),
                    "amount_minor": cents,
                    "payment_method": "cash",
                    "notes": r.get::<_, String>(4)?,
                    "created_by_name": r.get::<_, Option<String>>(5)?,
                    "created_at": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "cash_movements": rows }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn create_cash_movement_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(amount_cents) = parse_positive_minor(body.get("amount")) else {
        return err_400("movement_type, category, and positive amount are required");
    };
    let Some(movement_type) = body
        .get("movement_type")
        .or_else(|| body.get("type"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return err_400("movement_type is required");
    };
    let notes = body
        .get("notes")
        .or_else(|| body.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let session_id = body
        .get("session_id")
        .or_else(|| body.get("shift_id"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        });

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let id = format!("cm_{}", Uuid::new_v4());
            let eff_session = session_id.or_else(|| {
                conn.query_row(
                    "SELECT id FROM cash_sessions WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .ok()
            });
            conn.execute(
                "INSERT INTO cash_movements (id, shift_id, type, amount, reason, actor_user_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'system')",
                rusqlite::params![id, eff_session, movement_type, minor_to_major(amount_cents), notes],
            )?;
            let drawer_type = if movement_type == "cash_in" || movement_type == "pay_in" {
                "pay_in"
            } else if movement_type == "safe_drop" {
                "safe_drop"
            } else {
                "pay_out"
            };
            conn.execute(
                "INSERT INTO cash_drawer_movements (business_date, movement_type, amount_cents, reason, created_by, cash_session_id)
                 VALUES (?1, ?2, ?3, ?4, 'system', ?5)",
                rusqlite::params![today_ymd(), drawer_type, amount_cents, notes, eff_session],
            )?;
            Ok(json!({
                "cash_movement": {
                    "id": id,
                    "session_id": eff_session,
                    "movement_type": movement_type,
                    "amount": minor_to_major(amount_cents),
                    "amount_minor": amount_cents,
                    "notes": notes,
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::CREATED, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn list_expenses_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let category = q.get("category").cloned();
    let cost_type = q.get("cost_type").cloned();
    let start_date = q.get("start_date").cloned();
    let end_date = q.get("end_date").cloned();

    match db_read(&st.db, move |conn| {
        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref c) = category {
            conds.push(format!("oe.category = ?{}", params.len() + 1));
            params.push(c.clone());
        }
        if let Some(ref ct) = cost_type {
            conds.push(format!("oe.cost_type = ?{}", params.len() + 1));
            params.push(ct.clone());
        }
        if let Some(ref s) = start_date {
            conds.push(format!(
                "COALESCE(oe.business_date, date(oe.created_at)) >= date(?{})",
                params.len() + 1
            ));
            params.push(s.clone());
        }
        if let Some(ref e) = end_date {
            conds.push(format!(
                "COALESCE(oe.business_date, date(oe.created_at)) <= date(?{})",
                params.len() + 1
            ));
            params.push(e.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT COALESCE(CAST(oe.id AS TEXT), ''), COALESCE(oe.business_date, date(oe.created_at)), oe.category, oe.cost_type,
                    CAST(ROUND(COALESCE(oe.amount, 0.0) * 100.0) AS INTEGER),
                    COALESCE(oe.notes, ''), COALESCE(u.name, oe.actor_user_id, 'system'), oe.created_at
             FROM operating_expenses oe
             LEFT JOIN users u ON u.id = oe.actor_user_id
             {where_clause}
             ORDER BY 2 DESC, oe.created_at DESC LIMIT 200"
        );
        let p_refs: Vec<&dyn rusqlite::ToSql> =
            params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(p_refs.as_slice(), |r| {
                let cents: i64 = r.get(4)?;
                let notes: String = r.get(5)?;
                let title = notes.split(": ").next().unwrap_or("Expense").to_string();
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_date": r.get::<_, String>(1)?,
                    "category": r.get::<_, String>(2)?,
                    "cost_type": r.get::<_, String>(3)?,
                    "title": title,
                    "amount": minor_to_major(cents),
                    "amount_minor": cents,
                    "payment_method": "cash",
                    "notes": notes,
                    "created_by_name": r.get::<_, String>(6)?,
                    "created_at": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "expenses": rows }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn create_expense_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(amount_cents) = parse_positive_minor(body.get("amount")) else {
        return err_400("title, category, and positive amount are required");
    };
    let category = body
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("General")
        .to_string();
    let title = body
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&category)
        .to_string();
    let cost_type = body
        .get("cost_type")
        .and_then(|v| v.as_str())
        .filter(|s| *s == "direct" || *s == "indirect")
        .unwrap_or("indirect")
        .to_string();
    let bdate = body
        .get("business_date")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(today_ymd);
    let raw_notes = body
        .get("notes")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let notes = if raw_notes.is_empty() {
        title.clone()
    } else {
        format!("{title}: {raw_notes}")
    };
    let paid_from_session_id = body.get("paid_from_session_id").and_then(|v| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    });

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let id = format!("exp_{}", Uuid::new_v4());
            conn.execute(
                "INSERT INTO operating_expenses (id, category, cost_type, amount, notes, business_date, actor_user_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'system')",
                rusqlite::params![id, category, cost_type, minor_to_major(amount_cents), notes, bdate],
            )?;
            if let Some(ref sid) = paid_from_session_id {
                let cm_id = format!("cm_{}", Uuid::new_v4());
                conn.execute(
                    "INSERT INTO cash_movements (id, shift_id, type, amount, reason, actor_user_id)
                     VALUES (?1, ?2, 'petty_expense', ?3, ?4, 'system')",
                    rusqlite::params![cm_id, sid, minor_to_major(amount_cents), format!("Drawer expense: {title}")],
                )?;
                conn.execute(
                    "INSERT INTO cash_drawer_movements (business_date, movement_type, amount_cents, reason, created_by, cash_session_id)
                     VALUES (?1, 'pay_out', ?2, ?3, 'system', ?4)",
                    rusqlite::params![bdate, amount_cents, format!("Drawer expense: {title}"), sid],
                )?;
            }
            Ok(json!({
                "expense": {
                    "id": id,
                    "title": title,
                    "category": category,
                    "cost_type": cost_type,
                    "amount": minor_to_major(amount_cents),
                    "amount_minor": amount_cents,
                    "business_date": bdate,
                    "notes": notes,
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::CREATED, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn delete_expense_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            let changes = conn.execute("DELETE FROM operating_expenses WHERE id = ?1", [&id])?;
            Ok(json!({ "success": changes > 0, "deleted": changes }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn export_finance_csv_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let start_date = q.get("start_date").cloned();
    let end_date = q.get("end_date").cloned();

    match db_read(&st.db, move |conn| {
        let mut csv = String::from("id,business_date,movement_type,direction,category,amount,payment_method,description,created_at\n");
        if table_exists(conn, "finance_movements") {
            let mut conds = Vec::new();
            let mut params: Vec<String> = Vec::new();
            if let Some(ref s) = start_date {
                conds.push(format!("business_date >= ?{}", params.len() + 1));
                params.push(s.clone());
            }
            if let Some(ref e) = end_date {
                conds.push(format!("business_date <= ?{}", params.len() + 1));
                params.push(e.clone());
            }
            let where_clause = if conds.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", conds.join(" AND "))
            };
            let sql = format!(
                "SELECT id, business_date, movement_type, direction, category, amount_cents, payment_method, COALESCE(description, ''), created_at
                 FROM finance_movements {where_clause} ORDER BY created_at DESC LIMIT 5000"
            );
            let p_refs: Vec<&dyn rusqlite::ToSql> =
                params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(p_refs.as_slice(), |r| {
                let cents: i64 = r.get(5)?;
                let desc: String = r.get(7)?;
                let safe_desc = desc.replace('"', "\"\"");
                let cat: String = r.get(4)?;
                let safe_cat = cat.replace('"', "\"\"");
                Ok(format!(
                    "{},{},{},{},\"{}\",{:.2},{},\"{}\",{}\n",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    safe_cat,
                    minor_to_major(cents),
                    r.get::<_, String>(6)?,
                    safe_desc,
                    r.get::<_, String>(8)?,
                ))
            })?;
            for row in rows {
                csv.push_str(&row?);
            }
        }
        Ok(csv)
    })
    .await
    {
        Ok(csv) => {
            let mut resp = (StatusCode::OK, csv).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            resp.headers_mut().insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"financial_ledger.csv\""),
            );
            resp
        }
        Err(e) => err_500(e),
    }
}

// ── 5. Multi-branch EOD ───────────────────────────────────────────────────────

async fn list_multibranch_eod_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let limit = q
        .get("limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(30)
        .clamp(1, 100);
    match db_read(&st.db, move |conn| {
        if !table_exists(conn, "multibranch_eod_sync_logs") {
            return Ok(json!({
                "success": true,
                "count": 0,
                "logs": [],
                "consolidated": {
                    "total_revenue": 0.0,
                    "total_cogs": 0.0,
                    "total_waste": 0.0,
                    "total_staff_meals": 0.0,
                    "total_net_profit": 0.0,
                }
            }));
        }
        let mut stmt = conn.prepare(
            "SELECT id, branch_id, branch_name, closure_id, business_date, z_report_json, pnl_summary_json, created_at
             FROM multibranch_eod_sync_logs ORDER BY created_at DESC LIMIT ?1",
        )?;
        type EodSyncLogRow = (String, String, String, Option<String>, String, String, String, String);
        let rows: Vec<EodSyncLogRow> = stmt
            .query_map([limit], |r| {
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
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut total_rev_minor = 0i64;
        let mut total_cogs_minor = 0i64;
        let mut total_waste_minor = 0i64;
        let mut total_meals_minor = 0i64;
        let mut total_net_minor = 0i64;
        let mut logs = Vec::with_capacity(rows.len());

        for (id, bid, bname, cid, bdate, zj, pj, cat) in rows {
            let z_rep: Value = serde_json::from_str(&zj).unwrap_or_else(|_| json!({}));
            let pnl: Value = serde_json::from_str(&pj).unwrap_or_else(|_| json!({}));
            total_rev_minor += parse_non_negative_minor(pnl.get("net_revenue")).unwrap_or(0);
            total_cogs_minor += parse_non_negative_minor(pnl.get("cogs")).unwrap_or(0);
            total_waste_minor += parse_non_negative_minor(pnl.get("authorized_waste")).unwrap_or(0);
            total_meals_minor += parse_non_negative_minor(pnl.get("staff_meals")).unwrap_or(0);
            if let Some(np) = pnl.get("net_profit").and_then(|v| v.as_f64()).filter(|f| f.is_finite()) {
                total_net_minor += (np * 100.0).round() as i64;
            }
            logs.push(json!({
                "id": id,
                "branch_id": bid,
                "branch_name": bname,
                "closure_id": cid,
                "business_date": bdate,
                "z_report": z_rep,
                "pnl_summary": pnl,
                "created_at": cat,
            }));
        }
        Ok(json!({
            "success": true,
            "count": logs.len(),
            "logs": logs,
            "consolidated": {
                "total_revenue": minor_to_major(total_rev_minor),
                "total_cogs": minor_to_major(total_cogs_minor),
                "total_waste": minor_to_major(total_waste_minor),
                "total_staff_meals": minor_to_major(total_meals_minor),
                "total_net_profit": minor_to_major(total_net_minor),
            }
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn trigger_multibranch_eod_handler(
    State(st): State<AppState>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let closure_id = body
        .as_ref()
        .and_then(|b| b.get("closure_id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let bdate = today_ymd();
            let branch_name: String = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'business_name'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_else(|_| "OrderiX Main".to_string());
            let rev_minor: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)), 0)
                     FROM orders WHERE status != 'cancelled' AND date(created_at) = date(?1)",
                    [&bdate],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let exp_minor: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(amount, 0.0) * 100.0) AS INTEGER)), 0)
                     FROM operating_expenses WHERE COALESCE(business_date, date(created_at)) = date(?1)",
                    [&bdate],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let net_minor = rev_minor - exp_minor;
            let z_json = json!({ "business_date": bdate, "net_sales": minor_to_major(rev_minor) }).to_string();
            let pnl_json = json!({
                "net_revenue": minor_to_major(rev_minor),
                "cogs": 0.0,
                "authorized_waste": 0.0,
                "staff_meals": 0.0,
                "net_profit": minor_to_major(net_minor),
            })
            .to_string();
            let id = format!("eod_{}", Uuid::new_v4());
            conn.execute(
                "INSERT INTO multibranch_eod_sync_logs
                 (id, branch_id, branch_name, closure_id, business_date, z_report_json, pnl_summary_json)
                 VALUES (?1, 'branch-1', ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![id, branch_name, closure_id, bdate, z_json, pnl_json],
            )?;
            Ok(json!({
                "success": true,
                "bundle": {
                    "id": id,
                    "branch_name": branch_name,
                    "business_date": bdate,
                    "net_revenue": minor_to_major(rev_minor),
                    "net_profit": minor_to_major(net_minor),
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

// ── 6. Safe Vault & Anti-Theft ────────────────────────────────────────────────

async fn safe_vault_summary_handler(State(st): State<AppState>) -> impl IntoResponse {
    match db_read(&st.db, |conn| {
        let balance_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN direction = 'in' THEN CAST(ROUND(amount * 100.0) AS INTEGER) ELSE -CAST(ROUND(amount * 100.0) AS INTEGER) END), 0)
                 FROM safe_vault_ledger",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let drops_today_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(amount * 100.0) AS INTEGER)), 0)
                 FROM safe_vault_ledger
                 WHERE tx_type IN ('mid_shift_safe_drop', 'safe_drop') AND date(created_at) = date('now')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let payouts_today_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(amount * 100.0) AS INTEGER)), 0)
                 FROM safe_vault_ledger
                 WHERE direction = 'out' AND date(created_at) = date('now')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let bank_deposits_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(amount * 100.0) AS INTEGER)), 0)
                 FROM safe_vault_ledger
                 WHERE tx_type = 'bank_deposit' AND direction = 'out'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let safe_expenses_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(amount * 100.0) AS INTEGER)), 0)
                 FROM safe_vault_ledger
                 WHERE tx_type = 'safe_expense_payout' AND direction = 'out'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let mut stmt = conn.prepare(
            "SELECT id, tx_type, direction,
                    CAST(ROUND(amount * 100.0) AS INTEGER),
                    CAST(ROUND(balance_after * 100.0) AS INTEGER),
                    shift_id, closure_id, reference_note, actor_user_name, created_at
             FROM safe_vault_ledger ORDER BY created_at DESC, rowid DESC LIMIT 100",
        )?;
        let ledger = stmt
            .query_map([], |r| {
                let tx_type: String = r.get(1)?;
                let amt_minor: i64 = r.get(3)?;
                let bal_minor: i64 = r.get(4)?;
                let ref_note: Option<String> = r.get(7)?;
                let actor: Option<String> = r.get(8)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "tx_type": tx_type,
                    "entry_type": tx_type,
                    "direction": r.get::<_, String>(2)?,
                    "category": tx_type,
                    "amount": minor_to_major(amt_minor),
                    "amount_minor": amt_minor,
                    "balance_after": minor_to_major(bal_minor),
                    "running_balance": minor_to_major(bal_minor),
                    "shift_id": r.get::<_, Option<String>>(5)?,
                    "closure_id": r.get::<_, Option<String>>(6)?,
                    "reference_note": ref_note,
                    "reference_no": ref_note,
                    "notes": ref_note,
                    "actor_user_name": actor,
                    "actor_name": actor,
                    "created_at": r.get::<_, String>(9)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(json!({
            "safe_balance": minor_to_major(balance_minor),
            "current_balance": minor_to_major(balance_minor),
            "safe_balance_minor": balance_minor,
            "total_mid_shift_drops_today": minor_to_major(drops_today_minor),
            "drops_today": minor_to_major(drops_today_minor),
            "payouts_today": minor_to_major(payouts_today_minor),
            "total_bank_deposits": minor_to_major(bank_deposits_minor),
            "total_safe_expenses": minor_to_major(safe_expenses_minor),
            "ledger": ledger,
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn safe_vault_drop_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(amount_cents) = parse_positive_minor(body.get("amount")) else {
        return err_400("Valid positive amount is required");
    };
    let notes = body
        .get("notes")
        .or_else(|| body.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let bdate = today_ymd();
            let shift_id: Option<String> = conn
                .query_row(
                    "SELECT id FROM cash_sessions WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .ok();
            conn.execute(
                "INSERT INTO cash_drawer_movements (business_date, movement_type, amount_cents, reason, created_by, cash_session_id)
                 VALUES (?1, 'safe_drop', ?2, ?3, 'system', ?4)",
                rusqlite::params![bdate, amount_cents, format!("Mid-Shift Safe Drop: {notes}"), shift_id],
            )?;
            let cm_id = format!("cm_{}", Uuid::new_v4());
            conn.execute(
                "INSERT INTO cash_movements (id, shift_id, type, amount, reason, actor_user_id)
                 VALUES (?1, ?2, 'safe_drop', ?3, ?4, 'system')",
                rusqlite::params![cm_id, shift_id, minor_to_major(amount_cents), format!("Mid-Shift Safe Drop: {notes}")],
            )?;
            let cur_bal_minor: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(CASE WHEN direction = 'in' THEN CAST(ROUND(amount * 100.0) AS INTEGER) ELSE -CAST(ROUND(amount * 100.0) AS INTEGER) END), 0)
                     FROM safe_vault_ledger",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let bal_after_minor = cur_bal_minor + amount_cents;
            let ledger_id = format!("svl_{}", Uuid::new_v4());
            conn.execute(
                "INSERT INTO safe_vault_ledger
                 (id, tx_type, direction, amount, balance_after, shift_id, reference_note, actor_user_id, actor_user_name)
                 VALUES (?1, 'mid_shift_safe_drop', 'in', ?2, ?3, ?4, ?5, 'system', 'Staff')",
                rusqlite::params![
                    ledger_id,
                    minor_to_major(amount_cents),
                    minor_to_major(bal_after_minor),
                    shift_id,
                    notes
                ],
            )?;
            Ok(json!({
                "success": true,
                "drop": {
                    "id": ledger_id,
                    "amount": minor_to_major(amount_cents),
                    "amount_minor": amount_cents,
                    "balance_after": minor_to_major(bal_after_minor),
                    "notes": notes,
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn safe_vault_tx_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(amount_cents) = parse_positive_minor(body.get("amount")) else {
        return err_400("Valid positive amount is required");
    };
    let raw_type = body
        .get("tx_type")
        .or_else(|| body.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("manual_adjustment");
    let mapped_type = match raw_type {
        "deposit" => "bank_deposit",
        "withdrawal" => "owner_withdrawal",
        "bank_deposit"
        | "owner_withdrawal"
        | "safe_expense_payout"
        | "safe_to_drawer_float"
        | "shift_close_transfer"
        | "manual_adjustment" => raw_type,
        _ => "manual_adjustment",
    }
    .to_string();
    let dir = if body.get("direction").and_then(|v| v.as_str()) == Some("out")
        || matches!(
            mapped_type.as_str(),
            "owner_withdrawal" | "safe_expense_payout"
        ) {
        "out"
    } else {
        "in"
    };
    let ref_note = body
        .get("reference_note")
        .or_else(|| body.get("reference_no"))
        .or_else(|| body.get("notes"))
        .or_else(|| body.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let shift_id = body
        .get("shift_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let closure_id = body
        .get("closure_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    match st
        .db
        .write(move |conn| {
            let cur_bal_minor: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(CASE WHEN direction = 'in' THEN CAST(ROUND(amount * 100.0) AS INTEGER) ELSE -CAST(ROUND(amount * 100.0) AS INTEGER) END), 0)
                     FROM safe_vault_ledger",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let bal_after_minor = if dir == "in" {
                cur_bal_minor + amount_cents
            } else {
                cur_bal_minor - amount_cents
            };
            let ledger_id = format!("svl_{}", Uuid::new_v4());
            conn.execute(
                "INSERT INTO safe_vault_ledger
                 (id, tx_type, direction, amount, balance_after, shift_id, closure_id, reference_note, actor_user_id, actor_user_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'system', 'Staff')",
                rusqlite::params![
                    ledger_id,
                    mapped_type,
                    dir,
                    minor_to_major(amount_cents),
                    minor_to_major(bal_after_minor),
                    shift_id,
                    closure_id,
                    ref_note,
                ],
            )?;
            Ok(json!({
                "success": true,
                "transaction": {
                    "id": ledger_id,
                    "tx_type": mapped_type,
                    "direction": dir,
                    "amount": minor_to_major(amount_cents),
                    "amount_minor": amount_cents,
                    "balance_after": minor_to_major(bal_after_minor),
                }
            }))
        })
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn anti_theft_summary_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let from = q.get("from").cloned();
    let to = q.get("to").cloned();
    let actor = q.get("actor_user_id").cloned();
    let limit = q
        .get("limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(1, 500);

    match db_read(&st.db, move |conn| {
        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref f) = from {
            conds.push(format!("created_at >= ?{}", params.len() + 1));
            params.push(f.clone());
        }
        if let Some(ref t) = to {
            conds.push(format!("created_at <= ?{}", params.len() + 1));
            params.push(t.clone());
        }
        if let Some(ref a) = actor {
            conds.push(format!("actor_user_id = ?{}", params.len() + 1));
            params.push(a.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let lim_idx = params.len() + 1;
        let sql = format!(
            "SELECT id, event_type, severity, risk_points, order_id, order_number, bill_id, shift_id,
                    actor_user_id, actor_user_name, actor_role, item_name, quantity,
                    CAST(ROUND(COALESCE(amount_impact, 0.0) * 100.0) AS INTEGER),
                    reason, details_json, created_at
             FROM pos_anomaly_logs {where_clause}
             ORDER BY created_at DESC LIMIT ?{lim_idx}"
        );
        let mut boxed: Vec<rusqlite::types::Value> = params
            .into_iter()
            .map(rusqlite::types::Value::Text)
            .collect();
        boxed.push(rusqlite::types::Value::Integer(limit));
        let mut stmt = conn.prepare(&sql)?;
        let rows: Vec<Value> = stmt
            .query_map(rusqlite::params_from_iter(boxed), |r| {
                let impact_minor: i64 = r.get(13)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "event_type": r.get::<_, String>(1)?,
                    "severity": r.get::<_, String>(2)?,
                    "risk_points": r.get::<_, i64>(3)?,
                    "order_id": r.get::<_, Option<String>>(4)?,
                    "order_number": r.get::<_, Option<String>>(5)?,
                    "bill_id": r.get::<_, Option<String>>(6)?,
                    "shift_id": r.get::<_, Option<String>>(7)?,
                    "actor_user_id": r.get::<_, Option<String>>(8)?,
                    "actor_user_name": r.get::<_, Option<String>>(9)?,
                    "cashier_name": r.get::<_, Option<String>>(9)?,
                    "actor_role": r.get::<_, Option<String>>(10)?,
                    "item_name": r.get::<_, Option<String>>(11)?,
                    "quantity": r.get::<_, Option<f64>>(12)?,
                    "amount_impact": minor_to_major(impact_minor),
                    "reason": r.get::<_, Option<String>>(14)?,
                    "details": r.get::<_, Option<String>>(14)?,
                    "details_json": r.get::<_, Option<String>>(15)?,
                    "created_at": r.get::<_, String>(16)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut total_risk: i64 = 0;
        let mut post_print = 0i64;
        let mut no_sale = 0i64;
        let mut excess_disc = 0i64;
        let mut price_over = 0i64;
        let mut pre_blind = 0i64;
        let mut scorecards: HashMap<String, (String, String, i64, i64)> = HashMap::new();

        for row in &rows {
            let pts = row["risk_points"].as_i64().unwrap_or(0);
            total_risk += pts;
            match row["event_type"].as_str().unwrap_or("") {
                "post_print_item_removed" | "post_print_order_cancelled" => post_print += 1,
                "no_sale_drawer_open" => no_sale += 1,
                "excessive_discount" => excess_disc += 1,
                "price_override_down" => price_over += 1,
                "pre_blind_shortage" => pre_blind += 1,
                _ => {}
            }
            let aid = row["actor_user_id"]
                .as_str()
                .unwrap_or("unassigned")
                .to_string();
            let aname = row["actor_user_name"]
                .as_str()
                .unwrap_or("Staff Member")
                .to_string();
            let arole = row["actor_role"].as_str().unwrap_or("cashier").to_string();
            let entry = scorecards.entry(aid).or_insert((aname, arole, 0, 0));
            entry.2 += 1;
            entry.3 += pts;
        }
        let mut rankings: Vec<Value> = scorecards
            .into_iter()
            .map(|(uid, (name, role, count, score))| {
                json!({
                    "cashier_id": uid,
                    "actor_user_id": uid,
                    "cashier_name": name,
                    "actor_user_name": name,
                    "actor_role": role,
                    "anomaly_count": count,
                    "total_anomalies": count,
                    "risk_score": score,
                    "total_risk_score": score,
                })
            })
            .collect();
        rankings.sort_by(|a, b| {
            b["risk_score"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["risk_score"].as_i64().unwrap_or(0))
        });

        let integrity_status = if total_risk == 0 {
            "clean"
        } else if total_risk >= 30 {
            "critical"
        } else {
            "warning"
        };

        Ok(json!({
            "total_anomalies": rows.len(),
            "total_risk_score": total_risk,
            "overall_risk_score": total_risk,
            "post_print_deletions": post_print,
            "no_sale_drawer_opens": no_sale,
            "excessive_discounts": excess_disc,
            "downward_overrides": price_over,
            "pre_blind_shortages": pre_blind,
            "integrity_status": integrity_status,
            "cashier_rankings": rankings,
            "cashier_scorecard": rankings,
            "recent_anomalies": rows,
            "logs": rows,
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn insert_anomaly_log(
    st: &AppState,
    body: Value,
    default_type: &str,
) -> anyhow::Result<Value> {
    let event_type = body
        .get("event_type")
        .and_then(|v| v.as_str())
        .unwrap_or(default_type)
        .to_string();
    let (default_sev, default_pts) = match event_type.as_str() {
        "post_print_item_removed" | "post_print_order_cancelled" | "post_checkout_void" => {
            ("critical", 25i64)
        }
        "pre_blind_shortage" => ("high", 20i64),
        _ => ("medium", 10i64),
    };
    let severity = body
        .get("severity")
        .and_then(|v| v.as_str())
        .unwrap_or(default_sev)
        .to_string();
    let risk_points = body
        .get("risk_points")
        .and_then(|v| v.as_i64())
        .unwrap_or(default_pts);
    let order_id = body
        .get("order_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let order_number = body
        .get("order_number")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let bill_id = body
        .get("bill_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let shift_id = body
        .get("shift_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let actor_user_id = body
        .get("actor_user_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let actor_user_name = body
        .get("actor_user_name")
        .and_then(|v| v.as_str())
        .unwrap_or("Staff")
        .to_string();
    let actor_role = body
        .get("actor_role")
        .and_then(|v| v.as_str())
        .unwrap_or("cashier")
        .to_string();
    let item_name = body
        .get("item_name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let qty = body.get("quantity").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let amount_impact = body
        .get("amount_impact")
        .and_then(|v| v.as_f64())
        .filter(|f| f.is_finite())
        .unwrap_or(0.0);
    let reason = body
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("Recorded POS event")
        .to_string();
    let details_json = body
        .get("details_json")
        .or_else(|| body.get("details"))
        .map(|v| v.to_string());

    st.db
        .write(move |conn| {
            let id = format!("anom_{}", Uuid::new_v4());
            conn.execute(
                "INSERT INTO pos_anomaly_logs
                 (id, event_type, severity, risk_points, order_id, order_number, bill_id, shift_id,
                  actor_user_id, actor_user_name, actor_role, item_name, quantity, amount_impact, reason, details_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                rusqlite::params![
                    id,
                    event_type,
                    severity,
                    risk_points,
                    order_id,
                    order_number,
                    bill_id,
                    shift_id,
                    actor_user_id,
                    actor_user_name,
                    actor_role,
                    item_name,
                    qty,
                    amount_impact,
                    reason,
                    details_json,
                ],
            )?;
            Ok(json!({
                "success": true,
                "log": {
                    "id": id,
                    "event_type": event_type,
                    "severity": severity,
                    "risk_points": risk_points,
                    "reason": reason,
                }
            }))
        })
        .await
}

async fn anti_theft_log_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    match insert_anomaly_log(&st, body, "manual_anomaly").await {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn anti_theft_no_sale_handler(
    State(st): State<AppState>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let payload = body.map(|b| b.0).unwrap_or_else(|| json!({}));
    match insert_anomaly_log(&st, payload, "no_sale_drawer_open").await {
        Ok(mut val) => {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("message".into(), json!("No-sale drawer opening recorded"));
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}

// ── 7. Owner Pulse, Local Order Hub, Core Admin & Price Exceptions ────────────

async fn owner_pulse_live_handler(State(st): State<AppState>) -> impl IntoResponse {
    match db_read(&st.db, |conn| {
        let (orders_today, live_net_sales_minor): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM orders
                 WHERE date(created_at, 'localtime') = date('now', 'localtime')
                   AND COALESCE(status, '') NOT IN ('cancelled', 'voided')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));

        let cash_in_safe_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN direction = 'in' THEN CAST(ROUND(amount * 100.0) AS INTEGER) ELSE -CAST(ROUND(amount * 100.0) AS INTEGER) END), 0)
                 FROM safe_vault_ledger",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let open_orders: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM orders WHERE status IN ('open', 'pending', 'preparing', 'ready')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let active_tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM tables WHERE status = 'occupied' AND is_active = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let active_shift_id: Option<String> = conn
            .query_row(
                "SELECT id FROM cash_sessions WHERE status = 'open' ORDER BY opened_at DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .ok();

        let mut p_stmt = conn.prepare(
            "SELECT p.id, p.name, COALESCE(c.name, 'General'),
                    COALESCE(p.price_minor, 0),
                    COALESCE(p.cost_minor, 0),
                    COALESCE(SUM(CAST(ROUND(COALESCE(oi.quantity, 0.0)) AS INTEGER)), 0),
                    COALESCE(SUM(CAST(ROUND(COALESCE(oi.total, 0.0) * 100.0) AS INTEGER)), 0)
             FROM products p
             LEFT JOIN categories c ON c.id = p.category_id
             LEFT JOIN order_items oi ON oi.product_id = p.id AND oi.status NOT IN ('refunded', 'cancelled')
               AND EXISTS (SELECT 1 FROM orders o WHERE o.id = oi.order_id
                 AND date(o.created_at, 'localtime') >= date('now', 'localtime', '-30 days'))
             WHERE p.deleted_at IS NULL AND p.is_active = 1
             GROUP BY p.id
             LIMIT 100",
        )?;
        let prod_rows: Vec<(String, String, String, i64, i64, i64, i64)> = p_stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let count = prod_rows.len().max(1) as i64;
        let avg_units = prod_rows.iter().map(|r| r.5).sum::<i64>() / count;
        let mut total_bom_cogs_minor: i64 = 0;
        let mut sold_revenue_minor: i64 = 0;
        let mut matrix = Vec::with_capacity(prod_rows.len());
        let mut margin_leaks = Vec::new();

        for (pid, pname, cat, price_minor, cost_minor, sold, rev_minor) in prod_rows {
            let eff_rev = if rev_minor > 0 { rev_minor } else { price_minor };
            let unit_cogs = cost_minor;
            let cogs = if sold > 0 { unit_cogs * sold } else { unit_cogs };
            if sold > 0 {
                total_bom_cogs_minor += cogs;
                sold_revenue_minor += eff_rev;
            }
            let gross_profit = eff_rev - cogs;
            let margin_bps = if eff_rev > 0 {
                (gross_profit * 10_000) / eff_rev
            } else {
                0
            };
            let food_cost_bps = if price_minor > 0 {
                (unit_cogs * 10_000) / price_minor
            } else {
                0
            };
            if unit_cogs > 0 && food_cost_bps > 3500 && price_minor > 0 {
                let target_cogs = (price_minor * 35) / 100;
                let leak_minor = (unit_cogs - target_cogs) * sold.max(1);
                margin_leaks.push(json!({
                    "product_id": pid,
                    "product_name": pname,
                    "food_cost_pct": minor_to_major(food_cost_bps),
                    "target_food_cost_pct": 35.0,
                    "leak_amount": minor_to_major(leak_minor),
                }));
            }
            let quadrant = match (sold >= avg_units, margin_bps >= 5000) {
                (true, true) => "star",
                (true, false) => "plowhorse",
                (false, true) => "puzzle",
                (false, false) => "dog",
            };
            matrix.push(json!({
                "product_id": pid,
                "product_name": pname,
                "category": cat,
                "units_sold": sold,
                "revenue": minor_to_major(eff_rev),
                "cogs": minor_to_major(cogs),
                "gross_profit": minor_to_major(gross_profit),
                "margin_pct": minor_to_major(margin_bps),
                "quadrant": quadrant,
            }));
        }

        // Same-window margin: 30-day sold revenue vs 30-day sold COGS.
        // Mixing today's sales with all-history COGS produced impossible
        // margins (e.g. -3673%); mirrors TS sovereign-suites.ts semantics.
        let gross_margin_bps = if sold_revenue_minor > 0 {
            ((sold_revenue_minor - total_bom_cogs_minor) * 10_000) / sold_revenue_minor
        } else {
            0
        };
        let avg_ticket_minor = if orders_today > 0 {
            live_net_sales_minor / orders_today
        } else {
            0
        };

        let low_stock = list_low_stock_alerts(conn).unwrap_or_default();
        let mut operational_alerts: Vec<Value> = low_stock
            .iter()
            .take(10)
            .map(|a| {
                json!({
                    "id": format!("stock-{}", a.target_id),
                    "category": "stock",
                    "severity": if a.current_qty <= 0.0 { "critical" } else { "warning" },
                    "title": format!("Low stock: {}", a.name),
                    "detail": format!("Remaining {} <= threshold {}", a.current_qty, a.min_par_level),
                    "created_at": chrono::Utc::now().to_rfc3339(),
                })
            })
            .collect();

        if let Ok(mut hstmt) = conn.prepare(
            "SELECT id, COALESCE(notes, 'Critical breach'), recorded_at
             FROM haccp_ccp_logs WHERE status = 'critical_breach' ORDER BY recorded_at DESC LIMIT 5",
        )
            && let Ok(hrows) = hstmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            }) {
                for (hid, notes, rec_at) in hrows.flatten() {
                    operational_alerts.push(json!({
                        "id": format!("haccp-{hid}"),
                        "category": "haccp",
                        "severity": "critical",
                        "title": "HACCP critical breach",
                        "detail": notes,
                        "created_at": rec_at,
                    }));
                }
            }

        let mut astmt = conn.prepare(
            "SELECT id, actor_user_id, actor_user_name, event_type, severity,
                    COALESCE(reason, event_type),
                    CAST(ROUND(COALESCE(amount_impact, 0.0) * 100.0) AS INTEGER),
                    created_at
             FROM pos_anomaly_logs ORDER BY created_at DESC LIMIT 15",
        )?;
        let anomalies: Vec<Value> = astmt
            .query_map([], |r| {
                let amt_minor: i64 = r.get(6)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "user_id": r.get::<_, Option<String>>(1)?,
                    "cashier_name": r.get::<_, Option<String>>(2)?,
                    "anomaly_type": r.get::<_, String>(3)?,
                    "severity": r.get::<_, String>(4)?,
                    "summary": r.get::<_, String>(5)?,
                    "amount": minor_to_major(amt_minor),
                    "created_at": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let license = verify_stored_license(conn, None)?;
        let days_rem = license
            .remaining_ms
            .map(|ms| (ms.max(0) + 86_399_999) / 86_400_000);
        let renewal_visible = !license.valid || days_rem.is_some_and(|d| d <= 14);
        let renewal_msg = if !license.valid {
            "License requires activation or renewal".to_string()
        } else if let Some(d) = days_rem {
            format!("OrderiX license renews in {d} day(s)")
        } else {
            "OrderiX Perpetual License Active".to_string()
        };

        Ok(json!({
            "status": "ok",
            "live_net_sales": minor_to_major(live_net_sales_minor),
            "todaySales": minor_to_major(live_net_sales_minor),
            "orders_today": orders_today,
            "cash_in_safe": minor_to_major(cash_in_safe_minor),
            "estimated_bom_cogs": minor_to_major(total_bom_cogs_minor),
            "gross_margin_pct": minor_to_major(gross_margin_bps),
            "margin_leaks": margin_leaks,
            "matrix": matrix,
            "benchmarks": {
                "avg_ticket": minor_to_major(avg_ticket_minor),
                "avg_food_cost_pct": 0.0,
                "avg_table_turn_minutes": 0,
                "last_stocktake_shrinkage": 0.0,
                "last_stocktake_code": Value::Null,
            },
            "operational_alerts": operational_alerts,
            "anti_theft_anomalies": anomalies,
            "license": license,
            "renewal_banner": {
                "visible": renewal_visible,
                "severity": if !license.valid { "urgent" } else { "warning" },
                "days_remaining": days_rem,
                "message": renewal_msg,
                "cta_label": "Manage License",
            },
            "pos_snapshot": {
                "captured_at": Value::Null,
                "open_orders": open_orders,
                "active_tables": active_tables,
                "active_shift_id": active_shift_id,
                "image_data_url": Value::Null,
            },
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn owner_pulse_quick_action_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("");
    if action == "backup_db" {
        let db_path = st.db.db_path().to_path_buf();
        let backup_dir = st.data_dir.join("backups");
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let dst = backup_dir.join(format!("orderix-manual-{stamp}.db"));
        return match tokio::task::spawn_blocking(move || {
            create_sqlite_snapshot(&db_path, &dst).map(|sha| (dst, sha))
        })
        .await
        {
            Ok(Ok((path, sha))) => (
                StatusCode::OK,
                Json(json!({
                    "success": true,
                    "action": "backup_db",
                    "backup_path": path.to_string_lossy(),
                    "sha256": sha,
                })),
            )
                .into_response(),
            Ok(Err(e)) => err_500(e),
            Err(e) => err_500(anyhow::anyhow!(e)),
        };
    }

    if action == "log_expense" {
        let payload = body.get("payload").cloned().unwrap_or(Value::Null);
        let Some(amount_cents) = parse_positive_minor(payload.get("amount")) else {
            return err_400("Missing positive expense amount");
        };
        let category = payload
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("General")
            .to_string();
        let desc = payload
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("Owner quick expense")
            .to_string();
        return match st
            .db
            .write(move |conn| {
                let id = format!("exp_{}", Uuid::new_v4());
                conn.execute(
                    "INSERT INTO operating_expenses (id, category, cost_type, amount, notes, business_date, actor_user_id)
                     VALUES (?1, ?2, 'indirect', ?3, ?4, ?5, 'owner')",
                    rusqlite::params![id, category, minor_to_major(amount_cents), desc, today_ymd()],
                )?;
                Ok(json!({ "success": true, "action": "log_expense", "id": id }))
            })
            .await
        {
            Ok(val) => (StatusCode::OK, Json(val)).into_response(),
            Err(e) => err_500(e),
        };
    }

    err_400(format!("Unrecognized quick action: \"{action}\""))
}

async fn local_order_hub_status_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:3003")
        .to_string();

    match db_read(&st.db, move |conn| {
        let tunnel_url: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'cloudflare_tunnel_url'",
                [],
                |r| r.get(0),
            )
            .ok()
            .filter(|s: &String| !s.trim().is_empty());
        let base_url = tunnel_url
            .clone()
            .unwrap_or_else(|| format!("http://{host}"));
        let wa_connected = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'whatsapp_enabled'",
                [],
                |r| r.get::<_, String>(0),
            )
            .map(|v| v == "true")
            .unwrap_or(false);

        let mut stmt = conn.prepare(
            "SELECT id, number, section FROM tables WHERE is_active = 1 ORDER BY number ASC",
        )?;
        let tables: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut table_qrs = Vec::with_capacity(tables.len());
        let trimmed_base = base_url.trim_end_matches('/');
        for (tid, number, section) in tables {
            let menu_url = format!("{trimmed_base}/qr-menu?table={tid}");
            let qr_svg = QrCode::new(menu_url.as_bytes())
                .map(|c| c.render::<svg::Color>().min_dimensions(200, 200).build())
                .unwrap_or_default();
            let qr_b64 = base64::engine::general_purpose::STANDARD.encode(qr_svg.as_bytes());
            let qr_data_url = format!("data:image/svg+xml;base64,{qr_b64}");
            table_qrs.push(json!({
                "table_id": tid,
                "table_name": number,
                "section_name": section,
                "menu_url": menu_url,
                "qr_svg": qr_svg,
                "qr_data_url": qr_data_url,
            }));
        }

        let is_configured = |key: &str| -> bool {
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        };

        Ok(json!({
            "enabled": true,
            "public_base_url": base_url,
            "tunnel_url": tunnel_url,
            "whatsapp_connected": wa_connected,
            "table_qrs": table_qrs,
            "supported_aggregators": [
                { "provider": "talabat", "webhook_path": "/api/local-order-hub/webhooks/talabat", "configured": is_configured("webhook_secret_talabat") },
                { "provider": "elmenus", "webhook_path": "/api/local-order-hub/webhooks/elmenus", "configured": is_configured("webhook_secret_elmenus") },
                { "provider": "instashop", "webhook_path": "/api/local-order-hub/webhooks/instashop", "configured": is_configured("webhook_secret_instashop") },
                { "provider": "generic", "webhook_path": "/api/local-order-hub/webhooks/generic", "configured": is_configured("webhook_secret_generic") },
            ]
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn core_admin_overview_handler(State(st): State<AppState>) -> impl IntoResponse {
    let topo = st.topology.status();
    match db_read(&st.db, move |conn| {
        let (orders_today, rev_today_minor): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM orders WHERE date(created_at, 'localtime') = date('now', 'localtime') AND status != 'cancelled'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let (orders_month, rev_month_minor): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CAST(ROUND(COALESCE(total, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM orders WHERE strftime('%Y-%m', created_at, 'localtime') = strftime('%Y-%m', 'now', 'localtime') AND status != 'cancelled'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let (inv_value_minor, total_products, low_stock_count): (i64, i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM((quantity_micro * price_minor) / 1000000), 0),
                        COUNT(*),
                        COALESCE(SUM(CASE WHEN quantity_micro <= CAST(ROUND(CASE WHEN COALESCE(min_par_level, 0.0) > 0.0 THEN min_par_level ELSE COALESCE(reorder_level, 5.0) END * 1000000.0) AS INTEGER) THEN 1 ELSE 0 END), 0)
                 FROM inventory_items WHERE is_active = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));
        let staff_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM users WHERE is_active = 1", [], |r| r.get(0))
            .unwrap_or(0);
        let total_expenses_minor: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(CAST(ROUND(COALESCE(amount, 0.0) * 100.0) AS INTEGER)), 0)
                 FROM operating_expenses WHERE strftime('%Y-%m', created_at, 'localtime') = strftime('%Y-%m', 'now', 'localtime')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let net_profit_minor = rev_month_minor - total_expenses_minor;
        let margin_bps = if rev_month_minor > 0 {
            (net_profit_minor * 10_000) / rev_month_minor
        } else {
            0
        };

        let db_role: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'topology_role'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| match topo.role {
                crate::replication::NodeTopologyRole::WarmStandby => "standby".to_string(),
                _ => "primary".to_string(),
            });
        let primary_url: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'topology_primary_url'",
                [],
                |r| r.get(0),
            )
            .ok()
            .or(topo.primary_hub_url);
        let last_sync: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'topology_last_sync_at'",
                [],
                |r| r.get(0),
            )
            .ok()
            .or(topo.last_sync_utc);

        Ok(json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
            "stats": {
                "revenueToday": minor_to_major(rev_today_minor),
                "ordersToday": orders_today,
                "revenueMonth": minor_to_major(rev_month_minor),
                "ordersMonth": orders_month,
                "totalInventoryValue": minor_to_major(inv_value_minor),
                "totalProducts": total_products,
                "lowStockCount": low_stock_count,
                "staffCount": staff_count,
                "totalExpenses": minor_to_major(total_expenses_minor),
                "netProfit": minor_to_major(net_profit_minor),
                "marginPct": format!("{:.1}", minor_to_major(margin_bps)),
            },
            "lowStockItems": [],
            "priceOverrides": [],
            "topology": {
                "role": db_role,
                "primary_url": primary_url,
                "last_sync_at": last_sync,
            }
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn core_admin_failover_promote_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let pin = body
        .get("pin")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if pin.is_empty() {
        return err_400("Owner or Manager PIN is required to promote standby node");
    }

    let topo = st.topology.clone();
    match st
        .db
        .write(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT pin_hash FROM users WHERE is_active = 1 AND role IN ('owner', 'manager') AND pin_hash IS NOT NULL AND pin_hash != ''",
            )?;
            let hashes: Vec<String> = stmt
                .query_map([], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if !hashes.is_empty() && !hashes.iter().any(|h| hash_matches(h, &pin)) {
                return Ok(json!({ "_status": 403, "error": "Invalid Owner/Manager PIN" }));
            }
            conn.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ('topology_role', 'primary', datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value = 'primary', updated_at = excluded.updated_at",
                [],
            )?;
            let status = topo.promote_to_primary();
            Ok(json!({
                "success": true,
                "role": "primary",
                "promoted_at": status.promoted_at_utc,
            }))
        })
        .await
    {
        Ok(val) => {
            if val.get("_status").and_then(|v| v.as_u64()) == Some(403) {
                return (StatusCode::FORBIDDEN, Json(json!({ "error": val["error"] }))).into_response();
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}

async fn price_exceptions_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let start_date = q.get("start_date").cloned();
    let end_date = q.get("end_date").cloned();

    match db_read(&st.db, move |conn| {
        if !table_exists(conn, "price_override_logs") {
            return Ok(json!({
                "price_exceptions": [],
                "count": 0,
                "total_price_delta": 0.0,
            }));
        }
        let mut conds = Vec::new();
        let mut params: Vec<String> = Vec::new();
        if let Some(ref s) = start_date {
            conds.push(format!("date(created_at) >= date(?{})", params.len() + 1));
            params.push(s.clone());
        }
        if let Some(ref e) = end_date {
            conds.push(format!("date(created_at) <= date(?{})", params.len() + 1));
            params.push(e.clone());
        }
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let has_minor = has_column(conn, "price_override_logs", "original_unit_price_minor");
        let sql = if has_minor {
            format!(
                "SELECT id, order_id, order_number, product_id, product_name,
                        original_unit_price_minor, override_unit_price_minor,
                        quantity_micro, price_delta_total_minor, reason, approved_by, created_at
                 FROM price_override_logs {where_clause} ORDER BY created_at DESC LIMIT 500"
            )
        } else {
            format!(
                "SELECT id, order_id, order_number, product_id, product_name,
                        CAST(ROUND(original_unit_price * 100.0) AS INTEGER),
                        CAST(ROUND(override_unit_price * 100.0) AS INTEGER),
                        CAST(ROUND(quantity * 1000000.0) AS INTEGER),
                        CAST(ROUND(price_delta_total * 100.0) AS INTEGER),
                        reason, approved_by, created_at
                 FROM price_override_logs {where_clause} ORDER BY created_at DESC LIMIT 500"
            )
        };
        let p_refs: Vec<&dyn rusqlite::ToSql> =
            params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let mut stmt = conn.prepare(&sql)?;
        let mut total_delta_minor: i64 = 0;
        let rows: Vec<Value> = stmt
            .query_map(p_refs.as_slice(), |r| {
                let orig_m: i64 = r.get(5)?;
                let over_m: i64 = r.get(6)?;
                let qty_micro: i64 = r.get(7)?;
                let delta_m: i64 = r.get(8)?;
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    orig_m,
                    over_m,
                    qty_micro,
                    delta_m,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, String>(11)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .map(
                |(
                    id,
                    oid,
                    onum,
                    pid,
                    pname,
                    orig_m,
                    over_m,
                    qty_micro,
                    delta_m,
                    reason,
                    app_by,
                    cat,
                )| {
                    total_delta_minor += delta_m;
                    json!({
                        "id": id,
                        "order_id": oid,
                        "order_number": onum,
                        "product_id": pid,
                        "product_name": pname,
                        "original_unit_price": minor_to_major(orig_m),
                        "overridden_unit_price": minor_to_major(over_m),
                        "quantity": (qty_micro as f64) / 1_000_000.0,
                        "price_delta_total": minor_to_major(delta_m),
                        "reason": reason,
                        "approved_by": app_by,
                        "created_at": cat,
                    })
                },
            )
            .collect();

        Ok(json!({
            "price_exceptions": rows,
            "count": rows.len(),
            "total_price_delta": minor_to_major(total_delta_minor),
            "total_price_delta_minor": total_delta_minor,
        }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

// ── 8. Payment Methods CRUD + Merge ───────────────────────────────────────────

fn normalize_payment_method_name(
    raw: Option<&str>,
) -> std::result::Result<String, (StatusCode, &'static str)> {
    let Some(s) = raw else {
        return Err((StatusCode::BAD_REQUEST, "Name is required"));
    };
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.chars().count() > 60 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Name must be between 1 and 60 characters",
        ));
    }
    if matches!(
        collapsed.to_ascii_lowercase().as_str(),
        "cash" | "card" | "loyalty" | "loyalty wallet" | "wallet"
    ) {
        return Err((
            StatusCode::CONFLICT,
            "That name is reserved by a built-in payment method",
        ));
    }
    Ok(collapsed)
}

fn count_payment_method_usage(conn: &Connection, method_id: i64) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM bills WHERE payment_method_id = CAST(?1 AS TEXT)
            OR (payment_details IS NOT NULL AND payment_details LIKE '%\"payment_method_id\":' || ?1 || '%')",
        [method_id],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn list_payment_methods_from_db(
    conn: &Connection,
    include_inactive: bool,
) -> anyhow::Result<Vec<Value>> {
    if !table_exists(conn, "payment_methods") {
        return Ok(Vec::new());
    }
    let sql = if include_inactive {
        "SELECT id, name, is_active, sort_order, counts_as_cash_drawer_tender, is_free_method, COALESCE(free_accounting_mode, 'promotional')
         FROM payment_methods ORDER BY sort_order, id"
    } else {
        "SELECT id, name, is_active, sort_order, counts_as_cash_drawer_tender, is_free_method, COALESCE(free_accounting_mode, 'promotional')
         FROM payment_methods WHERE is_active = 1 ORDER BY sort_order, id"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows: Vec<(i64, String, i64, i64, i64, i64, String)> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    Ok(rows
        .into_iter()
        .map(|(id, name, active, sort, drawer, is_free, free_mode)| {
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(id));
            obj.insert("name".into(), json!(name));
            obj.insert("is_active".into(), json!(active != 0));
            obj.insert("sort_order".into(), json!(sort));
            obj.insert("counts_as_cash_drawer_tender".into(), json!(drawer != 0));
            obj.insert("is_free_method".into(), json!(is_free != 0));
            obj.insert("free_accounting_mode".into(), json!(free_mode));
            if include_inactive {
                obj.insert(
                    "usage_count".into(),
                    json!(count_payment_method_usage(conn, id)),
                );
            }
            Value::Object(obj)
        })
        .collect())
}

async fn list_payment_methods_handler(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let include_inactive = q.get("include_inactive").is_some_and(|v| v == "true");
    match db_read(&st.db, move |conn| {
        let methods = list_payment_methods_from_db(conn, include_inactive)?;
        Ok(json!({ "payment_methods": methods }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn payment_method_merge_history_handler(State(st): State<AppState>) -> impl IntoResponse {
    match db_read(&st.db, |conn| {
        if !table_exists(conn, "payment_method_merges") {
            return Ok(json!({ "merges": [] }));
        }
        let mut stmt = conn.prepare(
            "SELECT id, source_name, target_name, affected_payments, merged_at
             FROM payment_method_merges ORDER BY merged_at DESC, id DESC LIMIT 30",
        )?;
        let merges = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "source_name": r.get::<_, String>(1)?,
                    "target_name": r.get::<_, String>(2)?,
                    "affected_payments": r.get::<_, i64>(3)?,
                    "merged_at": r.get::<_, String>(4)?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({ "merges": merges }))
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(e) => err_500(e),
    }
}

async fn create_payment_method_handler(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let name = match normalize_payment_method_name(body.get("name").and_then(|v| v.as_str())) {
        Ok(n) => n,
        Err((code, msg)) => return (code, Json(json!({ "error": msg }))).into_response(),
    };
    let counts_as_cash = i64::from(
        body.get("counts_as_cash_drawer_tender")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    );
    let is_free = i64::from(
        body.get("is_free_method")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    );
    let free_mode = body
        .get("free_accounting_mode")
        .and_then(|v| v.as_str())
        .unwrap_or("promotional")
        .to_string();

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let max_sort: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(sort_order), 0) FROM payment_methods",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let res = conn.execute(
                "INSERT INTO payment_methods (name, is_active, sort_order, counts_as_cash_drawer_tender, is_free_method, free_accounting_mode)
                 VALUES (?1, 1, ?2, ?3, ?4, ?5)",
                rusqlite::params![name, max_sort + 10, counts_as_cash, is_free, free_mode],
            );
            if let Err(e) = res {
                if e.to_string().contains("UNIQUE") {
                    return Ok(json!({ "_status": 409, "error": "A payment method with this name already exists" }));
                }
                return Err(e.into());
            }
            let new_id = conn.last_insert_rowid();
            let list = list_payment_methods_from_db(conn, true)?;
            let found = list
                .into_iter()
                .find(|m| m["id"].as_i64() == Some(new_id))
                .unwrap_or_else(|| json!({ "id": new_id, "name": name }));
            Ok(json!({ "payment_method": found }))
        })
        .await
    {
        Ok(val) => {
            if let Some(code) = val.get("_status").and_then(|v| v.as_u64()) {
                let status = StatusCode::from_u16(code as u16).unwrap_or(StatusCode::CONFLICT);
                return (status, Json(json!({ "error": val["error"] }))).into_response();
            }
            (StatusCode::CREATED, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}

async fn update_payment_method_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Some(raw_name) = body.get("name")
        && let Err((code, msg)) = normalize_payment_method_name(raw_name.as_str())
    {
        return (code, Json(json!({ "error": msg }))).into_response();
    }
    if let Some(so) = body.get("sort_order")
        && so.as_i64().is_none_or(|n| n < 0)
    {
        return err_400("Invalid sort order");
    }

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let existing: Option<(String, i64, i64, i64, i64, String)> = conn
                .query_row(
                    "SELECT name, is_active, sort_order, counts_as_cash_drawer_tender, is_free_method, COALESCE(free_accounting_mode, 'promotional')
                     FROM payment_methods WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()?;
            let Some((cur_name, cur_act, cur_sort, cur_drawer, cur_free, cur_mode)) = existing
            else {
                return Ok(json!({ "_status": 404, "error": "Payment method not found" }));
            };

            let name = match body.get("name").and_then(|v| v.as_str()) {
                Some(n) => normalize_payment_method_name(Some(n))
                    .unwrap_or_else(|_| cur_name.clone()),
                None => cur_name,
            };
            let active = body
                .get("is_active")
                .and_then(|v| v.as_bool())
                .map(i64::from)
                .unwrap_or(cur_act);
            let sort = body
                .get("sort_order")
                .and_then(|v| v.as_i64())
                .unwrap_or(cur_sort);
            let drawer = body
                .get("counts_as_cash_drawer_tender")
                .and_then(|v| v.as_bool())
                .map(i64::from)
                .unwrap_or(cur_drawer);
            let is_free = body
                .get("is_free_method")
                .and_then(|v| v.as_bool())
                .map(i64::from)
                .unwrap_or(cur_free);
            let free_mode = body
                .get("free_accounting_mode")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or(cur_mode);

            let res = conn.execute(
                "UPDATE payment_methods
                 SET name = ?1, is_active = ?2, sort_order = ?3, counts_as_cash_drawer_tender = ?4,
                     is_free_method = ?5, free_accounting_mode = ?6, updated_at = CURRENT_TIMESTAMP
                 WHERE id = ?7",
                rusqlite::params![name, active, sort, drawer, is_free, free_mode, id],
            );
            if let Err(e) = res {
                if e.to_string().contains("UNIQUE") {
                    return Ok(json!({ "_status": 409, "error": "A payment method with this name already exists" }));
                }
                return Err(e.into());
            }
            let list = list_payment_methods_from_db(conn, true)?;
            let found = list
                .into_iter()
                .find(|m| m["id"].as_i64() == Some(id))
                .unwrap_or_else(|| json!({ "id": id }));
            Ok(json!({ "payment_method": found }))
        })
        .await
    {
        Ok(val) => {
            if let Some(code) = val.get("_status").and_then(|v| v.as_u64()) {
                let status = StatusCode::from_u16(code as u16).unwrap_or(StatusCode::BAD_REQUEST);
                return (status, Json(json!({ "error": val["error"] }))).into_response();
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}

async fn delete_payment_method_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<i64>,
) -> impl IntoResponse {
    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let exists: bool = conn
                .query_row("SELECT 1 FROM payment_methods WHERE id = ?1", [id], |_| Ok(true))
                .unwrap_or(false);
            if !exists {
                return Ok(json!({ "_status": 404, "error": "Payment method not found" }));
            }
            let used = count_payment_method_usage(conn, id);
            if used > 0 {
                return Ok(json!({
                    "_status": 409,
                    "error": format!("This method has {used} recorded payment(s). Disable or merge it instead.")
                }));
            }
            conn.execute("DELETE FROM payment_methods WHERE id = ?1", [id])?;
            Ok(json!({ "success": true }))
        })
        .await
    {
        Ok(val) => {
            if let Some(code) = val.get("_status").and_then(|v| v.as_u64()) {
                let status = StatusCode::from_u16(code as u16).unwrap_or(StatusCode::CONFLICT);
                return (status, Json(json!({ "error": val["error"] }))).into_response();
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}

async fn merge_payment_method_handler(
    State(st): State<AppState>,
    AxumPath(source_id): AxumPath<i64>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let target_type = if body.get("target_type").and_then(|v| v.as_str()) == Some("card") {
        "card".to_string()
    } else {
        "custom".to_string()
    };
    let target_id = body.get("target_id").and_then(|v| v.as_i64());
    if target_type == "custom" && target_id.is_none_or(|tid| tid == source_id) {
        return err_400("Choose a different merge target");
    }

    match st
        .db
        .write(move |conn| {
            ensure_w2b_tables(conn)?;
            let tx = conn.transaction()?;
            let source_name: Option<String> = tx
                .query_row(
                    "SELECT name FROM payment_methods WHERE id = ?1",
                    [source_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(source_name) = source_name else {
                return Ok(json!({ "_status": 404, "error": "Payment method not found" }));
            };

            let target_name = if target_type == "card" {
                "Card".to_string()
            } else {
                let tid = target_id.unwrap_or(-1);
                let tn: Option<String> = tx
                    .query_row("SELECT name FROM payment_methods WHERE id = ?1", [tid], |r| r.get(0))
                    .optional()?;
                let Some(tn) = tn else {
                    return Ok(json!({ "_status": 404, "error": "Target payment method not found" }));
                };
                tn
            };

            let mut bill_stmt =
                tx.prepare("SELECT id, payment_details FROM bills WHERE payment_details IS NOT NULL")?;
            let bill_rows: Vec<(String, String)> = bill_stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(bill_stmt);

            let mut affected = 0i64;
            for (bid, details) in bill_rows {
                let Ok(mut parsed) = serde_json::from_str::<Value>(&details) else {
                    continue;
                };
                let mut changed = false;
                if let Some(arr) = parsed.as_array_mut() {
                    for line in arr.iter_mut() {
                        if line.get("payment_method_id").and_then(|v| v.as_i64()) == Some(source_id)
                            && let Some(obj) = line.as_object_mut()
                        {
                            obj.insert("method".into(), json!(target_name));
                            if target_type == "card" {
                                obj.remove("payment_method_id");
                            } else if let Some(tid) = target_id {
                                obj.insert("payment_method_id".into(), json!(tid));
                            }
                            affected += 1;
                            changed = true;
                        }
                    }
                } else if parsed.get("payment_method_id").and_then(|v| v.as_i64()) == Some(source_id)
                    && let Some(obj) = parsed.as_object_mut()
                {
                    obj.insert("method".into(), json!(target_name));
                    if target_type == "card" {
                        obj.remove("payment_method_id");
                    } else if let Some(tid) = target_id {
                        obj.insert("payment_method_id".into(), json!(tid));
                    }
                    affected += 1;
                    changed = true;
                }
                if changed {
                    tx.execute(
                        "UPDATE bills SET payment_details = ?1 WHERE id = ?2",
                        rusqlite::params![parsed.to_string(), bid],
                    )?;
                }
            }

            let source_key = format!("custom:{source_id}");
            let target_key = if target_type == "card" {
                "card".to_string()
            } else {
                format!("custom:{}", target_id.unwrap_or(0))
            };
            let collision: bool = tx
                .query_row(
                    "SELECT 1 FROM payment_transaction_refs s
                     JOIN payment_transaction_refs t ON t.method = ?1 AND t.transaction_id = s.transaction_id
                     WHERE s.method = ?2 LIMIT 1",
                    [&target_key, &source_key],
                    |_| Ok(true),
                )
                .unwrap_or(false);
            if collision {
                return Ok(json!({
                    "_status": 409,
                    "error": "The methods contain the same transaction reference and cannot be merged automatically"
                }));
            }
            tx.execute(
                "UPDATE payment_transaction_refs SET method = ?1 WHERE method = ?2",
                [&target_key, &source_key],
            )?;
            tx.execute(
                "INSERT INTO payment_method_merges (source_name, target_name, affected_payments) VALUES (?1, ?2, ?3)",
                rusqlite::params![source_name, target_name, affected],
            )?;
            tx.execute("DELETE FROM payment_methods WHERE id = ?1", [source_id])?;
            tx.commit()?;

            let methods = list_payment_methods_from_db(conn, true)?;
            Ok(json!({
                "merge": {
                    "source_name": source_name,
                    "target_name": target_name,
                    "affected_payments": affected,
                },
                "payment_methods": methods,
            }))
        })
        .await
    {
        Ok(val) => {
            if let Some(code) = val.get("_status").and_then(|v| v.as_u64()) {
                let status = StatusCode::from_u16(code as u16).unwrap_or(StatusCode::BAD_REQUEST);
                return (status, Json(json!({ "error": val["error"] }))).into_response();
            }
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => err_500(e),
    }
}
