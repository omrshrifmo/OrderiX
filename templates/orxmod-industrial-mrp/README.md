# `orx-industrial-mrp` (Optional Industrial / MRP `.orxmod` Add-On)

Demonstrates how resellers ship an optional Industrial / Manufacturing Resource Planning (MRP) vertical extension (work orders, shop-floor routing, lot/batch tracking) without modifying the core `9.90 MB` OrderiX binary.

- Reads `v_orders_summary` and `v_bom_variance` via `ix-abi v1` read-only host views.
- Persists state strictly under `mod_industrial_mrp_*` tables (`schema.sql`).
- Runs inside a `4 MB` / `25M` fuel / `500 ms` epoch WASI sandbox.
