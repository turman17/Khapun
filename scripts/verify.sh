#!/usr/bin/env bash
# Full local check: JS typecheck + tests, Rust fmt + clippy + tests.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ -f bun.lock ]; then
  bun install --frozen-lockfile
else
  bun install
fi
bun run typecheck
bun test

cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

echo "verify: ok"
