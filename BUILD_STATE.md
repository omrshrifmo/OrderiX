# OrderiX `v6.0.0` Build State

- **Active Version:** `6.0.0` (strict version lock, Proprietary Commercial License)
- **Current Wave:** Wave 1 (Core POS, Hardware, Zero-Entry Finance, Fiscal, Card Replacement & All-OS)
- **Completed Waves:** Wave 0 (Kernel Lock, Repo Hygiene, Modular Pure-Rust Core, `/lite`, Layer 1 Kiosk Rescue)
- **Last Verified Commit:** Wave 0 committed on `main` (`wip/v5-checkpoint` ancestor verified)

## Modular Crates (`crates/`)

- `crates/orderix-db` — SQLite WAL pragmas, `VACUUM INTO` snapshot, `501`–`600` migrations, rollback, Event Bus
- `crates/orderix-fiscal` — `FiscalAdapter`, per-terminal monotonic `fiscal_sequences`, clock-drift guard, Credit Note `381`
- `crates/orderix-print` — Durable `print_jobs` queue
- `crates/orderix-abi` — `ix-abi v1` (`1.0.0`) `.orxmod` contract & Ed25519 signature verifier
- `crates/orderix-sync` — `orderix-iroh` P2P + CRDT consistency firewall
- `crates/orderix-core` — Core POS/ERP domain, `/lite` ES5 POS, `.orxlic` v6.0.0, importers, sentinel, Axum servers
- `crates/orderix-cli` — Headless CLI (`migrate`, `rollback`, `keygen`, `import`, `backup`, `restore`)

## Verified Gates

- Wave 0: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test --workspace` (15/15), `cargo audit`, `tsc --noEmit`, `docs:check`, `i18n:check`, `scale-365day`, `redos`, `cors`, `live-migration`
