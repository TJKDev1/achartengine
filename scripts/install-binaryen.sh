#!/usr/bin/env bash
# Installs the pinned Binaryen `wasm-opt` release that CI and scripts/build-web.sh use, and fails
# if the download doesn't match its pinned SHA-256. Dependabot doesn't see this pin. To update it,
# change the tag and checksums here and `binaryen_version` in scripts/build-web.sh.
#
# Usage: scripts/install-binaryen.sh DIR   (DIR must be on PATH, for example ~/.cargo/bin)
set -euo pipefail

if [ "$#" -ne 1 ] || [ -z "$1" ]; then
  echo "usage: scripts/install-binaryen.sh DIR" >&2
  exit 2
fi

dest=$1
tag=version_134.a
os=$(uname -s)
arch=$(uname -m)

bin=wasm-opt
case "$os:$arch" in
  Linux:x86_64)
    target=x86_64-linux
    sha256=1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd
    ;;
  Linux:aarch64 | Linux:arm64)
    target=aarch64-linux
    sha256=9dee1c7735f4aaff2a18bd62b6087147f49dff66e709de436ffa7560a208c4df
    ;;
  Darwin:arm64)
    target=arm64-macos
    sha256=59b85a599916ea2956cf2cd83d7daf26911b3aa695c2102bb1daf39b818d732c
    ;;
  Darwin:x86_64)
    target=x86_64-macos
    sha256=d79456af91d338282f04bce729445c84da569442b91fb1f0eab2c94175ed99ac
    ;;
  MINGW*:x86_64 | MSYS*:x86_64 | CYGWIN*:x86_64)
    target=x86_64-windows
    sha256=ef0abc38c2ff255e767709ee8796597bfb728f3eb5715eed9041b6398ac7ed16
    bin=wasm-opt.exe
    ;;
  *)
    echo "install-binaryen: unsupported platform $os ($arch)" >&2
    exit 1
    ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

archive="binaryen-${tag}-${target}.tar.gz"
url="https://github.com/WebAssembly/binaryen/releases/download/${tag}/${archive}"
curl --proto '=https' --tlsv1.2 -sSfL -o "$work/$archive" "$url"

if command -v sha256sum >/dev/null; then
  actual=$(sha256sum "$work/$archive" | tr -d '\r' | awk '{ print $1 }')
else
  actual=$(shasum -a 256 "$work/$archive" | tr -d '\r' | awk '{ print $1 }')
fi
if [ "$actual" != "$sha256" ]; then
  echo "install-binaryen: checksum mismatch for $archive (got $actual, expected $sha256)" >&2
  exit 1
fi

tar -xzf "$work/$archive" -C "$work"
mkdir -p "$dest"
dest=$(cd "$dest" && pwd)
install -m 755 "$work/binaryen-${tag}/bin/${bin}" "$dest/$bin"
# macOS release binaries dynamically link against @rpath/libbinaryen.dylib (`../lib`).
if [ -f "$work/binaryen-${tag}/lib/libbinaryen.dylib" ]; then
  lib_dir=$(dirname "$dest")/lib
  mkdir -p "$lib_dir"
  install -m 755 "$work/binaryen-${tag}/lib/libbinaryen.dylib" "$lib_dir/libbinaryen.dylib"
fi
