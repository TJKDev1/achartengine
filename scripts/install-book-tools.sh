#!/usr/bin/env bash
# Installs the mdBook and lychee releases that CI builds the docs site with, on x86_64 Linux, and
# fails if a download doesn't match its pinned SHA-256. Dependabot doesn't see these pins. To
# update one, change its version here and in CONTRIBUTING, and take the new checksum from the
# release page.
#
# Usage: scripts/install-book-tools.sh DIR   (DIR must be on PATH, for example ~/.cargo/bin)
set -euo pipefail

dest=$1
mdbook_version=0.5.4
mdbook_sha256=3f28de05dafca9d0f2eab99c662116b0e37b89b1d96a08f8f430b9eeae958cd7
lychee_version=0.24.2
lychee_sha256=1f4e0ef7f6554a6ed33dd7ac144fb2e1bbed98598e7af973042fc5cd43951c9a

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Downloads URL to $work/NAME and checks it against SHA256.
fetch() {
  local url=$1 name=$2 sha256=$3
  curl --proto '=https' --tlsv1.2 -sSfL -o "$work/$name" "$url"
  echo "$sha256  $work/$name" | sha256sum --check --strict
}

target=x86_64-unknown-linux-gnu
mdbook_url=https://github.com/rust-lang/mdBook/releases/download/v$mdbook_version
fetch "$mdbook_url/mdbook-v$mdbook_version-$target.tar.gz" mdbook.tar.gz "$mdbook_sha256"
tar -xzf "$work/mdbook.tar.gz" -C "$work"
install -m 755 "$work/mdbook" "$dest/mdbook"

lychee_url=https://github.com/lycheeverse/lychee/releases/download/lychee-v$lychee_version
fetch "$lychee_url/lychee-$target.tar.gz" lychee.tar.gz "$lychee_sha256"
tar -xzf "$work/lychee.tar.gz" -C "$work"
install -m 755 "$work/lychee-$target/lychee" "$dest/lychee"
