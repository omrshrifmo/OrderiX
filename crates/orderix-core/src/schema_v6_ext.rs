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
        ",
    )?;
    Ok(())
}
