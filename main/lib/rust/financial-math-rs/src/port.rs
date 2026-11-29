//! Verified Rust port of `financial-math.mjs`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

fn js_to_f64(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        Value::Bool(true) => 1.0,
        Value::Bool(false) => 0.0,
        _ => 0.0,
    }
}

fn js_to_f64_opt(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn js_round2_raw(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    let y = ((x + f64::EPSILON) * 100.0).round() / 100.0;
    if y == -0.0 { 0.0 } else { y }
}

fn f64_to_json_num(x: f64) -> Value {
    let clean = if x == -0.0 { 0.0 } else { x };
    if clean.fract() == 0.0 && clean.abs() < (i64::MAX as f64) {
        Value::Number(serde_json::Number::from(clean as i64))
    } else {
        serde_json::Number::from_f64(clean)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

/// Port of `round2` (`financial-math.mjs:6`).
pub fn round2(value: Value) -> Result<Value, String> {
    let Some(x) = js_to_f64_opt(&value) else {
        return Ok(Value::Number(0.into()));
    };
    let y = ((x + f64::EPSILON) * 100.0).round() / 100.0;
    Ok(crate::js::number(y))
}

/// Port of `computeBomGrossQuantity` (`financial-math.mjs:11`).
pub fn compute_bom_gross_quantity(
    net_qty: Value,
    waste_pct: Value,
    portion_multiplier: Value,
    yield_portions: Value,
) -> Result<Value, String> {
    let net_raw = js_to_f64(&net_qty);
    let net = if net_raw.is_finite() { net_raw } else { 0.0 };
    let waste_raw = js_to_f64(&waste_pct);
    let waste = if waste_raw.is_finite() {
        waste_raw.clamp(0.0, 99.0)
    } else {
        0.0
    };
    let mult_raw = js_to_f64(&portion_multiplier);
    let mult = if mult_raw == 0.0 || !mult_raw.is_finite() {
        1.0
    } else {
        mult_raw.max(0.0)
    };
    let yld_raw = js_to_f64(&yield_portions);
    let yld = if yld_raw == 0.0 || !yld_raw.is_finite() {
        1.0
    } else {
        yld_raw.max(0.0001)
    };
    let gross = (net * mult) / (1.0 - waste / 100.0) / yld;
    let rounded = (gross * 10000.0).round() / 10000.0;
    Ok(f64_to_json_num(rounded))
}

/// Port of `computeWeightedAvgCost` (`financial-math.mjs:20`).
pub fn compute_weighted_avg_cost(
    old_qty: Value,
    old_unit_cost: Value,
    received_qty: Value,
    received_unit_cost: Value,
) -> Result<Value, String> {
    let oq = js_to_f64(&old_qty).max(0.0);
    let oc = js_to_f64(&old_unit_cost).max(0.0);
    let rq = js_to_f64(&received_qty).max(0.0);
    let rc = js_to_f64(&received_unit_cost).max(0.0);
    let total_qty = oq + rq;
    if total_qty <= 0.0 || !total_qty.is_finite() {
        return Ok(f64_to_json_num(js_round2_raw(rc)));
    }
    let avg = ((oq * oc + rq * rc) / total_qty * 10000.0).round() / 10000.0;
    Ok(f64_to_json_num(avg))
}

/// Port of `computeLineTax` (`financial-math.mjs:30`).
pub fn compute_line_tax(
    quantity: Value,
    unit_price: Value,
    discount: Value,
    rate_percent: Value,
    inclusive: Value,
) -> Result<Value, String> {
    let qty = js_to_f64(&quantity).max(0.0);
    let price = js_to_f64(&unit_price).max(0.0);
    let disc = js_to_f64(&discount).max(0.0);
    let rate = js_to_f64(&rate_percent).max(0.0) / 100.0;
    let is_inc = match &inclusive {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !s.is_empty(),
        _ => false,
    };
    let line_total = (qty * price - disc).max(0.0);
    let (net_amount, tax_amount, gross_amount) = if is_inc {
        let gross = js_round2_raw(line_total);
        let net = js_round2_raw(gross / (1.0 + rate));
        let tax = js_round2_raw(gross - net);
        (net, tax, gross)
    } else {
        let net = js_round2_raw(line_total);
        let tax = js_round2_raw(net * rate);
        let gross = js_round2_raw(net + tax);
        (net, tax, gross)
    };
    let out = json!({
        "net_amount": f64_to_json_num(net_amount),
        "tax_amount": f64_to_json_num(tax_amount),
        "gross_amount": f64_to_json_num(gross_amount),
    });
    Ok(Value::String(out.to_string()))
}

/// Port of `reconcileShiftCash` (`financial-math.mjs:51`).
pub fn reconcile_shift_cash(
    opening_cash: Value,
    cash_sales: Value,
    cash_refunds: Value,
    cash_in: Value,
    cash_out: Value,
    actual_cash: Value,
) -> Result<Value, String> {
    let expected = js_round2_raw(
        js_to_f64(&opening_cash) + js_to_f64(&cash_sales) - js_to_f64(&cash_refunds)
            + js_to_f64(&cash_in)
            - js_to_f64(&cash_out),
    );
    let actual = js_round2_raw(js_to_f64(&actual_cash));
    let diff = js_round2_raw(actual - expected);
    let deficit = if diff < -0.009 {
        js_round2_raw(diff.abs())
    } else {
        0.0
    };
    let surplus = if diff > 0.009 { diff } else { 0.0 };
    let out = json!({
        "expected_cash": f64_to_json_num(expected),
        "actual_cash": f64_to_json_num(actual),
        "variance": f64_to_json_num(diff),
        "deficit": f64_to_json_num(deficit),
        "surplus": f64_to_json_num(surplus),
    });
    Ok(Value::String(out.to_string()))
}

/// Port of `classifyAnomalyRisk` (`financial-math.mjs:66`).
pub fn classify_anomaly_risk(
    event_type: Value,
    amount_impact: Value,
    recent_count: Value,
) -> Result<Value, String> {
    let evt = event_type.as_str().unwrap_or("");
    let amt = js_to_f64(&amount_impact).max(0.0);
    let cnt = (js_to_f64(&recent_count).max(0.0)) as i64;
    let (base_points, mut severity) = match evt {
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
    let out = json!({
        "severity": severity,
        "risk_points": escalated,
        "alert": escalated >= 20,
    });
    Ok(Value::String(out.to_string()))
}

/// Port of `computeBomExpectedProfit` (`financial-math.mjs:84`).
pub fn compute_bom_expected_profit(
    selling_price: Value,
    direct_material_cost: Value,
    prep_minutes: Value,
    labor_rate_per_hour: Value,
    yield_portions: Value,
    allocated_overhead: Value,
) -> Result<Value, String> {
    let price = js_to_f64(&selling_price).max(0.0);
    let mat = js_to_f64(&direct_material_cost).max(0.0);
    let prep = js_to_f64(&prep_minutes).max(0.0);
    let rate = js_to_f64(&labor_rate_per_hour).max(0.0);
    let yld_raw = js_to_f64(&yield_portions);
    let yld = if yld_raw == 0.0 || !yld_raw.is_finite() {
        1.0
    } else {
        yld_raw.max(0.1)
    };
    let overhead = js_to_f64(&allocated_overhead).max(0.0);
    let labor = (prep / 60.0) * rate;
    let direct_cost = js_round2_raw((mat + labor) / yld);
    let full_cost = js_round2_raw(direct_cost + overhead);
    let food_cost_pct = if price > 0.0 {
        js_round2_raw((direct_cost / price) * 100.0)
    } else {
        0.0
    };
    let net_margin = js_round2_raw(price - full_cost);
    let net_margin_pct = if price > 0.0 {
        js_round2_raw((net_margin / price) * 100.0)
    } else {
        0.0
    };
    let out = json!({
        "direct_prep_labor_cost": f64_to_json_num(js_round2_raw(labor)),
        "total_direct_cost": f64_to_json_num(direct_cost),
        "fully_loaded_unit_cost": f64_to_json_num(full_cost),
        "direct_food_cost_pct": f64_to_json_num(food_cost_pct),
        "net_contribution_margin": f64_to_json_num(net_margin),
        "net_contribution_margin_pct": f64_to_json_num(net_margin_pct),
    });
    Ok(Value::String(out.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bom_and_reconciliation() {
        let g = compute_bom_gross_quantity(json!(80), json!(20), json!(1), json!(1)).unwrap();
        assert_eq!(g, json!(100));
        let avg =
            compute_weighted_avg_cost(json!(1000), json!(0.15), json!(1000), json!(0.25)).unwrap();
        assert_eq!(avg, json!(0.2));
        let rec = reconcile_shift_cash(
            json!(500),
            json!(1200),
            json!(100),
            json!(50),
            json!(150),
            json!(1480),
        )
        .unwrap();
        assert!(rec.as_str().unwrap().contains("\"deficit\":20"));
    }
}
