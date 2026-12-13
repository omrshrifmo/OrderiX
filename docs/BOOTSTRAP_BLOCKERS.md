
## 2026-12-13 — v6.3.0 Phase 2 (§2.6)

- **Frontend lockfile regen blocked (environmental):** `npm install --package-lock-only --prefix frontend` fails with `EALLOWREMOTE` refusing `https://registry.npmjs.org/@tailwindcss/oxide-wasm32-wasi/-/oxide-wasm32-wasi-4.3.5.tgz` (3 attempts incl. `--omit=optional` and targeted `npm update`). Root lockfile regenerated fine. Frontend `package.json` carries PR #12 ranges; `frontend/package-lock.json` still resolves PR #12's *from* versions. Fallback: regenerate in CI (`npm install --package-lock-only` on a network-open runner) before tagging v6.3.0.
- **Remaining npm highs (breaking-fix only):** `unzipper <=0.12.4` (high, Zip Slip) inside `exceljs`; `katex 0.11.0-0.18.1` inside `markdownlint-cli2`. `npm audit fix --force` would downgrade `exceljs@1.7.0` / `markdownlint-cli2@0.16.0` — breaking, rejected. Root audit after Phase 2 fixes: 10 vulns (4 low, 4 moderate, 2 high), down from 42 (3 low, 27 moderate, 10 high, 2 critical).
- **cargo audit after bump:** 0 vulnerabilities; 16 allowed warnings (yanked `serde_core`/`serde_derive` 1.0.229, `sha2` 0.11.2; unmaintained `basic-toml`, `bincode`, `chrono`, `instant` — no fixed upgrade available).

## GenUI OpenUI package unavailable in sandbox (2026-12-13, Phase 3 §3.4)

- **Symptom:** `npm view @openuidev/react-lang` returns a version (registry metadata reachable),
  but the tarball fetch is expected to hit the sandbox egress `EALLOWREMOTE` policy that already
  blocked `@tailwindcss/oxide-wasm32-wasi` during the Phase 2 frontend lockfile regen.
- **Fallback shipped:** flag-gated native renderer (`NEXT_PUBLIC_ORDERIX_GENUI=1`) consuming the
  existing Rust `SafeGenUiCard` pipeline (`GET /api/intel/genui`) with a local component catalog
  mirroring `ALLOWED_GENUI_COMPONENTS`. Default OFF; static `BiCards` unchanged offline.
  Installing `@openuidev/react-lang`+`lang-core` and swapping the renderer is a follow-up once
  the frontend lockfile can be regenerated (CI).
