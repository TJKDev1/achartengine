//! Times the scenarios with criterion (ADR 0070).
//!
//! `cargo bench -p achart-bench --bench times` runs every benchmark of
//! `achart_bench::catalog`; a filter after `--` runs those whose id contains it, and each
//! scenario sets up only when it runs. `bench/budgets.toml` names each budget's benchmarks by
//! their ids, which `scripts/check-budgets.sh` reads from criterion's results.

use std::hint::black_box;
use std::time::{Duration, Instant};

use achart_bench::Error;
use achart_bench::abi::Abi;
use achart_bench::calls::{Compile, Instantiate, Load, PluginCall};
use achart_bench::catalog::{self, Scenario};
use achart_bench::data::{DatasetEdit, GraphStep};
use achart_bench::frame::{CrosshairMove, Frame, LinkedCrosshairMove};
use achart_bench::frontends::{CanvasPaint, WgpuMesh};
use achart_bench::inspect::InspectQuery;
use achart_bench::orders::OrderStep;
use achart_bench::panels::PanelCall;
use achart_bench::series::SeriesScenario;
use achart_bench::series_plugin::{SeriesAbi, SeriesCall};
use achart_bench::settings::Resolve;
use achart_bench::tools::{ToolAbi, ToolCall};
use achart_bench::workspace::{LargeWorkspace, open, save};
use criterion::{Criterion, criterion_group, criterion_main};

fn scenarios(criterion: &mut Criterion) {
    for scenario in catalog::all() {
        time(criterion, scenario);
    }
}

/// Times one scenario. The match has an arm for every scenario, so the catalog can't name a
/// benchmark this file doesn't time.
#[expect(
    clippy::too_many_lines,
    reason = "an arm for every scenario keeps the match exhaustive, so none is left out"
)]
fn time(criterion: &mut Criterion, scenario: Scenario) {
    let id = &scenario.id();
    match scenario {
        Scenario::Frame {
            build,
            rows,
            gesture,
            output,
        } => bench(
            criterion,
            id,
            || Frame::new(build, rows, gesture, output),
            Frame::run,
        ),
        Scenario::Crosshair { rows, output } => bench(
            criterion,
            id,
            || CrosshairMove::new(rows, output),
            CrosshairMove::run,
        ),
        Scenario::LinkedCrosshair { rows, output } => bench(
            criterion,
            id,
            || LinkedCrosshairMove::new(rows, output),
            LinkedCrosshairMove::run,
        ),
        Scenario::Inspect { rows } => {
            bench(criterion, id, || InspectQuery::new(rows), InspectQuery::run);
        }
        Scenario::WorkspaceOpen => bench_dropping_after(
            criterion,
            id,
            || LargeWorkspace::new().map(|workspace| workspace.json()),
            |json| open(json),
        ),
        Scenario::WorkspaceSave => bench(criterion, id, LargeWorkspace::new, |workspace| {
            Ok(save(&workspace.graph, &workspace.windows))
        }),
        Scenario::GraphStep { kind, rows } => {
            bench(criterion, id, || GraphStep::new(kind, rows), GraphStep::run);
        }
        // An append can't be repeated, so the appended rows come out again before each run.
        Scenario::DatasetEdit { kind, rows } => bench_batched(
            criterion,
            id,
            || DatasetEdit::new(kind, rows),
            DatasetEdit::prepare,
            |edit, ()| edit.run(),
        ),
        Scenario::Resolve(variant) => bench(
            criterion,
            id,
            || Resolve::new(variant),
            |resolve| Ok(resolve.run()),
        ),
        Scenario::Series { kind, stage, rows } => bench(
            criterion,
            id,
            || SeriesScenario::new(kind, stage, rows),
            |series| series.run(),
        ),
        Scenario::WgpuMesh(kind) => {
            bench(criterion, id, || WgpuMesh::new(kind), |mesh| Ok(mesh.run()));
        }
        Scenario::Canvas(kind) => bench(
            criterion,
            id,
            || Ok(CanvasPaint::new(kind)),
            |paint| Ok(paint.run()),
        ),
        Scenario::AbiEncode(message) => {
            bench(criterion, id, || Abi::new(message), |abi| abi.encode());
        }
        Scenario::AbiDecode(message) => {
            bench(criterion, id, || Abi::new(message), |abi| abi.decode());
        }
        Scenario::ToolAbiEncode(message) => {
            bench(criterion, id, || ToolAbi::new(message), |abi| abi.encode());
        }
        Scenario::ToolAbiDecode(message) => {
            bench(criterion, id, || ToolAbi::new(message), |abi| abi.decode());
        }
        Scenario::PluginCall(role) => bench_batched(
            criterion,
            id,
            || PluginCall::new(role),
            PluginCall::prepare,
            |call, input| call.run(input),
        ),
        Scenario::OrderStep { answers, rows } => bench_batched(
            criterion,
            id,
            || OrderStep::new(answers, rows),
            OrderStep::prepare,
            OrderStep::run,
        ),
        Scenario::ToolCall(message) => {
            bench(criterion, id, || ToolCall::new(message), |call| call.run());
        }
        Scenario::SeriesAbiEncode(message) => {
            bench(
                criterion,
                id,
                || SeriesAbi::new(message),
                |abi| abi.encode(),
            );
        }
        Scenario::SeriesAbiDecode(message) => {
            bench(
                criterion,
                id,
                || SeriesAbi::new(message),
                |abi| abi.decode(),
            );
        }
        Scenario::SeriesCall(message) => {
            bench(criterion, id, || SeriesCall::new(message), SeriesCall::run);
        }
        Scenario::PanelCall(message) => {
            bench(criterion, id, || PanelCall::new(message), PanelCall::run);
        }
        Scenario::Instantiate => {
            bench_dropping_after(criterion, id, Instantiate::new, |start| start.start());
        }
        Scenario::Compile(plugin) => {
            bench_dropping_after(
                criterion,
                id,
                || Compile::new(plugin),
                |compile| compile.run(),
            );
        }
        Scenario::Load(plugin) => {
            bench_dropping_after(criterion, id, || Load::new(plugin), |load| load.run());
        }
    }
}

/// Times `run` on the state `setup` makes, setting up only if the filter selects `id`.
fn bench<S, R>(
    criterion: &mut Criterion,
    id: &str,
    setup: impl FnOnce() -> Result<S, Error>,
    mut run: impl FnMut(&mut S) -> Result<R, Error>,
) {
    let mut setup = Some(setup);
    let mut state = None;
    criterion.bench_function(id, |bencher| {
        let state =
            state.get_or_insert_with(|| must(setup.take().map_or_else(no_setup, |setup| setup())));
        bencher.iter(|| black_box(must(run(state))));
    });
}

/// Times `run` on an input `prepare` makes before each run, outside the timing, for scenarios
/// that can't run twice on the same input. The input and what `run` returns are freed after the
/// timing.
fn bench_batched<S, I, R>(
    criterion: &mut Criterion,
    id: &str,
    setup: impl FnOnce() -> Result<S, Error>,
    mut prepare: impl FnMut(&mut S) -> Result<I, Error>,
    mut run: impl FnMut(&mut S, &mut I) -> Result<R, Error>,
) {
    let mut setup = Some(setup);
    let mut state = None;
    criterion.bench_function(id, |bencher| {
        let state =
            state.get_or_insert_with(|| must(setup.take().map_or_else(no_setup, |setup| setup())));
        bencher.iter_custom(|iterations| {
            let mut total = Duration::ZERO;
            for _ in 0..iterations {
                let mut input = must(prepare(state));
                let started = now();
                let output = black_box(must(run(state, &mut input)));
                total += started.elapsed();
                drop((output, input));
            }
            total
        });
    });
}

/// Times `run` on the state `setup` makes, freeing what it returns after the timing, for
/// scenarios that build something large: a host frees it later, outside the work measured.
fn bench_dropping_after<S, R>(
    criterion: &mut Criterion,
    id: &str,
    setup: impl FnOnce() -> Result<S, Error>,
    mut run: impl FnMut(&mut S) -> Result<R, Error>,
) {
    bench_batched(
        criterion,
        id,
        setup,
        |_| Ok(()),
        move |state, ()| run(state),
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "a benchmark measures wall-clock time; no engine code sees it"
)]
fn now() -> Instant {
    Instant::now()
}

fn no_setup<S>() -> Result<S, Error> {
    Err(Error::new("criterion ran a benchmark's setup twice"))
}

/// The value of a scenario that worked. A scenario that fails is a bug in it or in the engine,
/// and the run stops with its message.
#[expect(
    clippy::panic,
    reason = "criterion's benchmarks can't return errors, and a failed scenario has no time"
)]
fn must<T>(result: Result<T, Error>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{error}"),
    }
}

criterion_group!(benches, scenarios);
criterion_main!(benches);
