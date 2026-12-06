-- Namespaced storage for orx-industrial-mrp (ix-abi v1)
CREATE TABLE IF NOT EXISTS mod_industrial_mrp_work_orders (
    wo_id TEXT PRIMARY KEY,
    bom_product_id TEXT NOT NULL,
    planned_qty_micro INTEGER NOT NULL,
    completed_qty_micro INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'PLANNED',
    lot_batch_no TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mod_industrial_mrp_routing_steps (
    step_id TEXT PRIMARY KEY,
    wo_id TEXT NOT NULL REFERENCES mod_industrial_mrp_work_orders(wo_id),
    workcenter_code TEXT NOT NULL,
    sequence_no INTEGER NOT NULL,
    duration_minutes INTEGER NOT NULL DEFAULT 0,
    completed_at_ms INTEGER
);
