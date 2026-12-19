#!/usr/bin/env bash
# Checks that each plugin below stays under its size budget, gzipped, in its release build.
# That catches code size creeping into what every plugin links while it's still easy to take out:
#
# - the SMA plugin carries the core, the ABI and the SDK. A web build of the engine depends on
#   the core staying small.
# - the watchlist panel also carries `achart-ui`. A widget tree is built at run time, so a panel
#   or a shell links every widget's code whether it draws that widget or not; what only the host
#   draws belongs behind a feature (#699).
# - the shell test plugin carries the shell ABI's decoding, which every shell links whether it
#   draws what it decodes or not. Between them, the watchlist and the shell cover what an app's
#   shell links from the engine, so growth such as #700, #706 and #716 shows here (#732).
#
# It also fails if a module holds a path inside the home directory (scripts/wasm-paths.sh).
#
# When a change grows a plugin for a good reason, raise its budget in the same commit and say
# why in the message.
#
# Usage: scripts/check-wasm-size.sh   (needs cargo, jq and gzip)
set -euo pipefail

cd "$(dirname "$0")/.."
# shellcheck source=scripts/wasm-paths.sh
source scripts/wasm-paths.sh

# Each plugin's package and budget, as `package:bytes` gzipped.
budgets=(
  achart-plugin-sma:82000
  # 189,974 bytes measured on macOS after #732, with about 1% to spare.
  achart-test-plugin-watchlist:192000
  # 83,081 bytes measured on macOS after #732, with about 1% to spare.
  achart-test-plugin-shell:84000
)

# Where cargo builds, which CARGO_TARGET_DIR or a config may move. tr strips Windows' CRs.
target_dir=$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory | tr -d '\r')

packages=()
for entry in "${budgets[@]}"; do packages+=(-p "${entry%%:*}"); done
cargo build "${packages[@]}" --release --target wasm32-unknown-unknown --locked

over=0
for entry in "${budgets[@]}"; do
  package=${entry%%:*}
  budget=${entry##*:}
  wasm=$target_dir/wasm32-unknown-unknown/release/${package//-/_}.wasm
  size=$(gzip -9c "$wasm" | wc -c | tr -d ' ')
  echo "$package: $size bytes gzipped (budget $budget)"
  wasm_has_no_home_paths "$wasm" || over=1
  if [ "$size" -gt "$budget" ]; then
    echo "error: $package is over its size budget by $((size - budget)) bytes" >&2
    over=1
  fi
done
exit "$over"
