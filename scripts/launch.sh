#!/usr/bin/env bash
set -euo pipefail

# Launcher for Sentinel: starts or attaches to a detached tmux session,
# or runs directly in the current terminal with --direct.

SESSION_NAME="${SENTINEL_TMUX_SESSION:-sentinel}"
BIN="${SENTINEL_BIN:-$(command -v sentinel || echo "${HOME}/.local/bin/sentinel")}"

if [ ! -x "${BIN}" ]; then
  echo "error: sentinel binary not found at ${BIN}. Run ./scripts/install.sh first." >&2
  exit 1
fi

if [ "${1:-}" = "--direct" ]; then
  shift
  exec "${BIN}" "$@"
fi

if ! command -v tmux >/dev/null 2>&1; then
  exec "${BIN}" "$@"
fi

if tmux has-session -t "${SESSION_NAME}" 2>/dev/null; then
  exec tmux attach-session -t "${SESSION_NAME}"
else
  tmux new-session -d -s "${SESSION_NAME}" "${BIN}" "$@"
  exec tmux attach-session -t "${SESSION_NAME}"
fi
