# Post-Build Human Handoff

## `.deb` Package Smoke Test (`debian:12` / `ubuntu:22.04`)

`.github/workflows/release.yml` builds the `.deb` on `ubuntu-22.04` (`glibc <= 2.35`). Because the local host is CachyOS/Arch, `.deb` installation and runtime smoke testing must be verified on target Debian/Ubuntu environments after CI artifact generation:

1. **Ubuntu 22.04 (`ubuntu:22.04`)**

   ```bash
   docker run --rm -v "$PWD:/artifacts" ubuntu:22.04 bash -c "
     apt-get update && apt-get install -y /artifacts/OrderiX_*.deb &&
     orderix --version || true
   "
   ```

2. **Debian 12 (`debian:12`)**

   ```bash
   docker run --rm -v "$PWD:/artifacts" debian:12 bash -c "
     apt-get update && apt-get install -y /artifacts/OrderiX_*.deb &&
     orderix --version || true
   "
   ```

---

## v6.2.0 Release — Completed 2026-12-12 (user-approved)

- PR #15 merged into `main`: merge commit `fc7b4f0f1ce9c43ea181039084b54b31613ae354`
  (pre-merge CI run `48976083812`: 4/4 SUCCESS — Hygiene, Documentation, Lint/Build/i18n, Rust).
- Annotated tag `v6.2.0` created on the merge commit and pushed to origin.
- Release workflow run `48982140215`: attempt 1 macOS job cancelled at the 60-minute
  timeout during iOS `.ipa` packaging; attempt 2 macOS failed at `npm run build:frontend`
  (Next.js Google Fonts loader transient — `Cannot read properties of null (reading '1')`);
  attempt 3: all 6 jobs `success`, draft release created.
- Draft published: `OrderiX v6.2.0` — <https://github.com/omrshrifmo/OrderiX/releases/tag/v6.2.0>
  (30 assets: Linux deb/rpm/AppImage/snap/pkg.tar.zst, macOS dmg + app.tar.gz, Windows NSIS +
  portable zip, Android APKs x3 + .idsig, iOS .ipa, `latest.json`, `SHA256SUMS.txt`).
- Milestone: #1 `v6.2.0` — <https://github.com/omrshrifmo/OrderiX/milestone/1> (tracking issue #14
  open; PR #15 attached/closed).
- `.deb` Docker smoke test on `ubuntu:22.04` / `debian:12`: **skipped per user instruction**
  for this release; commands above remain for manual follow-up.
- Follow-up note (not changed in this release per no-source-edits instruction): the macOS
  release job has no explicit `timeout-minutes`, so it runs against GitHub's 360-minute
  default on hosted runners — attempt 1's cancellation at ~60m suggests the job's own
  step budget; consider adding `timeout-minutes: 180` and/or a font-fetch retry in
  `release.yml` before v6.2.1.
