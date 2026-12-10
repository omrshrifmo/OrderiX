use anyhow::Result;
use rusqlite::Connection;

/// Idempotently creates v6.0.0 operational extension tables for finance, card replacement,
/// print routing, omnichannel inbox/aggregators, workforce/LMS, and F&B/retail verticals.
pub fn ensure_v6_extended_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS cashless_intents (
            intent_id TEXT PRIMARY KEY,
            layer TEXT NOT NULL,
            order_id TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            currency TEXT NOT NULL,
            merchant_alias TEXT NOT NULL,
            qr_payload TEXT NOT NULL,
            payment_url TEXT,
            offline_capable INTEGER NOT NULL DEFAULT 0,
            mdr_bps INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'PENDING',
            provider_ref TEXT,
            created_at_ms INTEGER NOT NULL,
            settled_at_ms INTEGER
        );

        CREATE TABLE IF NOT EXISTS stored_value_accounts (
            account_id TEXT PRIMARY KEY,
            account_kind TEXT NOT NULL,
            customer_id TEXT NOT NULL,
            balance_minor INTEGER NOT NULL DEFAULT 0,
            credit_limit_minor INTEGER NOT NULL DEFAULT 0,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS fixed_assets (
            asset_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            cost_minor INTEGER NOT NULL,
            salvage_minor INTEGER NOT NULL DEFAULT 0,
            useful_life_months INTEGER NOT NULL,
            accumulated_dep_minor INTEGER NOT NULL DEFAULT 0,
            acquired_at_ms INTEGER NOT NULL,
            last_dep_at_ms INTEGER
        );

        CREATE TABLE IF NOT EXISTS lease_contracts (
            lease_id TEXT PRIMARY KEY,
            lessor_name TEXT NOT NULL,
            monthly_payment_minor INTEGER NOT NULL,
            remaining_months INTEGER NOT NULL,
            discount_rate_bps INTEGER NOT NULL,
            rou_asset_minor INTEGER NOT NULL,
            lease_liability_minor INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS bank_statement_lines (
            line_id TEXT PRIMARY KEY,
            source_format TEXT NOT NULL,
            tx_date TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            reference TEXT NOT NULL,
            matched_payment_id TEXT,
            matched_status TEXT NOT NULL DEFAULT 'UNMATCHED'
        );

        CREATE TABLE IF NOT EXISTS intercompany_eliminations (
            elim_id TEXT PRIMARY KEY,
            from_branch TEXT NOT NULL,
            to_branch TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            memo TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS printer_routes (
            printer_id TEXT PRIMARY KEY,
            transport TEXT NOT NULL,
            endpoint TEXT NOT NULL,
            failover_printer_id TEXT,
            health_status TEXT NOT NULL DEFAULT 'ONLINE',
            last_error TEXT
        );

        CREATE TABLE IF NOT EXISTS unified_inbox (
            msg_id TEXT PRIMARY KEY,
            channel TEXT NOT NULL,
            sender_id TEXT NOT NULL,
            direction TEXT NOT NULL,
            body TEXT NOT NULL,
            order_id TEXT,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS aggregator_orders (
            ext_order_id TEXT PRIMARY KEY,
            platform TEXT NOT NULL,
            branch_id TEXT NOT NULL,
            gross_minor INTEGER NOT NULL,
            commission_minor INTEGER NOT NULL,
            status TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sop_checklists (
            checklist_id TEXT PRIMARY KEY,
            role TEXT NOT NULL,
            shift_phase TEXT NOT NULL,
            steps_json TEXT NOT NULL,
            completed_by TEXT,
            completed_at_ms INTEGER
        );

        CREATE TABLE IF NOT EXISTS lms_modules (
            module_id TEXT PRIMARY KEY,
            trigger_mistake TEXT NOT NULL,
            title_en TEXT NOT NULL,
            title_ar TEXT NOT NULL,
            lesson_md TEXT NOT NULL,
            pass_score INTEGER NOT NULL DEFAULT 80
        );

        CREATE TABLE IF NOT EXISTS lms_completions (
            completion_id INTEGER PRIMARY KEY AUTOINCREMENT,
            employee_id TEXT NOT NULL,
            module_id TEXT NOT NULL,
            score INTEGER NOT NULL,
            completed_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS attendance_logs (
            log_id INTEGER PRIMARY KEY AUTOINCREMENT,
            employee_id TEXT NOT NULL,
            branch_id TEXT NOT NULL,
            event_type TEXT NOT NULL,
            active_effort_score INTEGER NOT NULL DEFAULT 100,
            recorded_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS entertainment_sessions (
            session_id TEXT PRIMARY KEY,
            station_name TEXT NOT NULL,
            table_or_folio_id TEXT NOT NULL,
            rate_per_min_minor INTEGER NOT NULL,
            started_at_ms INTEGER NOT NULL,
            ended_at_ms INTEGER,
            billed_minor INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'ACTIVE'
        );

        CREATE TABLE IF NOT EXISTS reservations (
            reservation_id TEXT PRIMARY KEY,
            customer_name TEXT NOT NULL,
            customer_phone TEXT NOT NULL,
            party_size INTEGER NOT NULL,
            reserved_at_ms INTEGER NOT NULL,
            table_id TEXT,
            status TEXT NOT NULL DEFAULT 'WAITLIST'
        );

        CREATE TABLE IF NOT EXISTS layaways (
            layaway_id TEXT PRIMARY KEY,
            customer_id TEXT NOT NULL,
            total_minor INTEGER NOT NULL,
            paid_minor INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'OPEN',
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS serial_rma_records (
            serial_no TEXT PRIMARY KEY,
            sku_id TEXT NOT NULL,
            customer_id TEXT,
            warranty_until_ms INTEGER NOT NULL,
            rma_status TEXT NOT NULL DEFAULT 'ACTIVE'
        );

        CREATE TABLE IF NOT EXISTS virtual_brands (
            brand_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            parent_branch_id TEXT NOT NULL,
            commission_bps INTEGER NOT NULL DEFAULT 0,
            active INTEGER NOT NULL DEFAULT 1
        );

        CREATE TABLE IF NOT EXISTS franchise_royalties (
            royalty_id TEXT PRIMARY KEY,
            branch_id TEXT NOT NULL,
            period_label TEXT NOT NULL,
            gross_sales_minor INTEGER NOT NULL,
            royalty_bps INTEGER NOT NULL,
            royalty_due_minor INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS recurring_overheads (
            overhead_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            category TEXT NOT NULL,
            monthly_amount_minor INTEGER NOT NULL,
            expense_account_code TEXT NOT NULL DEFAULT '5200',
            accrual_account_code TEXT NOT NULL DEFAULT '2150',
            last_accrued_date TEXT,
            active INTEGER NOT NULL DEFAULT 1,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS supplier_receipt_inbox (
            receipt_id TEXT PRIMARY KEY,
            source_channel TEXT NOT NULL,
            supplier_name TEXT NOT NULL,
            supplier_tax_id TEXT,
            gross_minor INTEGER NOT NULL,
            vat_minor INTEGER NOT NULL DEFAULT 0,
            wht_minor INTEGER NOT NULL DEFAULT 0,
            net_payable_minor INTEGER NOT NULL,
            raw_ocr_json TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'PENDING',
            posted_journal_id TEXT,
            created_at_ms INTEGER NOT NULL,
            posted_at_ms INTEGER
        );

        CREATE TABLE IF NOT EXISTS fiscal_period_locks (
            period_label TEXT PRIMARY KEY,
            locked_by TEXT NOT NULL,
            locked_at_ms INTEGER NOT NULL,
            reason TEXT
        );

        CREATE TABLE IF NOT EXISTS budget_targets (
            budget_id TEXT PRIMARY KEY,
            period_label TEXT NOT NULL,
            metric_key TEXT NOT NULL,
            target_minor INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS shareholder_ledger (
            entry_id TEXT PRIMARY KEY,
            shareholder_id TEXT NOT NULL,
            shareholder_name TEXT NOT NULL,
            ownership_bps INTEGER NOT NULL,
            entry_kind TEXT NOT NULL,
            amount_minor INTEGER NOT NULL,
            period_label TEXT,
            created_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS promotions (
            promo_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            promo_type TEXT NOT NULL,
            discount_bps INTEGER NOT NULL DEFAULT 0,
            fixed_discount_minor INTEGER NOT NULL DEFAULT 0,
            start_hour INTEGER,
            end_hour INTEGER,
            active INTEGER NOT NULL DEFAULT 1,
            created_at_ms INTEGER NOT NULL
        );
        ",
    )?;
    let _ = conn.execute(
        "ALTER TABLE hr_employee_profiles ADD COLUMN salary_base_minor INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE hr_employee_profiles ADD COLUMN employee_advances INTEGER NOT NULL DEFAULT 0",
        [],
    );
    // Migrate legacy REAL BOM/inventory/product/supply columns to exact i64 micro/minor units when present
    let has_col = |table: &str, col: &str| -> bool {
        let mut stmt = match conn.prepare(&format!("PRAGMA table_info({table})")) {
            Ok(s) => s,
            Err(_) => return false,
        };
        stmt.query_map([], |r| r.get::<_, String>(1))
            .map(|rows| rows.filter_map(|r| r.ok()).any(|c| c == col))
            .unwrap_or(false)
    };

    let _ = conn.execute(
        "ALTER TABLE inventory_items ADD COLUMN quantity_micro INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE inventory_items ADD COLUMN price_minor INTEGER NOT NULL DEFAULT 0",
        [],
    );
    if has_col("inventory_items", "quantity") {
        let _ = conn.execute(
            "UPDATE inventory_items SET quantity_micro = CAST(ROUND(COALESCE(quantity, 0.0) * 1000000.0) AS INTEGER) WHERE quantity_micro = 0 AND COALESCE(quantity, 0.0) != 0.0",
            [],
        );
    }
    if has_col("inventory_items", "cost_per_unit") {
        let _ = conn.execute(
            "UPDATE inventory_items SET price_minor = CAST(ROUND(COALESCE(cost_per_unit, 0.0) * 100.0) AS INTEGER) WHERE price_minor = 0 AND COALESCE(cost_per_unit, 0.0) != 0.0",
            [],
        );
    }

    let _ = conn.execute(
        "ALTER TABLE supplies ADD COLUMN quantity_micro INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE supplies ADD COLUMN price_minor INTEGER NOT NULL DEFAULT 0",
        [],
    );
    if has_col("supplies", "stock_quantity") {
        let _ = conn.execute(
            "UPDATE supplies SET quantity_micro = CAST(ROUND(COALESCE(stock_quantity, 0.0) * 1000000.0) AS INTEGER) WHERE quantity_micro = 0 AND COALESCE(stock_quantity, 0.0) != 0.0",
            [],
        );
    }
    if has_col("supplies", "cost_cents") {
        let _ = conn.execute(
            "UPDATE supplies SET price_minor = COALESCE(cost_cents, 0) WHERE price_minor = 0 AND COALESCE(cost_cents, 0) != 0",
            [],
        );
    }

    let _ = conn.execute(
        "ALTER TABLE bom_components ADD COLUMN quantity_micro INTEGER NOT NULL DEFAULT 0",
        [],
    );
    if has_col("bom_components", "quantity") {
        let _ = conn.execute(
            "UPDATE bom_components SET quantity_micro = CAST(ROUND(COALESCE(quantity, 0.0) * 1000000.0) AS INTEGER) WHERE quantity_micro = 0 AND COALESCE(quantity, 0.0) != 0.0",
            [],
        );
    }

    let _ = conn.execute(
        "ALTER TABLE products ADD COLUMN price_minor INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE products ADD COLUMN cost_minor INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE products ADD COLUMN quantity_micro INTEGER NOT NULL DEFAULT 0",
        [],
    );
    if has_col("products", "price") {
        let _ = conn.execute(
            "UPDATE products SET price_minor = CAST(ROUND(COALESCE(price, 0.0) * 100.0) AS INTEGER) WHERE price_minor = 0 AND COALESCE(price, 0.0) != 0.0",
            [],
        );
    }
    if has_col("products", "cost") {
        let _ = conn.execute(
            "UPDATE products SET cost_minor = CAST(ROUND(COALESCE(cost, 0.0) * 100.0) AS INTEGER) WHERE cost_minor = 0 AND COALESCE(cost, 0.0) != 0.0",
            [],
        );
    }
    if has_col("products", "stock_quantity") {
        let _ = conn.execute(
            "UPDATE products SET quantity_micro = CAST(ROUND(COALESCE(stock_quantity, 0.0) * 1000000.0) AS INTEGER) WHERE quantity_micro = 0 AND COALESCE(stock_quantity, 0.0) != 0.0",
            [],
        );
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS di_solver_config (
            branch_id TEXT NOT NULL,
            sku_id TEXT NOT NULL DEFAULT '*',
            moq INTEGER NOT NULL DEFAULT 12,
            case_pack INTEGER NOT NULL DEFAULT 6,
            price_endings_json TEXT NOT NULL DEFAULT '[95, 99, 50]',
            driver_capacity INTEGER NOT NULL DEFAULT 4,
            sla_window_min INTEGER NOT NULL DEFAULT 30,
            updated_at_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (branch_id, sku_id)
        );",
    )?;
    crate::routes_orders_cash::ensure_w3_schema(conn)?;
    Ok(())
}
