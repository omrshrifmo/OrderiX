use std::collections::HashMap;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::finance_math::{compute_bom_gross_quantity, compute_weighted_avg_cost, round2};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefundBomAction {
    ReturnToStock,
    #[serde(alias = "waste")]
    SpoiledWaste,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BomDeductionLine {
    pub target_type: String,
    pub target_id: String,
    pub component_name: String,
    pub unit: String,
    pub gross_qty: f64,
    pub unit_cost: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LowStockAlert {
    pub target_type: String,
    pub target_id: String,
    pub name: String,
    pub unit: String,
    pub current_qty: f64,
    pub min_par_level: f64,
    pub max_par_level: f64,
    pub supplier_id: Option<String>,
}

/// Resolves exact Unified BOM components for an order item (base + variant + addon + swaps).
/// Never double-deducts: a product uses EITHER 1-to-1 retail tracking OR Unified BOM.
pub fn resolve_item_bom_lines(
    conn: &Connection,
    product_id: &str,
    quantity: f64,
    variant_id: Option<&str>,
    addon_ids: &[String],
) -> Result<Vec<BomDeductionLine>> {
    let prod_row = conn
        .query_row(
            "SELECT track_inventory, name, cost_minor FROM products WHERE id = ?1",
            [product_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as f64 / 100.0,
                ))
            },
        )
        .optional()?;

    let bom_header = conn
        .query_row(
            "SELECT id, yield_portions FROM bom_headers WHERE product_id = ?1",
            [product_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
        )
        .optional()?;

    let Some((bom_id, yield_portions)) = bom_header else {
        if let Some((track_inv, name, cost)) = prod_row
            && track_inv != 0
        {
            return Ok(vec![BomDeductionLine {
                target_type: "product".to_string(),
                target_id: product_id.to_string(),
                component_name: name,
                unit: "each".to_string(),
                gross_qty: quantity,
                unit_cost: cost,
            }]);
        }
        return Ok(Vec::new());
    };

    let mut stmt = conn.prepare(
        "SELECT target_type, target_id, COALESCE(component_name, ''), unit, net_quantity, waste_pct,
                variant_id, addon_id, portion_multiplier, replaces_target_id
         FROM bom_components
         WHERE bom_id = ?1",
    )?;
    let rows = stmt.query_map([&bom_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, f64>(4)?,
            r.get::<_, f64>(5)?,
            r.get::<_, Option<String>>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, f64>(8)?,
            r.get::<_, Option<String>>(9)?,
        ))
    })?;

    let mut base_lines: Vec<BomDeductionLine> = Vec::new();
    let mut active_swaps: HashMap<String, BomDeductionLine> = HashMap::new();
    let mut addon_lines: Vec<BomDeductionLine> = Vec::new();

    for row in rows {
        let (t_type, t_id, comp_name, unit, net_qty, waste_pct, r_var, r_addon, mult, replaces) =
            row?;
        let gross = compute_bom_gross_quantity(net_qty, waste_pct, mult, yield_portions) * quantity;
        let unit_cost = lookup_target_cost(conn, &t_type, &t_id)?;
        let line = BomDeductionLine {
            target_type: t_type,
            target_id: t_id,
            component_name: comp_name,
            unit,
            gross_qty: gross,
            unit_cost,
        };

        if let Some(ref vid) = r_var
            && variant_id != Some(vid.as_str())
        {
            continue;
        }
        if let Some(ref aid) = r_addon {
            if !addon_ids.iter().any(|x| x == aid) {
                continue;
            }
            if let Some(replaced_id) = replaces {
                active_swaps.insert(replaced_id, line);
            } else {
                addon_lines.push(line);
            }
            continue;
        }
        if let Some(replaced_id) = replaces {
            active_swaps.insert(replaced_id, line);
        } else {
            base_lines.push(line);
        }
    }

    let mut final_lines = Vec::new();
    for b in base_lines {
        if let Some(swapped) = active_swaps.remove(&b.target_id) {
            final_lines.push(swapped);
        } else {
            final_lines.push(b);
        }
    }
    for (_, leftover_swap) in active_swaps {
        final_lines.push(leftover_swap);
    }
    final_lines.extend(addon_lines);
    Ok(final_lines)
}

fn lookup_target_cost(conn: &Connection, target_type: &str, target_id: &str) -> Result<f64> {
    if target_type == "inventory" {
        let c: Option<i64> = conn
            .query_row(
                "SELECT price_minor FROM inventory_items WHERE id = ?1",
                [target_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(c.unwrap_or(0) as f64 / 100.0)
    } else if target_type == "supply" {
        let c: Option<i64> = conn
            .query_row(
                "SELECT price_minor FROM supplies WHERE id = ?1",
                [target_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(c.unwrap_or(0) as f64 / 100.0)
    } else {
        Ok(0.0)
    }
}

pub fn apply_bom_stock_delta(
    conn: &mut Connection,
    lines: &[BomDeductionLine],
    sign: f64, // -1.0 for sale deduction, +1.0 for refund restoration
    reason: &str,
    reference_id: &str,
    actor_user_id: &str,
) -> Result<()> {
    let tx = conn.transaction()?;
    for line in lines {
        let delta = round2(line.gross_qty * sign);
        let delta_micro = (line.gross_qty * sign * 1_000_000.0).round() as i64;
        match line.target_type.as_str() {
            "inventory" => {
                let prev_micro: i64 = tx
                    .query_row(
                        "SELECT quantity_micro FROM inventory_items WHERE id = ?1",
                        [&line.target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let new_micro = (prev_micro + delta_micro).max(0);
                tx.execute(
                    "UPDATE inventory_items SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                    rusqlite::params![new_micro, &line.target_id],
                )?;
                tx.execute(
                    "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, reason, reference_id, actor_user_id)
                     VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_id,
                        delta,
                        prev_micro as f64 / 1_000_000.0,
                        new_micro as f64 / 1_000_000.0,
                        reason,
                        reference_id,
                        actor_user_id
                    ],
                )?;
            }
            "supply" => {
                let prev_micro: i64 = tx
                    .query_row(
                        "SELECT quantity_micro FROM supplies WHERE id = ?1",
                        [&line.target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let new_micro = (prev_micro + delta_micro).max(0);
                tx.execute(
                    "UPDATE supplies SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                    rusqlite::params![new_micro, &line.target_id],
                )?;
                tx.execute(
                    "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, reason, reference_id, actor_user_id)
                     VALUES (?1, 'supply', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_id,
                        delta,
                        prev_micro as f64 / 1_000_000.0,
                        new_micro as f64 / 1_000_000.0,
                        reason,
                        reference_id,
                        actor_user_id
                    ],
                )?;
            }
            "product" => {
                let prev_micro: i64 = tx
                    .query_row(
                        "SELECT quantity_micro FROM products WHERE id = ?1",
                        [&line.target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let new_micro = (prev_micro + delta_micro).max(0);
                tx.execute(
                    "UPDATE products SET quantity_micro = ?1, updated_at = datetime('now') WHERE id = ?2",
                    rusqlite::params![new_micro, &line.target_id],
                )?;
                tx.execute(
                    "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, reason, reference_id, actor_user_id)
                     VALUES (?1, 'product', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_id,
                        delta,
                        prev_micro as f64 / 1_000_000.0,
                        new_micro as f64 / 1_000_000.0,
                        reason,
                        reference_id,
                        actor_user_id
                    ],
                )?;
            }
            _ => {}
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn handle_refund_bom(
    conn: &mut Connection,
    lines: &[BomDeductionLine],
    action: RefundBomAction,
    refund_id: &str,
    actor_user_id: &str,
) -> Result<()> {
    match action {
        RefundBomAction::ReturnToStock => {
            apply_bom_stock_delta(conn, lines, 1.0, "refund_restock", refund_id, actor_user_id)
        }
        RefundBomAction::SpoiledWaste => {
            let tx = conn.transaction()?;
            for line in lines {
                let total_cost = round2(line.gross_qty * line.unit_cost);
                let reason = format!("refund_spoiled_waste:{refund_id}");
                tx.execute(
                    "INSERT INTO waste_logs (id, waste_type, source_type, source_id, item_name, quantity, unit, total_cost, reason, logged_by, logged_at)
                     VALUES (?1, 'spoiled_refund', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, datetime('now'))",
                    rusqlite::params![
                        Uuid::new_v4().to_string(),
                        &line.target_type,
                        &line.target_id,
                        &line.target_id,
                        line.gross_qty,
                        "unit",
                        total_cost,
                        reason,
                        actor_user_id
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        }
    }
}

pub fn receive_purchase_order(
    conn: &mut Connection,
    po_id: &str,
    actor_user_id: &str,
) -> Result<serde_json::Value> {
    let tx = conn.transaction()?;
    let po_status: String = tx
        .query_row(
            "SELECT status FROM purchase_orders WHERE id = ?1",
            [po_id],
            |r| r.get(0),
        )
        .context("purchase order not found")?;
    if po_status == "received" {
        return Ok(serde_json::json!({ "ok": true, "already_received": true }));
    }

    let mut stmt = tx.prepare(
        "SELECT id, target_type, target_id, ordered_qty, unit_cost FROM purchase_order_items WHERE purchase_order_id = ?1",
    )?;
    let items: Vec<(String, String, String, f64, f64)> = stmt
        .query_map([po_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut updated_costs = Vec::new();
    for (line_id, t_type, t_id, qty, unit_cost) in items {
        if t_type == "inventory" {
            let (old_qty_micro, old_price_minor): (i64, i64) = tx.query_row(
                "SELECT quantity_micro, price_minor FROM inventory_items WHERE id = ?1",
                [&t_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let old_qty = old_qty_micro as f64 / 1_000_000.0;
            let old_cost = old_price_minor as f64 / 100.0;
            let new_avg = compute_weighted_avg_cost(old_qty, old_cost, qty, unit_cost);
            let new_qty_micro = old_qty_micro + (qty * 1_000_000.0).round() as i64;
            let new_price_minor = (new_avg * 100.0).round() as i64;
            tx.execute(
                "UPDATE inventory_items SET quantity_micro = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                rusqlite::params![new_qty_micro, new_price_minor, &t_id],
            )?;
            tx.execute(
                "INSERT INTO stock_logs (id, target_type, target_id, change_qty, previous_qty, new_qty, reason, reference_id, actor_user_id)
                 VALUES (?1, 'inventory', ?2, ?3, ?4, ?5, 'po_received', ?6, ?7)",
                rusqlite::params![Uuid::new_v4().to_string(), &t_id, qty, old_qty, new_qty_micro as f64 / 1_000_000.0, po_id, actor_user_id],
            )?;
            updated_costs.push(serde_json::json!({ "target_id": t_id, "new_weighted_cost": new_avg, "new_qty": new_qty_micro as f64 / 1_000_000.0 }));
        } else if t_type == "supply" {
            let (old_qty_micro, old_price_minor): (i64, i64) = tx.query_row(
                "SELECT quantity_micro, price_minor FROM supplies WHERE id = ?1",
                [&t_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let old_qty = old_qty_micro as f64 / 1_000_000.0;
            let new_avg =
                compute_weighted_avg_cost(old_qty, old_price_minor as f64 / 100.0, qty, unit_cost);
            let new_qty_micro = old_qty_micro + (qty * 1_000_000.0).round() as i64;
            let new_price_minor = (new_avg * 100.0).round() as i64;
            tx.execute(
                "UPDATE supplies SET quantity_micro = ?1, price_minor = ?2, updated_at = datetime('now') WHERE id = ?3",
                rusqlite::params![new_qty_micro, new_price_minor, &t_id],
            )?;
            updated_costs.push(serde_json::json!({ "target_id": t_id, "new_weighted_cost": new_avg, "new_qty": new_qty_micro as f64 / 1_000_000.0 }));
        }
        tx.execute(
            "UPDATE purchase_order_items SET received_qty = ?1 WHERE id = ?2",
            rusqlite::params![qty, line_id],
        )?;
    }

    tx.execute(
        "UPDATE purchase_orders SET status = 'received', received_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1",
        [po_id],
    )?;
    tx.commit()?;
    Ok(serde_json::json!({ "ok": true, "po_id": po_id, "updated_costs": updated_costs }))
}

pub fn list_low_stock_alerts(conn: &Connection) -> Result<Vec<LowStockAlert>> {
    let mut alerts = Vec::new();
    let mut inv_stmt = conn.prepare(
        "SELECT id, name, unit, CAST(quantity_micro AS REAL) / 1000000.0 AS qty,
                CASE WHEN min_par_level > 0 THEN min_par_level ELSE reorder_level END AS min_par,
                CASE WHEN max_par_level > 0 THEN max_par_level ELSE (CASE WHEN min_par_level > 0 THEN min_par_level * 2 ELSE reorder_level * 2 END) END AS max_par,
                supplier_id
         FROM inventory_items
         WHERE is_active = 1
           AND (min_par_level > 0 OR reorder_level > 0)
           AND (CAST(quantity_micro AS REAL) / 1000000.0) <= (CASE WHEN min_par_level > 0 THEN min_par_level ELSE reorder_level END)",
    )?;
    let rows = inv_stmt.query_map([], |r| {
        Ok(LowStockAlert {
            target_type: "inventory".to_string(),
            target_id: r.get(0)?,
            name: r.get(1)?,
            unit: r.get(2)?,
            current_qty: r.get(3)?,
            min_par_level: r.get(4)?,
            max_par_level: r.get(5)?,
            supplier_id: r.get(6)?,
        })
    })?;
    for r in rows {
        alerts.push(r?);
    }
    Ok(alerts)
}

pub fn generate_draft_pos_for_low_stock(
    conn: &mut Connection,
    actor_user_id: &str,
) -> Result<Vec<String>> {
    let alerts = list_low_stock_alerts(conn)?;
    if alerts.is_empty() {
        return Ok(Vec::new());
    }

    let tx = conn.transaction()?;
    let default_supplier: String = tx
        .query_row("SELECT id FROM suppliers WHERE is_active = 1 LIMIT 1", [], |r| r.get(0))
        .optional()?
        .unwrap_or_else(|| {
            let sid = Uuid::new_v4().to_string();
            let _ = tx.execute(
                "INSERT INTO suppliers (id, name, contact_person, category) VALUES (?1, 'General Wholesale Supplier', 'Vendor', 'General')",
                [&sid],
            );
            sid
        });

    let mut grouped: HashMap<String, Vec<LowStockAlert>> = HashMap::new();
    for a in alerts {
        let sid = a
            .supplier_id
            .clone()
            .unwrap_or_else(|| default_supplier.clone());
        grouped.entry(sid).or_default().push(a);
    }

    let mut created = Vec::new();
    for (supplier_id, items) in grouped {
        let po_id = Uuid::new_v4().to_string();
        let po_num = format!("PO-AUTO-{}", po_id[..8].to_uppercase());
        let mut subtotal = 0.0;
        for item in &items {
            let needed = (item.max_par_level - item.current_qty).max(1.0);
            let unit_cost_minor: i64 = tx
                .query_row(
                    "SELECT price_minor FROM inventory_items WHERE id = ?1",
                    [&item.target_id],
                    |r| r.get(0),
                )
                .unwrap_or(1000);
            let unit_cost = unit_cost_minor as f64 / 100.0;
            let line_total = round2(needed * unit_cost);
            subtotal += line_total;
            tx.execute(
                "INSERT INTO purchase_order_items (id, purchase_order_id, target_type, target_id, item_name, unit, ordered_qty, received_qty, unit_cost, line_total)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    &po_id,
                    &item.target_type,
                    &item.target_id,
                    &item.name,
                    &item.unit,
                    needed,
                    unit_cost,
                    line_total
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO purchase_orders (id, po_number, supplier_id, status, subtotal, total_amount, notes, created_by)
             VALUES (?1, ?2, ?3, 'draft', ?4, ?4, 'Auto-generated from low-stock par alert', ?5)",
            rusqlite::params![&po_id, &po_num, &supplier_id, round2(subtotal), actor_user_id],
        )?;
        created.push(po_id);
    }
    tx.commit()?;
    Ok(created)
}
