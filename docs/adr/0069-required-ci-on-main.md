# 0069: Required CI on main

- Status: accepted, amended by [ADR 0070](0070-performance-budgets.md) (a new job may run beside
  `required` for a trial an ADR sets)
- Date: 2026-12-12
- Issue: #380

## Context

[ADR 0003](0003-pr-flow.md) sent larger changes through pull requests but left `main`
unprotected, so small changes could still be pushed straight to it. CI was a convention, not a
gate, and agents made up for that by running CI's slowest checks locally before every push. In
one day that came to about 3.3 hours of `cargo mutants` and 3 hours of whole-workspace clippy,
on top of the same jobs in CI. A CI run takes 3 to 7 minutes.

## Options

1. **Keep ADR 0003.** Quality holds only while every agent runs every check locally, and
   mutation tests are the slowest of them.
2. **Require CI on `main`, every change through a PR.** CI becomes the gate, and local runs only
   need to be fast enough to catch mistakes early. A one-line fix waits for CI instead of
   landing at once.

## Decision

Option 2. `main` requires one check, CI's `required` job, which passes when every other job
passed or was skipped because the change doesn't need it. The job list stays in the workflow,
not in the repository settings. Branch protection applies to admins too, so nobody pushes to
`main` directly.

A docs-only change skips the Rust jobs (`scripts/ci-changes.sh`), so it merges about a minute
after its PR opens. Auto-merge (`gh pr merge --auto --squash`) merges a PR the moment CI
passes, so opening one costs no waiting.

ADR 0003's line between small and larger changes stays, but it now decides only whether a PR
needs reviews: larger changes need the two from ADR 0003 and [0004](0004-readability.md), small
ones don't.

The same applies to ChartScript, the app and the website.

## Consequences

- CI is the only check every change must pass. Mutation tests run locally only to fix what CI's
  `mutants` job reports.
- Every change, even a typo fix, goes through a PR.
- A job added to CI must also be added to the `required` job's `needs`, or a failure in it won't
  block a merge.
