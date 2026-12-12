#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
echo "=== OrderiX v6.2.0 KSA ZATCA Phase 2 CSID & TLV QR Bench ==="
cargo test --manifest-path "${ROOT_DIR}/Cargo.toml" -p orderix-core --test wave1_forensic_tests -- --nocapture
if [[ -z "${ZATCA_CSID_PEM:-}" ]]; then
  echo "NOTE: ZATCA_CSID_PEM not set; local TLV QR, ICV/PIH chain & 24h window alert verified. Export ZATCA_CSID_PEM to submit to ZATCA sandbox."
fi
echo "PASS: ZATCA TLV QR + 24h offline replay check complete."
