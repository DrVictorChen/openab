#!/usr/bin/env bash
set -euo pipefail
BASE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$BASE"

UID_NUM="$(id -u)"
for n in codex cursor claude copilot; do
  label="com.weiming.openab.$n"
  launchctl bootout "gui/${UID_NUM}/$label" 2>/dev/null || true

done

for n in codex cursor claude copilot; do
  if [[ -f "logs/$n.pid" ]]; then
    pid=$(cat "logs/$n.pid" || true)
    if [[ -n "${pid:-}" ]] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" || true
    fi
    rm -f "logs/$n.pid"
  fi
done

echo "Stopped openab services (launchd + fallback mode)."
