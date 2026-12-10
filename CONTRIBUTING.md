# Contributing to OrderiX (`v6.1.1`)

OrderiX is a proprietary commercial POS/ERP platform (`omrshrifmo/OrderiX`) governed by [LICENSE](LICENSE).

## Development Workflow

1. **Requirements:** Rust (stable, Edition 2024), Node.js `>=22.12.0`.
2. **Modular Crates:** Keep modules focused (`~300–600 LOC` max) in `crates/orderix-*`. Never add `.unwrap()` or `.expect()` in `crates/*/src/` runtime paths.
3. **Database & Migrations:** Add append-only numbered migrations in `crates/orderix-db/migrations/`. All financial amounts use `i64` minor units and inventory/BOM quantities use `i64` micro-units (`1e6`).
4. **Verification Before Commit:**
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo fmt --check`
   - `cargo test --workspace`
   - `cargo audit`
   - `npm run lint && npm run docs:check && npm run i18n:check`
5. **Conventional Commits:** Use `feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`.
