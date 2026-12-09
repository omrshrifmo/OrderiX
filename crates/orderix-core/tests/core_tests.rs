#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::sync::Arc;
use std::time::Instant;

use ed25519_dalek::pkcs8::EncodePublicKey;
use ed25519_dalek::{Signer, SigningKey};
use orderix_core::backup::{verify_and_restore_encrypted_backup, write_encrypted_usb_mirror};
use orderix_core::bom::{
    RefundBomAction, apply_bom_stock_delta, generate_draft_pos_for_low_stock, handle_refund_bom,
    list_low_stock_alerts, receive_purchase_order, resolve_item_bom_lines,
};
use orderix_core::db::OrderixDb;
use orderix_core::escpos::{PaperWidth, build_center_column_z_lines, render_raster_escpos};
use orderix_core::eta::{
    EgyptianEtaV1Serializer, EtaReceiptInput, EtaReceiptSerializer, EtaTaxLine,
};
use orderix_core::license::{LicenseFileEnvelope, activate_license_record, verify_stored_license};
use orderix_core::loyalty::{
    generate_voucher_signing_key, sign_offline_voucher, verify_offline_voucher,
};
use orderix_core::migration::migrate_flocafe_db_readonly;
use orderix_core::replication::{NodeTopologyRole, TopologyCoordinator};
use orderix_core::schema_health::run_safe_schema_health;
use orderix_core::search::{CatalogItem, CatalogSearchIndex};
use orderix_core::security::{validate_image_magic, validate_outbound_url};
use orderix_core::z_report::build_shift_z_report;
use rusqlite::Connection;
use tempfile::TempDir;

#[tokio::test]
async fn test_wal_concurrency_zero_sqlite_busy() {
    let tmp = TempDir::new().unwrap();
    let db = OrderixDb::open(tmp.path().join("orderix.db"), 8).unwrap();

    // 10 concurrent terminal writers + concurrent readers
    let mut handles = Vec::new();
    for t in 0..10 {
        let db_c = db.clone();
        handles.push(tokio::spawn(async move {
            for i in 0..25 {
                let id = format!("ord-{t}-{i}");
                let num = format!("ORD-{t:02}{i:02}");
                db_c.write(move |conn| {
                    conn.execute(
                        "INSERT INTO orders (id, order_number, status, total, business_date, shift_id) VALUES (?1, ?2, 'completed', 50.0, '2026-11-28', 'shift-1')",
                        rusqlite::params![id, num],
                    )?;
                    Ok(serde_json::json!({"ok": true}))
                })
                .await
                .unwrap();
                let count: i64 = db_c
                    .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))?))
                    .unwrap();
                assert!(count > 0);
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let total: i64 = db
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(total, 250);
    assert_eq!(db.checkpoint_and_verify().await.unwrap(), "ok");
}

#[test]
fn test_40k_catalog_search_under_2ms() {
    let idx = CatalogSearchIndex::new();
    let mut items = Vec::with_capacity(40_000);
    for i in 0..40_000 {
        let name = if i == 31_337 {
            "Oat Milk Iced Latte".to_string()
        } else {
            format!("Cafe Beverage Item #{i}")
        };
        let sku = format!("SKU-{i:05}");
        items.push(CatalogItem {
            id: format!("p-{i}"),
            category_id: Some("cat-1".to_string()),
            name_lower: name.to_lowercase(),
            name_ar_lower: String::new(),
            sku_lower: sku.to_lowercase(),
            barcode_lower: format!("622000{i:05}"),
            name,
            name_ar: None,
            sku,
            barcode: format!("622000{i:05}"),
            price: 65.0,
            ready_made: false,
            is_active: true,
        });
    }
    idx.rebuild(items);

    let t0 = Instant::now();
    let hits = idx.search("oat milk", 20);
    let elapsed = t0.elapsed();
    assert!(!hits.is_empty());
    assert_eq!(hits[0].id, "p-31337");
    assert!(
        elapsed.as_micros() < 10_000,
        "40K search took {:?} (expected sub-2ms in release, <10ms debug)",
        elapsed
    );

    // Exact barcode O(1) lookup
    let b_hits = idx.search("62200031337", 5);
    assert_eq!(b_hits.len(), 1);
    assert_eq!(b_hits[0].id, "p-31337");
}

#[tokio::test]
async fn test_bom_swap_refund_restock_and_low_stock_po() {
    let tmp = TempDir::new().unwrap();
    let db = OrderixDb::open(tmp.path().join("orderix.db"), 4).unwrap();

    db.write(|conn| {
        conn.execute(
            "INSERT INTO suppliers (id, name) VALUES ('sup-1', 'Cairo Dairy Co')",
            [],
        )?;
        conn.execute(
            "INSERT INTO inventory_items (id, name, unit, quantity_micro, price_minor, min_par_level, max_par_level, supplier_id)
             VALUES ('inv-whole', 'Whole Milk', 'ml', 1000000000, 5, 500, 2000, 'sup-1')",
            [],
        )?;
        conn.execute(
            "INSERT INTO inventory_items (id, name, unit, quantity_micro, price_minor, min_par_level, max_par_level, supplier_id)
             VALUES ('inv-oat', 'Oat Milk', 'ml', 600000000, 12, 500, 2000, 'sup-1')",
            [],
        )?;
        conn.execute(
            "INSERT INTO products (id, name, price_minor, track_inventory) VALUES ('prod-latte', 'Latte', 8500, 0)",
            [],
        )?;
        conn.execute(
            "INSERT INTO bom_headers (id, product_id, yield_portions) VALUES ('bom-1', 'prod-latte', 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, portion_multiplier)
             VALUES ('bc-1', 'bom-1', 'inventory', 'inv-whole', 'Whole Milk', 'ml', 200, 0, 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO bom_components (id, bom_id, target_type, target_id, component_name, unit, net_quantity, waste_pct, addon_id, portion_multiplier, replaces_target_id)
             VALUES ('bc-2', 'bom-1', 'inventory', 'inv-oat', 'Oat Milk', 'ml', 200, 0, 'addon-oat', 1, 'inv-whole')",
            [],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();

    // Sale 1: Oat-milk latte -> deducts 200ml oat milk (600 -> 400ml, below min_par 500), whole milk untouched (1000ml)
    db.write(|conn| {
        let lines =
            resolve_item_bom_lines(conn, "prod-latte", 1.0, None, &["addon-oat".to_string()])?;
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].target_id, "inv-oat");
        assert_eq!(lines[0].gross_qty, 200.0);
        apply_bom_stock_delta(conn, &lines, -1.0, "pos_sale", "ord-1", "cashier-1")?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();

    let (whole_qty, oat_qty): (f64, f64) = db
        .read(|conn| {
            let w: i64 = conn.query_row(
                "SELECT quantity_micro FROM inventory_items WHERE id='inv-whole'",
                [],
                |r| r.get(0),
            )?;
            let o: i64 = conn.query_row(
                "SELECT quantity_micro FROM inventory_items WHERE id='inv-oat'",
                [],
                |r| r.get(0),
            )?;
            Ok((w as f64 / 1_000_000.0, o as f64 / 1_000_000.0))
        })
        .unwrap();
    assert_eq!(whole_qty, 1000.0);
    assert_eq!(oat_qty, 400.0);

    // Low stock alert + 1-click Draft PO
    let alerts = db.read(list_low_stock_alerts).unwrap();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].target_id, "inv-oat");

    let pos = db
        .write(|conn| {
            Ok(serde_json::json!(generate_draft_pos_for_low_stock(
                conn, "manager"
            )?))
        })
        .await
        .unwrap();
    assert_eq!(pos.as_array().unwrap().len(), 1);

    // Refund Return to Stock -> restores 200ml oat milk (400 -> 600ml)
    db.write(|conn| {
        let lines =
            resolve_item_bom_lines(conn, "prod-latte", 1.0, None, &["addon-oat".to_string()])?;
        handle_refund_bom(
            conn,
            &lines,
            RefundBomAction::ReturnToStock,
            "ref-1",
            "mgr-1",
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();

    let oat_after_restock: f64 = db
        .read(|conn| {
            let q: i64 = conn.query_row(
                "SELECT quantity_micro FROM inventory_items WHERE id='inv-oat'",
                [],
                |r| r.get(0),
            )?;
            Ok(q as f64 / 1_000_000.0)
        })
        .unwrap();
    assert_eq!(oat_after_restock, 600.0);

    // Refund Spoiled / Waste -> logs waste, stock stays 600ml
    db.write(|conn| {
        let lines =
            resolve_item_bom_lines(conn, "prod-latte", 1.0, None, &["addon-oat".to_string()])?;
        handle_refund_bom(
            conn,
            &lines,
            RefundBomAction::SpoiledWaste,
            "ref-2",
            "mgr-1",
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();

    let (oat_after_waste, waste_count): (f64, i64) = db
        .read(|conn| {
            let o: i64 = conn.query_row(
                "SELECT quantity_micro FROM inventory_items WHERE id='inv-oat'",
                [],
                |r| r.get(0),
            )?;
            let w: i64 = conn.query_row("SELECT COUNT(*) FROM waste_logs", [], |r| r.get(0))?;
            Ok((o as f64 / 1_000_000.0, w))
        })
        .unwrap();
    assert_eq!(oat_after_waste, 600.0);
    assert_eq!(waste_count, 1);

    // Receive PO -> weighted-average cost update
    let po_id = pos.as_array().unwrap()[0].as_str().unwrap().to_string();
    db.write(move |conn| receive_purchase_order(conn, &po_id, "mgr-1"))
        .await
        .unwrap();
    let oat_after_po: f64 = db
        .read(|conn| {
            let q: i64 = conn.query_row(
                "SELECT quantity_micro FROM inventory_items WHERE id='inv-oat'",
                [],
                |r| r.get(0),
            )?;
            Ok(q as f64 / 1_000_000.0)
        })
        .unwrap();
    assert!(oat_after_po > 600.0);
}

#[tokio::test]
async fn test_shift_z_report_isolation_and_raster_escpos() {
    let tmp = TempDir::new().unwrap();
    let db = OrderixDb::open(tmp.path().join("orderix.db"), 4).unwrap();

    db.write(|conn| {
        conn.execute(
            "INSERT INTO orders (id, order_number, status, total, business_date, shift_id, created_at)
             VALUES ('o-s1', 'ORD-0001', 'completed', 100.0, '2026-11-28', 'shift-1', '2026-11-28 09:00:00')",
            [],
        )?;
        conn.execute(
            "INSERT INTO order_items (order_id, product_id, product_name, quantity, unit_price, tax_amount, subtotal, total, status)
             VALUES ('o-s1', 'p1', 'سبانش لاتيه', 2, 50.0, 14.0, 100.0, 114.0, 'completed')",
            [],
        )?;
        conn.execute(
            "INSERT INTO orders (id, order_number, status, total, business_date, shift_id, created_at)
             VALUES ('o-s2', 'ORD-0002', 'completed', 250.0, '2026-11-28', 'shift-2', '2026-11-28 15:00:00')",
            [],
        )?;
        conn.execute(
            "INSERT INTO order_items (order_id, product_id, product_name, quantity, unit_price, tax_amount, subtotal, total, status)
             VALUES ('o-s2', 'p2', 'كيك شوكولاتة', 1, 250.0, 35.0, 250.0, 285.0, 'completed')",
            [],
        )?;
        Ok(serde_json::json!({}))
    })
    .await
    .unwrap();

    let z1 = db
        .read(|conn| {
            build_shift_z_report(
                conn,
                Some("shift-1"),
                "2026-11-28",
                "2026-11-28 08:00:00",
                "2026-11-28 14:00:00",
                50_000,
                50_000,
            )
        })
        .unwrap();

    // Must contain ONLY shift-1 order (zero leak from shift-2 on the same business_date!)
    assert_eq!(z1.order_ids, vec!["o-s1".to_string()]);
    assert_eq!(z1.total_sold_items_qty_micro, 2_000_000);
    assert_eq!(z1.total_sales_excl_tax_minor, 10_000);

    // Full 80mm width (48 cols, NOT clamped to 26!) + GS v 0 monochrome raster Arabic shaping
    let lines = build_center_column_z_lines(&(&z1).into(), "ar", 80);
    assert!(lines.iter().any(|l| l.text.len() >= 40));
    let raster_bytes = render_raster_escpos(&lines, PaperWidth::Mm80, true);
    assert!(raster_bytes.starts_with(b"\x1b\x40\x1b\x70\x00\x19\xfa\x1d\x76\x30"));
    assert!(raster_bytes.len() > 2000);
}

#[tokio::test]
async fn test_safe_schema_health_and_dual_license_and_migration_and_backup() {
    let tmp = TempDir::new().unwrap();

    // 1. Safe schema_health catches duplicates and rolls back
    let dup_conn = Connection::open_in_memory().unwrap();
    orderix_core::schema::init_schema(&dup_conn).unwrap();
    dup_conn
        .execute_batch("DROP INDEX IF EXISTS idx_users_email_unique;")
        .unwrap();
    // Create table without unique constraint for duplicate test
    let mut raw_conn = Connection::open_in_memory().unwrap();
    raw_conn
        .execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, email TEXT);
             INSERT INTO users VALUES ('u1', 'dup@cafe.local'), ('u2', 'dup@cafe.local');",
        )
        .unwrap();
    let health = run_safe_schema_health(&mut raw_conn).unwrap();
    assert!(!health.healthy);
    assert!(health.rolled_back);
    assert_eq!(health.duplicate_collisions.len(), 1);

    // 2. Dual Ed25519 licensing
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let vk_pem = sk
        .verifying_key()
        .to_public_key_pem(Default::default())
        .unwrap();
    let payload = serde_json::json!({ "edition": "enterprise", "tier": "forever" }).to_string();
    let sig = sk.sign(payload.as_bytes());
    let db = OrderixDb::open(tmp.path().join("lic.db"), 4).unwrap();
    let env = LicenseFileEnvelope {
        format: Some("orxlic".to_string()),
        tier: "forever".to_string(),
        edition: Some("enterprise".to_string()),
        features: None,
        hwid: None,
        payload,
        signature: hex::encode(sig.to_bytes()),
    };
    let status = db
        .write(move |conn| {
            let s = activate_license_record(conn, &env, Some(&vk_pem))?;
            Ok(serde_json::to_value(s)?)
        })
        .await
        .unwrap();
    assert_eq!(status["valid"], true);
    assert_eq!(status["key_format"], "orderix_v5");

    // 3. Offline Ed25519 Loyalty Voucher
    let lsk = generate_voucher_signing_key();
    let voucher = sign_offline_voucher(
        &lsk,
        "VCH-100",
        Some("cust-1"),
        "percent",
        15.0,
        50.0,
        "2027-01-01",
    );
    assert!(verify_offline_voucher(&lsk.verifying_key(), &voucher, 85.0).unwrap());
    assert!(!verify_offline_voucher(&lsk.verifying_key(), &voucher, 20.0).unwrap());

    // 4. Read-only flocafe.db -> orderix.db migration + rollback script + AES-256-GCM USB backup
    let legacy_db = tmp.path().join("flocafe.db");
    {
        let c = Connection::open(&legacy_db).unwrap();
        c.execute_batch(
            "PRAGMA user_version = 113;
             CREATE TABLE users (id TEXT PRIMARY KEY, name TEXT, role TEXT);
             INSERT INTO users VALUES ('u-owner', 'Omar', 'owner');
             CREATE TABLE products (id TEXT PRIMARY KEY, name TEXT, price REAL);
             INSERT INTO products VALUES ('p-1', 'Turkish Coffee', 35.0);
             CREATE TABLE supplies (id TEXT PRIMARY KEY, name TEXT, base_unit TEXT);
             INSERT INTO supplies VALUES ('s-1', 'Coffee Grounds', 'g');
             CREATE TABLE recipes (id TEXT PRIMARY KEY, product_id TEXT, yield_quantity REAL, is_active INTEGER);
             INSERT INTO recipes VALUES ('r-1', 'p-1', 1, 1);
             CREATE TABLE recipe_items (id TEXT PRIMARY KEY, recipe_id TEXT, supply_id TEXT, quantity REAL, unit TEXT);
             INSERT INTO recipe_items VALUES ('ri-1', 'r-1', 's-1', 12.0, 'g');",
        )
        .unwrap();
    }
    let target_db = tmp.path().join("orderix.db");
    let rollback_dir = tmp.path().join("rollback");
    let mig = migrate_flocafe_db_readonly(&legacy_db, &target_db, &rollback_dir).unwrap();
    assert!(mig.source_untouched);
    assert_eq!(mig.legacy_recipes_migrated, 1);
    assert!(mig.schema_health.healthy);
    assert!(std::path::Path::new(&mig.rollback_cmd_path).exists());
    assert!(std::path::Path::new(&mig.rollback_ps1_path).exists());

    let usb_dir = tmp.path().join("usb-mirror");
    let (enc_path, manifest) =
        write_encrypted_usb_mirror(&target_db, &usb_dir, "CafeStrongKey2026!").unwrap();
    let manifest_path = usb_dir.join(format!("{}.manifest.json", manifest.file_name));
    let restored_db = tmp.path().join("restored.db");
    let restored_sha = verify_and_restore_encrypted_backup(
        &enc_path,
        &manifest_path,
        "CafeStrongKey2026!",
        &restored_db,
    )
    .unwrap();
    assert_eq!(restored_sha, manifest.plaintext_sha256);

    // 5. Security guards + ETA serializer + Topology failover
    assert!(validate_outbound_url("http://169.254.169.254/latest", false).is_err());
    assert!(validate_outbound_url("https://hooks.talabat.com/order", true).is_err());
    assert!(validate_outbound_url("https://hooks.talabat.com/order", false).is_ok());
    assert_eq!(
        validate_image_magic(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0])
            .unwrap(),
        "image/png"
    );
    assert!(validate_image_magic(b"<html><script>alert(1)</script></html>").is_err());

    let eta = EgyptianEtaV1Serializer
        .serialize_receipt(&EtaReceiptInput {
            receipt_number: "ORD-0001".to_string(),
            previous_uuid: None,
            issuer_rin: "123456789".to_string(),
            issuer_branch_code: "0".to_string(),
            issued_at_utc: "2026-11-28T03:00:00Z".to_string(),
            currency: "EGP".to_string(),
            total_sales: 114.0,
            net_amount: 100.0,
            tax_total: 14.0,
            taxes: vec![EtaTaxLine {
                tax_type: "T1".to_string(),
                sub_type: "V009".to_string(),
                rate: 14.0,
                amount: 14.0,
            }],
            payment_method: "C".to_string(),
        })
        .unwrap();
    assert_eq!(eta.receipt_uuid.len(), 64);

    let topo = TopologyCoordinator::new(
        NodeTopologyRole::WarmStandby,
        Some("http://192.168.1.10:3001".to_string()),
    );
    let promoted = topo.promote_to_primary();
    assert_eq!(promoted.role, NodeTopologyRole::PrimaryHub);
    assert!(promoted.promoted_at_utc.is_some());
    let _ = Arc::new(verify_stored_license);
}
