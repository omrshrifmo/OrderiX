# Post-Build Human Handoff — OrderiX v6.3.0 (`feat/v6.3.0`, not pushed)

Baseline `v6.2.0` @ `3e47df8`. All work below is local commits on
`feat/v6.3.0`. **Nothing was pushed, tagged, or PR'd** (per execution
contract). The next human step is review → `git push` → tag `v6.3.0` →
let the release workflow run.

## Commits (oldest → newest)

| Commit | What |
| --- | --- |
| `08c78c1` | `docs: record v6.2.0 release handoff...` (pre-existing dirty file, committed alone at Phase 0) |
| `d088e99` | **Phase 1** — mount orders/cash + kds-public routers, live schema drift fixes, authed fetches, Linux glibc LTS workflow split |
| `42ecab4` | **Phase 2** — release artifacts honest (no fake blockmap, dual Windows installers, `.a` excluded from release assets), native MCP JSON-RPC (22 tools), lite POS wiring, Arabic print engine single-sourced in `orderix-print`, finance period-lock hardening + journal reverse endpoint, Dependabot-equivalent bumps |
| `b170449` | **Phase 3** — RTL logical classes, bn `revflo` fix, 40-key i18n parity in all 30 locales, docs dual-runtime reconciliation, Store Doctor (real probes), localized error-toast registry, Ctrl+K palette, What's New modal, POS fast-queue lane, flag-gated GenUI skeleton |
| `ea95705` | **Phase 4** — `orx-aggregator-mena` + `orx-emv-mena` `.orxmod` modules (WASM built, Ed25519 signed + verified), version sweep remainder |
| `4394ab0` | Lint fix: `react-hooks/set-state-in-effect` in new layout components |
| `e95cdf5` | `cargo fmt` on touched Phase 3 files |
| `22a2bb0` | §2.5 lock check tolerates legacy DBs without period tables |
| `TBD` (last two) | b9 horizon test alignment + this handoff (see gate notes) |

## Final Verification Gate — results (2026-12-13)

| Gate | Result |
| --- | --- |
| `docs:check` | ✅ PASS (0 lint errors; index + policy green) |
| `test:script-coverage` | ✅ PASS |
| `test:ci-route-parity` | ✅ PASS — 0 missing / 0 method / 0 WS / 0 stubs |
| `i18n:check` | ✅ PASS — 4254 leaf keys parity × 32 locales, print-labels drift, ar-jsx lint |
| frontend `tsc --noEmit` | ✅ PASS |
| `cargo clippy -p orderix-core --all-targets -- -D warnings` | ✅ PASS (0 warnings) |
| `npm run lint` | ✅ PASS — 0 errors (998 pre-existing warnings in `main/` untouched) |
| `npm run build` (backend tsc) | ✅ PASS |
| Frontend static export (`NEXT_BUILD_MODE=desktop next build`) | ✅ PASS — run directly; `npm run build:frontend`'s `npm ci` step is sandbox-blocked (see Blockers) |
| `test:receipt-column-oracle` | ✅ PASS — no golden regen needed after print split |
| `test:authorization-permissions` | ✅ PASS |
| **Live binary smoke** (fresh DB, `--e2e-seed`, owner JWT) | ✅ **26/26** — all 12 §1.1 routes, products `tax_rate_bps=1400` round-trip, diagnostics-preview 200 (was 500), store-doctor 200 w/ `journal_mode=wal`, scrubbed-bundle 200, MCP `tools/list`=22, journal-reverse unknown → 404 (no 500), kds/info unauthenticated 200 on :3001+:3002 |
| `cargo test --workspace` | ✅ **exit 0 — 89 passed, 0 failed** (after 2 fixes below) |
| `cargo audit` | ✅ 0 vulnerabilities (16 allowed warnings: yanked/unmaintained, no fix available) |
| `cargo fmt --check` (touched files) | ✅ PASS — workspace has pre-existing fmt debt in untouched files; not mass-reformatted |
| `git diff --check` | ✅ PASS |
| Invariant #3 grep (`@openuidev` in POS/KDS/kiosk/pay/customer-display/lite) | ✅ PASS — zero imports |

### Regressions found by the gate and fixed

1. `importers` opening-balance lock check crashed on DBs without
   `fiscal_periods` (`test_sprint_d_all_wizards...`) → table-exists guard
   (`22a2bb0`). Correct semantic: no period table ⇒ period cannot be locked.
2. `b9_polish_tests` asserted the pre-§2.2a horizon contract (same value
   copied to both windows). Updated to maturity-gated distinct windows with
   an aged, append-only-legal fixture decision. The ledger's
   `APPEND_ONLY_LEDGER` trigger blocks backdating via UPDATE — fixture
   INSERTs a dedicated aged row instead.

### NOT-RUN / CI-only (honest labels, never claimed locally)

- **glibc ≤2.35 proof** for `.deb`/`.rpm` — runs in CI (`build-linux-lts-packages`
  objdump gate). **macOS/Windows/iOS builds** — CI-only by definition.
- **`npm run build:frontend`** — its `npm ci` cannot complete in this sandbox
  (egress proxy refuses `@tailwindcss/oxide-wasm32-wasi` tarball,
  `EALLOWREMOTE`). The export itself was proven via direct `next build`.
  **Action before tagging: regenerate `frontend/package-lock.json` in CI**
  (ranges already bumped for Dependabot #12; lockfile still resolves old
  versions). Same for root `package-lock.json` version fields (cosmetic).
- **Full `npm test` chain** — not run end-to-end. Legacy suite has known
  pre-existing reds (documented in Phase 2: `test:first-run` stale seed URL,
  `test:phase7-setup-i18n`, `test:backup` ENOENT, ~49 others categorized in
  `scratch/PREEXISTING_RED_SUITES.md` — untracked, local only). Legacy-E2E at
  `workers=1` passed 37/37 triaged specs; at default 4 workers on this host
  it flakes under SQLite contention. Recommend CI `workers=2`.
- **Browser UI smoke (Gate §5 EN+AR visual pass)** — NOT-RUN in this session;
  compile/type/lint/live-API evidence substitutes. Run
  `npm run test:e2e:browser` (frontend chromium project) in CI/your machine
  before release; new surfaces to eyeball: Store Doctor panel, Ctrl+K
  palette, What's New modal, POS fast-queue chip.

## Blockers + fallbacks (full detail in `docs/BOOTSTRAP_BLOCKERS.md`)

1. **Frontend lockfile** — sandbox egress blocks one tarball; ranges bumped,
   lockfile regen deferred to CI. `node_modules` in-tree already satisfies
   ranges (builds pass).
2. **`@openuidev/*` not installed** — GenUI ships as a flag-gated native
   renderer over the existing Rust `SafeGenUiCard` pipeline
   (`NEXT_PUBLIC_ORDERIX_GENUI=1`, default OFF). Installing OpenUI + swapping
   the renderer is a follow-up once the lockfile can regenerate. A2UI format
   flag on the MCP tool was not added (optional per spec; renderer choice
   changed) — note if you want it.
3. **npm audit highs remaining (2)** — `unzipper` via `exceljs` and `katex`
   via `markdownlint-cli2`; fixes require breaking downgrades. Rejected.
   Root audit: 42 → 10 vulns.
4. **Baileys (WhatsApp)** — `@whiskeysockets/baileys` is not a declared
   dependency (only an `allowScripts` pin + dynamic loader). Runtime
   degrades gracefully. Decide: declare it properly or drop the pin.
5. **`.orxmod` signing key** used for Phase 4 artifacts lives only in
   untracked `scratch/v63-ledger/keys/` (gitignored). Re-keygen + re-sign
   with your partner key before distribution.
6. **`modules/ksa-wps-payroll.orxmod.json`** violates the SDK contract
   (`table_prefix: "hr_"`, zeroed signature) — pre-existing, flagged only.
   `orx-emv-mena` declares `network_outbound: true`; the aggregator module
   is `false` by design — inbound webhooks are host-verified before the
   module sees them.
7. **Aggregator webhook go-live** — Phase 4 modules integrate with the
   existing `POST /api/local-order-hub/webhook/{provider}` path;
   provider-side signature verification + SKU mapping tables are host
   config work for go-live, not bundled here.
8. **Disk** ended at ~7.9 GiB free (99% full `/home`). The `target/` prune
   rule (<2 GiB trigger) never fired. Consider a `cargo clean` on this host
   after release.

## Human-only remainders (in order)

1. Review diffs: `git diff 3e47df8..HEAD` (or per-phase commits above).
2. Regenerate `frontend/package-lock.json` (+ root lockfile versions) in CI
   or on a dev machine with registry access. Re-run `npm run build:frontend`.
3. Run the browser E2E pass (`npm run test:e2e:browser`) incl. the new
   Phase 3 surfaces, EN + AR.
4. `git push origin feat/v6.3.0`, open PR, merge.
5. Tag `v6.3.0`; release workflow runs (incl. glibc gate verdict and the
   offline Windows installer size assertion). `CHANGELOG.md` `[6.3.0]`
   section is generated by git-cliff at release time (repo law — not drafted
   by hand); release notes publish from it.
6. Optional credential NAMES only (no values were read or needed):
   `GEMINI_API_KEY`, `STRIPE_SECRET_KEY`, `GITHUB_TOKEN`, `OPENAI_API_KEY`,
   `ANTHROPIC_API_KEY` — all optional; Tier-0/local fallbacks are default.
7. Re-sign the two `.orxmod` bundles with the partner key before shipping.
8. Follow-ups worth a ticket: declare/remove Baileys dep; npm highs
   (`exceljs`/`markdownlint-cli2` majors); `customer-display` inner
   brand-dark hex leftovers (Phase 1 noted, deliberate); GenUI OpenUI swap
   once lockfile is free.
