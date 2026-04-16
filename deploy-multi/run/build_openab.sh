#!/usr/bin/env bash
set -euo pipefail
REPO="/Users/weiming/workspace/openab"
if [[ ! -d "$REPO/.git" ]]; then
  git clone https://github.com/openabdev/openab.git "$REPO"
else
  git -C "$REPO" pull --ff-only
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "cargo not found. Install Rust toolchain first:"
  echo "curl https://sh.rustup.rs -sSf | sh -s -- -y"
  echo "Then run: source \$HOME/.cargo/env"
  exit 1
fi

cd "$REPO"
cargo build --release
mkdir -p "$HOME/.local/bin"
install -m 755 target/release/openab "$HOME/.local/bin/openab"
"$HOME/.local/bin/openab" /dev/null >/dev/null 2>&1 || true
printf "openab installed to $HOME/.local/bin/openab\n"
