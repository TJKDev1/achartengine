# shellcheck shell=bash
# Sourced by the scripts that build .wasm files people download: keeps the build machine's paths
# out of them (#732).
#
# A panic's message names its source file. Cargo writes the workspace's own files relative to
# it, but a dependency from the registry or a git checkout is under $CARGO_HOME, by default
# ~/.cargo, so its path carries the user's home directory into every shipped module. Cargo's
# `trim-paths` profile setting would fix this, but it isn't stable yet, so this script adds
# rustc's --remap-path-prefix to RUSTFLAGS. RUSTFLAGS reaches only the --target build, so host
# build scripts and proc macros keep their cache. A home directory with a space in it would be
# split by RUSTFLAGS; such a path isn't remapped and wasm_has_no_home_paths reports it.

cargo_home=${CARGO_HOME:-$HOME/.cargo}
# rustc applies the last prefix that matches, so CARGO_HOME, inside $HOME by default, comes last.
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=/home --remap-path-prefix=$cargo_home=/cargo"

# Fails, naming the file, if a .wasm file still holds the home directory's path.
wasm_has_no_home_paths() {
  local wasm
  for wasm in "$@"; do
    if grep -qaF "$HOME/" "$wasm"; then
      echo "error: $wasm holds a path inside $HOME; see scripts/wasm-paths.sh" >&2
      return 1
    fi
  done
}
