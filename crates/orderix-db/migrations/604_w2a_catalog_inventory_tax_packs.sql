-- W2a: Catalog, Inventory, BOM, Stocktake, Purchasing, HACCP, Tax Packs, and Receipt Assets
-- Idempotent forward migration (604)

CREATE TABLE IF NOT EXISTS migration_import_batches (
    batch_id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'committed',
    inserted_records_json TEXT NOT NULL,
    row_count INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    rolled_back_at_ms INTEGER
);

CREATE TABLE IF NOT EXISTS recipes (
    id TEXT PRIMARY KEY,
    product_id TEXT NOT NULL,
    yield_quantity REAL NOT NULL DEFAULT 1,
    yield_micro INTEGER NOT NULL DEFAULT 1000000,
    prep_loss_percent REAL DEFAULT 0,
    version INTEGER DEFAULT 1,
    notes TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_recipes_product ON recipes(product_id);

CREATE TABLE IF NOT EXISTS recipe_items (
    id TEXT PRIMARY KEY,
    recipe_id TEXT NOT NULL REFERENCES recipes(id) ON DELETE CASCADE,
    supply_id TEXT NOT NULL,
    quantity REAL NOT NULL DEFAULT 0,
    quantity_micro INTEGER NOT NULL DEFAULT 0,
    unit TEXT NOT NULL DEFAULT 'g',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_recipe_items_recipe ON recipe_items(recipe_id);

CREATE TABLE IF NOT EXISTS prep_recipes (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    output_target_type TEXT NOT NULL DEFAULT 'inventory',
    output_target_id TEXT NOT NULL,
    yield_quantity REAL NOT NULL DEFAULT 1,
    yield_micro INTEGER NOT NULL DEFAULT 1000000,
    yield_unit TEXT NOT NULL DEFAULT 'kg',
    prep_time_minutes REAL NOT NULL DEFAULT 15,
    labor_rate_per_hour REAL NOT NULL DEFAULT 60,
    labor_rate_minor INTEGER NOT NULL DEFAULT 6000,
    shelf_life_hours INTEGER NOT NULL DEFAULT 48,
    storage_area TEXT NOT NULL DEFAULT 'Walk-In Chiller',
    notes TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS prep_recipe_components (
    id TEXT PRIMARY KEY,
    prep_recipe_id TEXT NOT NULL REFERENCES prep_recipes(id) ON DELETE CASCADE,
    target_type TEXT NOT NULL DEFAULT 'inventory',
    target_id TEXT NOT NULL,
    component_name TEXT NOT NULL DEFAULT '',
    unit TEXT NOT NULL DEFAULT 'g',
    net_quantity REAL NOT NULL DEFAULT 0,
    net_quantity_micro INTEGER NOT NULL DEFAULT 0,
    waste_pct REAL NOT NULL DEFAULT 0,
    waste_bps INTEGER NOT NULL DEFAULT 0,
    gross_quantity REAL NOT NULL DEFAULT 0,
    gross_quantity_micro INTEGER NOT NULL DEFAULT 0,
    custom_unit_cost_minor INTEGER
);
CREATE INDEX IF NOT EXISTS idx_prep_recipe_components_recipe_id ON prep_recipe_components(prep_recipe_id);

CREATE TABLE IF NOT EXISTS prep_production_logs (
    id TEXT PRIMARY KEY,
    prep_recipe_id TEXT NOT NULL REFERENCES prep_recipes(id) ON DELETE CASCADE,
    batch_lot_number TEXT NOT NULL,
    batches_multiplier REAL NOT NULL DEFAULT 1,
    multiplier_micro INTEGER NOT NULL DEFAULT 1000000,
    produced_quantity REAL NOT NULL DEFAULT 0,
    produced_micro INTEGER NOT NULL DEFAULT 0,
    total_batch_cost REAL NOT NULL DEFAULT 0,
    total_batch_cost_minor INTEGER NOT NULL DEFAULT 0,
    unit_cost REAL NOT NULL DEFAULT 0,
    unit_cost_minor INTEGER NOT NULL DEFAULT 0,
    haccp_batch_id TEXT,
    produced_by TEXT NOT NULL,
    produced_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_prep_production_logs_recipe_id ON prep_production_logs(prep_recipe_id);

CREATE TABLE IF NOT EXISTS supply_movements (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    supply_id TEXT NOT NULL,
    quantity_delta REAL NOT NULL DEFAULT 0,
    delta_micro INTEGER NOT NULL DEFAULT 0,
    movement_type TEXT NOT NULL,
    unit TEXT NOT NULL DEFAULT 'each',
    stock_after REAL NOT NULL DEFAULT 0,
    stock_after_micro INTEGER NOT NULL DEFAULT 0,
    reason TEXT,
    actor_user_id TEXT NOT NULL,
    reference_type TEXT,
    reference_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_supply_movements_supply_created ON supply_movements(supply_id, created_at, id);
CREATE INDEX IF NOT EXISTS idx_supply_movements_reference ON supply_movements(reference_type, reference_id);

CREATE TABLE IF NOT EXISTS inventory_movements (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    product_id TEXT NOT NULL,
    quantity_delta REAL NOT NULL DEFAULT 0,
    delta_micro INTEGER NOT NULL DEFAULT 0,
    movement_type TEXT NOT NULL,
    reference_type TEXT,
    reference_id TEXT,
    reason TEXT,
    actor_user_id TEXT NOT NULL,
    stock_after REAL NOT NULL DEFAULT 0,
    stock_after_micro INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_inventory_movements_product_created ON inventory_movements(product_id, created_at, id);
CREATE INDEX IF NOT EXISTS idx_inventory_movements_reference ON inventory_movements(reference_type, reference_id);

CREATE TABLE IF NOT EXISTS stocktake_sessions (
    id TEXT PRIMARY KEY,
    reference_code TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'in_progress',
    scope TEXT NOT NULL DEFAULT 'all',
    counter_name TEXT,
    variance_threshold REAL NOT NULL DEFAULT 50,
    total_expected_value REAL NOT NULL DEFAULT 0,
    total_actual_value REAL NOT NULL DEFAULT 0,
    total_variance_value REAL NOT NULL DEFAULT 0,
    total_expected_minor INTEGER NOT NULL DEFAULT 0,
    total_actual_minor INTEGER NOT NULL DEFAULT 0,
    total_variance_minor INTEGER NOT NULL DEFAULT 0,
    notes TEXT,
    started_by TEXT NOT NULL DEFAULT 'system',
    started_at TEXT NOT NULL DEFAULT (datetime('now')),
    reconciled_by TEXT,
    reconciled_at TEXT,
    created_by TEXT NOT NULL DEFAULT 'system',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS stocktake_lines (
    id TEXT PRIMARY KEY,
    stocktake_id TEXT NOT NULL REFERENCES stocktake_sessions(id) ON DELETE CASCADE,
    target_type TEXT NOT NULL DEFAULT 'inventory',
    target_id TEXT NOT NULL,
    item_name TEXT NOT NULL,
    unit TEXT NOT NULL DEFAULT 'each',
    expected_qty REAL NOT NULL DEFAULT 0,
    actual_qty REAL NOT NULL DEFAULT 0,
    variance_qty REAL NOT NULL DEFAULT 0,
    unit_cost REAL NOT NULL DEFAULT 0,
    variance_value REAL NOT NULL DEFAULT 0,
    expected_qty_micro INTEGER NOT NULL DEFAULT 0,
    actual_qty_micro INTEGER NOT NULL DEFAULT 0,
    variance_qty_micro INTEGER NOT NULL DEFAULT 0,
    unit_cost_minor INTEGER NOT NULL DEFAULT 0,
    variance_value_minor INTEGER NOT NULL DEFAULT 0,
    variance_reason TEXT
);
CREATE INDEX IF NOT EXISTS idx_stocktake_lines_session ON stocktake_lines(stocktake_id);

CREATE TABLE IF NOT EXISTS supplier_credit_notes (
    id TEXT PRIMARY KEY,
    supplier_id TEXT NOT NULL,
    po_id TEXT,
    haccp_log_id TEXT,
    amount REAL NOT NULL DEFAULT 0,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    reason TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'applied',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_supplier_credit_notes_supplier_id ON supplier_credit_notes(supplier_id);
CREATE INDEX IF NOT EXISTS idx_supplier_credit_notes_po_id ON supplier_credit_notes(po_id);

CREATE TABLE IF NOT EXISTS supplier_ledger_entries (
    id TEXT PRIMARY KEY,
    supplier_id TEXT NOT NULL,
    entry_type TEXT NOT NULL,
    reference_id TEXT,
    amount REAL NOT NULL DEFAULT 0,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    payment_method TEXT,
    shift_session_id TEXT,
    notes TEXT,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_supplier_ledger_entries_supplier_id ON supplier_ledger_entries(supplier_id);

CREATE TABLE IF NOT EXISTS haccp_templates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    category TEXT NOT NULL,
    frequency TEXT NOT NULL DEFAULT 'daily',
    is_active INTEGER NOT NULL DEFAULT 1,
    items_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS haccp_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    template_id INTEGER NOT NULL REFERENCES haccp_templates(id),
    status TEXT NOT NULL DEFAULT 'submitted',
    score_percent REAL NOT NULL DEFAULT 100,
    has_critical_failure INTEGER NOT NULL DEFAULT 0,
    answers_json TEXT NOT NULL DEFAULT '{}',
    submitted_by TEXT,
    reviewed_by TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_haccp_runs_template ON haccp_runs(template_id);

CREATE TABLE IF NOT EXISTS haccp_tasks (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    category TEXT NOT NULL,
    station_id TEXT,
    frequency TEXT NOT NULL DEFAULT 'daily',
    target_value TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS haccp_logs (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    business_date TEXT NOT NULL,
    shift_id INTEGER,
    status TEXT NOT NULL,
    measured_value TEXT,
    completed_by TEXT NOT NULL,
    verified_by TEXT,
    verified_at TEXT,
    corrective_action TEXT,
    notes TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS country_packs (
    id TEXT PRIMARY KEY,
    publisher TEXT NOT NULL,
    country TEXT NOT NULL,
    jurisdiction TEXT NOT NULL,
    active_version_id TEXT,
    status TEXT NOT NULL DEFAULT 'installed',
    disclaimer_acknowledged_at TEXT,
    disclaimer_acknowledged_by TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS country_pack_versions (
    id TEXT PRIMARY KEY,
    pack_id TEXT NOT NULL,
    version TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    manifest_json TEXT NOT NULL,
    pack_json TEXT NOT NULL,
    digest TEXT,
    signature TEXT,
    effective_from TEXT NOT NULL,
    effective_to TEXT,
    min_flo_version TEXT NOT NULL DEFAULT '2.4.0',
    published_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'installed',
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(pack_id, version)
);
CREATE INDEX IF NOT EXISTS idx_country_pack_versions_pack ON country_pack_versions(pack_id);

CREATE TABLE IF NOT EXISTS tax_categories (
    id TEXT PRIMARY KEY,
    pack_version_id TEXT NOT NULL,
    category_id TEXT NOT NULL,
    label TEXT NOT NULL,
    default_behavior TEXT,
    definition_json TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(pack_version_id, category_id)
);
CREATE INDEX IF NOT EXISTS idx_tax_categories_pack_version ON tax_categories(pack_version_id);

CREATE TABLE IF NOT EXISTS tax_rules (
    id TEXT PRIMARY KEY,
    pack_version_id TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    label TEXT NOT NULL,
    calculation_type TEXT NOT NULL,
    rate TEXT,
    rate_bps INTEGER,
    amount TEXT,
    amount_minor INTEGER,
    applies_per TEXT,
    base_rule_ids TEXT,
    definition_json TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(pack_version_id, rule_id)
);
CREATE INDEX IF NOT EXISTS idx_tax_rules_pack_version ON tax_rules(pack_version_id);

CREATE TABLE IF NOT EXISTS tax_overrides (
    id TEXT PRIMARY KEY,
    pack_version_id TEXT NOT NULL,
    entity_type TEXT NOT NULL,
    entity_id TEXT,
    field_name TEXT NOT NULL,
    value_json TEXT NOT NULL,
    created_by_user_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_tax_overrides_pack_version ON tax_overrides(pack_version_id);

CREATE TABLE IF NOT EXISTS installed_print_templates (
    template_id TEXT PRIMARY KEY,
    pack_id TEXT NOT NULL,
    pack_version_id TEXT NOT NULL,
    country TEXT NOT NULL,
    jurisdiction TEXT NOT NULL,
    display_name TEXT NOT NULL,
    paper_widths_json TEXT NOT NULL,
    renderer_json TEXT NOT NULL,
    template_payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'installed',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_installed_print_templates_pack_version ON installed_print_templates(pack_version_id);

CREATE TABLE IF NOT EXISTS tax_config_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    action TEXT NOT NULL,
    pack_id TEXT,
    pack_version_id TEXT,
    override_id TEXT,
    actor_user_id TEXT,
    details_json TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS receipt_assets (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL DEFAULT 'receipt_logo',
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_receipt_assets_kind ON receipt_assets(kind, id);
