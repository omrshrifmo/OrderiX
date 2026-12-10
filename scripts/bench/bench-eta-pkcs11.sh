#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
PKCS11_LIB="${ORDERIX_PKCS11_LIB:-/usr/lib/libeTPkcs11.so}"
echo "=== OrderiX v6.1.1 Egypt ETA v1.2 PKCS#11 USB Token Bench ==="
if [[ ! -f "${PKCS11_LIB}" ]]; then
  echo "BLOCKED: Physical PKCS#11 library not found at ${PKCS11_LIB}. Set ORDERIX_PKCS11_LIB=/path/to/libeTPkcs11.so and plug in ePass2003/WatchData USB token."
  exit 2
fi
cargo test --manifest-path "${ROOT_DIR}/Cargo.toml" -p orderix-core --test wave1_forensic_tests -- --nocapture
echo "PASS: ETA v1.2 + Credit Note 381 + PKCS#11 token path verified."
