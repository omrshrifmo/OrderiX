# Active Environment & Dependency Fallbacks

This document records active environmental or upstream constraints and the supported fallback used in the current build.

## Restricted Egress Lockfile Regeneration

- **Constraint:** Sandboxed build environments with restricted npm tarball egress may block fetching `@tailwindcss/oxide-wasm32-wasi` when running `npm install --package-lock-only` inside `frontend/`.
- **Supported fallback:** `frontend/package-lock.json` pins the Tailwind CSS package trio to their committed versions so offline builds succeed using the existing dependency tree (`NEXT_BUILD_MODE=desktop npm --prefix frontend run build`). Lockfile upgrades for `@tailwindcss/*` run on network-open CI runners.

## Native GenUI Renderer

- **Constraint:** `@openuidev/react-lang` is not bundled in the offline dependency tree.
- **Supported fallback:** When `NEXT_PUBLIC_ORDERIX_GENUI=1` is enabled, the frontend renders business intelligence cards through the built-in native renderer backed by the Rust `SafeGenUiCard` pipeline (`GET /api/intel/genui`), matching `ALLOWED_GENUI_COMPONENTS` without external runtime dependencies.

## Transitive Audit Exceptions

- **npm dev/tooling Advisories:** `unzipper` (transitive via `exceljs`) and `katex` (transitive via `markdownlint-cli2`) currently have no non-breaking semver patch without major downgrades; neither package executes on untrusted external network input in offline POS runtime paths.
- **Rust Crate Warnings:** Upstream unmaintained-crate advisories in transitive dependencies are tracked via `cargo audit` and CycloneDX SBOM generation (`npm run sbom`).
