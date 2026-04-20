#!/usr/bin/env bash
set -euo pipefail
cd /Users/weiming/workspace/openab/deploy-multi
export HOME=/Users/weiming
export PATH=/Users/weiming/.nvm/versions/node/v24.13.0/bin:/Users/weiming/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
set -a
source ./.env
set +a
exec /Users/weiming/.local/bin/openab run configs/copilot.toml
