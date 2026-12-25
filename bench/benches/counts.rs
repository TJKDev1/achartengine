//! Counts the scenarios' instructions with gungraun, on Linux only, where Valgrind runs
//! (ADR 0070). Elsewhere it builds to an empty program, so `cargo clippy --all-targets` passes.
//!
//! Before the benchmarks start, [`prepare`](linux::prepare) builds the plugins and writes the
//! walk's bars to a file, outside Valgrind, where that takes a second instead of minutes. Each
//! benchmark then sets up its scenario outside the count: it reads its bars from that file,
//! loads its plugins from the host's module cache, and warms the scenario up as its constructor
//! does. Valgrind doesn't follow the `cargo build` with which a setup checks that the plugins
//! are built, so that check runs at full speed.
//!
//! `prepare` can't compile the plugins: Valgrind shows a program fewer CPU features than the
//! machine has, so a module compiled outside it fails to load inside (ADR 0070). The `modules`
//! group runs first: each of its benchmarks compiles a plugin into the cache in its setup and
//! counts compiling it again without the cache. The benchmarks after it all load their plugins
//! from the cache, on the base's side and the PR's alike.
//!
//! The count covers the measured runs alone: each benchmark returns its scenario with the
//! result, so what the scenario holds is freed after the count. A scenario whose run takes fewer
//! than 100,000 instructions runs several times, so that a few added instructions don't count as
//! a regression (ADR 0070). Frames stop at the wgpu frontend's vertex bytes, since Valgrind has
//! no GPU.
//!
//! The memory scenario also runs DHAT for the heap at its peak, and writes the plugins' linear
//! memory, which DHAT doesn't see, to `target/bench-memory/<benchmark>.txt` for CI to compare.

#![cfg_attr(
    target_os = "linux",
    expect(
        clippy::exit,
        reason = "gungraun's `main!` exits with the runner's status"
    )
)]

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
gungraun::main!(
    config = gungraun::LibraryBenchmarkConfig::default()
        .env_clear(false)
        .env(achart_bench::PREPARED_VARIABLE, linux::PREPARED_FOLDER)
        .valgrind_args(["--trace-children=no"]);
    setup = linux::prepare();
    library_benchmark_groups = modules,
    frames,
    workspaces,
    graph_and_data,
    series_and_frontends,
    plugins,
    memory
);

#[cfg(target_os = "linux")]
use linux::{frames, graph_and_data, memory, modules, plugins, series_and_frontends, workspaces};

#[cfg(target_os = "linux")]
#[expect(
    unreachable_pub,
    unit_bindings,
    clippy::unnecessary_wraps,
    reason = "the code gungraun's macros generate for a benchmark with a config and a teardown"
)]
mod linux {
    use std::hint::black_box;

    use achart_bench::abi::{Abi, Message};
    use achart_bench::calls::{CallInput, Compile, Instantiate, Load, PluginCall, Role};
    use achart_bench::data::{DatasetEdit, EditKind, GraphStep, StepKind};
    use achart_bench::frame::{CrosshairMove, Frame, Gesture, LinkedCrosshairMove, Output};
    use achart_bench::frontends::{CanvasPaint, Kind, WgpuMesh};
    use achart_bench::inspect::InspectQuery;
    use achart_bench::memory::{Drawn, PluginChart, ROWS as MEMORY_ROWS};
    use achart_bench::orders::{Answers, OrderStep, StepInput};
    use achart_bench::panels::{PanelCall, PanelMessage};
    use achart_bench::plugins::{MODULE_CACHE, Module, Plugin, Shared};
    use achart_bench::rows::{WALK_FILE, WALK_FILE_ROWS, write_walk};
    use achart_bench::series::{Kind as SeriesKind, SeriesScenario, Stage};
    use achart_bench::series_plugin::{SeriesAbi, SeriesCall, SeriesMessage};
    use achart_bench::settings::{Resolve, Variant};
    use achart_bench::standard::Build;
    use achart_bench::tools::{ToolAbi, ToolCall, ToolMessage};
    use achart_bench::workspace::{LargeWorkspace, Opened, open, save};
    use achart_bench::{Error, HUNDRED_THOUSAND as HUNDRED_K, THOUSAND as K};
    use achart_chart::Inspected;
    use achart_host::PluginNode;
    use gungraun::{Dhat, LibraryBenchmarkConfig, library_benchmark, library_benchmark_group};

    const M: usize = 1_000_000;

    /// The folder [`prepare`] fills and each benchmark reads (`achart_bench::PREPARED_VARIABLE`).
    pub const PREPARED_FOLDER: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../target/bench-prepared");

    /// Builds the plugins, empties the module cache and writes the walk's bars to the prepared
    /// folder. gungraun runs it once, before the benchmarks and outside Valgrind, and stops if
    /// it panics.
    pub fn prepare() {
        // Builds every plugin in one cargo call; only the build is needed here.
        must(achart_bench::plugins::wasm(Plugin::Sma));
        let folder = std::path::Path::new(PREPARED_FOLDER);
        // So that each run compiles every plugin in the `modules` group, the base's and the
        // PR's alike.
        let emptied = match std::fs::remove_dir_all(folder.join(MODULE_CACHE)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
        must(emptied.map_err(|error| Error::context("emptying the module cache", error)));
        must(write_walk(&folder.join(WALK_FILE), WALK_FILE_ROWS));
    }

    /// The compile benchmark of `plugin`, after compiling the plugin into the module cache for
    /// the benchmarks after this group to load.
    fn compiled_and_cached(plugin: Plugin) -> Compile {
        // `Load::new` compiles the module into the cache when the cache doesn't hold it.
        drop(must(Load::new(plugin)));
        must(Compile::new(plugin))
    }

    #[library_benchmark]
    #[bench::sma(compiled_and_cached(Plugin::Sma))]
    #[bench::ema(compiled_and_cached(Plugin::Ema))]
    #[bench::alert(compiled_and_cached(Plugin::Alert))]
    #[bench::trendline(compiled_and_cached(Plugin::Trendline))]
    #[bench::random_walk(compiled_and_cached(Plugin::RandomWalk))]
    #[bench::candles(compiled_and_cached(Plugin::Candles))]
    #[bench::line(compiled_and_cached(Plugin::Line))]
    #[bench::panel(compiled_and_cached(Plugin::Panel))]
    fn plugin_compile(compile: Compile) -> (Compile, Module) {
        let module = must(compile.run());
        (compile, black_box(module))
    }

    library_benchmark_group!(name = modules, benchmarks = [plugin_compile]);

    /// How many times the short scenarios run in one count: the ABI messages, both frontends'
    /// commands, a line's draw at 1,000 rows, a compute or sink plugin's call, a tool call, a
    /// series' Bind or Feed, and starting a plugin.
    const SHORT: usize = 10;
    /// How many times the shorter ones run: a series' fit at 1,000 rows, a revise, and an
    /// incremental graph step.
    const SHORTER: usize = 100;
    /// How many times a series' bind runs, which reads no rows.
    const BIND: usize = 1_000;

    fn frame(build: Build, rows: usize, gesture: Gesture) -> Frame {
        must(Frame::new(build, rows, gesture, Output::Cpu))
    }

    #[library_benchmark]
    #[bench::native_pan_1000(frame(Build::Native, K, Gesture::Pan))]
    #[bench::native_pan_100000(frame(Build::Native, HUNDRED_K, Gesture::Pan))]
    #[bench::native_pan_1000000(frame(Build::Native, M, Gesture::Pan))]
    #[bench::native_zoom_1000(frame(Build::Native, K, Gesture::Zoom))]
    #[bench::native_zoom_100000(frame(Build::Native, HUNDRED_K, Gesture::Zoom))]
    #[bench::native_zoom_1000000(frame(Build::Native, M, Gesture::Zoom))]
    #[bench::plugin_pan_100000(frame(Build::Plugin, HUNDRED_K, Gesture::Pan))]
    #[bench::plugin_zoom_100000(frame(Build::Plugin, HUNDRED_K, Gesture::Zoom))]
    fn frame_cpu(mut frame: Frame) -> (Frame, usize) {
        let bytes = must(frame.run());
        (frame, black_box(bytes))
    }

    #[library_benchmark]
    #[bench::rows_1000(must(CrosshairMove::new(K, Output::Cpu)))]
    #[bench::rows_100000(must(CrosshairMove::new(HUNDRED_K, Output::Cpu)))]
    #[bench::rows_1000000(must(CrosshairMove::new(M, Output::Cpu)))]
    fn crosshair_cpu(mut moves: CrosshairMove) -> (CrosshairMove, usize) {
        let bytes = must(moves.run());
        (moves, black_box(bytes))
    }

    #[library_benchmark]
    #[bench::rows_1000(must(LinkedCrosshairMove::new(K, Output::Cpu)))]
    fn linked_crosshair_cpu(mut moves: LinkedCrosshairMove) -> (LinkedCrosshairMove, usize) {
        let bytes = must(moves.run());
        (moves, black_box(bytes))
    }

    #[library_benchmark]
    #[bench::rows_1000(must(InspectQuery::new(K)))]
    #[bench::rows_100000(must(InspectQuery::new(HUNDRED_K)))]
    fn inspect(mut query: InspectQuery) -> (InspectQuery, Inspected) {
        let found = must(query.run());
        (query, black_box(found))
    }

    library_benchmark_group!(
        name = frames,
        benchmarks = [frame_cpu, crosshair_cpu, linked_crosshair_cpu, inspect]
    );

    #[library_benchmark]
    #[bench::large(must(LargeWorkspace::new()).json())]
    fn workspace_open(json: String) -> (String, Opened) {
        let opened = must(open(&json));
        (json, black_box(opened))
    }

    #[library_benchmark]
    #[bench::large(must(LargeWorkspace::new()))]
    fn workspace_save(workspace: LargeWorkspace) -> (LargeWorkspace, String) {
        let json = save(&workspace.graph, &workspace.windows);
        (workspace, black_box(json))
    }

    library_benchmark_group!(
        name = workspaces,
        benchmarks = [workspace_open, workspace_save]
    );

    #[library_benchmark]
    #[bench::full_1000(must(GraphStep::new(StepKind::Full, K)), 1)]
    #[bench::full_100000(must(GraphStep::new(StepKind::Full, HUNDRED_K)), 1)]
    #[bench::full_1000000(must(GraphStep::new(StepKind::Full, M)), 1)]
    #[bench::incremental_1000(must(GraphStep::new(StepKind::Incremental, K)), SHORTER)]
    #[bench::incremental_100000(must(GraphStep::new(StepKind::Incremental, HUNDRED_K)), SHORTER)]
    #[bench::incremental_1000000(must(GraphStep::new(StepKind::Incremental, M)), SHORTER)]
    fn graph_step(mut step: GraphStep, times: usize) -> GraphStep {
        for _ in 0..times {
            must(step.run());
        }
        step
    }

    fn edit(kind: EditKind) -> DatasetEdit {
        must(DatasetEdit::new(kind, HUNDRED_K))
    }

    #[library_benchmark]
    #[bench::append(edit(EditKind::Append), 1)]
    #[bench::update_last(edit(EditKind::UpdateLast), 1)]
    #[bench::revise(edit(EditKind::Revise), SHORTER)]
    #[bench::reset(edit(EditKind::Reset), 1)]
    fn dataset(mut edit: DatasetEdit, times: usize) -> DatasetEdit {
        for _ in 0..times {
            black_box(must(edit.run()));
        }
        edit
    }

    #[library_benchmark]
    #[bench::current(must(Resolve::new(Variant::Current)))]
    #[bench::migrated(must(Resolve::new(Variant::Migrated)))]
    #[bench::newer(must(Resolve::new(Variant::Newer)))]
    #[bench::unreadable(must(Resolve::new(Variant::Unreadable)))]
    fn settings_resolve(resolve: Resolve) -> (Resolve, usize) {
        let warnings = resolve.run();
        (resolve, black_box(warnings))
    }

    library_benchmark_group!(
        name = graph_and_data,
        benchmarks = [graph_step, dataset, settings_resolve]
    );

    fn series_of(kind: SeriesKind, stage: Stage, rows: usize) -> SeriesScenario {
        must(SeriesScenario::new(kind, stage, rows))
    }

    #[library_benchmark]
    #[bench::candles_bind(series_of(SeriesKind::Candles, Stage::Bind, K), BIND)]
    #[bench::line_bind(series_of(SeriesKind::Line, Stage::Bind, K), BIND)]
    #[bench::candles_fit_1000(series_of(SeriesKind::Candles, Stage::Fit, K), SHORTER)]
    #[bench::candles_fit_100000(series_of(SeriesKind::Candles, Stage::Fit, HUNDRED_K), 1)]
    #[bench::candles_fit_1000000(series_of(SeriesKind::Candles, Stage::Fit, M), 1)]
    #[bench::candles_draw_1000(series_of(SeriesKind::Candles, Stage::Draw, K), 1)]
    #[bench::candles_draw_100000(series_of(SeriesKind::Candles, Stage::Draw, HUNDRED_K), 1)]
    #[bench::candles_draw_1000000(series_of(SeriesKind::Candles, Stage::Draw, M), 1)]
    #[bench::line_fit_1000(series_of(SeriesKind::Line, Stage::Fit, K), SHORTER)]
    #[bench::line_fit_100000(series_of(SeriesKind::Line, Stage::Fit, HUNDRED_K), 1)]
    #[bench::line_fit_1000000(series_of(SeriesKind::Line, Stage::Fit, M), 1)]
    #[bench::line_draw_1000(series_of(SeriesKind::Line, Stage::Draw, K), SHORT)]
    #[bench::line_draw_100000(series_of(SeriesKind::Line, Stage::Draw, HUNDRED_K), 1)]
    #[bench::line_draw_1000000(series_of(SeriesKind::Line, Stage::Draw, M), 1)]
    fn series(series: SeriesScenario, times: usize) -> SeriesScenario {
        for _ in 0..times {
            black_box(must(series.run()));
        }
        series
    }

    #[library_benchmark]
    #[bench::fill_rects(must(WgpuMesh::new(Kind::FillRects)))]
    #[bench::fill_triangles(must(WgpuMesh::new(Kind::FillTriangles)))]
    #[bench::segments(must(WgpuMesh::new(Kind::Segments)))]
    #[bench::polyline(must(WgpuMesh::new(Kind::Polyline)))]
    #[bench::polyline_in_dashes(must(WgpuMesh::new(Kind::PolylineInDashes)))]
    #[bench::crosshair_lines(must(WgpuMesh::new(Kind::CrosshairLines)))]
    #[bench::crosshair_lines_in_dashes(must(WgpuMesh::new(Kind::CrosshairLinesInDashes)))]
    #[bench::stroke_rects(must(WgpuMesh::new(Kind::StrokeRects)))]
    #[bench::text(must(WgpuMesh::new(Kind::Text)))]
    fn wgpu_mesh(mut mesh: WgpuMesh) -> WgpuMesh {
        for _ in 0..SHORT {
            black_box(mesh.run());
        }
        mesh
    }

    #[library_benchmark]
    #[bench::fill_rects(CanvasPaint::new(Kind::FillRects))]
    #[bench::fill_triangles(CanvasPaint::new(Kind::FillTriangles))]
    #[bench::segments(CanvasPaint::new(Kind::Segments))]
    #[bench::polyline(CanvasPaint::new(Kind::Polyline))]
    #[bench::polyline_in_dashes(CanvasPaint::new(Kind::PolylineInDashes))]
    #[bench::crosshair_lines(CanvasPaint::new(Kind::CrosshairLines))]
    #[bench::crosshair_lines_in_dashes(CanvasPaint::new(Kind::CrosshairLinesInDashes))]
    #[bench::stroke_rects(CanvasPaint::new(Kind::StrokeRects))]
    #[bench::text(CanvasPaint::new(Kind::Text))]
    fn canvas(mut paint: CanvasPaint) -> CanvasPaint {
        for _ in 0..SHORT {
            black_box(paint.run());
        }
        paint
    }

    library_benchmark_group!(
        name = series_and_frontends,
        benchmarks = [series, wgpu_mesh, canvas]
    );

    #[library_benchmark]
    #[bench::compute_init(must(Abi::new(Message::ComputeInit)))]
    #[bench::compute_update(must(Abi::new(Message::ComputeUpdate)))]
    #[bench::compute_changes(must(Abi::new(Message::ComputeChanges)))]
    #[bench::sink_update(must(Abi::new(Message::SinkUpdate)))]
    #[bench::source_update(must(Abi::new(Message::SourceUpdate)))]
    #[bench::source_changes(must(Abi::new(Message::SourceChanges)))]
    fn abi_encode(abi: Abi) -> Abi {
        for _ in 0..SHORT {
            black_box(must(abi.encode()));
        }
        abi
    }

    #[library_benchmark]
    #[bench::compute_init(must(Abi::new(Message::ComputeInit)))]
    #[bench::compute_update(must(Abi::new(Message::ComputeUpdate)))]
    #[bench::compute_changes(must(Abi::new(Message::ComputeChanges)))]
    #[bench::sink_update(must(Abi::new(Message::SinkUpdate)))]
    #[bench::source_update(must(Abi::new(Message::SourceUpdate)))]
    #[bench::source_changes(must(Abi::new(Message::SourceChanges)))]
    fn abi_decode(abi: Abi) -> Abi {
        for _ in 0..SHORT {
            black_box(must(abi.decode()));
        }
        abi
    }

    #[library_benchmark]
    #[bench::create(must(ToolAbi::new(ToolMessage::Create)))]
    #[bench::drag(must(ToolAbi::new(ToolMessage::Drag)))]
    #[bench::draw(must(ToolAbi::new(ToolMessage::Draw)))]
    fn abi_tool_encode(abi: ToolAbi) -> ToolAbi {
        for _ in 0..SHORT {
            black_box(must(abi.encode()));
        }
        abi
    }

    #[library_benchmark]
    #[bench::create(must(ToolAbi::new(ToolMessage::Create)))]
    #[bench::drag(must(ToolAbi::new(ToolMessage::Drag)))]
    #[bench::draw(must(ToolAbi::new(ToolMessage::Draw)))]
    fn abi_tool_decode(abi: ToolAbi) -> ToolAbi {
        for _ in 0..SHORT {
            black_box(must(abi.decode()));
        }
        abi
    }

    /// The plugin for `role`, compiled in this process, and the inputs of its next `times`
    /// calls.
    fn prepared(role: Role, times: usize) -> (PluginCall, Vec<CallInput>) {
        let mut call = must(PluginCall::new(role));
        let inputs = (0..times).map(|_| must(call.prepare())).collect();
        (call, inputs)
    }

    #[library_benchmark]
    #[bench::compute(prepared(Role::Compute, SHORT))]
    #[bench::sink(prepared(Role::Sink, SHORT))]
    #[bench::source(prepared(Role::Source, 1))]
    fn plugin_call(
        (mut call, inputs): (PluginCall, Vec<CallInput>),
    ) -> (PluginCall, Vec<CallInput>) {
        for input in &inputs {
            black_box(must(call.run(input)));
        }
        (call, inputs)
    }

    #[library_benchmark]
    #[bench::create(must(ToolCall::new(ToolMessage::Create)))]
    #[bench::drag(must(ToolCall::new(ToolMessage::Drag)))]
    #[bench::draw(must(ToolCall::new(ToolMessage::Draw)))]
    fn tool_call(call: ToolCall) -> ToolCall {
        for _ in 0..SHORT {
            black_box(must(call.run()));
        }
        call
    }

    #[library_benchmark]
    #[bench::bind(must(SeriesAbi::new(SeriesMessage::Bind)))]
    #[bench::feed(must(SeriesAbi::new(SeriesMessage::Feed)))]
    #[bench::draw(must(SeriesAbi::new(SeriesMessage::Draw)))]
    fn abi_series_encode(abi: SeriesAbi) -> SeriesAbi {
        for _ in 0..SHORT {
            black_box(must(abi.encode()));
        }
        abi
    }

    #[library_benchmark]
    #[bench::bind(must(SeriesAbi::new(SeriesMessage::Bind)))]
    #[bench::feed(must(SeriesAbi::new(SeriesMessage::Feed)))]
    #[bench::draw(must(SeriesAbi::new(SeriesMessage::Draw)))]
    fn abi_series_decode(abi: SeriesAbi) -> SeriesAbi {
        for _ in 0..SHORT {
            black_box(must(abi.decode()));
        }
        abi
    }

    #[library_benchmark]
    #[bench::bind(must(SeriesCall::new(SeriesMessage::Bind)), SHORT)]
    #[bench::feed(must(SeriesCall::new(SeriesMessage::Feed)), SHORT)]
    #[bench::draw(must(SeriesCall::new(SeriesMessage::Draw)), 1)]
    fn series_call(mut call: SeriesCall, times: usize) -> SeriesCall {
        for _ in 0..times {
            black_box(must(call.run()));
        }
        call
    }

    #[library_benchmark]
    #[bench::view(must(PanelCall::new(PanelMessage::View)))]
    #[bench::input(must(PanelCall::new(PanelMessage::Input)))]
    fn panel_call(mut call: PanelCall) -> PanelCall {
        for _ in 0..SHORT {
            black_box(must(call.run()));
        }
        call
    }

    /// A broker's node, and its next step.
    fn order_step_of(answers: Answers, rows: usize) -> (OrderStep, StepInput) {
        let mut step = must(OrderStep::new(answers, rows));
        let input = must(step.prepare());
        (step, input)
    }

    #[library_benchmark]
    #[bench::burst_1000(order_step_of(Answers::Burst, K))]
    #[bench::whole_fills_100000(order_step_of(Answers::WholeFills, HUNDRED_K))]
    fn order_step((mut step, mut input): (OrderStep, StepInput)) -> (OrderStep, StepInput) {
        black_box(must(step.run(&mut input)));
        (step, input)
    }

    #[library_benchmark]
    #[bench::sma(must(Instantiate::new()))]
    fn plugin_instantiate(start: Instantiate) -> (Instantiate, Vec<PluginNode<Shared>>) {
        let nodes = (0..SHORT).map(|_| must(start.start())).collect();
        (start, black_box(nodes))
    }

    #[library_benchmark]
    #[bench::sma(must(Load::new(Plugin::Sma)))]
    #[bench::ema(must(Load::new(Plugin::Ema)))]
    #[bench::alert(must(Load::new(Plugin::Alert)))]
    #[bench::trendline(must(Load::new(Plugin::Trendline)))]
    #[bench::random_walk(must(Load::new(Plugin::RandomWalk)))]
    #[bench::candles(must(Load::new(Plugin::Candles)))]
    #[bench::line(must(Load::new(Plugin::Line)))]
    #[bench::panel(must(Load::new(Plugin::Panel)))]
    fn plugin_load(load: Load) -> (Load, Module) {
        let module = must(load.run());
        (load, black_box(module))
    }

    library_benchmark_group!(
        name = plugins,
        benchmarks = [
            abi_encode,
            abi_decode,
            abi_tool_encode,
            abi_tool_decode,
            abi_series_encode,
            abi_series_decode,
            plugin_call,
            tool_call,
            series_call,
            panel_call,
            order_step,
            plugin_instantiate,
            plugin_load
        ]
    );

    #[library_benchmark(config = LibraryBenchmarkConfig::default().tool(Dhat::default()))]
    #[bench::plugin_chart_100000(
        args = (MEMORY_ROWS),
        setup = plugin_chart,
        teardown = write_linear_memory
    )]
    fn memory_chart(chart: PluginChart) -> Drawn {
        black_box(must(chart.run()))
    }

    fn plugin_chart(rows: usize) -> PluginChart {
        must(PluginChart::new(rows))
    }

    /// Writes the plugins' linear memory where CI's job reads it, and frees the chart, both
    /// outside the count.
    fn write_linear_memory(drawn: Drawn) {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/bench-memory");
        let written = std::fs::create_dir_all(folder).and_then(|()| {
            std::fs::write(
                format!("{folder}/memory_chart.plugin_chart_100000.txt"),
                format!("{}\n", drawn.linear_memory_bytes),
            )
        });
        drop(drawn);
        must(written.map_err(|error| Error::context("writing the linear memory", error)));
    }

    library_benchmark_group!(name = memory, benchmarks = [memory_chart]);

    /// The value of a scenario that worked. A scenario that fails is a bug in it or in the
    /// engine, and the run stops with its message.
    #[expect(
        clippy::panic,
        reason = "gungraun's benchmarks can't return errors, and a failed scenario has no count"
    )]
    fn must<T>(result: Result<T, Error>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{error}"),
        }
    }
}
