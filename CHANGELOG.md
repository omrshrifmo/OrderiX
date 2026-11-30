# Changelog

All notable changes to **OrderiX** are documented in this file.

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
