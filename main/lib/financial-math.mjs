/**
 * OrderiX Pure Financial, BOM, Tax, Z-Report & Anomaly Math Baseline
 * Used for rust-anything shadow verification against Rust Core.
 */

export function round2(value) {
  if (typeof value !== 'number' || !Number.isFinite(value)) return 0;
  return Math.round((value + Number.EPSILON) * 100) / 100;
}

export function computeBomGrossQuantity(netQty, wastePct, portionMultiplier, yieldPortions) {
  const net = Number(netQty) || 0;
  const waste = Math.min(99, Math.max(0, Number(wastePct) || 0));
  const mult = Math.max(0, Number(portionMultiplier) || 1);
  const yld = Math.max(0.0001, Number(yieldPortions) || 1);
  const gross = (net * mult) / (1 - waste / 100) / yld;
  return Math.round(gross * 10000) / 10000;
}

export function computeWeightedAvgCost(oldQty, oldUnitCost, receivedQty, receivedUnitCost) {
  const oq = Math.max(0, Number(oldQty) || 0);
  const oc = Math.max(0, Number(oldUnitCost) || 0);
  const rq = Math.max(0, Number(receivedQty) || 0);
  const rc = Math.max(0, Number(receivedUnitCost) || 0);
  const totalQty = oq + rq;
  if (totalQty <= 0) return round2(rc);
  return Math.round(((oq * oc + rq * rc) / totalQty) * 10000) / 10000;
}

export function computeLineTax(quantity, unitPrice, discount, ratePercent, inclusive) {
  const qty = Math.max(0, Number(quantity) || 0);
  const price = Math.max(0, Number(unitPrice) || 0);
  const disc = Math.max(0, Number(discount) || 0);
  const rate = Math.max(0, Number(ratePercent) || 0) / 100;
  const lineTotal = Math.max(0, qty * price - disc);
  let netAmount = 0;
  let taxAmount = 0;
  let grossAmount = 0;
  if (inclusive) {
    grossAmount = round2(lineTotal);
    netAmount = round2(grossAmount / (1 + rate));
    taxAmount = round2(grossAmount - netAmount);
  } else {
    netAmount = round2(lineTotal);
    taxAmount = round2(netAmount * rate);
    grossAmount = round2(netAmount + taxAmount);
  }
  return JSON.stringify({ net_amount: netAmount, tax_amount: taxAmount, gross_amount: grossAmount });
}

export function reconcileShiftCash(openingCash, cashSales, cashRefunds, cashIn, cashOut, actualCash) {
  const expected = round2(
    (Number(openingCash) || 0) +
    (Number(cashSales) || 0) -
    (Number(cashRefunds) || 0) +
    (Number(cashIn) || 0) -
    (Number(cashOut) || 0)
  );
  const actual = round2(Number(actualCash) || 0);
  const diff = round2(actual - expected);
  const deficit = diff < -0.009 ? round2(Math.abs(diff)) : 0;
  const surplus = diff > 0.009 ? diff : 0;
  return JSON.stringify({ expected_cash: expected, actual_cash: actual, variance: diff, deficit, surplus });
}

export function classifyAnomalyRisk(eventType, amountImpact, recentCount) {
  const amt = Math.max(0, Number(amountImpact) || 0);
  const cnt = Math.max(0, Number(recentCount) || 0);
  let basePoints = 10;
  let severity = 'medium';
  if (eventType === 'post_print_item_removed' || eventType === 'post_print_order_cancelled' || eventType === 'post_checkout_void') {
    basePoints = 25;
    severity = 'critical';
  } else if (eventType === 'pre_blind_shortage') {
    basePoints = 20;
    severity = 'high';
  }
  const escalatedPoints = basePoints + Math.min(30, cnt * 5) + (amt >= 500 ? 15 : amt >= 100 ? 5 : 0);
  if (escalatedPoints >= 35) severity = 'critical';
  else if (escalatedPoints >= 20 && severity === 'medium') severity = 'high';
  return JSON.stringify({ severity, risk_points: escalatedPoints, alert: escalatedPoints >= 20 });
}

export function computeBomExpectedProfit(sellingPrice, directMaterialCost, prepMinutes, laborRatePerHour, yieldPortions, allocatedOverhead) {
  const price = Math.max(0, Number(sellingPrice) || 0);
  const mat = Math.max(0, Number(directMaterialCost) || 0);
  const prep = Math.max(0, Number(prepMinutes) || 0);
  const rate = Math.max(0, Number(laborRatePerHour) || 0);
  const yld = Math.max(0.1, Number(yieldPortions) || 1);
  const overhead = Math.max(0, Number(allocatedOverhead) || 0);
  const labor = (prep / 60) * rate;
  const directCost = round2((mat + labor) / yld);
  const fullCost = round2(directCost + overhead);
  const foodCostPct = price > 0 ? round2((directCost / price) * 100) : 0;
  const netMargin = round2(price - fullCost);
  const netMarginPct = price > 0 ? round2((netMargin / price) * 100) : 0;
  return JSON.stringify({
    direct_prep_labor_cost: round2(labor),
    total_direct_cost: directCost,
    fully_loaded_unit_cost: fullCost,
    direct_food_cost_pct: foodCostPct,
    net_contribution_margin: netMargin,
    net_contribution_margin_pct: netMarginPct,
  });
}
