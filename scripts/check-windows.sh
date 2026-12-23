#!/usr/bin/env bash
# Lints crates and their tests for Windows from macOS or Linux, to find code behind
# `#[cfg(windows)]` or `#[cfg(unix)]` that doesn't compile or trips a lint there, such as an
# import only Unix code uses.
#
# It runs nothing and never links, so it can't find a test that fails on Windows, C code that
# doesn't build there or a missing library. CI's `test (windows-latest)` does.
#
# Some dependencies, such as ring, compile C code, which needs Microsoft's headers. A lint reads
# only Rust, so a stand-in takes the place of the C compiler and writes empty files. The build
# has its own target folder, so nothing else ever links them.
#
# Usage: scripts/check-windows.sh [crate...]   (achart-desktop without arguments; needs rustup)
set -euo pipefail

target=x86_64-pc-windows-msvc
cd "$(dirname "$0")/.."
if ! rustup target list --installed | grep -qx "$target"; then
  rustup target add "$target"
fi

tools=$(mktemp -d)
trap 'rm -rf "${tools:?}"' EXIT
cat >"$tools/clang-cl" <<'TOOL'
#!/usr/bin/env bash
# Creates the file each way of naming an output asks for: `-o file`, `-Fofile`, `-out:file`.
previous=
for argument in "$@"; do
  if [ "$previous" = -o ]; then : >"$argument"; fi
  case "$argument" in
    # `F[o]` keeps the spelling check from reading a word.
    [-/]F[o]*) : >"${argument:3}" ;;
    [-/]out:* | [-/]OUT:*) : >"${argument#*:}" ;;
  esac
  previous=$argument
done
TOOL
chmod +x "$tools/clang-cl"
cp "$tools/clang-cl" "$tools/llvm-lib"

if [ $# -eq 0 ]; then
  set -- achart-desktop
fi
packages=()
for crate in "$@"; do
  packages+=(--package "$crate")
done

# An empty wrapper turns off sccache, which refuses a compiler it doesn't know.
export RUSTC_WRAPPER='' CARGO_BUILD_RUSTC_WRAPPER=''
export CC_x86_64_pc_windows_msvc="$tools/clang-cl"
export CXX_x86_64_pc_windows_msvc="$tools/clang-cl"
export AR_x86_64_pc_windows_msvc="$tools/llvm-lib"
export CARGO_TARGET_DIR=target/windows-lint
cargo clippy "${packages[@]}" --all-targets --all-features --locked --target "$target" -- -D warnings
echo "check-windows: ok ($*)"
