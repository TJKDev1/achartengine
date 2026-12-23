#!/usr/bin/env bash
# Stop: if Rust or TOML files changed, run clippy (-D warnings). On failure, exit 2 so the
# errors go back to Claude to fix. Runs only once per stop (stop_hook_active) to avoid loops.
input=$(cat)
active=$(printf '%s' "$input" | jq -r '.stop_hook_active // false')
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
[ -f Cargo.toml ] || exit 0

# "Changed" means uncommitted (incl. untracked) OR committed but not yet pushed: Claude often
# commits before it stops, which leaves a clean tree. Pushed work already passed pre-push.
# Commits count from where the branch left its remote upstream, or origin/main if it has none, so
# a branch without commits of its own isn't checked when main moves on. A local upstream may hold
# unpushed work, so it doesn't count. If git fails or finds several such points, run the check.
files=(':(top)*.rs' ':(top)*.toml')
if ! changed=$(git status --porcelain --untracked-files=all -- "${files[@]}" 2>/dev/null); then
  changed="git status failed"
fi
if [ -z "$changed" ]; then
  base=$(git rev-parse --symbolic-full-name '@{upstream}' 2>/dev/null)
  case "$base" in
    refs/remotes/*) ;;
    *) base=refs/remotes/origin/main ;;
  esac
  if ! changed=$(git diff --no-relative --name-only "$base...HEAD" -- "${files[@]}" 2>/dev/null); then
    changed="no merge base with $base"
  elif [ "$(git merge-base --all "$base" HEAD | wc -l)" -ne 1 ]; then
    changed="several merge bases with $base"
  fi
fi
[ -z "$changed" ] && exit 0

out=$(cargo clippy --workspace --all-targets --all-features --quiet --message-format=short -- -D warnings 2>&1)
status=$?
[ $status -eq 0 ] && exit 0

if [ "$active" = "true" ]; then
  printf '{"systemMessage": "cargo clippy still fails; see `cargo clippy --workspace --all-targets`."}\n'
  exit 0
fi
{
  echo "cargo clippy failed (workspace lints are strict; fix these before finishing):"
  printf '%s\n' "$out" | grep -E '(error|warning)(\[|:)' | grep -v '^error: could not compile' | head -40
} >&2
exit 2
