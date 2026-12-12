#!/usr/bin/env bash
set -euo pipefail

# Idempotent, zero-sudo installer for Sentinel.
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
CFG_DIR="${XDG_CONFIG_HOME:-${HOME}/.config}/sentinel"

export PATH="${HOME}/.cargo/bin:${BIN_DIR}:${PATH}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo not found in PATH or ~/.cargo/bin" >&2
  exit 1
fi

echo "Building sentinel (release, -j 2)..."
cd "${REPO_DIR}"
cargo build --release -j 2

mkdir -p "${BIN_DIR}" "${CFG_DIR}"
install -m 0755 "${REPO_DIR}/target/release/sentinel" "${BIN_DIR}/sentinel"
echo "Installed binary -> ${BIN_DIR}/sentinel"

if [ ! -f "${CFG_DIR}/config.toml" ]; then
  cp "${REPO_DIR}/config/default.toml" "${CFG_DIR}/config.toml"
  chmod 0644 "${CFG_DIR}/config.toml"
  echo "Seeded default config -> ${CFG_DIR}/config.toml"
else
  echo "Existing config preserved -> ${CFG_DIR}/config.toml"
fi

echo "Done. Run: ${BIN_DIR}/sentinel"
