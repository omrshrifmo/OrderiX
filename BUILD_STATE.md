# OrderiX `v6.0.0` Build State

- **Active Version:** `6.0.0` (strict version lock, Proprietary Commercial License in `LICENSE`)
- **Waves Completed (Rust Kernel + Axum + SQLite WAL + Next.js Frontend + UniFFI):**
  - Wave 0 (`ae26717`): Modular Cargo workspace (`orderix-db`, `orderix-fiscal`, `orderix-print`, `orderix-abi`, `orderix-sync`, `orderix-core`, `orderix-iroh`, `orderix-cli`), `501`–`600` migrations, `/lite` ES5 POS (`< 51,200` bytes), Layer 1 Kiosk Rescue
  - Wave 1 (`cfa31ea`): Zero-Entry EAS 1–51 GL, Egypt/ZATCA fiscal + TLV QR, 5-layer card replacement, durable `print_jobs`, `/finance-pulse` UI
  - Wave 2 (`4761c0d`): F&B/retail/Mazaj verticals, `augurs-ets` + `good_lp`/`microlp` + `clarabel` OR solvers, DMN 1.5 Shadow Mode, Safe GenUI, payroll/CCTV/RBAC, `/intelligence` UI
  - Wave 3 & Forensic Gates (`f1732aa`): `:3011` proxy retired (`240` routes native SQLite), `wasmtime` fuel/epoch sandbox, `OpenWQ` local messaging + SMS/SMTP failover, AI Red-Team guardrails, MCP `2026-07-28`, PDPL/DR, `/operations-v6` UI, `ServeDir` static export + `orderix-cli serve --e2e-seed`, `test/load/soak_simulation.js`, `docs/merchant-kit/`
  - Release Readiness (`47f20d7` + final closure): `crates/orderix-uniffi` Mozilla `UniFFI` bridge + `mobile/flutter-pos/` + `mobile/ios-pos/`, `.github/workflows/release.yml` multi-OS/mobile matrix, `scripts/bench/` 1-command hardware runners, pure-Rust E2E SQLite CRUD + RBAC parity (`orderix-cli serve --e2e-seed`)
- **Verified Local Gates:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` (0 issues), `cargo test --workspace` (19 passed / 25 suites), `cargo audit`, `npx tsc --noEmit`, `npm run lint`, `npm run docs:check`, `npm run i18n:check`, `test:scale-365day` (1.546ms / 0.160ms), `test:live-migration-recovery`, `test:enterprise-suite` (Sections 1-25), `soak_simulation.js` (210,190 ops / 69 MB RSS), `scripts/bench/*.sh` dry-run verified
- **Verified Remote CI (`bc07e25`):** [CI #47483409544](https://github.com/omrshrifmo/OrderiX/actions/runs/47483409544) — **4/4 green** (Rust Core & Clippy, Docs Check, Hygiene/Anti-Stub/Release Config, Linux Lint/Build/i18n/Integration + full Playwright E2E)
- **Pending Physical Hardware Desk Runs:** See [BENCH_PENDING.md](BENCH_PENDING.md).
