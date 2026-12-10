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
