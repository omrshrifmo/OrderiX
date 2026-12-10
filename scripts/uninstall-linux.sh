#!/usr/bin/env bash
set -euo pipefail
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/com.orderix.pos"
echo "OrderiX v6.1.1 Uninstaller"
read -r -p "Preserve SQLite database & encrypted backups in ${DATA_DIR}? [Y/n]: " KEEP_DATA
KEEP_DATA="${KEEP_DATA:-Y}"
if [[ "${KEEP_DATA}" =~ ^[Nn]$ ]]; then
  echo "Removing ${DATA_DIR}..."
  rm -rf "${DATA_DIR}"
else
  echo "Preserving ${DATA_DIR} (zero data loss)."
fi
echo "Binary uninstall complete."
