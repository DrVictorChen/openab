#!/usr/bin/env bash
set -euo pipefail
BASE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$BASE"

if [[ ! -f .env ]]; then
  echo "Missing $BASE/.env"
  echo "Copy .env.example to .env and fill tokens first."
  exit 1
fi

OPENAB_BIN="$(command -v openab || true)"
if [[ -z "$OPENAB_BIN" && -x "$HOME/.local/bin/openab" ]]; then
  OPENAB_BIN="$HOME/.local/bin/openab"
fi
if [[ -z "$OPENAB_BIN" ]]; then
  echo "openab binary not found in PATH or ~/.local/bin/openab."
  echo "Build openab first, then retry."
  exit 1
fi

set -a
source .env
set +a

mkdir -p logs

"$OPENAB_BIN" configs/codex.toml > logs/codex.log 2>&1 & echo $! > logs/codex.pid
"$OPENAB_BIN" configs/cursor.toml > logs/cursor.log 2>&1 & echo $! > logs/cursor.pid
"$OPENAB_BIN" configs/claude.toml > logs/claude.log 2>&1 & echo $! > logs/claude.pid
"$OPENAB_BIN" configs/copilot.toml > logs/copilot.log 2>&1 & echo $! > logs/copilot.pid

echo "Started openab multi-bot services."
