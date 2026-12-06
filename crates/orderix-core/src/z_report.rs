use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::escpos::{ZCashMovementLine, ZPaymentMethodLine, ZReportPrintData, ZSoldItemLine};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftZReportSummary {
    pub shift_id: Option<String>,
    pub business_date: String,
    pub period_start: String,
    pub period_end: String,
    pub total_sold_items_qty_micro: i64,
    pub total_sales_excl_tax_minor: i64,
    pub total_tax_quantity_micro: i64,
    pub total_tax_amount_minor: i64,
    pub expected_cash_minor: i64,
    pub actual_cash_minor: i64,
    pub variance_minor: i64,
    pub deficit_minor: i64,
    pub surplus_minor: i64,
    pub sold_items_breakdown: Vec<ZSoldItemLine>,
    pub payment_methods_detailed: Vec<ZPaymentMethodLine>,
    pub cash_movements_detailed: Vec<ZCashMovementLine>,
    pub order_ids: Vec<String>,
}

#[inline]
pub fn reconcile_shift_cash_minor(
    opening_cash_minor: i64,
    cash_sales_minor: i64,
    cash_refunds_minor: i64,
    cash_in_minor: i64,
    cash_out_minor: i64,
    actual_cash_minor: i64,
) -> (i64, i64, i64, i64) {
    let expected =
        opening_cash_minor + cash_sales_minor - cash_refunds_minor + cash_in_minor - cash_out_minor;
    let variance = actual_cash_minor - expected;
    let deficit = if variance < 0 { -variance } else { 0 };
    let surplus = if variance > 0 { variance } else { 0 };
    (expected, variance, deficit, surplus)
}

#[inline]
fn is_manager_or_owner_role(role: &str) -> bool {
    matches!(
        role.trim().to_ascii_uppercase().as_str(),
        "MANAGER" | "OWNER" | "ADMIN"
    )
}

/// Builds a strictly shift-scoped (or parenthesized period-scoped) Z-report using exact `i64` minor/micro units.
pub fn build_shift_z_report(
    conn: &Connection,
    shift_id: Option<&str>,
    business_date: &str,
    period_start: &str,
    period_end: &str,
    opening_cash_minor: i64,
    actual_cash_minor: i64,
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

    // 1. Sold items bulk qty (micro) & pre-tax price (minor)
    let sold_sql = format!(
        "SELECT
            COALESCE(oi.product_name, 'Item') AS product_name,
            CAST(ROUND(SUM(COALESCE(oi.quantity, 1)) * 1000000.0) AS INTEGER) AS bulk_qty_micro,
            CAST(ROUND(AVG(COALESCE(oi.unit_price, 0)) * 100.0) AS INTEGER) AS unit_price_excl_tax_minor,
            CAST(ROUND(SUM(COALESCE(oi.quantity, 1) * COALESCE(oi.unit_price, 0) - COALESCE(oi.discount_amount, 0)) * 100.0) AS INTEGER) AS total_excl_tax_minor,
            CAST(ROUND(SUM(COALESCE(oi.tax_amount, 0)) * 100.0) AS INTEGER) AS item_tax_minor
         FROM order_items oi
         JOIN orders o ON o.id = oi.order_id
         WHERE {scope_sql}
           AND COALESCE(o.status, '') NOT IN ('cancelled', 'voided')
           AND COALESCE(oi.status, '') NOT IN ('cancelled', 'voided', 'refunded')
         GROUP BY oi.product_name
         HAVING SUM(COALESCE(oi.quantity, 1)) > 0
         ORDER BY bulk_qty_micro DESC, total_excl_tax_minor DESC"
    );

    let mut stmt = conn.prepare(&sold_sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(scope_params.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;

    let mut sold_items = Vec::new();
    let mut total_sold_qty_micro: i64 = 0;
    let mut total_sales_excl_tax_minor: i64 = 0;
    let mut total_tax_qty_micro: i64 = 0;
    let mut total_tax_amount_minor: i64 = 0;

    for row in rows {
        let (name, qty_micro, unit_excl_minor, tot_excl_minor, item_tax_minor) = row?;
        total_sold_qty_micro += qty_micro;
        total_sales_excl_tax_minor += tot_excl_minor;
        if item_tax_minor > 0 {
            total_tax_qty_micro += qty_micro;
        }
        total_tax_amount_minor += item_tax_minor;
        sold_items.push(ZSoldItemLine {
            product_name: name,
            bulk_qty: qty_micro as f64 / 1_000_000.0,
            unit_price_excl_tax: unit_excl_minor as f64 / 100.0,
            total_excl_tax: tot_excl_minor as f64 / 100.0,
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
        "SELECT LOWER(COALESCE(b.payment_method, 'cash')), COUNT(*), CAST(ROUND(COALESCE(SUM(b.paid_amount), 0) * 100.0) AS INTEGER)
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
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut payment_methods = Vec::new();
    let mut cash_sales_minor: i64 = 0;
    for row in pm_rows {
        let (method, count, total_minor) = row?;
        if method == "cash" {
            cash_sales_minor += total_minor;
        }
        payment_methods.push(ZPaymentMethodLine {
            label: method,
            count,
            total: total_minor as f64 / 100.0,
        });
    }

    // 4. Cash movements & refunds strictly scoped
    let mut cash_movements = Vec::new();
    let mut cash_in_minor: i64 = 0;
    let mut cash_out_minor: i64 = 0;
    let mov_sql = if let Some(sid) = shift_id.filter(|s| !s.trim().is_empty()) {
        (
            "SELECT type, CAST(ROUND(amount * 100.0) AS INTEGER), COALESCE(reason, '') FROM cash_movements WHERE shift_id = ?1 ORDER BY created_at ASC",
            vec![sid.to_string()],
        )
    } else {
        (
            "SELECT type, CAST(ROUND(amount * 100.0) AS INTEGER), COALESCE(reason, '') FROM cash_movements WHERE (created_at >= ?1 AND created_at <= ?2) ORDER BY created_at ASC",
            vec![period_start.to_string(), period_end.to_string()],
        )
    };
    let mut mov_stmt = conn.prepare(mov_sql.0)?;
    let mov_rows = mov_stmt.query_map(rusqlite::params_from_iter(mov_sql.1.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in mov_rows {
        let (kind, amount_minor, reason) = row?;
        if kind == "in" || kind == "cash_in" {
            cash_in_minor += amount_minor;
        } else if kind == "out" || kind == "cash_out" || kind == "expense" {
            cash_out_minor += amount_minor;
        }
        cash_movements.push(ZCashMovementLine {
            kind,
            amount: amount_minor as f64 / 100.0,
            reason,
        });
    }

    let cash_refunds_minor: i64 = if let Some(sid) = shift_id.filter(|s| !s.trim().is_empty()) {
        conn.query_row(
            "SELECT CAST(ROUND(COALESCE(SUM(amount), 0) * 100.0) AS INTEGER) FROM refunds WHERE shift_id = ?1 AND LOWER(method) = 'cash'",
            [sid],
            |r| r.get(0),
        )?
    } else {
        conn.query_row(
            "SELECT CAST(ROUND(COALESCE(SUM(amount), 0) * 100.0) AS INTEGER) FROM refunds WHERE (created_at >= ?1 AND created_at <= ?2) AND LOWER(method) = 'cash'",
            [period_start, period_end],
            |r| r.get(0),
        )?
    };

    let (expected_cash_minor, variance_minor, deficit_minor, surplus_minor) =
        reconcile_shift_cash_minor(
            opening_cash_minor,
            cash_sales_minor,
            cash_refunds_minor,
            cash_in_minor,
            cash_out_minor,
            actual_cash_minor,
        );

    Ok(ShiftZReportSummary {
        shift_id: shift_id.map(str::to_string),
        business_date: business_date.to_string(),
        period_start: period_start.to_string(),
        period_end: period_end.to_string(),
        total_sold_items_qty_micro: total_sold_qty_micro,
        total_sales_excl_tax_minor,
        total_tax_quantity_micro: total_tax_qty_micro,
        total_tax_amount_minor,
        expected_cash_minor,
        actual_cash_minor,
        variance_minor,
        deficit_minor,
        surplus_minor,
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
            expected_cash: s.expected_cash_minor as f64 / 100.0,
            actual_cash: s.actual_cash_minor as f64 / 100.0,
            deficit_amount: s.deficit_minor as f64 / 100.0,
            surplus_amount: s.surplus_minor as f64 / 100.0,
            total_sold_items_qty: s.total_sold_items_qty_micro as f64 / 1_000_000.0,
            total_sales_excl_tax: s.total_sales_excl_tax_minor as f64 / 100.0,
            total_tax_quantity: s.total_tax_quantity_micro as f64 / 1_000_000.0,
            total_tax_amount: s.total_tax_amount_minor as f64 / 100.0,
            sold_items: s.sold_items_breakdown.clone(),
            payment_methods: s.payment_methods_detailed.clone(),
            cash_movements: s.cash_movements_detailed.clone(),
        }
    }
}

/// Computes expected cash (minor units) for a shift from `payments` minus `payment_reversals`,
/// falling back to `bills` / `refunds` / `cash_movements` if no `payments` rows exist.
pub fn compute_shift_expected_cash_minor(conn: &Connection, shift_id: &str) -> Result<i64> {
    let payment_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM payments WHERE shift_id = ?1 AND tender_type = 'CASH'",
        [shift_id],
        |r| r.get(0),
    )?;
    if payment_count > 0 {
        let cash_paid: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_minor), 0) FROM payments WHERE shift_id = ?1 AND tender_type = 'CASH'",
            [shift_id],
            |r| r.get(0),
        )?;
        let cash_refunded: i64 = conn.query_row(
            "SELECT COALESCE(SUM(pr.amount_minor), 0)
             FROM payment_reversals pr JOIN payments p ON p.payment_id = pr.payment_id
             WHERE p.shift_id = ?1 AND pr.refund_tender = 'CASH'",
            [shift_id],
            |r| r.get(0),
        )?;
        return Ok(cash_paid - cash_refunded);
    }
    let summary = build_shift_z_report(conn, Some(shift_id), "", "", "", 0, 0)?;
    Ok(summary.expected_cash_minor)
}

/// Blind Z-report gate ("Financial Blindness"):
/// - Hides `expected_cash` / `expected_cash_minor` from non-manager/owner roles until `drawer_declarations` is submitted.
/// - Computes Over/Short server-side and exposes variance (`variance_minor`, `deficit_minor`, `surplus_minor`) ONLY to manager/owner roles.
pub fn build_blind_shift_z_report(
    conn: &Connection,
    shift_id: &str,
    role: &str,
) -> Result<serde_json::Value> {
    let decl: Option<(i64, i64, i64)> = conn
        .query_row(
            "SELECT declared_cash_minor, expected_cash_minor, variance_minor
             FROM drawer_declarations
             WHERE shift_id = ?1
             ORDER BY created_at_ms DESC, decl_id DESC
             LIMIT 1",
            [shift_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let manager_or_owner = is_manager_or_owner_role(role);
    let blind_locked = !manager_or_owner && decl.is_none();

    let (expected_minor, actual_minor, variance_minor) = match decl {
        Some((declared, expected, variance)) => (expected, declared, variance),
        None => {
            let expected = compute_shift_expected_cash_minor(conn, shift_id)?;
            (expected, 0, -expected)
        }
    };

    let deficit_minor = if variance_minor < 0 {
        -variance_minor
    } else {
        0
    };
    let surplus_minor = if variance_minor > 0 {
        variance_minor
    } else {
        0
    };

    Ok(serde_json::json!({
        "shift_id": shift_id,
        "blind_locked": blind_locked,
        "expected_cash_minor": if blind_locked { serde_json::Value::Null } else { serde_json::json!(expected_minor) },
        "expected_cash": if blind_locked { serde_json::Value::Null } else { serde_json::json!(expected_minor as f64 / 100.0) },
        "actual_cash_minor": if blind_locked { serde_json::Value::Null } else { serde_json::json!(actual_minor) },
        "actual_cash": if blind_locked { serde_json::Value::Null } else { serde_json::json!(actual_minor as f64 / 100.0) },
        "variance_minor": if manager_or_owner { serde_json::json!(variance_minor) } else { serde_json::Value::Null },
        "deficit_minor": if manager_or_owner { serde_json::json!(deficit_minor) } else { serde_json::Value::Null },
        "surplus_minor": if manager_or_owner { serde_json::json!(surplus_minor) } else { serde_json::Value::Null },
        "deficit_amount": if manager_or_owner { serde_json::json!(deficit_minor as f64 / 100.0) } else { serde_json::Value::Null },
        "surplus_amount": if manager_or_owner { serde_json::json!(surplus_minor as f64 / 100.0) } else { serde_json::Value::Null },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_blind_z_report_financial_blindness_and_variance_gating() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::schema::init_schema(&conn).unwrap();
        orderix_db::migrations::migrate_to_v6(&mut conn, None).unwrap();

        conn.execute(
            "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, created_at_ms)
             VALUES ('pay-1', 'ord-1', 'shift-blind-1', 'CASH', 25050, 1000)",
            [],
        )
        .unwrap();

        // 1. Cashier cannot read expected_cash or variance prior to blind declaration
        let before_cashier = build_blind_shift_z_report(&conn, "shift-blind-1", "CASHIER").unwrap();
        assert_eq!(before_cashier["blind_locked"], true);
        assert!(before_cashier["expected_cash"].is_null());
        assert!(before_cashier["expected_cash_minor"].is_null());
        assert!(before_cashier["variance_minor"].is_null());

        // 2. Manager CAN read expected_cash and variance even before declaration
        let before_mgr = build_blind_shift_z_report(&conn, "shift-blind-1", "MANAGER").unwrap();
        assert_eq!(before_mgr["blind_locked"], false);
        assert_eq!(before_mgr["expected_cash_minor"], 25050);
        assert_eq!(before_mgr["variance_minor"], -25050);
        assert_eq!(before_mgr["deficit_minor"], 25050);

        // 3. Cashier submits blind declaration (short by 50 minor = 0.50)
        conn.execute(
            "INSERT INTO drawer_declarations (shift_id, cashier_id, declared_cash_minor, expected_cash_minor, variance_minor, denominations_json, created_at_ms)
             VALUES ('shift-blind-1', 'cashier-1', 25000, 25050, -50, '{}', 2000)",
            [],
        )
        .unwrap();

        // 4. After declaration, cashier sees expected_cash unlocked, but variance remains hidden
        let after_cashier = build_blind_shift_z_report(&conn, "shift-blind-1", "CASHIER").unwrap();
        assert_eq!(after_cashier["blind_locked"], false);
        assert_eq!(after_cashier["expected_cash_minor"], 25050);
        assert_eq!(after_cashier["actual_cash_minor"], 25000);
        assert!(after_cashier["variance_minor"].is_null());
        assert!(after_cashier["deficit_minor"].is_null());
        assert!(after_cashier["surplus_minor"].is_null());

        // 5. Owner/Manager sees full Over/Short variance
        let after_owner = build_blind_shift_z_report(&conn, "shift-blind-1", "OWNER").unwrap();
        assert_eq!(after_owner["blind_locked"], false);
        assert_eq!(after_owner["expected_cash_minor"], 25050);
        assert_eq!(after_owner["actual_cash_minor"], 25000);
        assert_eq!(after_owner["variance_minor"], -50);
        assert_eq!(after_owner["deficit_minor"], 50);
        assert_eq!(after_owner["surplus_minor"], 0);
    }
}
