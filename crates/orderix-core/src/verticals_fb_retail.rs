use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MenuQuadrant {
    Star,
    Plowhorse,
    Puzzle,
    Dog,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuItemMetrics {
    pub item_id: String,
    pub name: String,
    pub units_sold: i64,
    pub margin_minor: i64,
    pub quadrant: MenuQuadrant,
}

/// Kasavana-Smith / BCG Menu Engineering Matrix classifier.
pub fn classify_menu_engineering(items: &[(String, String, i64, i64)]) -> Vec<MenuItemMetrics> {
    if items.is_empty() {
        return Vec::new();
    }
    let avg_units = items.iter().map(|i| i.2).sum::<i64>() / items.len() as i64;
    let avg_margin = items.iter().map(|i| i.3).sum::<i64>() / items.len() as i64;
    items
        .iter()
        .map(|(id, name, units, margin)| {
            let high_pop = *units >= avg_units;
            let high_margin = *margin >= avg_margin;
            let quadrant = match (high_pop, high_margin) {
                (true, true) => MenuQuadrant::Star,
                (true, false) => MenuQuadrant::Plowhorse,
                (false, true) => MenuQuadrant::Puzzle,
                (false, false) => MenuQuadrant::Dog,
            };
            MenuItemMetrics {
                item_id: id.clone(),
                name: name.clone(),
                units_sold: *units,
                margin_minor: *margin,
                quadrant,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreeWayMatchReq {
    pub po_id: String,
    pub item_id: String,
    pub branch_id: String,
    pub po_qty_micro: i64,
    pub grn_qty_micro: i64,
    pub bill_qty_micro: i64,
    pub po_unit_cost_minor: i64,
    pub bill_unit_cost_minor: i64,
    pub landed_cost_minor: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreeWayMatchResult {
    pub matched: bool,
    pub qty_variance_micro: i64,
    pub price_hike_bps: i64,
    pub effective_unit_cost_minor: i64,
    pub status: String,
}

/// PO -> GRN -> Vendor Bill 3-Way Match + Landed Cost Allocation + Price-Hike Detection.
pub fn execute_three_way_match(
    conn: &Connection,
    req: &ThreeWayMatchReq,
) -> Result<ThreeWayMatchResult> {
    let qty_variance_micro = req.bill_qty_micro - req.grn_qty_micro;
    let matched = req.po_qty_micro == req.grn_qty_micro
        && req.grn_qty_micro == req.bill_qty_micro
        && req.bill_unit_cost_minor <= req.po_unit_cost_minor;
    let price_hike_bps = if req.po_unit_cost_minor > 0 {
        ((req.bill_unit_cost_minor - req.po_unit_cost_minor) * 10_000) / req.po_unit_cost_minor
    } else {
        0
    };
    let units_whole = (req.grn_qty_micro / 1_000_000).max(1);
    let landed_per_unit = req.landed_cost_minor / units_whole;
    let effective_unit_cost_minor = req.bill_unit_cost_minor + landed_per_unit;
    let now_ms = chrono::Utc::now().timestamp_millis();

    if req.grn_qty_micro > 0 {
        conn.execute(
            "INSERT INTO inventory_ledger (item_id, branch_id, station_id, delta_micro, unit_cost_minor, landed_cost_minor, reason_code, source_id, created_at_ms)
             VALUES (?1, ?2, 'STORE', ?3, ?4, ?5, 'GRN', ?6, ?7)",
            rusqlite::params![
                req.item_id,
                req.branch_id,
                req.grn_qty_micro,
                req.bill_unit_cost_minor,
                req.landed_cost_minor,
                req.po_id,
                now_ms
            ],
        )?;
    }

    let status = if matched {
        "MATCHED_APPROVED"
    } else {
        "VARIANCE_HOLD"
    };
    Ok(ThreeWayMatchResult {
        matched,
        qty_variance_micro,
        price_hike_bps,
        effective_unit_cost_minor,
        status: status.to_string(),
    })
}

pub struct StationTransferReq<'a> {
    pub item_id: &'a str,
    pub branch_id: &'a str,
    pub from_station: &'a str,
    pub to_station: &'a str,
    pub qty_micro: i64,
    pub unit_cost_minor: i64,
    pub transfer_id: &'a str,
}

/// Paired inter-station material transfer (Store -> Bar / Kitchen / Shisha).
pub fn transfer_station_stock(conn: &Connection, req: &StationTransferReq<'_>) -> Result<()> {
    let item_id = req.item_id;
    let branch_id = req.branch_id;
    let from_station = req.from_station;
    let to_station = req.to_station;
    let qty_micro = req.qty_micro;
    let unit_cost_minor = req.unit_cost_minor;
    let transfer_id = req.transfer_id;
    anyhow::ensure!(qty_micro > 0, "transfer qty_micro must be > 0");
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO inventory_ledger (item_id, branch_id, station_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, 'TRANSFER_OUT', ?6, ?7),
                (?1, ?2, ?8, ?9, ?5, 'TRANSFER_IN', ?6, ?7)",
        rusqlite::params![
            item_id,
            branch_id,
            from_station,
            -qty_micro,
            unit_cost_minor,
            transfer_id,
            now_ms,
            to_station,
            qty_micro
        ],
    )?;
    Ok(())
}
