#!/usr/bin/env bash
# Checks the lite web build against ADR 0068's size budgets:
# - lite .wasm (`web/dist/achart_lite_bg.wasm`), gzipped -9: 170,500 bytes (amended in #527,
#   raised in #597, #677, #826, #827, #851, #886, #874 and #1036)
# - lite JS (wrapper + lite glue bundled and minified with esbuild, without the full chunk),
#   gzipped -9: 12,000 bytes
#
# Full module and full chunk sizes are reported without a budget when present.
# Builds web/dist/ with scripts/build-web.sh first if it isn't built yet, or when `--build` is
# passed. When a change grows either target for a good reason, raise the budget in the same commit
# and say why in the message.
#
# Usage: scripts/check-web-size.sh [--build]   (needs gzip and web/node_modules/.bin/esbuild)
set -euo pipefail

cd "$(dirname "$0")/.."

wasm_budget=170500
js_budget=12000
dist=web/dist
force_build=0

if [ "$#" -gt 0 ]; then
  if [ "$#" -eq 1 ] && [ "$1" = "--build" ]; then
    force_build=1
  else
    echo "usage: scripts/check-web-size.sh [--build]" >&2
    exit 2
  fi
fi

if ! command -v gzip >/dev/null; then
  echo "check-web-size: gzip isn't installed" >&2
  exit 1
fi

esbuild=web/node_modules/.bin/esbuild
if [ ! -x "$esbuild" ]; then
  echo "check-web-size: web/node_modules has no esbuild; run npm ci in web/" >&2
  exit 1
fi

if [ "$force_build" -eq 1 ] || [ ! -f "$dist/achart_lite_bg.wasm" ] || [ ! -f "$dist/index.js" ]; then
  bash scripts/build-web.sh
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

raw_bytes() {
  wc -c <"$1" | tr -d '[:space:]'
}

gz_bytes() {
  gzip -9 -c "$1" | wc -c | tr -d '[:space:]'
}

failed=0

lite_wasm="$dist/achart_lite_bg.wasm"
lite_wasm_raw=$(raw_bytes "$lite_wasm")
lite_wasm_gz=$(gz_bytes "$lite_wasm")
echo "achart_lite_bg.wasm: $lite_wasm_gz bytes gzipped ($lite_wasm_raw raw, budget $wasm_budget)"
if [ "$lite_wasm_gz" -gt "$wasm_budget" ]; then
  echo "error: achart_lite_bg.wasm is over budget by $((lite_wasm_gz - wasm_budget)) bytes" >&2
  failed=1
fi

# Bundle and minify the wrapper and lite glue together, keeping the full engine chunk external
# once #227 adds a dynamic import for it.
"$esbuild" "$dist/index.js" \
  --bundle \
  --format=esm \
  --minify \
  --log-level=warning \
  --external:./achart_full.js \
  --outfile="$work/lite.js"
lite_js_raw=$(raw_bytes "$work/lite.js")
lite_js_gz=$(gz_bytes "$work/lite.js")
echo "achart_lite.js (bundled): $lite_js_gz bytes gzipped ($lite_js_raw raw, budget $js_budget)"
if [ "$lite_js_gz" -gt "$js_budget" ]; then
  echo "error: lite JS is over budget by $((lite_js_gz - js_budget)) bytes" >&2
  failed=1
fi

if [ -f "$dist/achart_full_bg.wasm" ]; then
  full_wasm_raw=$(raw_bytes "$dist/achart_full_bg.wasm")
  full_wasm_gz=$(gz_bytes "$dist/achart_full_bg.wasm")
  echo "achart_full_bg.wasm: $full_wasm_gz bytes gzipped ($full_wasm_raw raw, no budget)"
fi

if [ -f "$dist/achart_full.js" ]; then
  "$esbuild" "$dist/achart_full.js" \
    --bundle \
    --format=esm \
    --minify \
    --log-level=warning \
    --outfile="$work/full.js"
  full_js_raw=$(raw_bytes "$work/full.js")
  full_js_gz=$(gz_bytes "$work/full.js")
  echo "achart_full.js (bundled): $full_js_gz bytes gzipped ($full_js_raw raw, no budget)"
fi

exit "$failed"
