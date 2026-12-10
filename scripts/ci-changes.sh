#!/usr/bin/env bash
# Decides whether a CI run needs the Rust jobs. Writes `code=false` to $GITHUB_OUTPUT when every
# file the change touches is documentation that no code reads, and `code=true` otherwise. A
# manual run, a new branch, or a base commit the checkout doesn't have runs everything.
#
# The guide in docs/guide/ counts as code: examples/first-plugin's tests include it and check its
# code blocks against the real files.
#
# Usage: BASE=<sha> HEAD_SHA=<sha> EVENT=<event name> scripts/ci-changes.sh
set -euo pipefail

docs_only='^(docs/|[^/]+\.md$|LICENSE-[A-Z]+$)'
code=true
if [ "$EVENT" != workflow_dispatch ] && [ -n "$BASE" ] \
  && [ "$BASE" != 0000000000000000000000000000000000000000 ] \
  && git cat-file -e "$BASE^{commit}" 2>/dev/null; then
  changed=$(git diff --name-only "$BASE" "$HEAD_SHA")
  if [ -n "$changed" ] \
    && ! grep -qvE "$docs_only" <<<"$changed" \
    && ! grep -qE '^docs/guide/' <<<"$changed"; then
    code=false
  fi
fi

echo "code=$code"
echo "code=$code" >>"${GITHUB_OUTPUT:-/dev/null}"
