#!/bin/sh
# Node checks, run by scripts/check.sh. Stops at the first failure.
set -eu

cd "$(dirname "$0")/.."

# BASELINE_CHECK_ONLY=node: CI sets up no Rust there; the full run compares it.
if [ -f Cargo.toml ] && [ "${BASELINE_CHECK_ONLY:-}" != node ]; then
  # Captured, not piped from cargo: a pipeline would hide its failure.
  metadata=$(cargo metadata --no-deps --format-version 1)
  printf '%s\n' "$metadata" | node scripts/check-manifest.mjs --cargo-metadata
else
  node scripts/check-manifest.mjs
fi
yarn install --immutable
for script in format:check lint build test; do
  yarn run "$script"
done
