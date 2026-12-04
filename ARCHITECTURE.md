# OrderiX Architecture (`v6.0.0`)

OrderiX is a self-hosted, offline- and local-first, then internet-connected POS/sales-first ERP, Operations Management, and Business Intelligence platform (`iX` Family Core Kernel + Flagship Vertical #1 `orderiX` F&B & Retail).

## Modular Cargo Workspace (`crates/`)

- `crates/orderix-db`: SQLite WAL connection pool, mandatory durability pragmas, `VACUUM INTO` pre-upgrade snapshots, `PRAGMA integrity_check`, 1-click rollback, and checksummed schema migrations (`500` -> `600`).
- `crates/orderix-fiscal`: Pluggable `FiscalAdapter` trait, per-terminal monotonic `fiscal_sequences`, clock-drift guard, Egypt ETA v1.2, KSA ZATCA UBL 2.1/CSID, and UUID-linked Credit Note `381`.
- `crates/orderix-print`: Pure-Rust ESC/POS + `cosmic-text` 1-bit `GS v 0` Arabic thermal rasterizer and durable SQLite `print_jobs` retry queue.
- `crates/orderix-abi`: Frozen `ix-abi v1` (`1.0.0`) SemVer `.orxmod` / WASI Component Model host contract, Ed25519 signature verification, capability enforcement, and `module_migrations`.
- `crates/orderix-sync`: Iroh 1.x P2P CRDT sync (`orderix-iroh`), LAN Warm-Standby promotion, and replication primitives.
- `crates/orderix-core`: Domain logic, SQLite WAL Event Bus, `bom` (`i64` micro-units), `finance_math` (`i64` minor units), `search` (FTS5 `<2ms`), `security`, `license` (`.orxlic`), `importers`, `sentinel` watchdog, `telemetry`, and Axum HTTP/WebSocket servers (`:3001–:3009`).
- `crates/orderix-cli`: Headless `musl`-compatible server binary, migration/rollback runner, Ed25519 `.orxlic` keygen, competitor importers, encrypted backup/restore, and 100k-order benchmark CLI.

## Core Invariants

1. **Zero-Drift Integer Math:** Currency stored as `i64` minor units (`*_minor`); BOM/stock quantities stored as `i64` micro-units (`*_micro`, `1 unit = 1,000,000`).
2. **Append-Only Ledgers:** `payments`, `payment_reversals`, `inventory_ledger`, `journal_entries`, `journal_lines`, `fiscal_documents`, and `di_decision_ledger` enforce `BEFORE UPDATE`/`BEFORE DELETE` abort triggers.
3. **Static 0ms Offline Cashier Counter:** Zero Generative UI, cloud LLM calls, or blocking network I/O on the cashier checkout path.
4. **Strict Consistency Boundaries:** Zero CRDT merges on per-terminal fiscal chains or double-entry GL.
5. **Typed Error Propagation:** Zero `.unwrap()` or `.expect()` in production runtime paths; all errors flow through typed `OrderixError` enums.
