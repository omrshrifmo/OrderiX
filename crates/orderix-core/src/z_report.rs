use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::escpos::{ZCashMovementLine, ZPaymentMethodLine, ZReportPrintData, ZSoldItemLine};
use crate::finance_math::{reconcile_shift_cash, round2};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftZReportSummary {
    pub shift_id: Option<String>,
    pub business_date: String,
    pub period_start: String,
    pub period_end: String,
    pub total_sold_items_qty: f64,
    pub total_sales_excl_tax: f64,
    pub total_tax_quantity: f64,
    pub total_tax_amount: f64,
    pub expected_cash: f64,
    pub actual_cash: f64,
    pub deficit_amount: f64,
    pub surplus_amount: f64,
    pub sold_items_breakdown: Vec<ZSoldItemLine>,
    pub payment_methods_detailed: Vec<ZPaymentMethodLine>,
    pub cash_movements_detailed: Vec<ZCashMovementLine>,
    pub order_ids: Vec<String>,
}

/// Builds a strictly shift-scoped (or parenthesized period-scoped) Z-report.
/// Fixes the FloCafe2 v4.9.2 SQL precedence leak (`OR DATE(o.created_at) = DATE(?)`)
/// and surfaces SQL errors instead of silently returning empty `sold_items`.
pub fn build_shift_z_report(
    conn: &Connection,
    shift_id: Option<&str>,
    business_date: &str,
    period_start: &str,
    period_end: &str,
    opening_cash: f64,
    actual_cash: f64,
) -> Result<ShiftZReportSummary> {
    let (scope_sql, scope_params): (&str, Vec<String>) =
        if let Some(sid) = shift_id.filter(|s| !s.trim().is_empty()) {
            ("o.shift_id = ?1", vec![sid.to_string()])
        } else {
            (
                "(o.created_at >= ?1 AND o.created_at <= ?2)",
                vec![period_start.to_string(), period_end.to_string()],
            )
        };

    // 1. Sold items bulk qty & pre-tax price (explicit error propagation, zero silent fallback)
    let sold_sql = format!(
        "SELECT
            COALESCE(oi.product_name, 'Item') AS product_name,
            SUM(COALESCE(oi.quantity, 1)) AS bulk_qty,
            AVG(COALESCE(oi.unit_price, 0)) AS unit_price_excl_tax,
            SUM(COALESCE(oi.quantity, 1) * COALESCE(oi.unit_price, 0) - COALESCE(oi.discount_amount, 0)) AS total_excl_tax,
            SUM(COALESCE(oi.tax_amount, 0)) AS item_tax_amount
         FROM order_items oi
         JOIN orders o ON o.id = oi.order_id
         WHERE {scope_sql}
           AND COALESCE(o.status, '') NOT IN ('cancelled', 'voided')
           AND COALESCE(oi.status, '') NOT IN ('cancelled', 'voided', 'refunded')
         GROUP BY oi.product_name
         HAVING SUM(COALESCE(oi.quantity, 1)) > 0
         ORDER BY bulk_qty DESC, total_excl_tax DESC"
    );

    let mut stmt = conn.prepare(&sold_sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(scope_params.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, f64>(1)?,
            r.get::<_, f64>(2)?,
            r.get::<_, f64>(3)?,
            r.get::<_, f64>(4)?,
        ))
    })?;

    let mut sold_items = Vec::new();
    let mut total_sold_qty = 0.0;
    let mut total_sales_excl_tax = 0.0;
    let mut total_tax_qty = 0.0;
    let mut total_tax_amount = 0.0;

    for row in rows {
        let (name, qty, unit_excl, tot_excl, item_tax) = row?;
        total_sold_qty += qty;
        total_sales_excl_tax += tot_excl;
        if item_tax > 0.0 {
            total_tax_qty += qty;
        }
        total_tax_amount += item_tax;
        sold_items.push(ZSoldItemLine {
            product_name: name,
            bulk_qty: round2(qty),
            unit_price_excl_tax: round2(unit_excl),
            total_excl_tax: round2(tot_excl),
        });
    }

    // 2. Scoped order IDs
    let orders_sql =
        format!("SELECT o.id FROM orders o WHERE {scope_sql} ORDER BY o.created_at ASC");
    let mut o_stmt = conn.prepare(&orders_sql)?;
    let order_ids: Vec<String> = o_stmt
        .query_map(rusqlite::params_from_iter(scope_params.iter()), |r| {
            r.get(0)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    // 3. Payment breakdown strictly scoped to same orders/shift
    let bill_scope = if let Some(sid) = shift_id.filter(|s| !s.trim().is_empty()) {
        (
            "COALESCE(b.shift_id, o.shift_id) = ?1",
            vec![sid.to_string()],
        )
    } else {
        (
            "(b.paid_at >= ?1 AND b.paid_at <= ?2)",
            vec![period_start.to_string(), period_end.to_string()],
        )
    };
    let pm_sql = format!(
        "SELECT LOWER(COALESCE(b.payment_method, 'cash')), COUNT(*), COALESCE(SUM(b.paid_amount), 0)
         FROM bills b
         LEFT JOIN orders o ON o.id = b.order_id
         WHERE {} AND b.payment_status IN ('paid', 'partially_refunded')
         GROUP BY LOWER(COALESCE(b.payment_method, 'cash'))",
        bill_scope.0
    );
    let mut pm_stmt = conn.prepare(&pm_sql)?;
    let pm_rows = pm_stmt.query_map(rusqlite::params_from_iter(bill_scope.1.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, f64>(2)?,
        ))
    })?;
    let mut payment_methods = Vec::new();
    let mut cash_sales = 0.0;
    for row in pm_rows {
        let (method, count, total) = row?;
        if method == "cash" {
            cash_sales += total;
        }
        payment_methods.push(ZPaymentMethodLine {
            label: method,
            count,
            total: round2(total),
        });
    }

    // 4. Cash movements & refunds strictly scoped
    let mut cash_movements = Vec::new();
    let mut cash_in = 0.0;
    let mut cash_out = 0.0;
    let mov_sql = if let Some(sid) = shift_id.filter(|s| !s.trim().is_empty()) {
        (
            "SELECT type, amount, COALESCE(reason, '') FROM cash_movements WHERE shift_id = ?1 ORDER BY created_at ASC",
            vec![sid.to_string()],
        )
    } else {
        (
            "SELECT type, amount, COALESCE(reason, '') FROM cash_movements WHERE (created_at >= ?1 AND created_at <= ?2) ORDER BY created_at ASC",
            vec![period_start.to_string(), period_end.to_string()],
        )
    };
    let mut mov_stmt = conn.prepare(mov_sql.0)?;
    let mov_rows = mov_stmt.query_map(rusqlite::params_from_iter(mov_sql.1.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, f64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in mov_rows {
        let (kind, amount, reason) = row?;
        if kind == "in" || kind == "cash_in" {
            cash_in += amount;
        } else if kind == "out" || kind == "cash_out" || kind == "expense" {
            cash_out += amount;
        }
        cash_movements.push(ZCashMovementLine {
            kind,
            amount: round2(amount),
            reason,
        });
    }

    let cash_refunds: f64 = if let Some(sid) = shift_id.filter(|s| !s.trim().is_empty()) {
        conn.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM refunds WHERE shift_id = ?1 AND LOWER(method) = 'cash'",
            [sid],
            |r| r.get(0),
        )?
    } else {
        conn.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM refunds WHERE (created_at >= ?1 AND created_at <= ?2) AND LOWER(method) = 'cash'",
            [period_start, period_end],
            |r| r.get(0),
        )?
    };

    let recon = reconcile_shift_cash(
        opening_cash,
        cash_sales,
        cash_refunds,
        cash_in,
        cash_out,
        actual_cash,
    );

    Ok(ShiftZReportSummary {
        shift_id: shift_id.map(str::to_string),
        business_date: business_date.to_string(),
        period_start: period_start.to_string(),
        period_end: period_end.to_string(),
        total_sold_items_qty: round2(total_sold_qty),
        total_sales_excl_tax: round2(total_sales_excl_tax),
        total_tax_quantity: round2(total_tax_qty),
        total_tax_amount: round2(total_tax_amount),
        expected_cash: recon.expected_cash,
        actual_cash: recon.actual_cash,
        deficit_amount: recon.deficit,
        surplus_amount: recon.surplus,
        sold_items_breakdown: sold_items,
        payment_methods_detailed: payment_methods,
        cash_movements_detailed: cash_movements,
        order_ids,
    })
}

impl From<&ShiftZReportSummary> for ZReportPrintData {
    fn from(s: &ShiftZReportSummary) -> Self {
        Self {
            store_name: "OrderiX".to_string(),
            branch_name: None,
            tax_number: None,
            z_number: 1,
            closure_number: s.shift_id.clone(),
            period_start: s.period_start.clone(),
            period_end: s.period_end.clone(),
            closed_by: "Manager".to_string(),
            expected_cash: s.expected_cash,
            actual_cash: s.actual_cash,
            deficit_amount: s.deficit_amount,
            surplus_amount: s.surplus_amount,
            total_sold_items_qty: s.total_sold_items_qty,
            total_sales_excl_tax: s.total_sales_excl_tax,
            total_tax_quantity: s.total_tax_quantity,
            total_tax_amount: s.total_tax_amount,
            sold_items: s.sold_items_breakdown.clone(),
            payment_methods: s.payment_methods_detailed.clone(),
            cash_movements: s.cash_movements_detailed.clone(),
        }
    }
}

/// Blind Z-report gate: hides `expected_cash` from CASHIER until `drawer_declarations` is submitted.
pub fn build_blind_shift_z_report(
    conn: &Connection,
    shift_id: &str,
    role: &str,
) -> anyhow::Result<serde_json::Value> {
    let decl_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM drawer_declarations WHERE shift_id = ?1",
            [shift_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let report = build_shift_z_report(conn, Some(shift_id), "", "", "", 0.0, 0.0)?;
    let blind_locked = role.eq_ignore_ascii_case("CASHIER") && decl_count == 0;
    Ok(serde_json::json!({
        "shift_id": shift_id,
        "blind_locked": blind_locked,
        "expected_cash": if blind_locked { serde_json::Value::Null } else { serde_json::json!(report.expected_cash) },
        "actual_cash": report.actual_cash,
        "deficit_amount": if blind_locked { serde_json::Value::Null } else { serde_json::json!(report.deficit_amount) },
        "surplus_amount": if blind_locked { serde_json::Value::Null } else { serde_json::json!(report.surplus_amount) },
    }))
}
