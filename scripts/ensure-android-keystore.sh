#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SECRETS_DIR="${ROOT_DIR}/.secrets"
ENV_FILE="${SECRETS_DIR}/android-signing.env"

if [ -f "${ENV_FILE}" ]; then
  # shellcheck disable=SC1090
  source "${ENV_FILE}"
fi

KEYSTORE_PATH="${ORDERIX_KEYSTORE_PATH:-${SECRETS_DIR}/orderix-release.jks}"
KEY_ALIAS="${ORDERIX_KEY_ALIAS:-orderix}"

if [ -n "${ORDERIX_KEYSTORE_PASS:-}" ] && [ -n "${ORDERIX_KEY_PASS:-}" ] && [ -f "${KEYSTORE_PATH}" ]; then
  echo "[Android Signing] Using configured keystore: ${KEYSTORE_PATH} (alias: ${KEY_ALIAS})"
  exit 0
fi

mkdir -p "${SECRETS_DIR}"
chmod 700 "${SECRETS_DIR}"

if [ ! -f "${KEYSTORE_PATH}" ]; then
  GEN_PASS="$(openssl rand -hex 24)"
  KEYSTORE_PASS="${ORDERIX_KEYSTORE_PASS:-$GEN_PASS}"
  KEY_PASS="${ORDERIX_KEY_PASS:-$KEYSTORE_PASS}"

  keytool -genkeypair -v \
    -keystore "${KEYSTORE_PATH}" \
    -alias "${KEY_ALIAS}" \
    -keyalg RSA -keysize 4096 -validity 10000 \
    -storepass "${KEYSTORE_PASS}" \
    -keypass "${KEY_PASS}" \
    -dname "CN=OrderiX Release, OU=Engineering, O=OrderiX, L=Cairo, ST=Cairo, C=EG"

  chmod 600 "${KEYSTORE_PATH}"
  cat > "${ENV_FILE}" <<EOF
export ORDERIX_KEYSTORE_PATH="${KEYSTORE_PATH}"
export ORDERIX_KEYSTORE_PASS="${KEYSTORE_PASS}"
export ORDERIX_KEY_ALIAS="${KEY_ALIAS}"
export ORDERIX_KEY_PASS="${KEY_PASS}"
EOF
  chmod 600 "${ENV_FILE}"

  echo "======================================================================"
  echo "IMPORTANT BACKUP REMINDER: New Android release keystore generated!"
  echo "  Keystore: ${KEYSTORE_PATH}"
  echo "  Env file: ${ENV_FILE}"
  echo "Back up ${SECRETS_DIR}/ securely offline. Both files are gitignored."
  echo "======================================================================"
fi
