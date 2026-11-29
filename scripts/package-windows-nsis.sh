#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

VERSION="${ORDERIX_VERSION:-5.0.0}"
WIN_BIN="target/x86_64-pc-windows-msvc/release/orderix-desktop.exe"
STAGE_DIR="target/nsis-stage"
OUT_DIR="release"
OUT_EXE="$OUT_DIR/OrderiX-${VERSION}-x64-setup.exe"
NSI_FILE="target/orderix-installer.nsi"

if ! command -v makensis >/dev/null 2>&1; then
  echo "ERROR: makensis not found in PATH ($PATH)" >&2
  exit 1
fi

if [[ ! -f "$WIN_BIN" ]]; then
  echo "Building orderix-desktop.exe via cargo xwin..."
  cargo xwin build --release --target x86_64-pc-windows-msvc -p orderix-desktop
fi

if [[ ! -d "frontend/out" ]]; then
  echo "Building static frontend export..."
  npm run build:frontend
fi

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/frontend" "$STAGE_DIR/sidecars/wa-worker" "$OUT_DIR"

cp "$WIN_BIN" "$STAGE_DIR/OrderiX.exe"
cp -a frontend/out/. "$STAGE_DIR/frontend/"
cp src-tauri/icons/icon.ico "$STAGE_DIR/icon.ico"

if [[ -d "sidecars/wa-worker" ]]; then
  cp sidecars/wa-worker/package.json "$STAGE_DIR/sidecars/wa-worker/"
  cp sidecars/wa-worker/index.mjs "$STAGE_DIR/sidecars/wa-worker/"
  if [[ -d "sidecars/wa-worker/node_modules" ]]; then
    cp -a sidecars/wa-worker/node_modules "$STAGE_DIR/sidecars/wa-worker/"
  fi
fi

cat > "$NSI_FILE" <<NSI
Unicode True
!include "MUI2.nsh"

Name "OrderiX ${VERSION}"
OutFile "${ROOT_DIR}/${OUT_EXE}"
InstallDir "\$PROGRAMFILES64\\OrderiX"
InstallDirRegKey HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "InstallLocation"
RequestExecutionLevel admin
SetCompressor /SOLID lzma

!define MUI_ICON "${ROOT_DIR}/${STAGE_DIR}/icon.ico"
!define MUI_UNICON "${ROOT_DIR}/${STAGE_DIR}/icon.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "\$INSTDIR\\OrderiX.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Arabic"

Section "OrderiX Core" SecMain
  SetOutPath "\$INSTDIR"
  File /r "${ROOT_DIR}/${STAGE_DIR}/*.*"

  WriteUninstaller "\$INSTDIR\\Uninstall.exe"

  CreateDirectory "\$SMPROGRAMS\\OrderiX"
  CreateShortcut "\$SMPROGRAMS\\OrderiX\\OrderiX.lnk" "\$INSTDIR\\OrderiX.exe" "" "\$INSTDIR\\icon.ico"
  CreateShortcut "\$SMPROGRAMS\\OrderiX\\Uninstall OrderiX.lnk" "\$INSTDIR\\Uninstall.exe"
  CreateShortcut "\$DESKTOP\\OrderiX.lnk" "\$INSTDIR\\OrderiX.exe" "" "\$INSTDIR\\icon.ico"

  WriteRegStr HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "DisplayName" "OrderiX"
  WriteRegStr HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "Publisher" "OrderiX"
  WriteRegStr HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "InstallLocation" "\$INSTDIR"
  WriteRegStr HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "UninstallString" '"\$INSTDIR\\Uninstall.exe"'
  WriteRegDWORD HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "NoModify" 1
  WriteRegDWORD HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "\$DESKTOP\\OrderiX.lnk"
  RMDir /r "\$SMPROGRAMS\\OrderiX"
  DeleteRegKey HKLM "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OrderiX"
  RMDir /r "\$INSTDIR"
SectionEnd
NSI

makensis -V2 "$NSI_FILE"
ls -lh "$OUT_EXE"
sha256sum "$OUT_EXE"
