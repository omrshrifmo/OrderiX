<p align="center">
  <img src="logo/OrderiX.svg" alt="OrderiX Logo" width="120" />
</p>

<h1 align="center">OrderiX v6.1.0</h1>

<p align="center">
  <strong>Offline-First Restaurant &amp; Cafe POS, Unified BOM/ERP, and Multi-Device Operations Platform</strong><br />
  Powered by Tauri 2 and a pure-Rust kernel (<code>orderix-core</code>) with an optional lazy-loaded WhatsApp sidecar — zero external Node.js prerequisite on Windows, macOS, or Linux.
</p>

<p align="center">
  <a href="https://github.com/omrshrifmo/OrderiX/releases/tag/v6.1.0">Release v6.1.0</a> •
  <a href="docs/README.md">Documentation</a> •
  <a href="CHANGELOG.md">Changelog</a> •
  <a href="SECURITY.md">Security</a> •
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

---

## Architecture Overview

OrderiX v6.1.0 runs on a native **Tauri 2 + pure-Rust (`orderix-core`)** 11-crate desktop core with an optional lazy-loaded WhatsApp sidecar:

- **`orderix-core` (Rust / Tauri 2):** Native desktop shell, SQLite WAL engine, thermal rasterizer, and local HTTP/WebSocket orchestration on ports `:3001` (API), `:3002` (KDS), `:3003` (Server App), and `:3009` (Control/Health) — no Node SEA runtime required for core routes.
- **`orderix-wa-worker` (Optional Lazy-Loaded Sidecar):** On-demand WhatsApp integration worker, spawned only when configured.
- **Static Frontend (`frontend/`):** Next.js 16 + React 19 statically exported for desktop and served locally with zero runtime Next.js server overhead.

---

## Key Capabilities

- **6 Role-Gated Workspaces:** Cashier / POS, Kitchen Display System (KDS), Server App, Manager / Back-Office, Owner Dashboard, and Customer PWA — enforced by backend-authoritative RBAC and audit attribution.
- **Automated POS-First Unified BOM &amp; ERP:** Real-time ingredient depletion on sale, configurable refund BOM restoration toggle, Weighted Average Cost (WAC) → COGS tracking, and 1-click Draft Purchase Orders on low-stock thresholds.
- **Arabic `GS v 0` Monochrome Thermal Raster Printing:** Pixel-accurate ESC/POS raster printing for 58mm, 76mm, and 80mm thermal printers with `ESC p` cash drawer kick and auto-cut.
- **Global Localization &amp; Compliance:** 32 UI locales (including full RTL Arabic), 245 countries, 162 currencies, data-only tax packs, and Egyptian Tax Authority (ETA) e-Receipt hooks.
- **High-Capacity Permanent History:** Tested for 365,000+ orders and 40,000+ menu/inventory items in local SQLite WAL storage.
- **Warm Standby Failover:** Automatic local network standby replication for uninterrupted floor operations.
- **Dual Ed25519 Licensing:** Offline cryptographic license verification supporting both `.flolic` and `.orxlic` license formats.
- **Zero-Cost Remote Access:** Built-in **Iroh 1.x** peer-to-peer tunneling and **Cloudflare Quick Tunnel** support for remote owner monitoring without port forwarding or VPS costs.
- **Multi-Surface Ecosystem:**
  - **OrderiX Desktop** (Windows x64 NSIS installer &amp; Linux amd64 AppImage)
  - **OrderiX Owner Desktop** (Windows x64)
  - **OrderiX Owner &amp; Customer Android APKs**
  - **Conditional Loyalty + Customer PWA**
  - **`orderix-owner-mcp`** (`orderix-owner-mcp.cjs` MCP server for AI-assisted owner operations)
- **Zero-Downtime Live-Cafe Migration &amp; Backups:** Seamless upgrade path from legacy installations, CMD/PowerShell rollback scripts, and **AES-256-GCM** encrypted USB backups.

---

## Download &amp; Installation

Pre-built binaries, installers, mobile packages, and checksums for **v6.1.0** are available on the [v6.1.0 Release Page](https://github.com/omrshrifmo/OrderiX/releases/tag/v6.1.0), including:

- `OrderiX_6.1.0_x64-setup.exe` (+ `.sig`, `< 65 MB`) — Windows Desktop POS NSIS Installer
- `OrderiX_6.1.0_universal.dmg` (`OrderiX.app.tar.gz` + `.sig`) — macOS Universal Desktop POS
- `OrderiX_6.1.0_amd64.AppImage` (+ `.sig`), `.deb`, `.rpm`, `.pkg.tar.zst` — Linux Desktop &amp; CLI Packages
- `OrderiX.Owner_6.1.0_x64-setup.exe` — Windows Owner Desktop
- `app-arm64-v8a-release.apk`, `app-armeabi-v7a-release.apk`, `app-x86_64-release.apk` (+ `.idsig`) — Android Split-ABI APKs
- `OrderiX-ios-pos.ipa` (+ `.sha256`) &amp; `liborderix_uniffi.a` — iOS POS Package with linked UniFFI kernel
- `orderix-owner-mcp.cjs` — Owner MCP Server (`v6.1.0`)
- `SHA256SUMS.txt` &amp; `latest.json` — Checksums and Ed25519-signed 3-OS updater manifest

Verify downloads against `SHA256SUMS.txt` before deployment.

---

## Development Quick Start

Requires **Node.js 22+** and **Rust** toolchain for Tauri/native builds.

```sh
npm run clean            # Free ports 3001, 3002, 3003
npm run build            # Compile TypeScript backend
npm run build:frontend   # Export static Next.js frontend
npm run lint             # Lint backend and frontend
npm test                 # Run test suite
```

---

## Documentation

- [Documentation Index](docs/README.md) — Architecture, ADRs, guides, and API/schema references
- [Documentation Policy](DOCUMENTATION.md) — Rules for maintaining `docs/`
- [Agent Guide](AGENTS.md) — Repository invariants, sharp edges, and verification commands
- [Changelog](CHANGELOG.md) — Release history
- [Security Policy](SECURITY.md) — Vulnerability reporting and security boundaries
- [Contributing](CONTRIBUTING.md) &amp; [Code of Conduct](CODE_OF_CONDUCT.md)
