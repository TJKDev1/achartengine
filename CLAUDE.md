# AChartEngine: notes for Claude

A Rust charting engine with a headless core, sandboxed WASM plugins and a native desktop host.
**[docs/DESIGN.md](docs/DESIGN.md) is the source of truth.** Read the relevant section before
changing architecture, and update it (or add an ADR in `docs/adr/`) when a decision changes.

## Commands

- Lint: `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- Test: `cargo test --workspace --all-features`
- wasm32: `cargo check -p achart-core --target wasm32-unknown-unknown` (and `--target wasm32v1-none`, which has no `std`)
- Windows lint from this machine: `bash scripts/check-windows.sh [crate...]` when code or tests
  differ by platform; it runs no tests
- Docs: `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- Dependencies: `cargo deny check` and `cargo shear`
- Hygiene: `typos`, `taplo fmt --check`, `zizmor .github/workflows` (actions are pinned to SHAs)
- Public API: `bash scripts/public-api.sh [crate...]` rewrites `public-api.txt` for the named
  crates (or all published libraries in `crates/` and `plugins/` with no args); commit the diff
- Changelog: `bash scripts/changelog.sh check` validates `changelog.d/` fragments and `assemble`
  folds them into `CHANGELOG.md` (see `changelog.d/README.md`)
- Prose: `bash scripts/check-prose.sh` (padding words in docs, comments and commit messages)
- Docs site: `bash scripts/check-book.sh` builds `docs/` with mdBook and checks its links
- Mutation tests: CI runs them on every PR. Run `cargo mutants --in-diff <(git diff HEAD)`
  locally only to fix a mutant CI reported missed.

While iterating, lint and test only the crates you changed (`-p <crate>`), plus the crates
that depend on them when you change a public API. Don't run the workspace-wide commands above
yourself before pushing: the pre-push hook runs them and blocks the push on a failure, and CI
runs everything. Several agents often build on this machine at once, and each workspace-wide
run in a fresh worktree compiles wasmtime and Cranelift.

## Rules

- The lints deny panics, indexing, wildcard matches, wall clocks and std float maths, and say what
  to use instead (`Cargo.toml`, `clippy.toml`). Fix the code; to suppress one, use
  `#[expect(lint, reason = "...")]`.
- `achart-core` is `#![no_std]` + `alloc` (ADR 0002): no I/O, no threads, no OS APIs. Add
  dependencies with `default-features = false`.
- Tests must fail when the behaviour breaks. CI's `cargo mutants` checks this on every change.
- Don't add a dependency without asking first.
- Code, comments, docs and commit messages follow `docs/STYLE.md`. Reread what you wrote for its
  "patterns to avoid" before committing; you won't notice them while writing.
- Crate layering lives in `scripts/check-layering.sh`. A new crate needs an entry there, and
  choosing what it may depend on is an architectural decision: ask if DESIGN doesn't settle it.

## Workflow

- Conventional Commits, such as `feat(core): ...`. Put user-facing changelog entries in
  `changelog.d/<slug>.<section>.md` rather than editing `CHANGELOG.md` directly.
- Every change goes through a PR: `main` requires CI's `required` job (ADR 0069). Turn on
  auto-merge with `gh pr merge --auto --squash` and move on; don't poll CI with sleep loops.
  A docs-only change skips the Rust jobs. Larger changes (new crate or dependency, ABI/public
  API/architecture, >~300 lines) also need an independent `/code-review` and
  `/readability-review` before you turn on auto-merge (ADR 0003, 0004).
- Planning lives on GitHub (TJKDev1/achartengine): milestones = phases, issues = work items, plus
  the project board. Reference issues in commits (`Closes #N`). File new work as issues instead
  of leaving TODOs.
- Ask the user before making architectural decisions that DESIGN.md doesn't settle.
