#!/usr/bin/env bash
# Counts the benchmarks of `bench/benches/counts.rs` at a PR's base and at the commit checked
# out, in this checkout, and fails when one got more than 3 % slower (ADR 0070): its instruction
# count, its heap bytes at the peak, or the memory scenario's plugin linear memory. Every
# benchmark that changed by 1 % or more, up or down, goes in a table in $GITHUB_STEP_SUMMARY.
#
# With ACCEPT_SLOWER=true, the PR has the `accept-slower` label: a rise is still reported, and
# the script passes.
#
# Usage: BASE=<sha> [ACCEPT_SLOWER=true] scripts/bench-compare.sh
#        (needs cargo, jq, valgrind and gungraun-runner at the version Cargo.lock pins)
#
# The script checks out the base and then the commit it started at again, so everything runs
# from functions that bash has read before the checkout replaces this file.
set -euo pipefail

fail_percent=3
report_percent=1
# Where the memory scenario writes its linear memory (`benches/counts.rs`).
linear_memory=target/bench-memory/memory_chart.plugin_chart_100000.txt

main() {
  local started result= token=${GH_TOKEN:-}
  unset GH_TOKEN
  local head target_dir head_gungraun base_gungraun base_memory= status=0 slower=false rows
  head=$(git rev-parse HEAD)
  head_gungraun=$(gungraun_version < Cargo.lock)
  target_dir=$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)
  # A cached target folder may hold the counts of another run.
  rm -rf "$target_dir/gungraun" target/bench-memory

  if [ "${1:-}" = --record ]; then
    # Measure the run a hit avoids separately from compilation, which the PR may need too.
    cargo bench -p achart-bench --bench counts --locked --no-run
    started=$SECONDS
    counts --save-baseline=base
    python3 scripts/bench-baseline.py record "$RUNNER_TEMP/bench-base" \
      "$target_dir/gungraun" "$((SECONDS - started))"
    return
  fi

  # Distinguish an unavailable base from one that predates the benchmarks.
  git rev-parse --verify --end-of-options "$BASE^{commit}" >/dev/null
  if ! git cat-file -e "$BASE:bench/benches/counts.rs" 2>/dev/null; then
    echo "The base has no counted benchmarks, so each one is new."
  elif base_gungraun=$(git show "$BASE:Cargo.lock" | gungraun_version) &&
    [ "$base_gungraun" != "$head_gungraun" ]; then
    # gungraun-runner is installed at the PR's version, and refuses the base's library.
    echo "The base uses gungraun $base_gungraun and the PR $head_gungraun, so the counts" \
      "can't be compared." >>"${GITHUB_STEP_SUMMARY:-/dev/stdout}"
    return
  elif [ "${1:-}" = --reuse ] && result=$(GH_TOKEN="$token" python3 scripts/bench-baseline.py \
    restore "$RUNNER_TEMP/bench-base" "$target_dir/gungraun"); then
    echo "$result" >>"${GITHUB_STEP_SUMMARY:-/dev/stdout}"
    base_memory=$(cat "$linear_memory")
  else
    # A failed restore may have copied only part of the baseline.
    rm -rf "$target_dir/gungraun" target/bench-memory
    git checkout --quiet --detach "$BASE"
    started=$SECONDS
    counts --save-baseline=base
    echo "${result:-No reusable main counts.} Built and counted $BASE in this job in" \
      "$((SECONDS - started)) s." >>"${GITHUB_STEP_SUMMARY:-/dev/stdout}"
    base_memory=$(cat "$linear_memory" 2>/dev/null || true)
    git checkout --quiet --detach "$head"
  fi
  rm -f "$linear_memory"

  # gungraun exits with 3 when a benchmark went past a limit, and cargo passes that on. Any
  # other failure means a benchmark couldn't run.
  counts --baseline=base --callgrind-limits="ir=$fail_percent%" \
    --dhat-limits="gb=$fail_percent%" --save-summary=json || status=$?
  case $status in
    0) ;;
    3) slower=true ;;
    *) exit "$status" ;;
  esac

  rows=$(changed_counts "$target_dir/gungraun/achart-bench/counts")
  if [ -n "$base_memory" ]; then
    rows+=$(compare_linear_memory "$base_memory") || slower=true
  fi

  write_summary "$rows" "$slower" >>"${GITHUB_STEP_SUMMARY:-/dev/stdout}"
  if [ "$slower" = true ] && [ "${ACCEPT_SLOWER:-false}" != true ]; then
    exit 1
  fi
}

# The version of the gungraun crate in Cargo.lock, or nothing if it has none.
gungraun_version() {
  awk '
    { sub(/\r$/, "") }
    $0 == "name = \"gungraun\"" { found = 1; next }
    found { gsub(/^version = "|"$/, ""); print; found = 0 }'
}

# Runs the counted benchmarks, as many at once as the machine has cores. CI compares
# instructions alone, so Callgrind's cache simulation, which takes more than half of each run,
# is off. `counts.rs` keeps Valgrind out of the benchmarks' child processes itself; passing it
# here does the same for a base from before #411, whose setups would otherwise run cargo under
# Valgrind.
counts() {
  cargo bench -p achart-bench --bench counts --locked -- --parallel=auto \
    --valgrind-args=--trace-children=no --callgrind-args=--cache-sim=no "$@"
}

# The metrics in the summaries under $1 that changed by $report_percent % or more, or that the
# base didn't have, one per line: benchmark, metric, base, head and change in %, separated by
# tabs.
changed_counts() {
  find "$1" -name summary.json -print0 | xargs -0 -r jq -r --argjson min "$report_percent" '
    (.module_path + "::" + .id) as $benchmark
    | .profiles[] | .data.total.metrics | to_entries[]
    | select(.key == "Ir" or .key == "AtTGmaxBytes")
    | (if .key == "Ir" then "instructions" else "heap bytes at the peak" end) as $metric
    | .value.values as $values
    | if $values.old == null then
        [$benchmark, $metric, "", ($values.new | tostring), "new"]
      else
        (.value.change.diff_pct | tonumber) as $change
        | select($change >= $min or $change <= -$min)
        | [$benchmark, $metric, ($values.old | tostring), ($values.new | tostring),
           ($change * 100 | round / 100 | tostring)]
      end
    | @tsv' | sort
}

# Compares the plugins' linear memory with the base's, $1. Prints a row for the table, after a
# newline, if it changed by $report_percent % or more, and fails if it rose more than
# $fail_percent %.
compare_linear_memory() {
  local head_memory change
  head_memory=$(cat "$linear_memory" 2>/dev/null) || return 0
  change=$(jq -n --argjson old "$1" --argjson new "$head_memory" \
    '($new - $old) * 100 / $old * 100 | round / 100') || true
  if [ -z "$change" ]; then
    echo "The linear memory of the base, $1, and of the PR, $head_memory, don't compare." >&2
    return 1
  fi
  if jq -en --argjson change "$change" --argjson min "$report_percent" \
    '$change >= $min or $change <= -$min' >/dev/null; then
    printf '\n%s\t%s\t%s\t%s\t%s' counts::memory::memory_chart::plugin_chart_100000 \
      "plugin linear memory" "$1" "$head_memory" "$change"
  fi
  ! jq -en --argjson change "$change" --argjson max "$fail_percent" '$change > $max' >/dev/null
}

# The job summary: the rows of $1 as a table, and what to do if $2 says a benchmark got slower.
write_summary() {
  echo "## Benchmarks against the base"
  echo
  if [ -z "${1//[$'\n']/}" ]; then
    echo "No benchmark changed by $report_percent % or more."
  else
    echo "Benchmarks that changed by $report_percent % or more. A rise of more than" \
      "$fail_percent % fails."
    echo
    echo "| Benchmark | Metric | Base | Head | Change (%) |"
    echo "|-----------|--------|-----:|-----:|-----------:|"
    grep -v '^$' <<<"$1" |
      awk -F'\t' '{ printf "| `%s` | %s | %s | %s | %s |\n", $1, $2, $3, $4, $5 }'
  fi
  if [ "$2" = true ]; then
    echo
    if [ "${ACCEPT_SLOWER:-false}" = true ]; then
      echo "A benchmark rose more than $fail_percent %, and the PR has the \`accept-slower\` label."
    else
      echo "A benchmark rose more than $fail_percent %. If the PR has to be slower, add the"
      echo "\`accept-slower\` label, say why in its description, and re-run this job (ADR 0070)."
    fi
  fi
}

main "$@"; exit
