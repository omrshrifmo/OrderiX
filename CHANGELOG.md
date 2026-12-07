# Changelog

All notable changes to **OrderiX** are documented in this file.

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
