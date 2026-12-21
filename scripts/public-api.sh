#!/usr/bin/env bash
# Writes each workspace library's public API to public-api.txt in its folder (DESIGN §6.5),
# except unpublished ones. Pass crate names to update only those crates.
# The files are committed, so any public API change shows up as a diff in review. CI reruns
# this with no arguments and fails if a file changed; rerun it locally and commit the result.
#
# Needs cargo-public-api (`cargo install --locked cargo-public-api`) and a nightly toolchain for
# rustdoc JSON, which the script installs. The nightly is pinned because rustdoc's output
# changes between nightlies, and the files must not change unless the API does. When you bump
# it, rerun the script and commit the diff.
set -euo pipefail

toolchain=nightly-2026-11-25
if ! rustup which --toolchain "$toolchain" cargo >/dev/null 2>&1; then
  rustup toolchain install "$toolchain" --profile minimal >/dev/null
fi

# Library crates as "name directory", leaving out those with `publish = false`, such as
# `achart-bench`, which have no API of its own (ADR 0070). jq on Windows prints CRLF; strip
# the CR.
crates=$(cargo metadata --format-version 1 --no-deps --locked | jq -r '
  .packages[] | select(any(.targets[]; .kind | index("lib")) and .publish != [])
  | "\(.name) \(.manifest_path | rtrimstr("Cargo.toml"))"' | tr -d '\r')

find_crate_dir() {
  local requested=$1 crate dir
  while read -r crate dir; do
    if [ "$crate" = "$requested" ]; then
      printf '%s\n' "$dir"
      return 0
    fi
  done <<<"$crates"
  return 1
}

run_crate() {
  local crate=$1 dir=$2 features=
  # achart-ui keeps the palette's row grid behind `row-parts` so plugins don't link it (#699),
  # and the host depends on that API, so its listing includes it.
  # achart-text exposes its native font catalog under system-fonts (#87).
  case "$crate" in
    achart-ui|achart-text) features=--all-features ;;
  esac
  # -s leaves out blanket impls (`impl<T> From<T> for T` etc.), which are noise.
  cargo "+$toolchain" public-api --package "$crate" $features -s | tr -d '\r' >"${dir}public-api.txt"
  echo "public-api: $crate"
}

if [ $# -eq 0 ]; then
  while read -r crate dir; do
    run_crate "$crate" "$dir"
  done <<<"$crates"
else
  dirs=()
  for requested in "$@"; do
    if ! dir=$(find_crate_dir "$requested"); then
      echo "public-api: unknown or unpublished library crate \`$requested\`" >&2
      exit 1
    fi
    dirs+=("$dir")
  done
  i=0
  for requested in "$@"; do
    run_crate "$requested" "${dirs[$i]}"
    i=$((i + 1))
  done
fi
