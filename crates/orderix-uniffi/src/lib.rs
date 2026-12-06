use std::sync::{Arc, Mutex};

use orderix_core::accounting::{
    JournalPostReq, compute_egypt_compound_tax_minor, post_balanced_journal, seed_eas_coa,
};
use orderix_core::escpos::{PaperWidth, ReceiptLine, render_raster_escpos};
use orderix_core::schema::init_schema;
use orderix_db::{
    RamTier, configure_connection_pragmas, emit_event, list_recent_events, migrate_to_v6,
};
use orderix_fiscal::{
    FiscalAuthority, IssueFiscalRequest, encode_zatca_tlv_qr_b64, issue_terminal_fiscal_document,
};
use orderix_print::enqueue_print_job;
use rusqlite::Connection;
use thiserror::Error;
use uuid::Uuid;

uniffi::setup_scaffolding!();

#[derive(Debug, Error, uniffi::Error)]
pub enum OrderixFfiError {
    #[error("database error: {msg}")]
    Database { msg: String },
    #[error("fiscal error: {msg}")]
    Fiscal { msg: String },
    #[error("print error: {msg}")]
    Print { msg: String },
    #[error("lock poisoned")]
    LockPoisoned,
}

#[derive(uniffi::Object)]
pub struct OrderixMobileKernel {
    conn: Mutex<Connection>,
}

#[uniffi::export]
impl OrderixMobileKernel {
    #[uniffi::constructor]
    pub fn open(db_path: String) -> Result<Arc<Self>, OrderixFfiError> {
        let mut conn = Connection::open(&db_path)
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        init_schema(&conn).map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        configure_connection_pragmas(&conn, false, RamTier::Tier1UltraLight)
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        migrate_to_v6(&mut conn, None)
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        Ok(Arc::new(Self {
            conn: Mutex::new(conn),
        }))
    }

    pub fn checkout_i64_bom(
        &self,
        order_id: String,
        net_subtotal_minor: i64,
        tender_type: String,
        bom_item_id: String,
        bom_delta_micro: i64,
        bom_unit_cost_minor: i64,
    ) -> Result<String, OrderixFfiError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrderixFfiError::LockPoisoned)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let entry_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let (service_minor, vat_minor, total_minor) =
            compute_egypt_compound_tax_minor(net_subtotal_minor, 1200, 1400);

        seed_eas_coa(&conn).map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;

        conn.execute(
            "INSERT INTO payments (payment_uuid, order_id, shift_id, tender_type, amount_minor, mdr_fee_minor, created_at_ms)
             VALUES (?1, ?2, 'mobile-shift', ?3, ?4, 0, ?5)",
            rusqlite::params![Uuid::new_v4().to_string(), order_id, tender_type, total_minor, now_ms],
        )
        .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;

        let mut lines = vec![
            (
                if tender_type == "CASH" {
                    "1101"
                } else {
                    "1102"
                },
                total_minor,
                0,
                None,
            ),
            ("4101", 0, net_subtotal_minor, None),
            ("2103", 0, service_minor, None),
            ("2102", 0, vat_minor, None),
        ];

        let mut cogs_minor = 0i64;
        if bom_delta_micro != 0 {
            conn.execute(
                "INSERT INTO inventory_ledger (item_id, branch_id, station_id, delta_micro, unit_cost_minor, reason_code, source_id, created_at_ms)
                 VALUES (?1, 'branch-1', 'MOBILE', ?2, ?3, 'POS_BOM', ?4, ?5)",
                rusqlite::params![bom_item_id, -bom_delta_micro.abs(), bom_unit_cost_minor, order_id, now_ms],
            )
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
            cogs_minor = (bom_delta_micro.abs() * bom_unit_cost_minor) / 1_000_000;
            if cogs_minor > 0 {
                lines.push(("5101", cogs_minor, 0, None));
                lines.push(("1103", 0, cogs_minor, None));
            }
        }

        post_balanced_journal(
            &conn,
            &JournalPostReq {
                branch_id: "branch-1",
                entry_date: &entry_date,
                source_type: "POS_SALE",
                source_id: &order_id,
                memo: "Mobile UniFFI Checkout",
                created_by: "mobile-pos",
                lines: &lines,
            },
        )
        .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;

        let tlv_qr = encode_zatca_tlv_qr_b64(
            "OrderiX Mobile",
            "300000000000003",
            &chrono::Utc::now().to_rfc3339(),
            &format!("{:.2}", total_minor as f64 / 100.0),
            &format!("{:.2}", vat_minor as f64 / 100.0),
        );
        let doc = issue_terminal_fiscal_document(
            &conn,
            &IssueFiscalRequest {
                terminal_id: "mobile-1",
                authority: FiscalAuthority::EgyptEta,
                doc_type: "RECEIPT_V12",
                order_id: &order_id,
                orig_doc_uuid: None,
                payload_blob: "{}",
                tlv_qr_b64: &tlv_qr,
                now_ms,
            },
        )
        .map_err(|e| OrderixFfiError::Fiscal { msg: e.to_string() })?;

        emit_event(
            &conn,
            "order.paid",
            "ORDER",
            &order_id,
            "branch-1",
            "mobile-1",
            &serde_json::json!({ "total_minor": total_minor, "cogs_minor": cogs_minor, "doc_uuid": doc.doc_uuid }),
        )
        .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;

        Ok(serde_json::json!({
            "ok": true,
            "total_minor": total_minor,
            "doc_uuid": doc.doc_uuid,
            "icv": doc.icv
        })
        .to_string())
    }

    pub fn enqueue_receipt_print(
        &self,
        printer_id: String,
        receipt_text: String,
    ) -> Result<i64, OrderixFfiError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrderixFfiError::LockPoisoned)?;
        let lines: Vec<ReceiptLine> = receipt_text
            .lines()
            .map(|l| ReceiptLine {
                text: l.to_string(),
                bold: false,
                double_size: false,
            })
            .collect();
        let raster = render_raster_escpos(&lines, PaperWidth::Mm80, false);
        enqueue_print_job(&conn, &printer_id, "RECEIPT", &raster)
            .map_err(|e| OrderixFfiError::Print { msg: e.to_string() })
    }

    pub fn pending_fiscal_count(&self) -> Result<i64, OrderixFfiError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrderixFfiError::LockPoisoned)?;
        conn.query_row(
            "SELECT COUNT(*) FROM fiscal_documents WHERE submit_status = 'QUEUED'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })
    }

    pub fn recent_events_json(&self, limit: u32) -> Result<String, OrderixFfiError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrderixFfiError::LockPoisoned)?;
        let evs = list_recent_events(&conn, limit as usize)
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        serde_json::to_string(&evs).map_err(|e| OrderixFfiError::Database { msg: e.to_string() })
    }

    pub fn list_catalog_json(&self) -> Result<String, OrderixFfiError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrderixFfiError::LockPoisoned)?;
        let mut stmt = conn
            .prepare(
                "SELECT p.id,
                        COALESCE(p.sku, p.id) AS sku,
                        p.name,
                        COALESCE(p.name_ar, p.name) AS name_ar,
                        p.price_minor,
                        COALESCE(bc.target_id, p.id) AS bom_item_id,
                        CAST(ROUND(COALESCE(bc.gross_quantity, 1.0) * 1000000.0) AS INTEGER) AS bom_micro,
                        p.cost_minor AS bom_unit_cost_minor
                 FROM products p
                 LEFT JOIN bom_headers bh ON bh.product_id = p.id
                 LEFT JOIN bom_components bc ON bc.bom_id = bh.id
                 WHERE p.is_active = 1 AND p.deleted_at IS NULL
                 GROUP BY p.id
                 ORDER BY p.sort_order ASC, p.name ASC
                 LIMIT 200",
            )
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        let rows = stmt
            .query_map([], |r| {
                Ok(serde_json::json!({
                    "id": r.get::<_, String>(0)?,
                    "sku": r.get::<_, String>(1)?,
                    "name": r.get::<_, String>(2)?,
                    "name_ar": r.get::<_, String>(3)?,
                    "price_minor": r.get::<_, i64>(4)?,
                    "bom_item_id": r.get::<_, String>(5)?,
                    "bom_micro": r.get::<_, i64>(6)?,
                    "bom_unit_cost_minor": r.get::<_, i64>(7)?,
                }))
            })
            .map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(|e| OrderixFfiError::Database { msg: e.to_string() })?);
        }
        serde_json::to_string(&items).map_err(|e| OrderixFfiError::Database { msg: e.to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn uniffi_mobile_kernel_roundtrip() {
        let tmp = TempDir::new().expect("tempdir");
        let db_path = tmp.path().join("mobile.db");
        let kernel =
            OrderixMobileKernel::open(db_path.to_string_lossy().into_owned()).expect("open");
        let res = kernel
            .checkout_i64_bom(
                "MOB-1".into(),
                10_000,
                "CASH".into(),
                "beans".into(),
                18_000,
                50_000,
            )
            .expect("checkout");
        assert!(res.contains("\"ok\":true"));
        assert_eq!(kernel.pending_fiscal_count().expect("fiscal"), 1);
        let job_id = kernel
            .enqueue_receipt_print("bt-80mm".into(), "OrderiX Mobile\nفاتورة".into())
            .expect("print");
        assert!(job_id > 0);
        let evs = kernel.recent_events_json(10).expect("events");
        assert!(evs.contains("order.paid"));

        {
            let conn = kernel.conn.lock().expect("lock");
            conn.execute(
                "INSERT INTO products (id, name, sku, price_minor, cost_minor, is_active)
                 VALUES ('prod-1', 'Cortado', 'cortado', 5500, 1200, 1)",
                [],
            )
            .expect("insert product");
        }
        let catalog = kernel.list_catalog_json().expect("catalog");
        assert!(catalog.contains("Cortado"));
        assert!(catalog.contains("5500"));
    }
}
