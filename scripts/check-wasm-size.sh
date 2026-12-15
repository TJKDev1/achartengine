#!/usr/bin/env bash
# Checks that the SMA plugin's release build stays under a size budget, gzipped. The plugin
# carries the core, the ABI and the SDK, so this catches code size creeping into them while
# it's still easy to take out. A web build of the engine depends on the core staying small.
#
# When a change grows the plugin for a good reason, raise the budget in the same commit and say
# why in the message.
#
# Usage: scripts/check-wasm-size.sh   (needs cargo, jq and gzip)
set -euo pipefail

budget=82000
# Where cargo builds, which CARGO_TARGET_DIR or a config may move. tr strips Windows' CRs.
target_dir=$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory | tr -d '\r')
wasm=$target_dir/wasm32-unknown-unknown/release/achart_plugin_sma.wasm

cargo build -p achart-plugin-sma --release --target wasm32-unknown-unknown --locked
size=$(gzip -9c "$wasm" | wc -c | tr -d ' ')

echo "achart-plugin-sma: $size bytes gzipped (budget $budget)"
if [ "$size" -gt "$budget" ]; then
    echo "error: over the size budget by $((size - budget)) bytes" >&2
    exit 1
fi
