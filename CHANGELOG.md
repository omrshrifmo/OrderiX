# Changelog

All notable changes to **OrderiX** are documented in this file.

## [6.2.0] - 2026-12-12

### Added

- OrderiX v6.2.0 — B9 completion, hardened wizard flows, OpenUI/A2UI BI cards

### Changed

- complete version surfaces in README and owner UI, regenerate changelog
- Merge pull request #15 from omrshrifmo/feat/v6.2.0

### Fixed

- complete version bump, translate new keys in all locales, isolate merchant test DB
- run B9 panel hooks unconditionally, gate render after hooks
- Axum 0.8 route syntax and set-state-in-effect lint fixes for CI
- collapse nested ifs in license-grace and restore guards for clippy -D warnings

## [6.1.1] - 2026-12-12

### Added

- complete W1 auth/RBAC, O1 exemptions, O4 precision migration, and O6 clippy lints
- merge W1 security, O1 auth, O4 precision, and O6 clippy lints
- complete W3 orders, cash, KDS/WS, hospitality routes, and /lite
- merge W3 orders, cash, KDS, /ws/kds, and /lite
- wire W2a catalog, inventory, printers/assets, and tax routes
- merge W2a catalog, inventory, BOM, tax packs, and printers/assets
- complete finance, HR/O5 statutory payroll, integrations, and db-tools routes
- merge W2b finance, HR/O5 statutory payroll, integrations, and db-tools
- complete desktop IPC adapter, native startup error dialog, and ESC/POS print routes
- merge W4 Tauri IPC adapter, native dialogs, and Arabic ESC/POS print routes
- W6 UI/UX polish, responsive POS, semantic theming, and license gate
- merge W6 responsive POS, app shell, theme tokens, and distinct operations tabs
- complete W5 Arabic/RTL localization, Cairo font, and CI guards
- merge W5 Arabic/RTL localization, Cairo font, and CI guards
- complete Flo to OrderiX rebrand across UI, printers, services, scripts, and docs
- merge W7 Flo -> OrderiX rebrand across locales, services, printing, and packaging
- implement B9 polish items (DI outcomes, solver config, statutory exports, adoption & productization)

### Changed

- add seeded v6.1.0 SQLite upgrade snapshots
- allow 405 Method Not Allowed on POST-only endpoints in GET probe
- add visibility-aware polling and isolate 1s clocks
- merge W8 visibility-aware polling, isolated 1s clocks, and shared KDS clock
- add sharded Playwright worker-server, auth helpers, and CI route parity test
- merge E2E testing track and CI route parity test
- wire test:visibility-polling and test:ci-route-parity in package.json
- fix Arabic shaping expectation for مرحبا (ح initial, ب medial)
- fix e2e project target and pin deb build to ubuntu-22.04
- remove invalid playwright --project=chromium and raise rust timeout to 45m
- run playwright with --project=legacy-e2e
- set E2E_LEGACY_SINGLE_SERVER=1 for playwright legacy-e2e
- add 5s read timeout to mock TCP listener
- fix wave0 version/auth asserts and serialize legacy Playwright in CI
- build Linux packages on ubuntu-24.04 for AppImage bundler

### Fixed

- resolve remaining conflict marker in db.ts and HashMap import in frontend_parity.rs
- deduplicate parity, kds-info, and receipt-asset routes
- bump v6.1.1, harden deb/ipa packaging, hold eslint 10, and enforce pre-migration DB backups
- extract OperationsV6View so Next.js page.tsx has no custom props
- restore useTranslations in customer-display and call-center while preserving W8 clocks
- resolve route parity, WS /kds, and native stub mismatches
- wrap B9 finance-pulse statutory buttons and update Tauri 6.1.1 schemas
- isolate per-page settings and fix FloorplanEditor default floor
- resolve CI lint, rustfmt, and markdownlint gate failures
- initialize remaining localStorage state lazily in B9ProductizationPanel
- invoke tr() in finance page for Arabic localization check
- align finance page enterprise-suite check with useTranslations
- format Rust workspace crates and align owner-pulse i18n check
- align owner-pulse i18n check and intel_v60 outcome timestamp
- authenticate print routes tests as owner and start e2e server in browser script
- authenticate wave1-3 forensic calls, seed WPS IBAN, clean clippy dead code

## [6.1.0] - 2026-12-07

### Added
- **Sprint A — Core Ledger & Telemetry Integrity:** Blind Z-report `i64` minor-unit math, retired legacy `REAL` columns, intelligence/MCP `6.1.0` contract alignment, and offline replay hardening.
- **Sprint B — Zero-Entry Finance, KSA WPS & Hospitality:** Zero-Entry Finance Pulse UI, KSA WPS SIF payroll export, Hotel PMS connectors (FIAS + Oracle OHIP), and OpenWQ live dispatch.
- **Sprint C — Mobile UniFFI, iOS `.ipa` & Turnkey Kiosk Parity:** Flutter UniFFI live catalog bridge, static-linked `liborderix_uniffi.a` iOS `.ipa` (`OrderiX-ios-pos.ipa` with post-build symbol & `> 1 MB` verification), KDS 4-lane filters, QR Pay-at-Table, and Call Center dispatch.
- **Sprint D — 1-Click Migration Wizards, Iroh P2P Soak & `ix-abi v1` Partner SDK:**
  - Guided 1-Click Migration Wizards (catalog, recipes/BOM, customers, suppliers, COA, opening balances) from Odoo, QuickBooks, Zoho, Foodics, Loyverse, Daftra, and Excel/CSV with dry-run validation and atomic batch rollback.
  - 8-node concurrent multi-branch Iroh P2P QUIC CRDT soak test verifying menu sync, stock transfers, consolidated P&L, zero data loss, and `< 64 MB` bounded RAM growth.
  - Public `ix-abi v1` `.orxmod` Partner SDK (`scripts/orxmod-sdk.mjs`), capability/Ed25519 signing guide, and working `orx-starter-loyalty` + `orx-industrial-mrp` starter templates.

## [6.0.0] - 2026-12-05

### Added
- **Pure-Rust 11-Crate Kernel & `ix-abi v1`:** Offline-first Tauri 2 + `orderix-core` Axum runtime, UniFFI Flutter/iOS bridge (`MethodChannel`), and `.orxmod` WASI plugin ABI.
- **Zero-Entry Finance, Egypt Tax Pack & MENA Payroll:** Automated 1/30th daily overhead accruals, blind cash Z-report Over/Short GL posting, WhatsApp/Camera supplier receipt OCR inbox, Egypt Monthly VAT, Quarterly Form 41 WHT, EAS 24 Deferred Tax, EAS 13 FX Revaluation, Shareholder Equity Ledger, and 1-click Egypt NOSI / KSA GOSI payroll.
- **Decision Intelligence & 5 Pure-Rust OR Solvers:** `augurs-ets` + `augurs-mstl` + `augurs-changepoint` forecasting, Clarabel QP psychological pricing, MILP rostering, Transfer LP, VRP multi-driver dispatch, and append-only `di_decision_ledger` + `di_decision_outcomes`.
- **OpenWQ Omnichannel & External MCP 2026-07-28:** Meta IG/FB comment-to-DM, WhatsApp Cloud API, unified inbox, and bilingual Owner MCP `6.0.0`.

## [5.0.0] - 2026-11-30

### Added
- **Tauri 2 + Rust `orderix-core` Runtime:** Native desktop shell, SQLite WAL engine, and local orchestration on ports `:3001` (API), `:3002` (KDS), `:3003` (Server App), and `:3009` (Control/Health).
- **Bundled Standalone Node SEA Sidecars:** `orderix-api-worker` and lazy-loaded `orderix-wa-worker` packaged as Single Executable Applications — zero Tauri 2 and zero Node.js prerequisite on Windows.
- **6 Role-Gated Workspaces:** Cashier/POS, KDS, Server App, Manager/Back-Office, Owner Dashboard, and Customer PWA with backend-authoritative RBAC and audit attribution.
- **Automated POS-First Unified BOM & ERP:** Real-time ingredient depletion, configurable refund BOM restoration toggle, Weighted Average Cost (WAC) → COGS, and 1-click Draft Purchase Orders on low-stock thresholds.
- **Arabic `GS v 0` Monochrome Thermal Raster Printing:** Pixel-accurate ESC/POS raster printing for 58mm, 76mm, and 80mm printers with `ESC p` cash drawer kick and auto-cut.
- **Global Localization & Compliance:** 32 UI locales, 245 countries, 162 currencies, data-only tax packs, and Egyptian Tax Authority (ETA) e-Receipt hooks.
- **High-Capacity History & Failover:** Verified 365,000-order / 40,000-item SQLite WAL permanence and Warm Standby local failover.
- **Dual Ed25519 Licensing:** Offline cryptographic verification for `.flolic` and `.orxlic` license files.
- **Zero-Cost Remote Access:** Built-in Iroh 1.x peer-to-peer tunneling and Cloudflare Quick Tunnel support.
- **Multi-Surface Ecosystem:** OrderiX Desktop (Windows x64 NSIS, Linux amd64 AppImage), OrderiX Owner Desktop (Windows x64), Owner & Customer Android APKs, Conditional Loyalty + Customer PWA, and `orderix-owner-mcp.cjs`.
- **Live-Cafe Migration & Encrypted Backups:** Zero-downtime live-cafe migration, CMD/PowerShell rollback scripts, and AES-256-GCM USB backups.
