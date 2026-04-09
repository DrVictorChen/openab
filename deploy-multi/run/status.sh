#!/usr/bin/env bash
set -euo pipefail
BASE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$BASE"
for n in codex cursor claude copilot; do
  if [[ -f "logs/$n.pid" ]]; then
    pid=$(cat "logs/$n.pid" || true)
    if [[ -n "${pid:-}" ]] && kill -0 "$pid" 2>/dev/null; then
      echo "$n: running (pid=$pid)"
    else
      echo "$n: not running (stale pid)"
    fi
  else
    echo "$n: not running"
  fi
done
