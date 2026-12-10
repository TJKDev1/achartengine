#!/usr/bin/env bash
# Builds the docs site from `docs/` into `target/book` and fails on a broken internal link.
#
# Every Markdown file in `docs/` must have a chapter in `docs/SUMMARY.md`: mdBook skips a file it
# isn't told about, and a link to that file would then break only on the site. lychee runs
# offline, so it checks links between pages and their #fragments but not web URLs.
#
# Needs `mdbook` and `lychee` on PATH; `scripts/install-book-tools.sh` pins the versions CI uses.
#
# Usage: scripts/check-book.sh
set -euo pipefail

cd "$(dirname "$0")/.."

missing=0
while IFS= read -r file; do
  chapter=${file#docs/}
  if ! grep -qF "]($chapter)" docs/SUMMARY.md; then
    echo "docs/SUMMARY.md has no chapter for $file" >&2
    missing=1
  fi
done < <(git ls-files --cached --others --exclude-standard 'docs/*.md' ':!docs/SUMMARY.md')
if [ "$missing" -ne 0 ]; then
  exit 1
fi

rm -rf target/book
mdbook build docs
# mdBook's 404 page links to the site root, which only exists once deployed.
lychee --offline --include-fragments --no-progress --exclude-path '404\.html$' target/book
