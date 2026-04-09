#!/usr/bin/env bash
set -euo pipefail
BASE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$BASE"
for n in codex cursor claude copilot; do
  if [[ -f "logs/$n.pid" ]]; then
    pid=$(cat "logs/$n.pid" || true)
    if [[ -n "${pid:-}" ]] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" || true
    fi
    rm -f "logs/$n.pid"
  fi
done
echo "Stopped openab services (if running)."
