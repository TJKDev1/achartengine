# 0006: Build the full app in its own private repo

- Status: superseded by [0023](0023-open-app-and-desktop-host.md)
- Date: 2026-11-29
- Issue: none

## Context

DESIGN D3 puts a reference app next to the engine, in `app/`, to dogfood the plugin API. We also
want to build a full app on the engine: exchange feeds, trading, a script language, AI analysis,
signed updates and installers. That app is much larger than a reference app, and we haven't
decided yet how it will be licensed or released.

The engine repo is public, so GitHub Actions minutes are free there, including the Windows and
macOS jobs and `cargo mutants`. A private repo on GitHub Free gets 2,000 minutes a month, Windows
minutes count double and macOS minutes ten times, and we don't want to pay for more.

## Options

1. **Everything in this repo.** One checkout, and an engine change and its use land in one
   commit. But the app's code becomes public, the engine's strict CI runs on app code, and app
   code can reach engine internals that a third party can't.
2. **The app in a separate private repo** that depends on the engine like any third party would.
   Changes that touch both repos take two steps, and CI on the private repo has to stay small.

## Decision

Option 2. The app lives in [`TJKDev1/achart-app`](https://github.com/TJKDev1/achart-app)
(private). This repo keeps the engine crates, the general plugins that prove each extension point
(DESIGN §10) and a small reference app.

Code goes in the engine whenever it's useful outside the app: I/O primitives, the order
confirmation gate, request signing, widgets and general plugins. The app repo keeps what only the
product needs. This keeps principle 2 honest, because the app can only use the public API, and it
keeps most CI in the public repo, where it's free.

The app depends on the engine by git revision, and later by crates.io version. To work on both at
once, the two checkouts sit side by side and the app adds an uncommitted `[patch]` for the engine
crates in `.cargo/config.toml`.

## Consequences

- When the app needs something the engine lacks, the engine's public API grows first.
- CI on the app repo runs clippy and tests on Linux only, on pull requests and pushes to `main`,
  with a build cache and cancel-in-progress. Windows and macOS builds run on release tags only.
  Mutation tests and the full checks run locally. A self-hosted runner is the next step if this
  isn't enough.
- The app keeps its own `CLAUDE.md` and rules. Nothing private (keys, exchange agreements, app
  plans) goes into this repo.
