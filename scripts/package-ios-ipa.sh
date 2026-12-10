#!/usr/bin/env bash
set -euo pipefail

# Packages a runnable iOS arm64 .ipa (OrderiX-ios-pos.ipa) from mobile/ios-pos + liborderix_uniffi.a.
# Must be run on macOS with Xcode Command Line Tools installed.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

OUT_DIR="${ROOT_DIR}/dist-ios"
APP_NAME="OrderixPos"
IPA_NAME="OrderiX-ios-pos.ipa"
STATIC_LIB="${ROOT_DIR}/target/aarch64-apple-ios/release/liborderix_uniffi.a"
GEN_DIR="${ROOT_DIR}/mobile/ios-pos/Sources/Generated"
STAGE_DIR="${OUT_DIR}/stage"
PAYLOAD_DIR="${STAGE_DIR}/Payload"
APP_BUNDLE="${PAYLOAD_DIR}/${APP_NAME}.app"

if [ ! -f "$STATIC_LIB" ]; then
  echo "Building orderix-uniffi for aarch64-apple-ios..."
  cargo build --release --target aarch64-apple-ios -p orderix-uniffi
fi
if command -v xcrun >/dev/null 2>&1; then
  xcrun strip -S -x "$STATIC_LIB" || true
elif command -v strip >/dev/null 2>&1; then
  strip -S -x "$STATIC_LIB" || true
fi

rm -rf "$GEN_DIR" "$STAGE_DIR"
mkdir -p "$GEN_DIR" "$APP_BUNDLE" "$OUT_DIR"

echo "Generating UniFFI Swift bindings..."
cargo run --release -p orderix-uniffi --bin uniffi-bindgen -- \
  generate --library "$STATIC_LIB" --language swift --out-dir "$GEN_DIR"

HEADER_FILE="$(find "$GEN_DIR" -name '*.h' | head -n 1)"
if [ -z "$HEADER_FILE" ]; then
  echo "ERROR: UniFFI C header not found in $GEN_DIR" >&2
  exit 1
fi

SDK_PATH="$(xcrun --sdk iphoneos --show-sdk-path)"
echo "Compiling ${APP_NAME} (arm64-apple-ios15.0) against ${SDK_PATH}..."
xcrun --sdk iphoneos swiftc \
  -target arm64-apple-ios15.0 \
  -sdk "$SDK_PATH" \
  -O \
  -import-objc-header "$HEADER_FILE" \
  -I "$GEN_DIR" \
  -Xlinker -force_load \
  -Xlinker "$STATIC_LIB" \
  -framework Foundation \
  -framework SwiftUI \
  -framework UIKit \
  -framework SystemConfiguration \
  -framework Security \
  -framework CoreFoundation \
  -framework Network \
  -lc++ \
  -lsqlite3 \
  -lresolv \
  "${ROOT_DIR}/mobile/ios-pos/Sources/OrderixPosApp.swift" \
  "${GEN_DIR}"/*.swift \
  -o "${APP_BUNDLE}/${APP_NAME}"

# Verify static UniFFI linking (never dynamic liborderix_uniffi.dylib)
OTOOL_OUT="$(otool -L "${APP_BUNDLE}/${APP_NAME}")"
if printf '%s\n' "$OTOOL_OUT" | grep -q "liborderix_uniffi.dylib"; then
  echo "ERROR: ${APP_NAME} dynamically linked liborderix_uniffi.dylib instead of static liborderix_uniffi.a" >&2
  exit 1
fi
UNIFFI_SYM_COUNT="$(nm "${APP_BUNDLE}/${APP_NAME}" 2>/dev/null | grep -c "uniffi_orderix_uniffi" || true)"
UNIFFI_STR_COUNT="$(strings "${APP_BUNDLE}/${APP_NAME}" | grep -c "uniffi_orderix_uniffi" || true)"
if [ "$UNIFFI_SYM_COUNT" -eq 0 ] && [ "$UNIFFI_STR_COUNT" -eq 0 ]; then
  echo "ERROR: uniffi_orderix_uniffi symbols missing from ${APP_BUNDLE}/${APP_NAME}" >&2
  exit 1
fi

cp "${ROOT_DIR}/mobile/ios-pos/Info.plist" "${APP_BUNDLE}/Info.plist"
printf 'APPL????' > "${APP_BUNDLE}/PkgInfo"

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "Codesigning ${APP_BUNDLE} with identity ${APPLE_SIGNING_IDENTITY}..."
  codesign --force --sign "${APPLE_SIGNING_IDENTITY}" --timestamp=none "${APP_BUNDLE}"
else
  echo "No APPLE_SIGNING_IDENTITY set; applying ad-hoc codesign..."
  codesign --force --sign - --timestamp=none "${APP_BUNDLE}" || true
fi

(cd "$STAGE_DIR" && zip -qry "${OUT_DIR}/${IPA_NAME}" Payload)
IPA_BYTES="$(wc -c < "${OUT_DIR}/${IPA_NAME}" | tr -d ' ')"
if [ "$IPA_BYTES" -le 1048576 ]; then
  echo "ERROR: ${OUT_DIR}/${IPA_NAME} is too small (${IPA_BYTES} bytes <= 1 MB); UniFFI staticlib may not be linked" >&2
  exit 1
fi
shasum -a 256 "${OUT_DIR}/${IPA_NAME}" > "${OUT_DIR}/${IPA_NAME}.sha256"

echo "Packaged ${OUT_DIR}/${IPA_NAME} (${IPA_BYTES} bytes)"
