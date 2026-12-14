#!/usr/bin/env bash
# Checks the time budgets of ADR 0070 on the reference machine, before a release: runs
# `benches/times.rs` and compares criterion's median for each benchmark row of
# `bench/budgets.toml` with its budget, printing both.
#
# A row with `missed = <issue>` is known to miss: its miss is printed with the issue and
# doesn't fail the check, and once it passes the check says to take the line out. A row with
# `pending = <issue>` has no benchmark yet and is skipped, unless the issue is closed, which
# fails the check (it needs `gh`). A `profiled` row is listed for the person to compare with
# #412's or #413's profiling. The check fails on any other miss, on a benchmark whose result
# didn't come from this run, and on a benchmark row with no benchmarks and no `pending`.
#
# Usage: scripts/check-budgets.sh [--no-run] [criterion arguments...]
#   --no-run  compares the results of the last run of this script instead of running again
# Run it on the reference machine, on mains power, once no `rustc` is left running. It reads
# criterion's results under `$CARGO_TARGET_DIR`, or `target`. Needs cargo, jq and awk.
set -euo pipefail

cd "$(dirname "$0")/.."

target="${CARGO_TARGET_DIR:-target}"
# Criterion keeps results from earlier runs; only those newer than this file count.
marker="$target/criterion/.check-budgets-run"
run=true
if [ "${1:-}" = "--no-run" ]; then
    run=false
    shift
fi
if "$run"; then
    mkdir -p "$target/criterion"
    touch "$marker"
    cargo bench -p achart-bench --bench times --locked -- "$@"
elif [ ! -f "$marker" ]; then
    echo "error: no run of this script to compare; run it without --no-run first" >&2
    exit 1
fi

# Whether issue `$1` is closed, if `gh` can say.
closed() {
    command -v gh >/dev/null &&
        [ "$(gh issue view "$1" --json state --jq .state 2>/dev/null)" = "CLOSED" ]
}

# One line per budget, its fields split by `|`, which no row's text holds: what, milliseconds,
# checked_by, pending, missed, issue, then the benchmark ids split by spaces. A `benchmarks`
# list may span lines.
rows=$(awk '
    function flush() {
        if (what != "") {
            printf "%s|%s|%s|%s|%s|%s|%s\n", what, ms, by, pending, missed, issue, ids
        }
        what = ""; ms = ""; by = ""; pending = ""; missed = ""; issue = ""; ids = ""; listing = 0
    }
    function add_ids(text) {
        while (match(text, /"[^"]*"/)) {
            ids = ids (ids == "" ? "" : " ") substr(text, RSTART + 1, RLENGTH - 2)
            text = substr(text, RSTART + RLENGTH)
        }
    }
    /^\[\[budget\]\]/ { flush(); next }
    listing { add_ids($0); if ($0 ~ /\]/) listing = 0; next }
    /^what = / { what = substr($0, 9, length($0) - 9) }
    /^milliseconds = / { ms = $3 }
    /^megabytes = / { ms = "" }
    /^checked_by = / { by = $3; gsub(/"/, "", by) }
    /^pending = / { pending = $3 }
    /^missed = / { missed = $3 }
    /^issue = / { issue = $3 }
    /^benchmarks = \[/ {
        rest = substr($0, index($0, "[") + 1)
        add_ids(rest)
        if (rest !~ /\]/) listing = 1
    }
    END { flush() }
' bench/budgets.toml)

failed=0
while IFS='|' read -r what ms by pending missed issue ids; do
    if [ "$by" = "profiled" ]; then
        printf 'profiled  %s (#%s)\n' "$what" "$issue"
        continue
    fi
    if [ -n "$pending" ]; then
        if closed "$pending"; then
            printf 'CLOSED    %s: #%s is closed; write its benchmark\n' "$what" "$pending"
            failed=1
        else
            printf 'pending   %s (#%s)\n' "$what" "$pending"
        fi
        continue
    fi
    if [ -z "$ids" ]; then
        printf 'NO BENCH  %s: no benchmarks and no pending issue\n' "$what"
        failed=1
        continue
    fi
    for id in $ids; do
        estimates="$target/criterion/${id//\//_}/new/estimates.json"
        if [ ! -f "$estimates" ] || [ -z "$(find "$estimates" -newer "$marker")" ]; then
            printf 'NO RESULT %s: %s has no result from this run\n' "$what" "$id"
            failed=1
            continue
        fi
        median=$(jq '.median.point_estimate / 1000000' "$estimates")
        if awk -v median="$median" -v budget="$ms" 'BEGIN { exit !(median <= budget) }'; then
            if [ -n "$missed" ]; then
                printf 'ok        %s: %.3f ms of %s ms; passes, remove missed = %s\n' \
                    "$id" "$median" "$ms" "$missed"
            else
                printf 'ok        %s: %.3f ms of %s ms\n' "$id" "$median" "$ms"
            fi
        elif [ -n "$missed" ]; then
            printf 'missed    %s: %.3f ms of %s ms (#%s)\n' "$id" "$median" "$ms" "$missed"
        else
            printf 'MISSED    %s: %.3f ms of %s ms\n' "$id" "$median" "$ms"
            failed=1
        fi
    done
done <<<"$rows"

exit "$failed"
