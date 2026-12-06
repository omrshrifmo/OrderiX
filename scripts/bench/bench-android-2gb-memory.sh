#!/usr/bin/env bash
set -euo pipefail

# Repeatable memory benchmark targeting 2 GB RAM Android 7.1 (API 25) devices.
# Measures:
#   1. Native Rust UniFFI kernel + SQLite Tier1UltraLight RSS (must stay <= 64 MB).
#   2. Optional live Android 7.1+ device/emulator PSS via `adb shell dumpsys meminfo` (must stay <= 120 MB).

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

MAX_RUST_RSS_KB="${MAX_RUST_RSS_KB:-65536}"      # 64 MB strict ceiling
MAX_ANDROID_PSS_KB="${MAX_ANDROID_PSS_KB:-122880}" # 120 MB ceiling on 2 GB Android 7.1
PKG_NAME="${ORDERIX_ANDROID_PKG:-com.orderix.pos}"

echo "=== OrderiX 2 GB RAM Android 7.1 Memory Benchmark ==="
echo "Building orderix-uniffi (release)..."
TEST_BIN="$(cargo test --release -p orderix-uniffi --no-run --message-format=json 2>/dev/null | node -e '
  const fs = require("fs");
  for (const line of fs.readFileSync(0, "utf8").split("\n")) {
    if (!line.trim()) continue;
    try {
      const msg = JSON.parse(line);
      if (msg.reason === "compiler-artifact" && msg.target?.name === "orderix_uniffi" && msg.executable) {
        console.log(msg.executable);
        process.exit(0);
      }
    } catch {}
  }
')"
if [ -z "$TEST_BIN" ] || [ ! -x "$TEST_BIN" ]; then
  echo "ERROR: Could not locate compiled orderix-uniffi test binary" >&2
  exit 1
fi

PEAK_RSS_KB=0
if command -v /usr/bin/time >/dev/null 2>&1; then
  TIME_OUT="$(/usr/bin/time -v "$TEST_BIN" 2>&1 >/dev/null || true)"
  PEAK_RSS_KB="$(printf '%s\n' "$TIME_OUT" | awk -F: '/Maximum resident set size/ {gsub(/ /,"",$2); print $2; exit}')"
fi

if [ -z "${PEAK_RSS_KB:-}" ] || [ "$PEAK_RSS_KB" -eq 0 ] 2>/dev/null; then
  # Fallback using bash + /proc/self/status VmHWM via python3 resource.getrusage
  PEAK_RSS_KB="$(python3 -c "
import subprocess, resource
p = subprocess.run(['$TEST_BIN'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
print(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
")"
fi

LIB_BYTES=0
if [ -f target/release/liborderix_uniffi.so ]; then
  LIB_BYTES="$(stat -c%s target/release/liborderix_uniffi.so)"
elif [ -f target/aarch64-linux-android/release/liborderix_uniffi.so ]; then
  LIB_BYTES="$(stat -c%s target/aarch64-linux-android/release/liborderix_uniffi.so)"
fi

echo "Rust UniFFI Peak RSS : ${PEAK_RSS_KB} KB (budget <= ${MAX_RUST_RSS_KB} KB)"
echo "UniFFI Shared Lib    : ${LIB_BYTES} bytes"

if [ "$PEAK_RSS_KB" -gt "$MAX_RUST_RSS_KB" ]; then
  echo "FAIL: Rust UniFFI RSS ${PEAK_RSS_KB} KB exceeds ${MAX_RUST_RSS_KB} KB budget" >&2
  exit 1
fi

ANDROID_PSS_KB="N/A"
if command -v adb >/dev/null 2>&1 && adb get-state >/dev/null 2>&1; then
  MEM_TOTAL_KB="$(adb shell awk '/MemTotal/ {print $2}' /proc/meminfo | tr -d '\r')"
  SDK_INT="$(adb shell getprop ro.build.version.sdk | tr -d '\r')"
  echo "Connected Android SDK: ${SDK_INT}, MemTotal: ${MEM_TOTAL_KB} KB"
  PSS_LINE="$(adb shell dumpsys meminfo "$PKG_NAME" 2>/dev/null | awk '/TOTAL/ {print $2; exit}' | tr -d '\r' || true)"
  if [ -n "$PSS_LINE" ]; then
    ANDROID_PSS_KB="$PSS_LINE"
    echo "Android App TOTAL PSS: ${ANDROID_PSS_KB} KB (budget <= ${MAX_ANDROID_PSS_KB} KB)"
    if [ "$ANDROID_PSS_KB" -gt "$MAX_ANDROID_PSS_KB" ]; then
      echo "FAIL: Android PSS ${ANDROID_PSS_KB} KB exceeds ${MAX_ANDROID_PSS_KB} KB budget" >&2
      exit 1
    fi
  else
    echo "INFO: Package $PKG_NAME not running on connected device; skipped live PSS check."
  fi
else
  echo "INFO: No adb device connected; ran local Rust UniFFI Tier1UltraLight RSS benchmark."
fi

echo "PASS: 2 GB Android 7.1 memory budget verified (Rust RSS=${PEAK_RSS_KB} KB, Android PSS=${ANDROID_PSS_KB})."
