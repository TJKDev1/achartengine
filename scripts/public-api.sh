#!/usr/bin/env bash
# Writes each workspace library's public API to public-api.txt in its folder (DESIGN §6.5),
# except unpublished ones.
# The files are committed, so any public API change shows up as a diff in review. CI reruns
# this and fails if a file changed; rerun it locally and commit the result when that happens.
#
# Needs cargo-public-api (`cargo install --locked cargo-public-api`) and a nightly toolchain for
# rustdoc JSON, which the script installs. The nightly is pinned because rustdoc's output
# changes between nightlies, and the files must not change unless the API does. When you bump
# it, rerun the script and commit the diff.
set -euo pipefail

toolchain=nightly-2026-11-25
rustup toolchain install "$toolchain" --profile minimal >/dev/null

# Library crates as "name directory", leaving out those with `publish = false`, such as
# `achart-bench`, which have no API of their own (ADR 0070). jq on Windows prints CRLF; strip
# the CR.
crates=$(cargo metadata --format-version 1 --no-deps --locked | jq -r '
  .packages[] | select(any(.targets[]; .kind | index("lib")) and .publish != [])
  | "\(.name) \(.manifest_path | rtrimstr("Cargo.toml"))"' | tr -d '\r')

while read -r crate dir; do
  # -s leaves out blanket impls (`impl<T> From<T> for T` etc.), which are noise.
  cargo "+$toolchain" public-api --package "$crate" -s | tr -d '\r' >"${dir}public-api.txt"
  echo "public-api: $crate"
done <<<"$crates"
