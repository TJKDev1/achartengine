# Contributing to AChartEngine

Thanks for helping. [DESIGN.md](DESIGN.md) is the source of truth for architecture.
Read it before proposing structural changes. Larger decisions are recorded as ADRs in
[docs/adr/](adr/README.md).

## Setup

```sh
rustup show            # installs the pinned toolchain from rust-toolchain.toml
cargo install --locked lefthook cargo-deny git-cliff cargo-mutants cargo-shear typos-cli taplo-cli zizmor wasmtime-cli cargo-public-api
rustup toolchain install nightly-2026-11-25 --profile minimal   # cargo-public-api needs rustdoc JSON
lefthook install       # git hooks: fmt on commit, message check, clippy+tests on a code push
cargo install --locked mdbook@0.5.4 lychee@0.24.2   # the docs site, at the versions CI uses
```

## Everyday commands

| What | Command |
|------|---------|
| Format | `cargo fmt --all` |
| Lint (same as CI) | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| Test | `cargo test --workspace --all-features` |
| `wasm32` check | `cargo check -p achart-core --target wasm32-unknown-unknown` |
| `no_std` check | `cargo check -p achart-core --target wasm32v1-none` |
| Lint for Windows from macOS or Linux | `bash scripts/check-windows.sh [crate...]` (runs no tests; see below) |
| Tests on WASM | `cargo test -p achart-core --target wasm32-wasip1` (needs `wasmtime` on `PATH`) |
| Docs | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` |
| Dependencies | `cargo deny check` |
| Crate layering | `bash scripts/check-layering.sh` |
| Public API snapshots | `bash scripts/public-api.sh [crate...]` (commit the changed `public-api.txt`) |
| Changelog fragments | `bash scripts/changelog.sh check` (`assemble` folds `changelog.d/` into `CHANGELOG.md`) |
| Padding words ([STYLE](STYLE.md)) | `bash scripts/check-prose.sh` |
| Docs site and its links | `bash scripts/check-book.sh` (builds into `target/book`) |
| WASM size budget | `bash scripts/check-wasm-size.sh` |
| Spelling, TOML, workflows | `typos`, `taplo fmt --check`, `zizmor .github/workflows`, `actionlint` |

## Code rules

The lints in the root `Cargo.toml` and `clippy.toml` are **very strict on purpose**, and CI
rejects any warning. In short:

- **No panics in library code.** No `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!`
  or `unreachable!`; return errors instead. Tests may unwrap.
- **No printing.** No `println!`, `eprintln!` or `dbg!`. Use `tracing` for diagnostics.
- **Every public item has docs.** Functions that can fail need an `# Errors` section.
- **Suppressing a lint** uses `#[expect(lint, reason = "...")]`, never `#[allow]`. `expect` warns
  once the lint stops firing, so suppressions can't go stale.
- **`unsafe` is denied workspace-wide.** Code that really needs it puts
  `#[expect(unsafe_code, reason = "...")]` on the smallest item that holds it: one function, as
  in `achart-host-wasmtime`'s module cache, whose reason names the ADR with the safety argument
  (ADR 0071). `achart-sdk` opts in for the whole crate on wasm32 only, since every export it
  generates reads the host's buffers by pointer. Every block needs a `// SAFETY:` comment and
  should do only one unsafe operation.
- **Modules** use `foo.rs` plus `foo/`, never `foo/mod.rs`.
- **Errors:** libraries use `thiserror` with typed errors; binaries and tests may use `anyhow`.
- **Keep it simple.** Pick the clever solution only when the simple one clearly fails a
  requirement, and leave a comment explaining why.
- **Readability.** Code, comments, docs and commit messages follow [docs/STYLE.md](STYLE.md).
  Clippy limits function length, arguments and nesting.

### Determinism

The engine must give bit-for-bit identical output for identical input (DESIGN §7). Clippy
enforces the following in core code:

- No wall clock (`SystemTime::now`, `Instant::now`), `thread::sleep` or `env::var`. Time comes
  from the engine's logical clock.
- No `std` float transcendentals (`sin`, `exp`, `powf`, `atan2`, `hypot`, …) or `powi`, because
  their results vary by platform. Use `libm`.
- No `std::collections::HashMap`/`HashSet`, because iteration order is random. Use `BTreeMap`,
  `IndexMap`, or a fixed-seed hasher.

Host or frontend code that really needs one of these uses `#[expect(clippy::disallowed_methods,
reason = "...")]`.

## Tests

- Unit tests go in a `#[cfg(test)] mod tests` at the bottom of the file. Integration tests go in
  `tests/`.
- Snapshot tests use `insta` for draw lists and other structured output. Property tests use
  `proptest` for update-protocol invariants such as "streaming equals full recompute".
- Rendering tests compare images against references with a tolerance.
- Determinism tests run a scenario twice and compare output hashes.
- Benchmarks are needed for anything on a hot path. Each scenario is written once in `bench/`
  (`achart-bench`) and runs under criterion for times and under gungraun for the instruction
  counts CI compares with the PR's base ([ADR 0070](adr/0070-performance-budgets.md)). CI's
  required `bench` job blocks a code PR if instructions, peak heap bytes or plugin linear
  memory rise more than 3 %. It uses the base commit's counts from a successful push to
  `main` when the CPU model and flags, tools and benchmark setup match. Otherwise it counts
  the base in the PR job. On a hit the summary shows how long the skipped run took on
  `main` after compilation and how long the lookup took. The PR still builds its benchmarks,
  so compare job durations to measure the change in CI time. To compare locally, run
  `BASE=<sha> scripts/bench-compare.sh` in a Linux container with Valgrind and
  `gungraun-runner`. If a PR has to be slower, name the benchmark in the PR description,
  say how much it slowed down and why, add `accept-slower` and re-run the failed job.
  Explain any increase to a budget in the PR description too.
- CI runs `cargo mutants` on changed code: it mutates the code and fails if no test catches the
  change. If a mutant survives, add the missing assertion, or exclude truly untestable code in
  `.cargo/mutants.toml` (`exclude_re`) with a comment. To fix a mutant CI reported, run it locally with `cargo mutants --in-diff <(git diff)`.
  CI splits the mutants across 12 `mutants shard` jobs, and the `mutants` job passes only if
  they all do. A failed shard uploads its `mutants.out-<shard>` artifact, whose `missed.txt`
  lists the mutants that survived. To test a range by hand, run the CI workflow manually with
  `base` set to the commit to diff against.

### Check Windows code from macOS or Linux

Before you push code that differs by platform, or tests that use it, run
`bash scripts/check-windows.sh <crate>`. It lints the crate, its tests and all its features for
`x86_64-pc-windows-msvc`, so an import that only `#[cfg(unix)]` code uses fails in minutes instead
of in CI. The first run compiles the dependencies into `target/windows-lint`, about 1 GB. If the
Rust target is missing, the script adds it with rustup. It needs no Windows SDK: a stand-in for
the C compiler writes empty files, since a lint never links.

It runs nothing. How Windows treats renames, open files, locks and paths shows only in CI's
`test (windows-latest)` job, and so do errors from the linker or a dependency's C code.

### Capture a Windows access violation

The counter test binary exited once with `0xc0000005` (`STATUS_ACCESS_VIOLATION`,
[#179](https://github.com/TJKDev1/achartengine/issues/179)). The next 70 runs passed.
To catch a recurrence, open PowerShell at the workspace root with
[Sysinternals ProcDump](https://learn.microsoft.com/en-us/sysinternals/downloads/procdump)
on `PATH`. Use the executable Cargo reports for this build. Older copies can have
different hashes in the same directory.

```powershell
$artifacts = cargo test --workspace --all-features --no-run --message-format=json
if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed' }
$exe = @($artifacts | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
    $_.reason -eq 'compiler-artifact' -and $_.profile.test -and
    $_.target.name -eq 'achart_test_plugin_counter' -and $_.executable
} | Select-Object -ExpandProperty executable)
if ($exe.Count -ne 1) { throw 'Expected one counter test executable' }
$dumps = New-Item -ItemType Directory -Path "$env:LOCALAPPDATA\counter-$(New-Guid)"
procdump.exe -ma -e -x $dumps.FullName $exe[0]
```

Repeat the last line to run the same binary again. `-x` launches it under ProcDump.
`-e` dumps only unhandled exceptions. Avoid `-e 1`: Wasmtime handles some first-chance
faults itself. Keep the full dump (`-ma`) private because it contains process memory.

If it crashes, copy the executable and its matching PDB beside the dump before rebuilding.
Record `git rev-parse HEAD`, `rustc -Vv`, the Cargo command, `RUSTFLAGS` and any test
arguments. In WinDbg, open the dump and run `!analyze -v`, `.ecxr` and `k`. Share a
redacted faulting thread stack, module and instruction offset, access type (read, write
or execute) and address on #179.

### Fuzzing

`fuzz/` holds a libFuzzer target for each decoder that reads bytes a plugin wrote: `cargo fuzz
list` names them. It is its own workspace, so `libfuzzer-sys` stays out of the engine's. The
`Fuzz` workflow runs each target for 5 minutes every week, and on demand. To run one locally
(Linux or macOS; on Windows, use WSL):

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz
cd fuzz
mkdir -p corpus-local/response
cargo +nightly fuzz run response corpus-local/response corpus/response -- -max_total_time=60
```

The fuzzer reads the seeds in `fuzz/corpus/<target>/` and writes the inputs it finds to the
first directory, `corpus-local/`, which git ignores. `cargo run --example seeds` writes the
seeds. A crash lands in `fuzz/artifacts/<target>/`: fix the decoder, and add the input as a
regression test in the crate's own tests.

## Commits and workflow

- **Every change** goes through a pull request. `main` requires CI's `required` job, which
  passes when every other job passed or skipped because the change doesn't need it
  ([ADR 0069](adr/0069-required-ci-on-main.md)). A docs-only change skips the Rust jobs.
  `gh pr merge --auto --squash` merges the PR as soon as CI passes. A job added to CI must be
  added to the `required` job's `needs` too, unless an ADR gives it a trial beside `required`
  first ([ADR 0070](adr/0070-performance-budgets.md)).
- **Larger changes** also need reviews before they merge ([ADR 0003](adr/0003-pr-flow.md)). A
  change is larger if it does any of:
  - adds a crate, or a dependency to an existing crate;
  - changes the plugin ABI, a public API or the architecture (anything DESIGN.md or an ADR
    describes);
  - touches more than about 300 lines, not counting lockfiles and snapshots.

  The PR needs green CI and two reviews by a model that did not write the change: `/code-review`
  for correctness, and `/readability-review` against [STYLE](STYLE.md)
  ([ADR 0004](adr/0004-readability.md)). Fix what they find, then turn on auto-merge with a
  Conventional Commit title.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/), and the
  `commit-msg` hook checks them:
  `type(scope)!: summary`, where type is one of `feat fix perf refactor docs test build ci chore
  style revert`. Keep the first line ≤ 72 characters and the scope lowercase (for example
  `feat(core): add column store`).
- Reference issues in commit bodies (`Closes #12`).
- A PR that breaks the public API, adds a feature or fixes a user-visible bug adds a fragment
  under `changelog.d/<slug>.<section>.md` (see `changelog.d/README.md`) instead of editing
  `CHANGELOG.md` directly, so parallel PRs don't conflict. CI's `hygiene` job validates fragments
  with `bash scripts/changelog.sh check`. Periodically and before tagging, run
  `bash scripts/changelog.sh assemble` to fold fragments into `CHANGELOG.md`'s `[Unreleased]`
  section, and `git cliff --unreleased` (configured in `cliff.toml`) to check for anything missed,
  then group entries by area and merge small ones. The commit subjects are its other source, so
  write them for a reader of the changelog.

## Planning

The vision and current goals live on GitHub:

- **Milestones** are phases (for example "M1 Plugin ABI spike").
- **Issues** are units of work, labelled by area (`area:core`, `area:host`, …) and kind.
- The **project board** shows what's in progress.

Open an issue before starting anything non-trivial.

## License

Contributions are dual-licensed under MIT OR Apache-2.0 without additional terms or conditions,
as defined in the Apache-2.0 license.
