#!/usr/bin/env bash
# Builds the docs site from `docs/` into `target/book` and fails on a broken internal link.
#
# Every Markdown file in `docs/` must have an entry in `docs/SUMMARY.md`: mdBook skips a file it
# isn't told about, and a link to that file would then break only on the site. lychee runs
# offline, so it checks links between pages and their #fragments but not web URLs. A page links
# to a file outside `docs/` by its URL on GitHub, so those links are checked against the working
# tree here.
#
# Needs `mdbook` and `lychee` on PATH; `scripts/install-book-tools.sh` pins the versions CI uses.
#
# Usage: scripts/check-book.sh
set -euo pipefail

cd "$(dirname "$0")/.."

has_missing_page=0
while IFS= read -r file; do
  page=${file#docs/}
  if ! grep -qF "]($page)" docs/SUMMARY.md; then
    echo "docs/SUMMARY.md has no entry for $file" >&2
    has_missing_page=1
  fi
done < <(git ls-files --cached --others --exclude-standard 'docs/*.md' ':!docs/SUMMARY.md')

repo_url='https://github.com/TJKDev1/achartengine/blob/main/'
has_missing_file=0
while IFS= read -r path; do
  if [ ! -e "$path" ]; then
    echo "docs/ links to $repo_url$path, which doesn't exist" >&2
    has_missing_file=1
  fi
done < <(grep -rhoE "${repo_url//./\\.}[^)#> ]+" docs | sed "s#^$repo_url##" | sort -u)

if [ "$has_missing_page" -ne 0 ] || [ "$has_missing_file" -ne 0 ]; then
  exit 1
fi

# The hello lists the operations a client can call. Each has a level-three heading in the reference.
host_ops=$(sed -n '/^pub(crate) const OPERATIONS:/,/^];/p' crates/achart-desktop/src/dev_channel.rs |
  grep -oE '"[^"]+"' | tr -d '"' | sort)
book_ops=$(sed -n 's/^### `\([^`]*\)`$/\1/p' docs/dev-channel.md | sort)
if ! diff -u <(echo "$host_ops") <(echo "$book_ops"); then
  echo "docs/dev-channel.md must list each operation in the host's hello once" >&2
  exit 1
fi

rm -rf target/book
mdbook build docs
# mdBook's 404 page links to the site root, which only exists once deployed.
lychee --offline --include-fragments --no-progress --exclude-path '404\.html$' target/book
