use serde::{Deserialize, Serialize};

#[inline]
pub fn round2(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    let y = ((x + f64::EPSILON) * 100.0).round() / 100.0;
    if y == -0.0 { 0.0 } else { y }
}

#[inline]
pub fn compute_bom_gross_quantity(
    net_qty: f64,
    waste_pct: f64,
    portion_multiplier: f64,
    yield_portions: f64,
) -> f64 {
    let net = if net_qty.is_finite() { net_qty } else { 0.0 };
    let waste = if waste_pct.is_finite() {
        waste_pct.clamp(0.0, 99.0)
    } else {
        0.0
    };
    let mult = if portion_multiplier == 0.0 || !portion_multiplier.is_finite() {
        1.0
    } else {
        portion_multiplier.max(0.0)
    };
    let yld = if yield_portions == 0.0 || !yield_portions.is_finite() {
        1.0
    } else {
        yield_portions.max(0.0001)
    };
    let gross = (net * mult) / (1.0 - waste / 100.0) / yld;
    (gross * 10000.0).round() / 10000.0
}

#[inline]
pub fn compute_weighted_avg_cost(
    old_qty: f64,
    old_unit_cost: f64,
    received_qty: f64,
    received_unit_cost: f64,
) -> f64 {
    let oq = old_qty.max(0.0);
    let oc = old_unit_cost.max(0.0);
    let rq = received_qty.max(0.0);
    let rc = received_unit_cost.max(0.0);
    let total_qty = oq + rq;
    if total_qty <= 0.0 || !total_qty.is_finite() {
        return round2(rc);
    }
    ((oq * oc + rq * rc) / total_qty * 10000.0).round() / 10000.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineTaxResult {
    pub net_amount: f64,
    pub tax_amount: f64,
    pub gross_amount: f64,
}

pub fn compute_line_tax(
    quantity: f64,
    unit_price: f64,
    discount: f64,
    rate_percent: f64,
    inclusive: bool,
) -> LineTaxResult {
    let line_total = (quantity.max(0.0) * unit_price.max(0.0) - discount.max(0.0)).max(0.0);
    let rate = rate_percent.max(0.0) / 100.0;
    if inclusive {
        let gross = round2(line_total);
        let net = round2(gross / (1.0 + rate));
        let tax = round2(gross - net);
        LineTaxResult {
            net_amount: net,
            tax_amount: tax,
            gross_amount: gross,
        }
    } else {
        let net = round2(line_total);
        let tax = round2(net * rate);
        let gross = round2(net + tax);
        LineTaxResult {
            net_amount: net,
            tax_amount: tax,
            gross_amount: gross,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftCashReconciliation {
    pub expected_cash: f64,
    pub actual_cash: f64,
    pub variance: f64,
    pub deficit: f64,
    pub surplus: f64,
}

pub fn reconcile_shift_cash(
    opening_cash: f64,
    cash_sales: f64,
    cash_refunds: f64,
    cash_in: f64,
    cash_out: f64,
    actual_cash: f64,
) -> ShiftCashReconciliation {
    let expected = round2(opening_cash + cash_sales - cash_refunds + cash_in - cash_out);
    let actual = round2(actual_cash);
    let diff = round2(actual - expected);
    let deficit = if diff < -0.009 {
        round2(diff.abs())
    } else {
        0.0
    };
    let surplus = if diff > 0.009 { diff } else { 0.0 };
    ShiftCashReconciliation {
        expected_cash: expected,
        actual_cash: actual,
        variance: diff,
        deficit,
        surplus,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnomalyRiskResult {
    pub severity: String,
    pub risk_points: i64,
    pub alert: bool,
}

pub fn classify_anomaly_risk(
    event_type: &str,
    amount_impact: f64,
    recent_count: i64,
) -> AnomalyRiskResult {
    let amt = amount_impact.max(0.0);
    let cnt = recent_count.max(0);
    let (base_points, mut severity) = match event_type {
        "post_print_item_removed" | "post_print_order_cancelled" | "post_checkout_void" => {
            (25_i64, "critical")
        }
        "pre_blind_shortage" => (20_i64, "high"),
        _ => (10_i64, "medium"),
    };
    let amt_bonus = if amt >= 500.0 {
        15
    } else if amt >= 100.0 {
        5
    } else {
        0
    };
    let escalated = base_points + (cnt * 5).min(30) + amt_bonus;
    if escalated >= 35 {
        severity = "critical";
    } else if escalated >= 20 && severity == "medium" {
        severity = "high";
    }
    AnomalyRiskResult {
        severity: severity.to_string(),
        risk_points: escalated,
        alert: escalated >= 20,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BomProfitSummary {
    pub direct_prep_labor_cost: f64,
    pub total_direct_cost: f64,
    pub fully_loaded_unit_cost: f64,
    pub direct_food_cost_pct: f64,
    pub net_contribution_margin: f64,
    pub net_contribution_margin_pct: f64,
}

pub fn compute_bom_expected_profit(
    selling_price: f64,
    direct_material_cost: f64,
    prep_minutes: f64,
    labor_rate_per_hour: f64,
    yield_portions: f64,
    allocated_overhead: f64,
) -> BomProfitSummary {
    let price = selling_price.max(0.0);
    let mat = direct_material_cost.max(0.0);
    let prep = prep_minutes.max(0.0);
    let rate = labor_rate_per_hour.max(0.0);
    let yld = if yield_portions == 0.0 || !yield_portions.is_finite() {
        1.0
    } else {
        yield_portions.max(0.1)
    };
    let overhead = allocated_overhead.max(0.0);
    let labor = (prep / 60.0) * rate;
    let direct_cost = round2((mat + labor) / yld);
    let full_cost = round2(direct_cost + overhead);
    let food_cost_pct = if price > 0.0 {
        round2((direct_cost / price) * 100.0)
    } else {
        0.0
    };
    let net_margin = round2(price - full_cost);
    let net_margin_pct = if price > 0.0 {
        round2((net_margin / price) * 100.0)
    } else {
        0.0
    };
    BomProfitSummary {
        direct_prep_labor_cost: round2(labor),
        total_direct_cost: direct_cost,
        fully_loaded_unit_cost: full_cost,
        direct_food_cost_pct: food_cost_pct,
        net_contribution_margin: net_margin,
        net_contribution_margin_pct: net_margin_pct,
    }
}
