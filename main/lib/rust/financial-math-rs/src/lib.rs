//! JS bindings for `financial-math.mjs`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use napi_derive::napi;

pub mod js;
pub mod port;
pub mod wire;

#[allow(unused_imports)]
use serde_json::Value;

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[allow(dead_code)]
fn run<T>(f: impl FnOnce() -> Result<T, String>) -> napi::Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result.map_err(napi::Error::from_reason),
        Err(payload) => Err(napi::Error::from_reason(format!(
            "Rust panic: {}",
            panic_message(&*payload)
        ))),
    }
}

/// `round2`.
#[napi(js_name = "round2")]
pub fn round2(value: String) -> napi::Result<String> {
    run(move || {
        let value = crate::js::from_json(&value)?;
        let out = port::round2(value)?;
        crate::js::to_json(&out)
    })
}

/// `computeBomGrossQuantity`.
#[napi(js_name = "computeBomGrossQuantity")]
pub fn compute_bom_gross_quantity(
    net_qty: String,
    waste_pct: String,
    portion_multiplier: String,
    yield_portions: String,
) -> napi::Result<String> {
    run(move || {
        let net_qty = crate::js::from_json(&net_qty)?;
        let waste_pct = crate::js::from_json(&waste_pct)?;
        let portion_multiplier = crate::js::from_json(&portion_multiplier)?;
        let yield_portions = crate::js::from_json(&yield_portions)?;
        let out = port::compute_bom_gross_quantity(
            net_qty,
            waste_pct,
            portion_multiplier,
            yield_portions,
        )?;
        crate::js::to_json(&out)
    })
}

/// `computeWeightedAvgCost`.
#[napi(js_name = "computeWeightedAvgCost")]
pub fn compute_weighted_avg_cost(
    old_qty: String,
    old_unit_cost: String,
    received_qty: String,
    received_unit_cost: String,
) -> napi::Result<String> {
    run(move || {
        let old_qty = crate::js::from_json(&old_qty)?;
        let old_unit_cost = crate::js::from_json(&old_unit_cost)?;
        let received_qty = crate::js::from_json(&received_qty)?;
        let received_unit_cost = crate::js::from_json(&received_unit_cost)?;
        let out = port::compute_weighted_avg_cost(
            old_qty,
            old_unit_cost,
            received_qty,
            received_unit_cost,
        )?;
        crate::js::to_json(&out)
    })
}

/// `computeLineTax`.
#[napi(js_name = "computeLineTax")]
pub fn compute_line_tax(
    quantity: String,
    unit_price: String,
    discount: String,
    rate_percent: String,
    inclusive: String,
) -> napi::Result<String> {
    run(move || {
        let quantity = crate::js::from_json(&quantity)?;
        let unit_price = crate::js::from_json(&unit_price)?;
        let discount = crate::js::from_json(&discount)?;
        let rate_percent = crate::js::from_json(&rate_percent)?;
        let inclusive = crate::js::from_json(&inclusive)?;
        let out = port::compute_line_tax(quantity, unit_price, discount, rate_percent, inclusive)?;
        crate::js::to_json(&out)
    })
}

/// `reconcileShiftCash`.
#[napi(js_name = "reconcileShiftCash")]
pub fn reconcile_shift_cash(
    opening_cash: String,
    cash_sales: String,
    cash_refunds: String,
    cash_in: String,
    cash_out: String,
    actual_cash: String,
) -> napi::Result<String> {
    run(move || {
        let opening_cash = crate::js::from_json(&opening_cash)?;
        let cash_sales = crate::js::from_json(&cash_sales)?;
        let cash_refunds = crate::js::from_json(&cash_refunds)?;
        let cash_in = crate::js::from_json(&cash_in)?;
        let cash_out = crate::js::from_json(&cash_out)?;
        let actual_cash = crate::js::from_json(&actual_cash)?;
        let out = port::reconcile_shift_cash(
            opening_cash,
            cash_sales,
            cash_refunds,
            cash_in,
            cash_out,
            actual_cash,
        )?;
        crate::js::to_json(&out)
    })
}

/// `classifyAnomalyRisk`.
#[napi(js_name = "classifyAnomalyRisk")]
pub fn classify_anomaly_risk(
    event_type: String,
    amount_impact: String,
    recent_count: String,
) -> napi::Result<String> {
    run(move || {
        let event_type = crate::js::from_json(&event_type)?;
        let amount_impact = crate::js::from_json(&amount_impact)?;
        let recent_count = crate::js::from_json(&recent_count)?;
        let out = port::classify_anomaly_risk(event_type, amount_impact, recent_count)?;
        crate::js::to_json(&out)
    })
}

/// `computeBomExpectedProfit`.
#[napi(js_name = "computeBomExpectedProfit")]
pub fn compute_bom_expected_profit(
    selling_price: String,
    direct_material_cost: String,
    prep_minutes: String,
    labor_rate_per_hour: String,
    yield_portions: String,
    allocated_overhead: String,
) -> napi::Result<String> {
    run(move || {
        let selling_price = crate::js::from_json(&selling_price)?;
        let direct_material_cost = crate::js::from_json(&direct_material_cost)?;
        let prep_minutes = crate::js::from_json(&prep_minutes)?;
        let labor_rate_per_hour = crate::js::from_json(&labor_rate_per_hour)?;
        let yield_portions = crate::js::from_json(&yield_portions)?;
        let allocated_overhead = crate::js::from_json(&allocated_overhead)?;
        let out = port::compute_bom_expected_profit(
            selling_price,
            direct_material_cost,
            prep_minutes,
            labor_rate_per_hour,
            yield_portions,
            allocated_overhead,
        )?;
        crate::js::to_json(&out)
    })
}

// ---- the binary wire ------------------------------------------------------------------------

type WireBuffers = (
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint32Array,
);

thread_local! {
    static WIRE: std::cell::RefCell<Option<WireBuffers>> = const { std::cell::RefCell::new(None) };
    static PENDING: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Registers the argument, result and argument-length buffers `index.cjs` uses.
#[napi(js_name = "rustAnythingWireInit")]
pub fn rust_anything_wire_init(
    input: napi::bindgen_prelude::Uint8Array,
    output: napi::bindgen_prelude::Uint8Array,
    len: napi::bindgen_prelude::Uint32Array,
) {
    WIRE.with(|w| *w.borrow_mut() = Some((input, output, len)));
}

/// Copies a result that did not fit into the (now larger) result buffer.
#[napi(js_name = "rustAnythingWireFlush")]
pub fn rust_anything_wire_flush() -> f64 {
    let bytes = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    WIRE.with(|w| {
        let mut w = w.borrow_mut();
        let Some((_, output, _)) = w.as_mut() else {
            return -1.0;
        };
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = bytes.len().min(out.len());
        out[..n].copy_from_slice(&bytes[..n]);
        n as f64
    })
}

/// Reads the argument bytes (`wLen[0]` of them), runs `f`, and writes its result; a negative
/// return is the size of a result that did not fit, kept for `rustAnythingWireFlush`.
fn wire_io(
    f: impl FnOnce(&mut wire::Reader, &mut wire::Writer) -> Result<(), String>,
) -> napi::Result<f64> {
    WIRE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some((input, output, len)) = guard.as_mut() else {
            return Err(napi::Error::from_reason(
                "rust-anything: the wire buffers are not registered",
            ));
        };
        let len = (len.first().copied().unwrap_or(0) as usize).min(input.len());
        let mut w = wire::Writer(SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut())));
        w.0.clear();
        let result = run(|| f(&mut wire::Reader::new(&input[..len]), &mut w));
        let keep = |w: wire::Writer| SCRATCH.with(|s| *s.borrow_mut() = w.0);
        match result {
            // A result of another shape than the TS type: JS runs the call through JSON.
            Err(e) if e.reason.starts_with(wire::MISMATCH) => {
                keep(w);
                return Ok(f64::NAN);
            }
            Err(e) => {
                keep(w);
                let mut m = wire::Writer::default();
                m.string16(&e.reason);
                // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
                let out = unsafe { output.as_mut() };
                if m.0.len() > out.len() {
                    return Err(e);
                }
                out[..m.0.len()].copy_from_slice(&m.0);
                return Ok(f64::INFINITY);
            }
            Ok(()) => {}
        }
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = w.0.len();
        if n > out.len() {
            PENDING.with(|p| *p.borrow_mut() = w.0);
            return Ok(-(n as f64));
        }
        out[..n].copy_from_slice(&w.0);
        keep(w);
        Ok(n as f64)
    })
}

static S_ROUND2_0: wire::Schema = wire::Schema::Dyn;
static S_ROUND2_OUT: wire::Schema = wire::Schema::Dyn;

/// `round2` over the binary wire.
#[napi(js_name = "round2Wire")]
pub fn round2_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let value: serde_json::Value = wire::read_value(r, &S_ROUND2_0)?;
        let out = &port::round2(value)?;
        wire::write_value(w, out, &S_ROUND2_OUT)?;
        Ok(())
    })
}

static S_COMPUTE_BOM_GROSS_QUANTITY_0: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_GROSS_QUANTITY_1: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_GROSS_QUANTITY_2: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_GROSS_QUANTITY_3: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_GROSS_QUANTITY_OUT: wire::Schema = wire::Schema::Dyn;

/// `computeBomGrossQuantity` over the binary wire.
#[napi(js_name = "computeBomGrossQuantityWire")]
pub fn compute_bom_gross_quantity_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let net_qty: serde_json::Value = wire::read_value(r, &S_COMPUTE_BOM_GROSS_QUANTITY_0)?;
        let waste_pct: serde_json::Value = wire::read_value(r, &S_COMPUTE_BOM_GROSS_QUANTITY_1)?;
        let portion_multiplier: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_GROSS_QUANTITY_2)?;
        let yield_portions: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_GROSS_QUANTITY_3)?;
        let out = &port::compute_bom_gross_quantity(
            net_qty,
            waste_pct,
            portion_multiplier,
            yield_portions,
        )?;
        wire::write_value(w, out, &S_COMPUTE_BOM_GROSS_QUANTITY_OUT)?;
        Ok(())
    })
}

static S_COMPUTE_WEIGHTED_AVG_COST_0: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_WEIGHTED_AVG_COST_1: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_WEIGHTED_AVG_COST_2: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_WEIGHTED_AVG_COST_3: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_WEIGHTED_AVG_COST_OUT: wire::Schema = wire::Schema::Dyn;

/// `computeWeightedAvgCost` over the binary wire.
#[napi(js_name = "computeWeightedAvgCostWire")]
pub fn compute_weighted_avg_cost_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let old_qty: serde_json::Value = wire::read_value(r, &S_COMPUTE_WEIGHTED_AVG_COST_0)?;
        let old_unit_cost: serde_json::Value = wire::read_value(r, &S_COMPUTE_WEIGHTED_AVG_COST_1)?;
        let received_qty: serde_json::Value = wire::read_value(r, &S_COMPUTE_WEIGHTED_AVG_COST_2)?;
        let received_unit_cost: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_WEIGHTED_AVG_COST_3)?;
        let out = &port::compute_weighted_avg_cost(
            old_qty,
            old_unit_cost,
            received_qty,
            received_unit_cost,
        )?;
        wire::write_value(w, out, &S_COMPUTE_WEIGHTED_AVG_COST_OUT)?;
        Ok(())
    })
}

static S_COMPUTE_LINE_TAX_0: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_LINE_TAX_1: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_LINE_TAX_2: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_LINE_TAX_3: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_LINE_TAX_4: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_LINE_TAX_OUT: wire::Schema = wire::Schema::Dyn;

/// `computeLineTax` over the binary wire.
#[napi(js_name = "computeLineTaxWire")]
pub fn compute_line_tax_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let quantity: serde_json::Value = wire::read_value(r, &S_COMPUTE_LINE_TAX_0)?;
        let unit_price: serde_json::Value = wire::read_value(r, &S_COMPUTE_LINE_TAX_1)?;
        let discount: serde_json::Value = wire::read_value(r, &S_COMPUTE_LINE_TAX_2)?;
        let rate_percent: serde_json::Value = wire::read_value(r, &S_COMPUTE_LINE_TAX_3)?;
        let inclusive: serde_json::Value = wire::read_value(r, &S_COMPUTE_LINE_TAX_4)?;
        let out = &port::compute_line_tax(quantity, unit_price, discount, rate_percent, inclusive)?;
        wire::write_value(w, out, &S_COMPUTE_LINE_TAX_OUT)?;
        Ok(())
    })
}

static S_RECONCILE_SHIFT_CASH_0: wire::Schema = wire::Schema::Dyn;
static S_RECONCILE_SHIFT_CASH_1: wire::Schema = wire::Schema::Dyn;
static S_RECONCILE_SHIFT_CASH_2: wire::Schema = wire::Schema::Dyn;
static S_RECONCILE_SHIFT_CASH_3: wire::Schema = wire::Schema::Dyn;
static S_RECONCILE_SHIFT_CASH_4: wire::Schema = wire::Schema::Dyn;
static S_RECONCILE_SHIFT_CASH_5: wire::Schema = wire::Schema::Dyn;
static S_RECONCILE_SHIFT_CASH_OUT: wire::Schema = wire::Schema::Dyn;

/// `reconcileShiftCash` over the binary wire.
#[napi(js_name = "reconcileShiftCashWire")]
pub fn reconcile_shift_cash_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let opening_cash: serde_json::Value = wire::read_value(r, &S_RECONCILE_SHIFT_CASH_0)?;
        let cash_sales: serde_json::Value = wire::read_value(r, &S_RECONCILE_SHIFT_CASH_1)?;
        let cash_refunds: serde_json::Value = wire::read_value(r, &S_RECONCILE_SHIFT_CASH_2)?;
        let cash_in: serde_json::Value = wire::read_value(r, &S_RECONCILE_SHIFT_CASH_3)?;
        let cash_out: serde_json::Value = wire::read_value(r, &S_RECONCILE_SHIFT_CASH_4)?;
        let actual_cash: serde_json::Value = wire::read_value(r, &S_RECONCILE_SHIFT_CASH_5)?;
        let out = &port::reconcile_shift_cash(
            opening_cash,
            cash_sales,
            cash_refunds,
            cash_in,
            cash_out,
            actual_cash,
        )?;
        wire::write_value(w, out, &S_RECONCILE_SHIFT_CASH_OUT)?;
        Ok(())
    })
}

static S_CLASSIFY_ANOMALY_RISK_0: wire::Schema = wire::Schema::Dyn;
static S_CLASSIFY_ANOMALY_RISK_1: wire::Schema = wire::Schema::Dyn;
static S_CLASSIFY_ANOMALY_RISK_2: wire::Schema = wire::Schema::Dyn;
static S_CLASSIFY_ANOMALY_RISK_OUT: wire::Schema = wire::Schema::Dyn;

/// `classifyAnomalyRisk` over the binary wire.
#[napi(js_name = "classifyAnomalyRiskWire")]
pub fn classify_anomaly_risk_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let event_type: serde_json::Value = wire::read_value(r, &S_CLASSIFY_ANOMALY_RISK_0)?;
        let amount_impact: serde_json::Value = wire::read_value(r, &S_CLASSIFY_ANOMALY_RISK_1)?;
        let recent_count: serde_json::Value = wire::read_value(r, &S_CLASSIFY_ANOMALY_RISK_2)?;
        let out = &port::classify_anomaly_risk(event_type, amount_impact, recent_count)?;
        wire::write_value(w, out, &S_CLASSIFY_ANOMALY_RISK_OUT)?;
        Ok(())
    })
}

static S_COMPUTE_BOM_EXPECTED_PROFIT_0: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_EXPECTED_PROFIT_1: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_EXPECTED_PROFIT_2: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_EXPECTED_PROFIT_3: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_EXPECTED_PROFIT_4: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_EXPECTED_PROFIT_5: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BOM_EXPECTED_PROFIT_OUT: wire::Schema = wire::Schema::Dyn;

/// `computeBomExpectedProfit` over the binary wire.
#[napi(js_name = "computeBomExpectedProfitWire")]
pub fn compute_bom_expected_profit_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let selling_price: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_EXPECTED_PROFIT_0)?;
        let direct_material_cost: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_EXPECTED_PROFIT_1)?;
        let prep_minutes: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_EXPECTED_PROFIT_2)?;
        let labor_rate_per_hour: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_EXPECTED_PROFIT_3)?;
        let yield_portions: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_EXPECTED_PROFIT_4)?;
        let allocated_overhead: serde_json::Value =
            wire::read_value(r, &S_COMPUTE_BOM_EXPECTED_PROFIT_5)?;
        let out = &port::compute_bom_expected_profit(
            selling_price,
            direct_material_cost,
            prep_minutes,
            labor_rate_per_hour,
            yield_portions,
            allocated_overhead,
        )?;
        wire::write_value(w, out, &S_COMPUTE_BOM_EXPECTED_PROFIT_OUT)?;
        Ok(())
    })
}
