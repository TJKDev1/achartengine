#!/usr/bin/env bash
# Decides whether a CI run needs the Rust jobs, and what the mutants and bench jobs compare
# against.
# Writes two outputs to $GITHUB_OUTPUT:
#
# - `code`: `false` when every file the change touches is documentation that no code reads, and
#   `true` otherwise. A manual run, a new branch, or a base commit the checkout doesn't have runs
#   everything.
# - `base`: the commit to diff against, or empty when there is none (a new branch, or a manual
#   run without one). The mutants job tests the whole workspace when it is empty.
#
# A PR's run checks out GitHub's merge of the PR into main, so its base is that commit's first
# parent. The base in the event can be older, and would charge the PR for what main gained since.
#
# The guide in docs/guide/ counts as code: examples/first-plugin's tests include it and check its
# code blocks against the real files.
#
# Usage: BASE=<sha> HEAD_SHA=<sha> EVENT=<event name> scripts/ci-changes.sh
set -euo pipefail

docs_only='^(docs/|changelog\.d/|[^/]+\.md$|LICENSE-[A-Z]+$)'
base=
if [ "$EVENT" = pull_request ]; then
  BASE=$(git rev-parse "$HEAD_SHA^1")
fi
if [ -n "$BASE" ] && [ "$BASE" != 0000000000000000000000000000000000000000 ] \
  && git cat-file -e "$BASE^{commit}" 2>/dev/null; then
  base=$(git rev-parse "$BASE^{commit}")
fi

code=true
if [ "$EVENT" != workflow_dispatch ] && [ -n "$base" ]; then
  changed=$(git diff --name-only "$base" "$HEAD_SHA")
  if [ -n "$changed" ] \
    && ! grep -qvE "$docs_only" <<<"$changed" \
    && ! grep -qE '^docs/guide/' <<<"$changed"; then
    code=false
  fi
fi

echo "code=$code"
echo "base=$base"
{
  echo "code=$code"
  echo "base=$base"
} >>"${GITHUB_OUTPUT:-/dev/null}"
