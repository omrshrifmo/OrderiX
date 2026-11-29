# Changelog

## [5.0.0] - 2026-11-28
### Added
- Tauri 2 + compiled Rust Core (`crates/orderix-core/`) replacing Electron runtime.
- Unified BOM & Costing engine with 1-tap refund restock/waste loop and low-stock 1-click Draft PO generation.
- Rust high-DPI monochrome raster ESC/POS engine (`GS v 0`) with full 58mm/76mm/80mm Arabic shaping.
- 6 Role-Gated Workspaces, CoreAdmin, Owner Pulse, LocalOrderHub, Conditional Loyalty Engine, and Warm Standby Failover.
- Native compiled & signed Android APKs (`com.orderix.owner` with `liborderix_iroh.so`, `com.orderix.customer` with geofencing) and Tauri 2 Owner Desktop.
- Dual Ed25519 licensing (`.flolic` + `.orxlic`), reserved Egyptian ETA e-Receipt schema hooks, and AES-256-GCM USB backup mirroring.
