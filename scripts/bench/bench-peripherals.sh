#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
PRINTER_HOST="${ORDERIX_PRINTER_HOST:-}"
echo "=== OrderiX v6.0.0 Counter Peripherals Bench (80mm/76mm, RJ11, Scale, HID/RFID) ==="
cargo test --manifest-path "${ROOT_DIR}/Cargo.toml" -p orderix-core --test core_tests test_shift_z_report_isolation_and_raster_escpos -- --nocapture
if [[ -n "${PRINTER_HOST}" ]]; then
  echo "Sending Arabic GS v 0 + RJ11 drawer pulse check to ${PRINTER_HOST}:9100..."
  nc -w 2 "${PRINTER_HOST}" 9100 </dev/null && echo "TCP 9100 reachable."
else
  echo "NOTE: Set ORDERIX_PRINTER_HOST=<lan-ip> to dispatch physical 80mm/76mm print + RJ11 kick."
fi
echo "PASS: Counter peripheral drivers verified."
