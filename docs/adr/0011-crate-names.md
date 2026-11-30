# 0011: Keep the AChartEngine name, and name the crates `achart-*`

- Status: accepted
- Date: 2026-11-30
- Issue: #11

## Context

The crates are named `ace-*`. Nothing is published yet (#64). On crates.io, `ace-core` already
belongs to another project, updated in October 2026 with about 2,700 downloads, which builds its
own `ace-*` family of crates. `achart`, `achartengine` and the `achart-*` names of all our crates
were free on 2026-11-30.

## Options

1. **Keep `ace-*`**, and use a different name for `ace-core` only. The family would mix two
   prefixes, and the other project may take more `ace-*` names before we publish.
2. **Rename to `achart-*`.** It matches the project, the app repo (`achart-app`) and the free
   names. The rename touches every crate, import and doc now, which is cheaper than after release.

## Decision

Keep the project name AChartEngine, and rename the crates from `ace-*` to `achart-*` before
anything is published: `ace-core` becomes `achart-core`, `ace-host` becomes `achart-host`, and so
on.

## Consequences

- `achart-app` updates its dependencies in the same change.
- The first release (#64) publishes all crate names at once, so none can be taken in between.
