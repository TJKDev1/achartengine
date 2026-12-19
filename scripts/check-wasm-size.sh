#!/usr/bin/env bash
# Checks that two plugins' release builds stay under a size budget each, gzipped, which catches
# code size creeping into what every plugin links while it's still easy to take out:
#
# - the SMA plugin carries the core, the ABI and the SDK. A web build of the engine depends on
#   the core staying small.
# - the watchlist panel also carries `achart-ui`. A widget tree is built at run time, so a panel
#   or a shell links every widget's code whether it draws that widget or not; what only the host
#   draws belongs behind a feature (#699).
#
# When a change grows a plugin for a good reason, raise its budget in the same commit and say
# why in the message.
#
# Usage: scripts/check-wasm-size.sh   (needs cargo, jq and gzip)
set -euo pipefail

# Each plugin's package and budget in bytes, gzipped.
plugins=(
  achart-plugin-sma 82000
  # About 2% above its 202,103 bytes once the palette's row grid went behind `row-parts`
  # (#699), so the 5,377 bytes that grid had added would fail.
  achart-test-plugin-watchlist 206000
)

# Where cargo builds, which CARGO_TARGET_DIR or a config may move. tr strips Windows' CRs.
target_dir=$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory | tr -d '\r')

packages=()
for ((i = 0; i < ${#plugins[@]}; i += 2)); do packages+=(-p "${plugins[i]}"); done
cargo build "${packages[@]}" --release --target wasm32-unknown-unknown --locked

over=0
for ((i = 0; i < ${#plugins[@]}; i += 2)); do
  package=${plugins[i]}
  budget=${plugins[i + 1]}
  wasm=$target_dir/wasm32-unknown-unknown/release/${package//-/_}.wasm
  size=$(gzip -9c "$wasm" | wc -c | tr -d ' ')
  echo "$package: $size bytes gzipped (budget $budget)"
  if [ "$size" -gt "$budget" ]; then
    echo "error: $package is over its size budget by $((size - budget)) bytes" >&2
    over=1
  fi
done
exit "$over"
