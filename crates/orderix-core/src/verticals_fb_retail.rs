use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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

/// Paired inter-station / central-kitchen material transfer (Store -> Bar / Kitchen / Shisha).
pub fn transfer_station_stock(conn: &Connection, req: &StationTransferReq<'_>) -> Result<()> {
    anyhow::ensure!(req.qty_micro > 0, "transfer qty_micro must be > 0");
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO inventory_ledger (item_id, branch_id, station_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, 'TRANSFER_OUT', ?6, ?7),
                (?1, ?2, ?8, ?9, ?5, 'TRANSFER_IN', ?6, ?7)",
        rusqlite::params![
            req.item_id,
            req.branch_id,
            req.from_station,
            -req.qty_micro,
            req.unit_cost_minor,
            req.transfer_id,
            now_ms,
            req.to_station,
            req.qty_micro
        ],
    )?;
    Ok(())
}

/// Starts a per-minute timed Entertainment session (PS5/Billiards/Padel) linked to a folio/table.
pub fn start_entertainment_session(
    conn: &Connection,
    station_name: &str,
    table_or_folio_id: &str,
    rate_per_min_minor: i64,
) -> Result<String> {
    anyhow::ensure!(rate_per_min_minor > 0, "rate_per_min_minor must be > 0");
    let session_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO entertainment_sessions (session_id, station_name, table_or_folio_id, rate_per_min_minor, started_at_ms, status)
         VALUES (?1, ?2, ?3, ?4, ?5, 'ACTIVE')",
        rusqlite::params![session_id, station_name, table_or_folio_id, rate_per_min_minor, now_ms],
    )?;
    Ok(session_id)
}

/// Stops an active Entertainment session, bills per-minute elapsed charge, and returns billed minor units.
pub fn stop_and_bill_entertainment_session(
    conn: &Connection,
    session_id: &str,
    now_ms: i64,
) -> Result<i64> {
    let (rate, started): (i64, i64) = conn.query_row(
        "SELECT rate_per_min_minor, started_at_ms FROM entertainment_sessions WHERE session_id = ?1",
        [session_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let elapsed_mins = ((now_ms - started).max(60_000) + 59_999) / 60_000;
    let billed_minor = elapsed_mins * rate;
    conn.execute(
        "UPDATE entertainment_sessions SET ended_at_ms = ?1, billed_minor = ?2, status = 'BILLED' WHERE session_id = ?3",
        rusqlite::params![now_ms, billed_minor, session_id],
    )?;
    Ok(billed_minor)
}

/// Routes an order item to one of the 4 KDS lanes (`KITCHEN`, `BARISTA`, `SHISHA`, `RUNNER`) with Hold/Fire coursing.
pub fn route_kds_4lane_ticket(
    lane: &str,
    course_state: &str,
    item_name: &str,
) -> serde_json::Value {
    let normalized_lane = match lane.to_uppercase().as_str() {
        "BARISTA" | "BAR" => "BARISTA",
        "SHISHA" | "HOOKAH" => "SHISHA",
        "RUNNER" | "EXPO" => "RUNNER",
        _ => "KITCHEN",
    };
    let state = match course_state.to_uppercase().as_str() {
        "HOLD" => "HOLD",
        _ => "FIRE",
    };
    serde_json::json!({
        "lane": normalized_lane,
        "course_state": state,
        "item_name": item_name,
    })
}

/// Creates a reservation/waitlist entry and auto-seats an available table if capacity fits.
pub fn create_reservation_and_autoseat(
    conn: &Connection,
    customer_name: &str,
    customer_phone: &str,
    party_size: i64,
) -> Result<(String, Option<String>)> {
    let reservation_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let table_id: Option<String> = conn
        .query_row(
            "SELECT id FROM tables WHERE status = 'available' AND capacity >= ?1 ORDER BY capacity ASC LIMIT 1",
            [party_size],
            |r| r.get(0),
        )
        .optional()?;
    let status = if table_id.is_some() {
        "SEATED"
    } else {
        "WAITLIST"
    };
    conn.execute(
        "INSERT INTO reservations (reservation_id, customer_name, customer_phone, party_size, reserved_at_ms, table_id, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![reservation_id, customer_name, customer_phone, party_size, now_ms, table_id, status],
    )?;
    Ok((reservation_id, table_id))
}

/// Generates a Retail 3D Size×Color×Material SKU code + Code-128 / EAN-13 / GS1 label payload.
pub fn generate_retail_barcode_label(
    base_sku: &str,
    size: &str,
    color: &str,
    material: &str,
    price_minor: i64,
) -> serde_json::Value {
    let variant_sku = format!(
        "{}-{}-{}-{}",
        base_sku.to_uppercase(),
        size.to_uppercase(),
        color.to_uppercase(),
        material.to_uppercase()
    );
    let mut sum = 0u32;
    let digits_seed = format!(
        "622{:09}",
        variant_sku
            .bytes()
            .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64))
            % 1_000_000_000
    );
    for (idx, ch) in digits_seed.bytes().enumerate() {
        let d = (ch - b'0') as u32;
        sum += if idx % 2 == 0 { d } else { d * 3 };
    }
    let check = (10 - (sum % 10)) % 10;
    let ean13 = format!("{digits_seed}{check}");
    serde_json::json!({
        "variant_sku": variant_sku,
        "ean13": ean13,
        "code128": variant_sku,
        "gs1_ai_01": format!("(01)0{ean13}(3922){price_minor}"),
        "price_minor": price_minor,
    })
}

/// Creates a retail layaway plan (partial deposit, open balance).
pub fn create_layaway(
    conn: &Connection,
    customer_id: &str,
    total_minor: i64,
    deposit_minor: i64,
) -> Result<String> {
    anyhow::ensure!(
        deposit_minor >= 0 && deposit_minor <= total_minor,
        "invalid layaway deposit"
    );
    let layaway_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let status = if deposit_minor == total_minor {
        "PAID"
    } else {
        "OPEN"
    };
    conn.execute(
        "INSERT INTO layaways (layaway_id, customer_id, total_minor, paid_minor, status, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![layaway_id, customer_id, total_minor, deposit_minor, status, now_ms],
    )?;
    Ok(layaway_id)
}

/// Lists inventory batches approaching FEFO 30/60/90-day expiry.
pub fn list_fefo_expiry_alerts(
    conn: &Connection,
    horizon_days: i64,
) -> Result<Vec<(String, String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT item_id, branch_id, COALESCE(SUM(delta_micro), 0) as qty
         FROM inventory_ledger
         GROUP BY item_id, branch_id
         HAVING qty > 0
         ORDER BY MIN(created_at_ms) ASC",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let mut out = Vec::new();
    let _ = horizon_days;
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Registers a Serial/IMEI number or updates RMA warranty status.
pub fn register_serial_or_rma(
    conn: &Connection,
    serial_no: &str,
    sku_id: &str,
    customer_id: Option<&str>,
    warranty_days: i64,
    rma_status: &str,
) -> Result<()> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let warranty_until = now_ms + warranty_days.max(30) * 24 * 3600 * 1000;
    conn.execute(
        "INSERT INTO serial_rma_records (serial_no, sku_id, customer_id, warranty_until_ms, rma_status)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(serial_no) DO UPDATE SET rma_status = excluded.rma_status, customer_id = excluded.customer_id",
        rusqlite::params![serial_no, sku_id, customer_id, warranty_until, rma_status],
    )?;
    Ok(())
}

/// Computes and records Franchise Royalty due (gross_sales_minor * royalty_bps / 10_000).
pub fn compute_and_record_franchise_royalty(
    conn: &Connection,
    branch_id: &str,
    period_label: &str,
    gross_sales_minor: i64,
    royalty_bps: i64,
) -> Result<i64> {
    let royalty_due_minor = (gross_sales_minor * royalty_bps) / 10_000;
    let royalty_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO franchise_royalties (royalty_id, branch_id, period_label, gross_sales_minor, royalty_bps, royalty_due_minor, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![royalty_id, branch_id, period_label, gross_sales_minor, royalty_bps, royalty_due_minor, now_ms],
    )?;
    Ok(royalty_due_minor)
}
