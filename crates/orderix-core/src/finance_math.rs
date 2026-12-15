use serde::{Deserialize, Serialize};

// Exact money arithmetic (Wave B-2 B7, F-1B-2).
//
// All round2 money paths are computed in integer minor units (cents) with
// i128 intermediates and ROUND_HALF_UP (half away from zero for negatives),
// eliminating IEEE-754 drift such as 1.005 -> 1.00. Inputs are converted to
// exact micro-units (1e-6) via their shortest decimal string form, so a
// caller passing 1.005 (f64) is treated as exactly 100500 micro.
// Public f64 signatures and JSON field shapes are preserved: every public
// fn still takes/returns f64, but the computation never multiplies floats.

const MICRO: i128 = 1_000_000;

/// f64 major -> exact micro (1e-6 major). Non-finite -> 0. Ties away from
/// zero. Uses the shortest round-trip decimal representation, so float
/// noise (e.g. 0.30000000000000004) collapses to the intended value.
fn to_micro(x: f64) -> i128 {
    if !x.is_finite() {
        return 0;
    }
    let s = format!("{x:.10}");
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.as_str()),
    };
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, f),
        None => (s, ""),
    };
    let int_val: i128 = int_part.parse().unwrap_or(0);
    let mut frac = String::with_capacity(10);
    frac.push_str(frac_part);
    while frac.len() < 10 {
        frac.push('0');
    }
    // Keep 6 micro digits; 7th digit >= 5 rounds the 6th up (half-up).
    let keep: i128 = frac[..6].parse().unwrap_or(0);
    let mut micro = int_val * MICRO + keep;
    if frac.as_bytes()[6] >= b'5' {
        micro += 1;
    }
    if neg {
        -micro
    } else {
        micro
    }
}

/// Integer division rounded half away from zero (denominator > 0 assumed
/// positive by callers; sign handled symmetrically).
fn div_round_half_up(num: i128, den: i128) -> i128 {
    debug_assert!(den != 0);
    let (n, d) = if den < 0 { (-num, -den) } else { (num, den) };
    let q = n / d;
    let r = n % d;
    if r.abs() * 2 >= d {
        q + n.signum()
    } else {
        q
    }
}

/// micro -> f64 major, via minor rounding (2dp) when caller wants round2.
fn micro_to_f64(micro: i128) -> f64 {
    // Exact-ish: minor (i128) -> f64 is exact for all realistic amounts.
    let minor = div_round_half_up(micro, 10_000);
    minor as f64 / 100.0
}

/// Round to 2dp, half-up, computed exactly. Non-finite -> 0.
#[inline]
pub fn round2(x: f64) -> f64 {
    micro_to_f64(to_micro(x))
}

/// Exact integer minor units for a major-unit amount (round2 semantics).
/// Used to keep the `*_minor` columns in sync with the float columns.
#[inline]
pub fn major_to_minor(x: f64) -> i64 {
    div_round_half_up(to_micro(x), 10_000) as i64
}

/// Round to 4dp (quantities/costs), half-up, computed exactly.
fn round4_from_micro(micro: i128) -> f64 {
    // micro is 1e-6; 4dp unit = 100 micro.
    let units4 = div_round_half_up(micro, 100);
    units4 as f64 / 10_000.0
}

#[inline]
pub fn compute_bom_gross_quantity(
    net_qty: f64,
    waste_pct: f64,
    portion_multiplier: f64,
    yield_portions: f64,
) -> f64 {
    let net = to_micro(net_qty).max(0);
    let waste_bps: i128 = if waste_pct.is_finite() {
        let w = (waste_pct.clamp(0.0, 99.0) * 100.0).round();
        w as i128
    } else {
        0
    };
    let mult = if portion_multiplier == 0.0 || !portion_multiplier.is_finite() {
        MICRO
    } else {
        to_micro(portion_multiplier).max(0)
    };
    let yld = if yield_portions == 0.0 || !yield_portions.is_finite() {
        MICRO
    } else {
        to_micro(yield_portions).max(100) // >= 0.0001
    };
    // gross = net * mult / (1 - waste/100) / yld   (all in micro scaling)
    //      = net * mult * 10000 / (10000 - waste_bps) / yld
    let step1 = div_round_half_up(net * mult, MICRO);
    let step2 = div_round_half_up(step1 * 10_000, 10_000 - waste_bps);
    let gross = div_round_half_up(step2 * MICRO, yld);
    round4_from_micro(gross)
}

#[inline]
pub fn compute_weighted_avg_cost(
    old_qty: f64,
    old_unit_cost: f64,
    received_qty: f64,
    received_unit_cost: f64,
) -> f64 {
    let oq = to_micro(old_qty).max(0);
    let oc = to_micro(old_unit_cost).max(0);
    let rq = to_micro(received_qty).max(0);
    let rc = to_micro(received_unit_cost).max(0);
    let total_qty = oq + rq;
    if total_qty <= 0 {
        return round2(received_unit_cost.max(0.0));
    }
    // weighted = (oq*oc + rq*rc) / total_qty, micro^2 / micro = micro
    let numer = oq * oc + rq * rc;
    let weighted = div_round_half_up(numer, total_qty);
    round4_from_micro(weighted)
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
    // line_total micro = qty_micro * price_micro / MICRO - discount_micro
    let qty = to_micro(quantity).max(0);
    let price = to_micro(unit_price).max(0);
    let disc = to_micro(discount).max(0);
    let line_total = (div_round_half_up(qty * price, MICRO) - disc).max(0);
    // rate in micro-percent (100% = 100_000_000 micro units of percent)
    let rate_micro_pct = to_micro(rate_percent).max(0);
    let to_minor = |micro: i128| div_round_half_up(micro, 10_000);
    if inclusive {
        let gross_minor = to_minor(line_total);
        // net = gross / (1 + rate/100) = gross * 100 * MICRO / (100*MICRO + rate_micro_pct)
        let net_micro = div_round_half_up(
            gross_minor * 10_000 * 100 * MICRO,
            100 * MICRO + rate_micro_pct,
        );
        let net_minor = to_minor(net_micro);
        let tax_minor = gross_minor - net_minor;
        LineTaxResult {
            net_amount: net_minor as f64 / 100.0,
            tax_amount: tax_minor as f64 / 100.0,
            gross_amount: gross_minor as f64 / 100.0,
        }
    } else {
        let net_minor = to_minor(line_total);
        // tax = net * rate/100 ; rate_micro_pct is percent*MICRO
        let tax_minor = div_round_half_up(net_minor * rate_micro_pct, 100 * MICRO);
        let gross_minor = net_minor + tax_minor;
        LineTaxResult {
            net_amount: net_minor as f64 / 100.0,
            tax_amount: tax_minor as f64 / 100.0,
            gross_amount: gross_minor as f64 / 100.0,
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
    let to_minor = |x: f64| div_round_half_up(to_micro(x), 10_000);
    let expected_minor = to_minor(opening_cash) + to_minor(cash_sales) - to_minor(cash_refunds)
        + to_minor(cash_in)
        - to_minor(cash_out);
    let actual_minor = to_minor(actual_cash);
    let diff_minor = actual_minor - expected_minor;
    // Threshold preserved: |diff| > 0.009 major. With exact cents, a 1-cent
    // diff (0.01) is the smallest deficit/surplus magnitude.
    let surplus_minor = if diff_minor >= 1 { diff_minor } else { 0 };
    ShiftCashReconciliation {
        expected_cash: expected_minor as f64 / 100.0,
        actual_cash: actual_minor as f64 / 100.0,
        variance: diff_minor as f64 / 100.0,
        deficit: if diff_minor <= -1 {
            (-diff_minor) as f64 / 100.0
        } else {
            0.0
        },
        surplus: surplus_minor as f64 / 100.0,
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
    let to_minor = |x: f64| div_round_half_up(to_micro(x).max(0), 10_000);
    let price_minor = to_minor(selling_price);
    let mat_micro = to_micro(direct_material_cost).max(0);
    let prep_micro = to_micro(prep_minutes).max(0);
    let rate_micro = to_micro(labor_rate_per_hour).max(0);
    let yld = if yield_portions == 0.0 || !yield_portions.is_finite() {
        MICRO
    } else {
        to_micro(yield_portions).max(MICRO / 10) // >= 0.1
    };
    let labor_micro = div_round_half_up(prep_micro * rate_micro, 60 * MICRO);
    // direct = (mat + labor) / yld, minor-rounded
    let direct_minor = div_round_half_up(
        div_round_half_up((mat_micro + labor_micro) * MICRO, yld),
        10_000,
    );
    let full_minor = direct_minor + to_minor(allocated_overhead);
    // pct values are 2dp percentages: pct_minor = round2(num/den*100)*100
    let pct2 = |num_minor: i128, den_minor: i128| -> f64 {
        if den_minor <= 0 {
            0.0
        } else {
            div_round_half_up(num_minor * 100 * 100, den_minor) as f64 / 100.0
        }
    };
    let net_minor = price_minor - full_minor;
    BomProfitSummary {
        direct_prep_labor_cost: div_round_half_up(labor_micro, 10_000) as f64 / 100.0,
        total_direct_cost: direct_minor as f64 / 100.0,
        fully_loaded_unit_cost: full_minor as f64 / 100.0,
        direct_food_cost_pct: pct2(direct_minor, price_minor),
        net_contribution_margin: net_minor as f64 / 100.0,
        net_contribution_margin_pct: pct2(net_minor, price_minor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round2_half_up_exact() {
        assert_eq!(round2(1.005), 1.01);
        assert_eq!(round2(2.675), 2.68);
        assert_eq!(round2(-1.005), -1.01);
        assert_eq!(round2(0.004), 0.0);
        assert_eq!(round2(1.0049), 1.0);
        assert_eq!(round2(f64::NAN), 0.0);
        assert_eq!(round2(f64::INFINITY), 0.0);
    }

    #[test]
    fn line_tax_exclusive_exact() {
        let r = compute_line_tax(3.0, 33.33, 0.0, 14.0, false);
        assert_eq!(r.net_amount, 99.99);
        assert_eq!(r.tax_amount, 14.0); // 99.99 * 0.14 = 13.9986 -> 14.00
        assert_eq!(r.gross_amount, 113.99);
    }

    #[test]
    fn line_tax_inclusive_exact() {
        let r = compute_line_tax(1.0, 114.0, 0.0, 14.0, true);
        assert_eq!(r.gross_amount, 114.0);
        assert_eq!(r.net_amount, 100.0);
        assert_eq!(r.tax_amount, 14.0);
    }

    #[test]
    fn weighted_avg_cost_exact() {
        let v = compute_weighted_avg_cost(10.0, 2.0, 10.0, 3.0);
        assert_eq!(v, 2.5);
        let v2 = compute_weighted_avg_cost(0.0, 0.0, 5.0, 1.23456);
        assert_eq!(v2, 1.2346);
    }

    #[test]
    fn bom_profit_exact() {
        let s = compute_bom_expected_profit(100.0, 30.0, 60.0, 10.0, 2.0, 5.0);
        assert_eq!(s.direct_prep_labor_cost, 10.0);
        assert_eq!(s.total_direct_cost, 20.0);
        assert_eq!(s.fully_loaded_unit_cost, 25.0);
        assert_eq!(s.direct_food_cost_pct, 20.0);
        assert_eq!(s.net_contribution_margin, 75.0);
        assert_eq!(s.net_contribution_margin_pct, 75.0);
    }

    #[test]
    fn shift_cash_exact() {
        let r = reconcile_shift_cash(100.0, 500.0, 50.0, 0.0, 25.0, 520.0);
        assert_eq!(r.expected_cash, 525.0);
        assert_eq!(r.variance, -5.0);
        assert_eq!(r.deficit, 5.0);
        assert_eq!(r.surplus, 0.0);
    }
}
