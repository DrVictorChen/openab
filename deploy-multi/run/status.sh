#!/usr/bin/env bash
set -euo pipefail
BASE="$(cd "$(dirname "$0")/.." && pwd)"
cd "$BASE"

UID_NUM="$(id -u)"
for n in codex cursor claude copilot; do
  label="com.weiming.openab.$n"

  if launchctl print "gui/${UID_NUM}/$label" >/tmp/openab_status.$$ 2>&1; then
    state=$(rg -o 'state = [^[:space:]]+' /tmp/openab_status.$$ | head -n1 | awk '{print $3}' || true)
    if [[ -n "${state:-}" ]]; then
      echo "$n: running (launchd:$state)"
      rm -f /tmp/openab_status.$$
      continue
    fi
  fi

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
  rm -f /tmp/openab_status.$$
done
