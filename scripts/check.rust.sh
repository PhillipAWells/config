#!/bin/sh
# Rust checks, run by scripts/check.sh. Stops at the first failure.
# A project may set CARGO_FEATURES in scripts/check.env; empty means no flag.
set -eu

cd "$(dirname "$0")/.."

if [ -f scripts/check.env ]; then
  . ./scripts/check.env
fi
# `=` rather than `:=`, so that an empty value is kept.
: "${CARGO_FEATURES=--all-features}"

# CARGO_FEATURES is split into words on purpose; -f stops filename expansion.
set -f
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked $CARGO_FEATURES -- -D warnings
cargo test --workspace --locked $CARGO_FEATURES
