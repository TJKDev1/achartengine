# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

Nothing has been released yet, so this section covers everything up to the first release.

### Breaking changes

These change a public API or the plugin ABI. With no release out, they matter only to code
written against `main`.

- **Crate names:** the crates are `achart-*`, renamed from `ace-*` (#92, ADR 0011).
- **Market crates:** `achart-indicators`, `achart-sources`, `achart-transforms`,
  `achart-trading` and `achart-market-series` moved into `plugins/` (#181, ADR 0030).
- **core:** columns can have missing values (#145, ADR 0015), and carry metadata for display
  format and export rules (#153).
- **core:** host edits can be undone and redone (#154), and a node can be restarted along with
  everything downstream (#157).
- **core:** history never reaches a node as an append. After an input's reset or revise, an
  append the node returns becomes a revise at the end of its output, so sinks and an armed
  broker don't act on old rows (#197, ADR 0037).
- **view:** numbers and dates are formatted per locale (#159).
- **host:** host calls are checked against the user's grants and refused with typed errors
  (#167). Storage (#168), HTTP (#170), WebSocket (#173), server-sent events (#174) and secrets
  (#175) went through the same change.
- **host:** output ports carry tags such as `orders`, and a live broker must be armed before
  orders reach it (#183, ADR 0031).
- **workspace:** a graph saves into `workspace.json` and is rebuilt from it (#196, ADR 0035).

### Added

- **core:** typed columns and datasets (#41), a `no_std` + `alloc` build, the dataflow graph with
  typed ports (#71), and the update protocol with a step scheduler (#72). Nodes get a logical
  clock and seeded random numbers, and steps and host edits are journaled so a replay repeats
  them (#76, #93). Answers to resets are checked (#80), and output schemas can be derived from
  the inputs (#188).
- **view:** the scales moved out of the core into `achart-view` (#136, ADR 0013): linear, log,
  time, band and session-time scales with ticks (#79, #150), time labels in a display time zone
  with the UTC offset shown for repeated clock times (#141, #202), a viewport with pan, zoom
  and an auto-scaled y range (#137), panes sharing the x-axis with several y-axes (#158), a
  crosshair that reads every dataset under the cursor (#139, #151), level of detail for large
  datasets (#149), and hit-testing of input events from the frontend (#195).
- **draw and series:** draw commands, and candle, line, OHLC bar, histogram, area, baseline,
  marker and volume profile series (#83, #101, #143, #146).
- **frontend-wgpu:** renders draw lists with wgpu (#85), and text with harfrust, skrifa and a
  glyph atlas that grows to 4096 texels (#86, #189).
- **Plugins:** the plugin ABI in `achart-abi` (#103, ADR 0001), plugins running as graph nodes
  on wasmtime (#104), `achart-sdk` for writing them in Rust (#106), a test harness for a
  plugin's wasm build (#111), MessagePack settings (#115), the manifest in a custom section of
  the module (#133, ADR 0012), host calls as plain Rust functions starting with `log` (#142),
  per-node fuel and time metering with hot reload (#194), and settings schemas that the host
  checks and describes as forms (#205).
- **Data plugins:** CSV and seeded random-walk sources (#81), a recomputed SMA and an
  incremental EMA, also built as plugins (#82, #115), resampling (#94), volume profiles (#101),
  aligning one dataset onto another's times (#148), and bar replay (#178). Indicators and
  transforms skip missing values (#147).
- **Trading:** an MA-cross strategy and a backtest broker (#176).
- **Bus and sinks:** the bus, sink plugins and an alert sink (#182, ADR 0029).

### Fixed

- **core:** consumers aren't woken for changes that alter nothing, and dictionary entries that
  no row uses are reused (#90).
- **deps:** wasmtime 51.0.1 for its security advisories, and serde 1.0.230 because 1.0.229 was
  yanked.

### Tests

- The vertical slice's output hashes are pinned on every platform, the plugin ABI's decode path
  is fuzzed (#140), and the alert sink checks a licence read upstream before it posts (#187).

### Build

- The workspace, strict lints, determinism bans, hooks and CI, with crate layering, `typos`,
  `taplo`, `actionlint`, `zizmor`, actions pinned to SHAs, `achart-core` tests on
  `wasm32-wasip1`, public API snapshots and mutation tests.

### Documentation

- The design and its ADRs, starting with the plugin ABI spikes on wasmtime and Extism (#42,
  #66, ADR 0001), a style guide with readability checks (#39), and a glossary with templates for
  decisions and spikes (#190).
