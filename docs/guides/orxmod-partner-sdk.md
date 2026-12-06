# `ix-abi v1` `.orxmod` Partner SDK & Signing Guide

Third-party resellers and vertical integrators can extend OrderiX (`v6.1.0+`) using sandboxed `.orxmod` (`wasm32-wasip2`) modules without modifying the core `9.90 MB` binary.

## Architecture & Zero-Idle Guarantee

- **Core binary isolation:** The core `orderix-core` binary remains `9.90 MB` and ships zero vertical-specific bloat.
- **Zero-idle footprint:** Disabled `.orxmod` modules consume `0 MB` RAM and expose `0` routes.
- **Sandboxed execution:** Active modules execute inside `wasmtime` (`crates/orderix-abi/src/lib.rs`) bounded by `ram_ceiling_mb`, `cpu_fuel_limit`, and `epoch_timeout_ms`.

## Capability Model

Every `.orxmod` bundle declares its capabilities in `manifest.json` under `ix_abi: "1.0.0"`:

| Field | Rule | Purpose |
| --- | --- | --- |
| `module_id` | `orx-<name>` | Unique kebab-case module identifier |
| `table_prefix` | `mod_<id>_` | Strict SQLite table namespace (`OrxModManifest::validate_contract`) |
| `capabilities.db_read_views` | `v_orders_summary`, `v_bom_variance`, `v_shift_closures` | Read-only typed host SQLite views |
| `capabilities.db_write_prefix` | Must equal `table_prefix` | Prevents mutations to core `orders`, `payments`, or `journal_lines` |
| `capabilities.network_outbound` | `false` (default) | Outbound network access is denied unless explicitly granted |
| `capabilities.fs_access` | `"none"` or `"exports-only"` | Filesystem sandbox scope |

## Starter Templates

Two working `.orxmod` starter templates ship in `templates/`:

1. **`templates/orxmod-wasi-plugin/` (`orx-starter-loyalty`):** Minimal WASI/WAT loyalty points calculator reacting to `order.paid` and `shift.closed`.
2. **`templates/orxmod-industrial-mrp/` (`orx-industrial-mrp`):** Optional Industrial / Manufacturing Resource Planning (MRP) add-on with namespaced `mod_industrial_mrp_work_orders` and `mod_industrial_mrp_routing_steps` tables (`schema.sql`), reading `v_bom_variance` and `v_orders_summary`.

## Capability Validation & Ed25519 Signing

`orderix-abi` verifies an Ed25519 signature over the canonical string:

```text
<ix_abi>|<module_id>|<version>|<table_prefix>|<sha256_hex(wasm_bytes)>
```

Use `scripts/orxmod-sdk.mjs` (zero external dependencies) to generate keys, sign, and verify:

```bash
# 1. Generate Ed25519 partner keypair
node scripts/orxmod-sdk.mjs keygen --out-dir .keys

# 2. Validate contract & sign manifest.json + plugin.wat into a .orxmod bundle
node scripts/orxmod-sdk.mjs sign \
  --manifest templates/orxmod-industrial-mrp/manifest.json \
  --wasm templates/orxmod-industrial-mrp/plugin.wat \
  --key .keys/orxmod-signing.key.pem \
  --bundle dist/orx-industrial-mrp.orxmod

# 3. Verify signature & ix-abi v1 contract
node scripts/orxmod-sdk.mjs verify \
  --manifest templates/orxmod-industrial-mrp/manifest.json \
  --wasm templates/orxmod-industrial-mrp/plugin.wat \
  --pubkey .keys/orxmod-verify.pub.pem
```

See also the frozen ABI contract in [ix-abi-v1.md](../ix-abi-v1.md).
