# 0070: Performance budgets, timed on a reference machine and guarded in CI by instruction counts

- Status: accepted, amended below (Inspect, #651, and benchmark setups, #411). CI requires
  `bench` after its trial (#416).
- Date: 2026-12-13
- Issue: #407
- Work: #408 to #410 wrote the benchmarks, #411 the CI guard, #293 brought a million rows in
  view within the frame budget, and #415 cached compiled plugins between launches. #412 and #413
  profile the desktop host and the lite web build against these budgets, and #416 ended the CI
  guard's trial
- Amends: [ADR 0065](0065-series-plugins.md) (the frame budget below replaces its split of a
  16.7 ms frame), [ADR 0068](0068-lite-web-build.md) (the lite build draws the crosshair on a
  canvas of its own) and [ADR 0069](0069-required-ci-on-main.md) (a new job may run beside
  `required` for a trial)

## Context

The engine has two kinds of performance limit so far. Sizes are budgeted and checked:
`scripts/check-wasm-size.sh` fails CI when the SMA plugin grows past 82,000 bytes gzipped, or
the watchlist panel, which also links `achart-ui`, past 206,000 (#699), and
[ADR 0068](0068-lite-web-build.md) gives the lite web build's `.wasm` and JS budgets of their own,
which `scripts/check-web-size.sh` will check. Times are budgeted in two places and checked in
neither: ADR 0068 moves the crosshair to a second canvas if a move costs more than 4 ms, and
[ADR 0065](0065-series-plugins.md) gives the series of one chart 8 ms of a 16.7 ms frame and each
series' Draw 2 ms. Nothing in the repo measures either; there are no benchmarks yet.

#407 asks for a number for each thing a user waits on: a frame while panning and zooming, a
crosshair move, the start of the app, opening and saving a workspace, the memory a chart takes, and
one call into a plugin. A number means nothing without the machine it holds on and the
measurement that checks it, so those are settled here too.

Times measured on GitHub's shared runners vary from run to run, because the runners are virtual
machines that share hardware with other jobs and differ in CPU model; differences of 10 % and more
between runs of the same code are common. A CI check on wall-clock times would either fail at
random or need a threshold too wide to catch anything. Instruction counts taken under Valgrind's
Callgrind don't depend on the machine's load: two runs of a wasm program under `wasmtime` in a
Linux container on the reference machine counted 345,491,035 and 345,490,641 instructions,
0.0001 % apart. They don't give milliseconds, though, and the budgets are in milliseconds, because
that is what a user notices. Valgrind runs on Linux; there is no port for Apple Silicon macOS or
for Windows.

CI takes 3 to 7 minutes ([ADR 0069](0069-required-ci-on-main.md)). The last run on `main` took
3 min 20 s, and its slowest job, the macOS tests, 2 min 46 s.

## Options

**Where the budgets hold.**

1. **The slowest machine we support.** The numbers would be the ones users on old hardware feel,
   but we don't own such a machine, so every check would be an estimate.
2. **One reference machine we own, with a rule for slower ones.** The numbers can be measured
   whenever someone needs them. The rule has to say how much slower machines may be.
3. **A budget per platform.** Three sets of numbers to keep in step, for a difference that is
   mostly CPU speed.

**What CI measures.**

1. **Wall-clock times on GitHub's runners**, with criterion or divan. Too noisy, as above.
2. **Wall-clock times on a runner of our own.** Steady, but a machine to keep up, and a public repo
   running PR code on it is a security problem.
3. **Instruction counts under Callgrind**, with gungraun (the renamed iai-callgrind, 0.20). Steady
   on shared runners and one run per benchmark. Counts aren't times: a change that keeps the count
   and misses the cache more gets past it.
4. **CodSpeed**, which runs criterion-style benchmarks under Valgrind in its own action and compares
   them on its servers. One harness for both local and CI numbers, but a required check would then
   depend on an outside service and its account.
5. **Hardware counters with Linux perf**, through gungraun. As steady as Callgrind without its
   slowdown, but GitHub's hosted runners are virtual machines that don't expose the CPU's counters
   to the guest.

**What times a benchmark locally.**

1. **criterion** (0.8). Maintained, already named in CONTRIBUTING, keeps baselines to compare a
   branch with `main`, and writes its estimates as JSON a script can read.
2. **divan** (0.1). Less code per benchmark, but its last release was in April 2025.
3. **gungraun alone**, locally in a Linux container. Gives counts only, so nobody could check a
   budget in milliseconds.

**What CI compares a PR with.**

1. **A fixed count per benchmark.** Fails only once the budget is gone, and a count would need
   converting to a time to mean anything.
2. **The count of the PR's base for the same benchmark.** Catches each change as it comes. The
   absolute budgets need a check of their own.

## Decision

The budgets hold on one reference machine, with a rule for slower ones. CI compares each PR's
instruction counts, taken with gungraun, with its base's, and fails a rise. The times are checked
against the budgets with criterion and by profiling on the reference machine, by a person before
each release.

### The reference machine

The reference machine is the MacBook Pro with an M1 Max (2021, 10 CPU cores, 32 GB) that the
project is built on, running on mains power, with no build running. Several agents build on it
at once, so a measurement waits until no `rustc` process is left. Its single-thread speed is that
of a mid-range laptop of 2024, about 2,400 in Geekbench 6's single-core test, and its built-in
display runs at 120 Hz. The lite web build is measured on the same machine in the current stable
Chrome, and #413 checks Firefox and Safari against the same numbers.

Times scale with single-thread speed. A machine with half the reference's single-core score may
take twice each time budget, and the frame budgets below are set so that it still draws at 60 Hz.
A machine that misses by more than its score explains is treated as a bug in its own platform
code, such as a frontend or the window system's integration, and filed like any missed budget.
Windows and Linux have no reference machine of their own; #412 profiles Windows with this rule.

### The standard chart

Most budgets measure one scenario, the **standard chart**: one chart whose price pane holds
candles, an SMA of 20 and an EMA of 50, and whose second pane holds volume, so four series, as
ADR 0065 expects. Its rows are one-minute bars of time, open, high, low, close and volume. It comes
in two builds:

- **native:** the random-walk source of `achart-sources` with a fixed seed, the SMA and EMA nodes
  of `achart-indicators`, and the native series of `achart-market-series` and `achart-series`;
- **plugin:** the same source, which stays native until the SDK builds sources, the SMA and EMA
  plugins, and the candle and line series plugins (#291). Volume stays a native series until it is
  built as a plugin.

The app ships its indicators and series as plugins, so the plugin build is the one users see, and
the native build tells a slow plugin boundary apart from slow drawing.

A benchmark draws a plot 2,000 pixels wide and 1,000 high at a scale factor of 1, as ADR 0065
measured. Profiling the real app (#412, #413) uses a plot of 2,000 by 1,000 device pixels at a
scale factor of 2, the reference machine's own, so 1,000 by 500 in logical pixels. Both are 2,000
device pixels across.

A **frame** is the CPU time on the thread that draws, from handling the input event to the frame
handed to the frontend's output. It includes the viewport change, the Feeds, the series' Draws, the
axes, the legend and the crosshair, and the frontend's work on the draw list, and leaves out the GPU
and the wait for the display. A pan frame drags the view 10 pixels, alternating left and right so
the rows in view stay the same; a zoom frame turns the wheel one notch in and the next one out.

### The budgets

| What | Budget on the reference machine | Checked by |
|------|-------------------------------|------------|
| A pan or zoom frame of the standard chart, 1,000 rows in view | 4 ms | benchmark, #412, #413 |
| The same, 100,000 rows in view | 8 ms | benchmark, #412, #413 |
| The same with the plugin build, 100,000 rows in view | 8 ms | benchmark, #412 |
| The same, 1,000,000 rows in view | 8 ms | benchmark, #412, #413 |
| A crosshair move over the standard chart, at each of those sizes | 4 ms | benchmark, #412, #413 |
| A crosshair move over a 2 by 2 layout of standard charts in one link group, 1,000 rows each | 8 ms | benchmark, #412 |
| Desktop start to the first chart, launched again | 500 ms | #412 |
| Desktop start to the first chart, first launch after an install or a plugin update | 2 s | #412 |
| Lite web start to the first chart | 100 ms | #413 |
| Open the large workspace: `Workspace::from_json` and `Graph::load` | 20 ms | benchmark |
| Save the large workspace: `Graph::save` and `Workspace::to_json` | 10 ms | benchmark |
| Open the large workspace in the desktop host, to every window's first frame | 1 s | #412 |
| Memory of the desktop host with one plugin standard chart of 100,000 rows | 200 MB | #412 |
| Memory of each further plugin standard chart of 100,000 rows, on another symbol | 32 MB | #412 |
| Memory a lite web page gains from one standard chart of 100,000 rows | 32 MB | #413 |
| The SMA plugin's `.wasm`, gzipped (`check-wasm-size.sh`) | 82,000 bytes | CI's `wasm32` job |
| The watchlist panel's `.wasm`, gzipped (`check-wasm-size.sh`, #699) | 206,000 bytes | CI's `wasm32` job |
| The lite `.wasm` and lite JS, gzipped (ADR 0068) | 120,000 and 12,000 bytes | CI's `web` job |

**Frames.** Most charts show a few hundred bars, so 1,000 rows in view is the common case. At 4 ms,
a machine with a quarter of the reference's speed, such as an old laptop or a phone running the
lite build, still draws it at 60 Hz. 100,000 and 1,000,000 rows are zoomed-out views. With level
of detail the marks drawn depend on the pixel columns and not on the rows (DESIGN §5), so both get
8 ms: a machine half as fast holds 60 Hz, and the reference fits its display's 8.3 ms frame. A
million rows misses this today, because `pixel_columns` visits every row in view; #293 fixes that.
The plugin build gets the same 8 ms as the native one, because it is what users see. Its four
series cross the boundary with their draw lists, about 150 KB each for candles at this width
(ADR 0065), so the native build has to leave that room.

This replaces ADR 0065's "the series of one chart together get 8 ms of a 16.7 ms frame", which
counted the series alone against a frame twice as long. ADR 0065's ceiling of 2 ms for one series'
Draw stays as the point where the host reports a series, and a plugin series may still take twice
its native build. A chart whose four series all sat at that ceiling would miss the frame budget;
the ceiling marks a misbehaving series, and the budget is what the chart is planned to take.

**The crosshair** keeps ADR 0068's 4 ms, measured from the pointer move to the frame handed over.
On the desktop a crosshair move calls no series (ADR 0065), so its cost hardly depends on the rows.
In the lite build a full redraw of the chart may take the frame's 8 ms, twice the crosshair's
budget, so the lite build draws the crosshair on a canvas of its own over the chart, and a
crosshair move redraws only that canvas. ADR 0068 left this to a benchmark; this table decides it.

**Linked charts.** Charts in one link group follow each other's crosshair ([ADR
0051](0051-chart-layouts-and-link-groups.md)), so a crosshair move over one chart of a 2 by 2
layout moves it in all four. That gets 8 ms, the frame budget, for four crosshairs and the legends
beside them. A host draws again only the charts whose frame changed: a pan of one chart in the
layout redraws that chart, within the single chart's budget, and leaves the other three's draw
lists as they were. Without that rule a window of four charts at 100,000 rows each would take four
times the frame budget on every pan.

**Starting.** Desktop start counts from the process starting to the first frame handed over that
shows the plugin standard chart with its rows, from a workspace holding only that chart. Its source
is the native CSV source of `achart-sources` reading the random-walk source's 100,000 rows, written
once to a file, so the start includes reading them. The bundled plugins are loaded. 500 ms is under
the second or so after which a start feels slow, and comes to 1 s on a machine half as fast. The
budget is the median of 10 launches after one launch that isn't counted, so the OS has the files
cached. It assumes a launch after the first doesn't compile the plugins again. The host does today:
`WasmtimeRuntime::load` calls `Module::new` every time, and `achart-host-wasmtime` builds wasmtime
without its `cache` feature, so #415 adds a cache of compiled modules.

The first launch after an install compiles every bundled plugin with Cranelift, and gets 2 s. It is
measured as the median of 5 launches, each after emptying the compiled-module cache and the OS's
file cache (`sudo purge`).

Lite web start counts from the page importing the package to the first frame of the native
standard chart with 1,000 rows set with `setData`, with the files served from `localhost` so the
network doesn't count; ADR 0068's size budget covers the download. It includes compiling and
instantiating the `.wasm`. It is measured cold, in a fresh browser profile each time, so V8 has no
cached code for the module, as on a first visit; the budget is the median of 10 such loads. At
100 ms the chart appears with the page on the reference, and within half a second on a phone four
times slower.

**Workspaces.** The **large workspace** has 4 windows with 4 charts each, laid out two by two. Each
chart has the standard chart's graph, a source node, an SMA, an EMA and four series, and 25
drawings, which comes to 48 nodes, 64 series and 400 drawings. Each window and each chart has a
theme layer and a settings layer of five values, and the saved undo history holds 200 edits
([ADR 0045](0045-undo-history-across-reload-and-replay.md)). When panels land (ABI 11, #314), each
window adds two panels.

Opening it in `achart-workspace` and `achart-core` builds the graph through a factory of native
nodes, so no plugin is compiled and no source fetches rows. That gets 20 ms, a loose number: a
file of this size is a few hundred kilobytes of JSON, so parsing it and building 48 nodes should
take a few milliseconds, and the instruction counts in CI keep it from creeping up. Saving runs
while the user works, so it gets 10 ms, a little over one 120 Hz frame; the write to disk isn't
counted, since the host writes a temporary file and renames it (ADR 0035). Both are criterion's
median.

The desktop host's open of the large workspace gets 1 s, counted from the open command to every
window's first frame, with the plugins compiled and cached. Each chart's source is the native CSV
source reading a file of 10,000 rows of its own symbol, cached by the OS. It is the median of 10
opens.

**Memory.** For the desktop host, memory is the process's physical footprint, which
`footprint <pid>` prints as `phys_footprint` on macOS: the GPU device, fonts, the glyph atlas,
wasmtime and the plugins included. It is read after the chart's first frame and 10 s without
input, and the budget is the largest of 3 launches. A further chart's memory is what the footprint
grows by when the chart is added and drawn, read the same way. 32 MB is about seven times the rows'
own 4.8 MB (100,000 rows of six 8-byte columns). In the plugin build the rows are held twice, as
the source's output and as the candle series' copy (ADR 0065), and the SMA and EMA outputs, 1.6 MB
each, twice too, as outputs and as the line series' copies. With the draw lists and the
level-of-detail blocks that is about 17 MB, and the rest of the 32 MB is room for the plugins'
allocators, which keep freed memory. The native series read the graph's outputs and keep no
copies, so the native build takes less.

For a lite web page, memory is what Chrome's `performance.memory.usedJSHeapSize` (with
`--enable-precise-memory-info`, after a forced garbage collection) and the `.wasm` memory's
`buffer.byteLength` grow by when the chart is created, read the same way. #412 also checks that
the footprint after an hour of live data is within 10 % of the footprint after the first minute.

**Plugin calls.** One call is the round trip from the host into the plugin and back: encoding the
message, the call through wasmtime with fuel on, the plugin's work and decoding the answer. The
module is compiled and the instance set up before the timing starts. Each budget is criterion's
median.

| Role | Hot message and scenario | Budget |
|------|--------------------------|--------|
| compute | Update with one changed row on one input, the SMA plugin | 20 µs |
| sink | Update with one changed row, the alert plugin | 20 µs |
| source | Update that appends 1,000 rows, the random-walk test plugin | 200 µs |
| tool | Create, Drag or Draw of one trendline | 20 µs each |
| series | Feed of one changed row, the candle plugin | 20 µs |
| series | Draw of the candle plugin with 100,000 rows in view | 2 ms, and at most twice the native series (ADR 0065) |
| panel | View of a panel of 100 widgets | 1 ms |
| panel | Input of one pointer or key event | 100 µs |
| shell | View of a window with 4 panels and its chart layout | 200 µs |
| any | Instantiating from a compiled module, and Init | 1 ms |

A live tick runs every node downstream of the source that changed. In the large workspace that is
up to 48 plugin calls, so 20 µs each comes to about 1 ms of a frame. [ADR 0001](0001-plugin-abi.md)
measured an empty round trip at 350 ns, so most of the 20 µs is left for encoding and the plugin's
own work. Compiling a plugin has no budget of its own: it counts against the first launch, and CI
guards the compile of the SMA plugin as it guards everything else. The panel and shell roles ship
with ABI 11 (#314), and their benchmarks come with them.

### Benchmarks

The scenarios live in one crate, `achart-bench` in `bench/`, with `publish = false`, which may
depend on every crate in the workspace, as the demo does. #408 adds it to
`scripts/check-layering.sh` with that rule, and leaves it out of the mutation tests and the
public-API snapshots, since it is test code with no API of its own. Each scenario is a function
that sets up the state and a function that runs the measured part. Two bench targets call the same
functions:

- `benches/times.rs`, with criterion, for milliseconds;
- `benches/counts.rs`, with gungraun, for instruction counts and, in the memory scenarios, DHAT's
  heap bytes at the peak. It has `harness = false`, its body sits behind
  `#[cfg(target_os = "linux")]`, and on other systems its `main` is empty.

Keeping one copy of each scenario means the counts CI guards and the times a person checks come
from the same code. gungraun is a dev-dependency for Linux only
(`[target.'cfg(target_os = "linux")'.dev-dependencies]`), so the Windows and macOS builds never
compile it, and criterion is added without its default features. Both are new dependencies, which
#408 adds after asking.

Every budget the table marks "benchmark" gets one, and so does every hot path without a budget:
graph steps, dataset appends and revises, settings resolving through their layers, the ABI's
encoding and decoding, and the wgpu and Canvas2D frontends' work per draw command. A benchmark
runs for at least 100,000 instructions, looping over many messages or rows if it has to, so that a
few added instructions don't count as a regression.

A frame benchmark stops where the frontend's CPU work ends. Under criterion on a Mac it draws with
the wgpu frontend into a texture on the real device, with no window, and stops at
`Queue::submit`; these are the frames the budgets name. CI has no GPU, so the counted frames stop
at the wgpu frontend's `Tessellator`, the triangles and vertex bytes the renderer builds on the CPU
and draws through, and criterion times that path too, under `frame_cpu` and `crosshair_cpu`. The
Canvas2D frontend's work into its `Recorder` (ADR 0068) isn't part of a frame: it is counted and
timed per draw command, beside the wgpu frontend's.

DHAT counts what the program allocates on its heap, and wasmtime maps each instance's linear memory
with `mmap`, which DHAT doesn't see. So each memory scenario also reports the size of every
instance's linear memory after it ran, and the CI guard compares that sum as it compares a count.

A counted benchmark runs wasmtime as the desktop host does. It uses the host's own `Config` from
`WasmtimeRuntime::new`, with no smaller memory reservations for Valgrind's sake. Compilation is
single-threaded already, since `achart-host-wasmtime` builds wasmtime without its default
`parallel-compilation` feature, so Cranelift's work doesn't spread over threads in a different
order from run to run. Each benchmark compiles its plugins in its own process, during setup.
Valgrind shows the program a CPU with fewer features than the real one, so a module Cranelift
compiled outside Valgrind fails to load inside it: on arm64 the reference machine's container
reported `compilation setting "has_fp16" is enabled, but not available on the host`, and on
x86_64 the same happens with AVX-512, which Valgrind doesn't emulate. Compiling a 2 MB module
under Callgrind takes about 3 s, so the compile benchmark uses the SMA plugin alone.

On a Mac, `cargo bench -p achart-bench --bench times` gives the times, with criterion's
`--save-baseline main` on `main` and `--baseline main` on a branch to compare the two. The counts
run in a Linux container (OrbStack or Docker Desktop). Valgrind 3.22 and wasmtime work there; the
counts are arm64's, so they compare only with other runs in the same container and not with CI's
x86_64 counts.

### The CI guard

#411 adds a `bench` job to CI. It runs on pull requests that change code (`scripts/ci-changes.sh`),
on `ubuntu-latest`, with Valgrind from the runner's packages and `gungraun-runner` at the version
`Cargo.lock` pins. It counts the commit CI checks out for a PR, GitHub's merge of the PR into its
base (`refs/pull/N/merge`), against `github.event.pull_request.base.sha`. It builds and runs the
counts at the base with `--save-baseline=main`, then at the merge with `--baseline=main`, in the
same checkout so that cargo rebuilds only the crates that changed.

It fails when a benchmark's instruction count, a memory scenario's heap bytes at the peak, or the
sum of its linear memories rises more than 3 % over the base's (gungraun's
`--callgrind-limits='ir=3%'` and `--dhat-limits='gb=3%'`, and a check in the job's script for the
linear memories). Two runs of the same code differed by 0.0001 % in the trial above, so 3 % catches
small regressions without failing at random. The job's trial records the spread between runs of
unchanged benchmarks, and if it stays under 0.1 %, #416 lowers the threshold to 1 %. A benchmark the
base doesn't have yet is reported as new and doesn't fail. The job writes every benchmark that
changed by 1 % or more, up or down, to its summary.

Comparing in one job, against a base the job builds itself, costs a second build and run. Reusing
`main`'s counts from its own CI run would save that, but those come from another runner, and
GitHub's runners have different CPU models, for which glibc picks different copies of `memcpy` and
the other string routines. Building both sides in one job rules that out. The job is estimated at
about 6 minutes, which keeps CI within its 3 to 7, with the benchmarks running within 60 s per side
under Valgrind; #411 measures it. If a typical PR's `bench` job goes past 7 minutes, #411 switches
to `main`'s cached counts and records the CPU model and feature flags from `/proc/cpuinfo` with
them, comparing only counts from a runner with the same model and flags.

A PR that has to be slower, such as a check the engine was missing, gets the `accept-slower`
label, and its description says which benchmark got slower, by how much and why. The job reads the
labels through the API when it runs. Adding a label doesn't start CI, so after adding it, re-run
the failed jobs, and the `bench` job passes. The regression still shows in the summary.

The job runs beside `required` at first, outside its `needs`, so a failure shows on the PR and
doesn't block the merge. This amends ADR 0069, whose rule is that every CI job is in `required`'s
`needs`: a new job may run beside it for a trial that an ADR sets. Here the trial is 20 runs on PRs
that change code without a failure the PR's own change didn't cause. Valgrind, wasmtime under
Valgrind, glibc and the runner image are each a way for the job to fail that we haven't seen yet,
and a required job that fails at random blocks every merge. Whoever works through the "Performance
budgets" milestone checks the record once the 20 runs are in and moves the job into `needs` (#416).

The size budgets stay where they are, in the `wasm32` job and ADR 0068's `web` job. Sizes are exact,
so CI checks them against their budgets directly.

### Before a release

CI never checks a time in milliseconds. Before an engine release is tagged, a person runs
`scripts/check-budgets.sh` on the reference machine: it runs `benches/times.rs` and compares
criterion's median for each benchmark row with its budget in `bench/budgets.toml`, printing both
and failing on a miss. The person also runs the profiling of #412 and #413 for the rows they check:
the real app's frames, its starts, its memory and the three browsers. In the real app, pan and zoom
come from scripted input, a list of input events the desktop host or a Playwright script replays at
120 events a second. A frame budget is checked as the 95th percentile of the frames over ten seconds
of that input, and a crosshair budget as the slowest of 100 moves, as ADR 0068's test reports it.
The results go in the release PR as a table.

A missed budget is filed as an `area:perf` issue. If the same budget was met at the previous
release, the release waits for a fix or for a raise. If it was never met, as the million rows
before #293, the release goes ahead with the issue open.

### Changing a budget

`bench/budgets.toml` holds every time and memory budget in the table, from #408 on, as
`check-wasm-size.sh` holds the size budget. A benchmark row names its benchmark, which
`check-budgets.sh` checks. A row only profiling checks is marked `profiled` with its issue, #412 or
#413, and the person compares it with that profiling's results by hand. The table above records
where the budgets started. A budget is raised in a PR of its own, or in the PR that needs the
raise, and its description says why: which change needs the time or memory, what was tried to
avoid it, and the measurement before and after on the reference machine. A budget is lowered the
same way, when a release's measurement shows it has room to spare that a user would notice. When
the reference machine is replaced, a PR measures every scenario on both machines and rewrites the
budgets for the new one.

## Consequences

- Each benchmark is written once and run by two harnesses. A scenario that only one of them runs is
  a mistake, and #408's review checks for it.
- Starts, the desktop open and memory in the real app have no benchmark. They are checked only
  before a release.
- CI gets a `bench` job estimated at about 6 minutes, which becomes its slowest job. It gates merges
  only after its trial.
- A regression under 3 % passes CI. Several of them add up, and the release check is what catches
  the total.
- Instruction counts miss slowdowns from memory access, such as a layout that misses the cache
  more. Only the release check sees those.
- Times are checked once per release, on one machine. A slowdown that only shows on Windows or in
  one browser waits for #412 or #413.
- A host must redraw only the charts whose frame changed, or a window of several charts misses the
  frame budget on every pan.
- The desktop start budget needs the compiled-module cache of #415.
- ADR 0065's split of the frame is gone; its per-series ceiling stays.

## Amendment: an Inspect query's budget (#651)

Inspect ([ADR 0093](0093-inspect-a-pixel.md)) draws a chart again recording which part emitted
which commands, and walks that list from the top for the command under the point. It runs on a
right-click, not on every frame, so its budget is about the answer feeling instant: the menu or
panel that shows it opens in the frame after the click.

| What | Budget on the reference machine | Checked by |
|------|-------------------------------|------------|
| An Inspect query on the standard chart, 1,000 and 100,000 rows in view | 4 ms | benchmark |

The benchmark, `inspect/1000` and `inspect/100000`, draws the standard chart once with the wgpu
frontend's text measurer, as the desktop does, and times `ChartView::inspect` at the middle of the
chart. No mark covers that point, so the walk tests every command down to the background, the
slowest query on the chart. The query stops at the answer, with no frontend work, since the host
draws its next frame as it would anyway. `benches/counts.rs` counts it too, so CI compares it with
the base.

Measured on the reference machine with other builds running (load average about 11), criterion's
medians were 0.31 to 0.39 ms at 1,000 rows and 0.26 to 0.33 ms at 100,000, against 0.70 and 1.84 ms
for `crosshair/1000` and `crosshair/100000` in the same runs. The query costs less at 100,000 rows
because the series' lists come from level of detail (DESIGN §5), and the inspect draw reuses them.

4 ms is the crosshair's budget, which ADR 0093 said an inspect would stay within. It is a quarter
of a frame at 60 Hz, so a machine four times slower than the reference still answers within one
frame, and the measured query leaves it ten times over.

A normal frame with Inspect off has no benchmark of its own: the frame benchmarks are that frame,
since a normal draw records no parts, and CI's counts of them against the base show what Inspect
added to it.

## Amendment: cheap setups for the CI guard (#411)

The first trial of the counted benchmarks under Valgrind (#426) took about 35 minutes for 16 of
them, almost all of it setup, against the 60 s a side estimated above. Timing each of the 96
benchmarks on its own, in a Linux container on the reference machine, found three costs. First,
gungraun runs Valgrind with `--trace-children=yes`, so the `cargo build` with which each setup
checks that the plugins are built ran under Callgrind, and a benchmark whose plugins weren't
built yet waited more than 7 minutes for that build. Second, the standard chart's rows come from
a million steps of the random-walk node, about 0.4 s natively and 95 s under Callgrind, in each
of the 9 benchmarks at a million rows. Third, each benchmark compiled its plugins under
Callgrind: the SMA plugin took about 30 s with gungraun's settings, not the 3 s estimated above,
and a frame drawn by plugins compiles four of them.

Every benchmark stays in the counted set, the million-row cases included. A setup for the whole
run, which gungraun runs once before the benchmarks and outside Valgrind,
builds the plugins and writes the walk's first 1,001,000 bars to
`target/bench-prepared/walk.bin` in about a second. The run sets the `ACHART_BENCH_PREPARED`
environment variable to that folder, and each benchmark reads its bars from the file there,
which holds the bars the walk makes. Criterion and the tests don't set it, and walk as before.
Valgrind no longer follows a benchmark's child processes (`--trace-children=no`), so the cargo
check runs at full speed.

The benchmarks load their plugins from the host's module cache
([ADR 0071](0071-compiled-module-cache.md)) in the same folder, as the desktop host does on a
launch after the first, and no longer compile them in their own processes. The whole-run setup
can't fill the cache, because a module compiled outside Valgrind fails to load inside it. So
the setup empties the cache, and the first group of benchmarks fills it: one compile benchmark
for each of the 8 plugins, which compiles its plugin into the cache in its setup and counts
compiling it again without the cache. gungraun finishes a group before it starts the next, so
every later benchmark loads its plugins from a full cache, and a new `plugin_load` benchmark for
each plugin counts loading its module. A module compiled under Valgrind loads in every other
process under Valgrind, since they all see the same CPU features.

Filling the cache the same way on both sides keeps the counts steady. When a benchmark compiled its
plugin in its own setup, its count differed by up to 1.3 % from one that loaded it, because of the
heap the compile left behind. With benchmarks running side by side, which one compiled changed from
run to run. A load counted in the process that had just written the cache varied by up to 3.6 %,
since the cache's folder held whatever the other benchmarks had written by then. With the cache
filled in a group of its own, two runs of the same commit differed by at most 0.08 %.

CI turns off Callgrind's cache simulation (`--cache-sim=no`). The counts don't change, since the
simulation only adds metrics the job doesn't compare, and a run takes less than half as long: 7 s
instead of 19 s for the full graph step at a million rows. The job (`scripts/bench-compare.sh`) runs
the benchmarks four at a time (`--parallel=auto` on the runner's 4 cores), and names the base's
baseline `base` rather than `main`. In an arm64 container limited to 4 cores, one side of the 111
benchmarks took 107 to 118 s, which keeps the job near the 6 minutes estimated above. #411 records
its runtime on GitHub's runners.

A change to the setups can move the counts of a scenario whose measured part it doesn't touch,
because the heap a setup leaves behind changes how many instructions `malloc` takes in the count.
Reading the bars from a file moved the ABI encode benchmarks by up to 8 % and the million-row
frames by up to 2 % against bars made by the walk. A PR that changes a setup on purpose gets the
`accept-slower` label for that run, and so may a PR that changes the Rust toolchain, since each
side then builds with its own compiler. When the two sides lock different versions of gungraun,
the job skips the comparison, because `gungraun-runner` runs only a library of its own version.

## Trial result: CI requires `bench` (#416)

From #701's merge on 19 December 2026 through 09:25 UTC on 21 December, 73 pull request
`bench` jobs finished: 71 passed and two failed. This excludes 39 cancellations, 20 workflows
without a `bench` job and three jobs still running in the 135 workflows started by 09:19:55 UTC.

Both failures, [#697](https://github.com/TJKDev1/achartengine/actions/runs/50504576440) and
[#702](https://github.com/TJKDev1/achartengine/actions/runs/50506560071), compared the old
setup at `d10e0033` with #701's new one. Both counted 1,406,122 instructions on the base and
1,543,468 on the merge for `abi_encode source_update` (+9.77 %). The setup change above moved
the count on two unrelated PRs, so the trial started over.

After the second failure finished at 15:59:34 UTC on 19 December, 61 jobs started and
finished on 35 PRs. All passed with 111 benchmarks on each side and none used
`accept-slower`. That clears the 20 runs needed to add `bench` to `required`. The median job
took 10 minutes and 56 of 61 took over 7 minutes, so the condition for caching counts in
#411 holds. The trial built both sides in the same job.

Since #760, a successful push to `main` can supply the base counts for seven days. The PR
job checks the exact base commit, CPU model and flags, tools, benchmark setup and profile
checksums. If the artifact is missing or incompatible, the job measures both commits on
the same runner. An unavailable base commit fails the comparison.

To measure unchanged code, group those 61 logs by `BASE` and compare the base column of
each benchmark's `Instructions` line across jobs. For the 15 commits measured more than once,
59 of 1,665 spreads (maximum minus minimum, divided by minimum) reached 0.1 %. The largest
was 1.125 % for `series_call feed` at `faa38233`:
[410,663](https://github.com/TJKDev1/achartengine/actions/runs/50767060752) to
[415,282](https://github.com/TJKDev1/achartengine/actions/runs/50767344858) instructions.
The limit stays at 3 %.
