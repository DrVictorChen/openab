#!/usr/bin/env bash
set -euo pipefail
BASE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$BASE"

if [[ ! -f .env ]]; then
  echo "Missing $BASE/.env"
  echo "Copy .env.example to .env and fill tokens first."
  exit 1
fi

mkdir -p logs

# Preferred mode: launchd KeepAlive (auto-restart on crash)
UID_NUM="$(id -u)"
USE_LAUNCHD=true
for n in codex cursor claude copilot; do
  plist="$HOME/Library/LaunchAgents/com.weiming.openab.$n.plist"
  if [[ ! -f "$plist" ]]; then
    USE_LAUNCHD=false
    break
  fi
done

if [[ "$USE_LAUNCHD" == "true" ]]; then
  for n in codex cursor claude copilot; do
    label="com.weiming.openab.$n"
    plist="$HOME/Library/LaunchAgents/$label.plist"
    launchctl bootstrap "gui/${UID_NUM}" "$plist" 2>/dev/null || true
    launchctl enable "gui/${UID_NUM}/$label" 2>/dev/null || true
    launchctl kickstart -k "gui/${UID_NUM}/$label"
    rm -f "logs/$n.pid"
  done
  echo "Started openab services via launchd KeepAlive."
  exit 0
fi

# Fallback mode: raw background processes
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

"$OPENAB_BIN" configs/codex.toml > logs/codex.log 2>&1 & echo $! > logs/codex.pid
"$OPENAB_BIN" configs/cursor.toml > logs/cursor.log 2>&1 & echo $! > logs/cursor.pid
"$OPENAB_BIN" configs/claude.toml > logs/claude.log 2>&1 & echo $! > logs/claude.pid
"$OPENAB_BIN" configs/copilot.toml > logs/copilot.log 2>&1 & echo $! > logs/copilot.pid

echo "Started openab multi-bot services (fallback mode)."
