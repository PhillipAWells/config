#!/bin/sh
# Project checks, run by scripts/check.sh after check.rust.sh (which covers all features).
# Stops at the first failure.
set -eu

cd "$(dirname "$0")/.."

# Each feature must build and pass on its own.
cargo test --locked -p pawells-config --no-default-features
for feature in env json global credentials testing; do
  cargo test --locked -p pawells-config --no-default-features --features "$feature"
  cargo clippy --locked -p pawells-config --all-targets --no-default-features --features "$feature" -- -D warnings
done

# Every feature so far builds for wasm32. Fresh machines and CI runners do not
# have the wasm32 standard library.
wasm=wasm32-unknown-unknown
if [ ! -d "$(rustc --print target-libdir --target "$wasm")" ]; then
  rustup target add "$wasm"
fi
cargo build --locked -p pawells-config --target "$wasm" --all-features
for feature in env json global credentials testing; do
  cargo check --locked -p pawells-config --target "$wasm" --no-default-features --features "$feature"
done
