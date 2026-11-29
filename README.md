# OrderiX v5.0.0

**OrderiX** is an offline-first, local-sovereign POS, Kitchen Display System (KDS), automated BOM inventory & costing ERP, and multi-terminal cafe/restaurant operations suite powered by **Tauri 2 + Rust Core**.

## Key Capabilities
- **Rust Core & Tauri 2 Shell:** Native WebView2 (Windows) / WebKitGTK (Linux) backed by Axum HTTP/WebSocket servers (`:3001`, `:3002`, `:3003`, `:3009`), SQLite WAL single write-actor + N-reader pool, and sub-2ms in-memory 40,000-item catalog search.
- **6 Role-Gated Workspaces:** POS & Floor, Cash & Shifts, Inventory & BOM, Finance & P&L, Team & Safety, and Owner Pulse & System.
- **POS-First Unified BOM ERP:** Automatic ingredient depletion, size/modifier/swap deductions, 1-tap refund restock vs. spoiled waste, weighted-average PO costing, and 1-click low-stock Draft PO generation.
- **Thermal ESC/POS Raster Engine:** High-DPI monochrome raster (`GS v 0`) with bundled offline Arabic font shaping across full 58mm, 76mm, and 80mm thermal paper widths.
- **Local-First Suite:** CoreAdmin fleet manager, Owner Pulse + OrderiX Owner Desktop & Android APK (`com.orderix.owner` with embedded `liborderix_iroh.so`), LocalOrderHub QR/WhatsApp/delivery webhooks, Conditional Loyalty + Customer Android APK (`com.orderix.customer`), Cloudflare Protected Quick Tunnel, and Iroh 1.x P2P sync.
- **Zero-Downtime Migration & Encrypted Backups:** Read-only auto-migration from legacy `flocafe.db` into `orderix.db`, dual Ed25519 licensing (`.flolic` + `.orxlic`), AES-256-GCM USB backup mirroring, and 365-day permanent order history.
