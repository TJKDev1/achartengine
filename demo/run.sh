#!/usr/bin/env bash
# Builds the demo's plugins for wasm32 and starts the demo. Run it from the repository's root.
set -euo pipefail

cargo build --locked --release --target wasm32-unknown-unknown \
  -p achart-test-plugin-random-walk -p achart-plugin-sma
cargo run --locked --release -p achart-demo -- target/wasm32-unknown-unknown/release "$@"
