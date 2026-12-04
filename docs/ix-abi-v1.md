# `ix-abi v1` Specification (`1.0.0`)

`ix-abi v1` is the frozen SemVer `1.0.0` contract governing all `.orxmod` and `wasm32-wasip2` modules running on `orderix-core` across all 26+ `iX` verticals.

## Core Guarantees

- **Zero-Idle Footprint:** Disabled modules consume `0 MB` RAM and expose `0` UI routes.
- **Namespaced Storage:** Modules may only create or mutate tables prefixed `mod_<module_id>_*`.
- **Read-Only Core Views:** Modules read core tables exclusively through typed `ix-abi v1` host views (`v_orders_summary`, `v_bom_variance`, `v_shift_closures`) and never mutate `orders`, `payments`, or `journal_lines` directly.
- **Event Bus Commands:** State-changing requests must be emitted as typed commands through the SQLite WAL Event Bus.
- **Namespaced Migrations:** Tracked in `module_migrations(module_id, version, checksum_md5, applied_at)`.
- **Crash & Resource Isolation:** Every module runs with explicit `ram_ceiling_mb`, `cpu_fuel_limit`, `epoch_timeout_ms`, and an Ed25519 signature verified against `manifest.json` and the `.wasm` SHA-256 digest.

## Manifest Schema

```json
{
  "schema_version": "1.0.0",
  "ix_abi": "1.0.0",
  "module_id": "orx-bizarch",
  "vertical": "core",
  "version": "6.0.0",
  "runtime": "wasm32-wasip2",
  "ram_ceiling_mb": 2,
  "cpu_fuel_limit": 50000000,
  "epoch_timeout_ms": 500,
  "table_prefix": "mod_bizarch_",
  "subscriptions": ["order.paid", "refund.spoiled", "shift.closed", "stock.depleted"],
  "capabilities": {
    "db_read_views": ["v_orders_summary", "v_bom_variance", "v_shift_closures"],
    "db_write_prefix": "mod_bizarch_",
    "network_outbound": false,
    "fs_access": "none"
  },
  "ed25519_signature": "<hex-signature>"
}
```
