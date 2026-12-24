#!/usr/bin/env bash
# Builds the lite web build into web/dist/ (ADR 0068): achart_lite_bg.wasm, its JS glue
# achart_lite.js and the glue's achart_lite.d.ts, then the TypeScript wrapper in web/src/, which
# compiles against that .d.ts, as index.js and its modules beside them.
#
# Four steps: cargo builds the package crate with the `web` profile, the wasm-bindgen CLI writes
# the glue, wasm-opt shrinks the module, and tsc compiles the TypeScript wrapper beside them.
# rust-toolchain.toml pins cargo, and this script checks both tool versions:
# - the wasm-bindgen CLI must match the `wasm-bindgen` crate in Cargo.lock to the patch, or the
#   glue won't match the module; install it with
#   `cargo install --locked wasm-bindgen-cli --version <that version>`.
# - wasm-opt must match the pinned binaryen release, since different releases (for example 120 and
#   134) produce different `.wasm` sizes; install it with `scripts/install-binaryen.sh` or set
#   `ALLOW_BINARYEN_MISMATCH=1` for a local override.
#
# The wrapper is compiled with the TypeScript that web/package-lock.json pins, so run `npm ci` in
# web/ first.
#
# Usage: scripts/build-web.sh   (needs cargo, the wasm32-unknown-unknown target, wasm-bindgen,
# wasm-opt, gzip, jq and web/node_modules)
set -euo pipefail

cd "$(dirname "$0")/.."
# Keeps the build machine's paths out of the modules (#732).
# shellcheck source=scripts/wasm-paths.sh
source scripts/wasm-paths.sh

dist=web/dist
target=wasm32-unknown-unknown
# Keep in sync with scripts/install-binaryen.sh.
binaryen_version=134

for tool in cargo wasm-bindgen wasm-opt gzip jq; do
  if ! command -v "$tool" >/dev/null; then
    echo "build-web: $tool isn't installed" >&2
    exit 1
  fi
done
tsc=web/node_modules/.bin/tsc
if [ ! -x "$tsc" ]; then
  echo "build-web: web/node_modules has no tsc; run npm ci in web/" >&2
  exit 1
fi

# The version of the `wasm-bindgen` crate that Cargo.lock holds. `sub` strips Windows' CRs without
# a pipe that would fail with SIGPIPE under `pipefail` when awk exits early.
locked=$(awk '
  { sub(/\r$/, "") }
  $0 == "name = \"wasm-bindgen\"" { found = 1; next }
  found { gsub(/^version = "|"$/, ""); print; exit }' Cargo.lock)
cli=$(wasm-bindgen --version | tr -d '\r' | awk '{ print $2 }')
if [ -z "$locked" ]; then
  echo "build-web: Cargo.lock has no wasm-bindgen crate" >&2
  exit 1
fi
if [ "$cli" != "$locked" ]; then
  echo "build-web: the wasm-bindgen CLI is $cli, but Cargo.lock holds the crate at $locked." >&2
  echo "Install the matching CLI: cargo install --locked wasm-bindgen-cli --version $locked" >&2
  exit 1
fi

# Binaryen prints `wasm-opt version 134` (Homebrew) or `wasm-opt version 134 (version_134.a)`
# (GitHub release); field 3 is the release number in both.
wasm_opt=$(wasm-opt --version | tr -d '\r' | awk '{ print $3 }')
if [ -z "$wasm_opt" ]; then
  echo "build-web: couldn't read wasm-opt's version" >&2
  exit 1
fi
if [ "$wasm_opt" != "$binaryen_version" ] && [ "${ALLOW_BINARYEN_MISMATCH:-}" != 1 ]; then
  echo "build-web: wasm-opt is binaryen $wasm_opt, but the build pins $binaryen_version." >&2
  echo "Install binaryen $binaryen_version (bash scripts/install-binaryen.sh DIR), or set ALLOW_BINARYEN_MISMATCH=1." >&2
  exit 1
fi

# The WebAssembly features rustc's wasm32-unknown-unknown target turns on, named one by one.
# `--all-features` would let wasm-opt use features some browsers lack.
wasm_features=(
  --enable-bulk-memory
  --enable-nontrapping-float-to-int
  --enable-sign-ext
  --enable-mutable-globals
  --enable-reference-types
  --enable-multivalue
)

# Where cargo builds, which CARGO_TARGET_DIR or a config may move. tr strips Windows' CRs.
target_dir=$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory | tr -d '\r')

mkdir -p "$dist"
trap 'rm -f "$dist"/*_bg.opt.wasm' EXIT

# Builds the package with `features` (empty for none) into $dist/<name>_bg.wasm and its glue.
# The full build (#227) will call it again with `full` and the name `achart_full`, after the lite
# build, since both write the same file in the target directory.
build_module() {
  local name=$1 features=$2
  cargo build -p achart-web-package --profile web --target "$target" --locked \
    ${features:+--features "$features"}
  wasm-bindgen --target web --out-name "$name" --out-dir "$dist" \
    "$target_dir/$target/web/achart_web_package.wasm"
  # Unrestricted one-caller inlining shrinks the raw module but compresses much worse gzipped.
  # Capping it at 20 instructions, converging, and stripping custom metadata sections keeps the
  # gzipped module smallest while staying on the explicit feature list above (#527). Building the
  # control flow anew from flat code afterwards, and optimizing that twice, saves 680 bytes more.
  # Write to a separate file first so Windows never holds input and output open together.
  wasm-opt -Oz --one-caller-inline-max-function-size 20 --converge \
    --flatten --rereloop -Oz -Oz \
    --strip-debug --strip-producers --strip-target-features \
    "${wasm_features[@]}" \
    "$dist/${name}_bg.wasm" -o "$dist/${name}_bg.opt.wasm"
  mv -f "$dist/${name}_bg.opt.wasm" "$dist/${name}_bg.wasm"
  wasm_has_no_home_paths "$dist/${name}_bg.wasm"
  local size gzipped
  size=$(wc -c <"$dist/${name}_bg.wasm" | tr -d '[:space:]')
  gzipped=$(gzip -9 -c "$dist/${name}_bg.wasm" | wc -c | tr -d '[:space:]')
  echo "build-web: $dist/${name}_bg.wasm is $size bytes, $gzipped gzipped"
}

build_module achart_lite ""
"$tsc" -p web/tsconfig.build.json
echo "build-web: compiled the wrapper into $dist"
