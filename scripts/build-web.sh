#!/usr/bin/env bash
# Builds the lite web build into web/dist/ (ADR 0068): achart_lite_bg.wasm, its JS glue
# achart_lite.js and the glue's achart_lite.d.ts, which the TypeScript wrapper compiles against.
#
# Three steps, each with a pinned tool: cargo builds the package crate with the `web` profile,
# the wasm-bindgen CLI writes the glue, and wasm-opt shrinks the module. The CLI must be the
# version of the `wasm-bindgen` crate in Cargo.lock to the patch, or the glue won't match the
# module; install it with `cargo install --locked wasm-bindgen-cli --version <that version>`.
# wasm-opt comes with binaryen.
#
# Usage: scripts/build-web.sh   (needs cargo, the wasm32-unknown-unknown target, wasm-bindgen,
# wasm-opt and gzip)
set -euo pipefail

cd "$(dirname "$0")/.."

dist=web/dist
target=wasm32-unknown-unknown

for tool in cargo wasm-bindgen wasm-opt gzip; do
  if ! command -v "$tool" >/dev/null; then
    echo "build-web: $tool isn't installed" >&2
    exit 1
  fi
done

# The version of the `wasm-bindgen` crate that Cargo.lock holds. tr strips Windows' CRs.
locked=$(tr -d '\r' <Cargo.lock | awk '
  $0 == "name = \"wasm-bindgen\"" { found = 1; next }
  found { gsub(/^version = "|"$/, ""); print; exit }')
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

mkdir -p "$dist"

# Builds the package with `features` (empty for none) into $dist/<name>_bg.wasm and its glue.
# The full build (#227) will call it again with `full` and the name `achart_full`, after the lite
# build, since both write the same file in target/.
build_module() {
  local name=$1 features=$2
  cargo build -p achart-web-package --profile web --target "$target" --locked \
    ${features:+--features "$features"}
  wasm-bindgen --target web --out-name "$name" --out-dir "$dist" \
    "target/$target/web/achart_web_package.wasm"
  # Inlining a function into its one caller makes the module smaller but compresses worse. With
  # it, the lite .wasm was 18,000 bytes smaller but 19,500 bytes larger gzipped, and gzipped is
  # what a page downloads, so wasm-opt is told not to.
  wasm-opt -Oz --one-caller-inline-max-function-size 0 "${wasm_features[@]}" \
    "$dist/${name}_bg.wasm" -o "$dist/${name}_bg.wasm"
  local size gzipped
  size=$(wc -c <"$dist/${name}_bg.wasm" | tr -d ' ')
  gzipped=$(gzip -9c "$dist/${name}_bg.wasm" | wc -c | tr -d ' ')
  echo "build-web: $dist/${name}_bg.wasm is $size bytes, $gzipped gzipped"
}

build_module achart_lite ""
