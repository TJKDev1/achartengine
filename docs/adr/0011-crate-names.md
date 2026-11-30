# 0011: Keep the AChartEngine name, and name the crates `achart-*`

- Status: accepted
- Date: 2026-11-30
- Issue: #11

## Context

The crates are named `ace-*`. Nothing is published yet (#64). On crates.io,
[`ace-core`](https://crates.io/crates/ace-core) belongs to another project. It was last updated
in October 2026 and has about 2,700 downloads, and it publishes a family of `ace-*` crates.
`achart`, `achartengine` and every `achart-*` name we need were free on 2026-11-30. The project
name itself has no known clash, so it stays.

## Options

1. **Keep `ace-*`**, and use a different name for `ace-core` only. The family would mix two
   prefixes, and the other project may take more `ace-*` names before we publish.
2. **Rename to `achart-*`.** It matches the project, the app repo (`achart-app`) and the free
   names. The rename touches every crate, import and doc now, which is cheaper than after release.

## Decision

Option 2, because one prefix that matches the project is easier to find, and the names are free
now. `ace-core` becomes `achart-core`, `ace-host` becomes `achart-host`, and so on.

## Consequences

- The rename updates the code, DESIGN and ADR 0009. ADRs 0001 to 0007 keep the `ace-*` names
  they were written with, under a line that points here.
- `achart-app` updates its dependencies and imports in a follow-up change, once the rename is on
  `main` (ADR 0006).
- The first release (#64) publishes all crate names at once, so none can be taken in between.
