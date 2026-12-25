//! Every scenario runs, and gives the same answer each time it repeats its work, so a run's
//! time or count doesn't depend on how many runs came before it.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use achart_draw::Command;

use super::{Scenario, all};
use crate::Error;
use crate::abi::Abi;
use crate::calls::{Compile, Instantiate, Load, PluginCall};
use crate::data::{DatasetEdit, GraphStep};
use crate::frame::{CrosshairMove, Frame, LinkedCrosshairMove};
use crate::frontends::{CanvasPaint, WgpuMesh};
use crate::inspect::InspectQuery;
use crate::orders::OrderStep;
use crate::panels::PanelCall;
use crate::series::SeriesScenario;
use crate::series_plugin::{SeriesAbi, SeriesCall};
use crate::settings::Resolve;
use crate::tools::{ToolAbi, ToolCall};
use crate::workspace::{LargeWorkspace, open, save};

/// Runs `run` three times and checks that the first and the third give the same answer. A
/// scenario that alternates, such as a pan left and then right, is back where it started after
/// two runs; one that doesn't gives the same answer every time.
fn repeats<T: PartialEq + std::fmt::Debug>(
    scenario: Scenario,
    mut run: impl FnMut() -> Result<T, Error>,
) {
    let id = scenario.id();
    let first = run().unwrap_or_else(|error| panic!("{id}: {error}"));
    run().unwrap_or_else(|error| panic!("{id}: {error}"));
    let third = run().unwrap_or_else(|error| panic!("{id}: {error}"));
    assert_eq!(first, third, "{id} gave another answer on its third run");
}

/// A hash of every command in `commands`, so two frames compare by what they draw: a frame
/// back where it started draws the same list, and one a pixel off doesn't.
fn digest(commands: &[Command]) -> u64 {
    let mut hasher = DefaultHasher::new();
    format!("{commands:?}").hash(&mut hasher);
    hasher.finish()
}

/// Sets up each of the catalog's scenarios that `pick` keeps, at their [small](Scenario::small)
/// size, and checks that each repeats.
fn check(pick: impl Fn(&Scenario) -> bool) {
    let picked: BTreeSet<String> = all()
        .into_iter()
        .filter(|scenario| pick(scenario))
        .map(|scenario| {
            check_one(scenario.small());
            scenario.small().id()
        })
        .collect();
    assert!(!picked.is_empty(), "the catalog has such scenarios");
}

#[expect(
    clippy::too_many_lines,
    reason = "an arm for every scenario keeps the match exhaustive, so none is left out"
)]
fn check_one(scenario: Scenario) {
    let id = scenario.id();
    match scenario {
        Scenario::Frame {
            build,
            rows,
            gesture,
            output,
        } => {
            let mut frame = Frame::new(build, rows, gesture, output)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || {
                let commands = frame.draw()?;
                Ok((digest(&commands), frame.hand_over(&commands)?))
            });
        }
        Scenario::Crosshair { rows, output } => {
            let mut moves = CrosshairMove::new(rows, output)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || {
                let commands = moves.draw()?;
                Ok((digest(&commands), moves.hand_over(&commands)?))
            });
        }
        Scenario::LinkedCrosshair { rows, output } => {
            let mut moves = LinkedCrosshairMove::new(rows, output)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || {
                let commands = moves.draw()?;
                Ok((digest(&commands), moves.hand_over(&commands)?))
            });
        }
        Scenario::Inspect { rows } => {
            let mut query =
                InspectQuery::new(rows).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || query.run());
        }
        Scenario::WorkspaceOpen => {
            let json = LargeWorkspace::new()
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"))
                .json();
            repeats(scenario, || {
                open(&json).map(|opened| opened.graph.order().len())
            });
        }
        Scenario::WorkspaceSave => {
            let workspace =
                LargeWorkspace::new().unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || Ok(save(&workspace.graph, &workspace.windows)));
        }
        Scenario::GraphStep { kind, rows } => {
            let mut step = GraphStep::new(kind, rows)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || step.run().map(|()| step.outputs_hash()));
        }
        Scenario::DatasetEdit { kind, rows } => {
            let mut edit = DatasetEdit::new(kind, rows)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || {
                edit.prepare()?;
                edit.run()
            });
        }
        Scenario::Resolve(variant) => {
            let resolve =
                Resolve::new(variant).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || Ok(resolve.run()));
        }
        Scenario::Series { kind, stage, rows } => {
            let series = SeriesScenario::new(kind, stage, rows)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || series.run());
        }
        Scenario::WgpuMesh(kind) => {
            let mut mesh =
                WgpuMesh::new(kind).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || Ok(mesh.run()));
        }
        Scenario::Canvas(kind) => {
            let mut paint = CanvasPaint::new(kind);
            repeats(scenario, || Ok(paint.run()));
        }
        Scenario::AbiEncode(message) => {
            let abi = Abi::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || abi.encode());
        }
        Scenario::AbiDecode(message) => {
            let abi = Abi::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || abi.decode());
        }
        Scenario::ToolAbiEncode(message) => {
            let abi =
                ToolAbi::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || abi.encode());
        }
        Scenario::ToolAbiDecode(message) => {
            let abi =
                ToolAbi::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || abi.decode());
        }
        Scenario::PluginCall(role) => {
            let mut call =
                PluginCall::new(role).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || {
                let input = call.prepare()?;
                call.run(&input)
            });
        }
        Scenario::OrderStep { answers, rows } => {
            let mut step = OrderStep::new(answers, rows)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || {
                let mut input = step.prepare()?;
                let unanswered = step.run(&mut input)?;
                assert_eq!(unanswered, step.left(), "{id}");
                Ok(unanswered)
            });
        }
        Scenario::ToolCall(message) => {
            let call =
                ToolCall::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || call.run());
        }
        Scenario::SeriesAbiEncode(message) => {
            let abi =
                SeriesAbi::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || abi.encode());
        }
        Scenario::SeriesAbiDecode(message) => {
            let abi =
                SeriesAbi::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || abi.decode());
        }
        Scenario::SeriesCall(message) => {
            let mut call = SeriesCall::new(message)
                .unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || call.run());
        }
        Scenario::PanelCall(message) => {
            let mut call =
                PanelCall::new(message).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || call.run());
        }
        Scenario::Instantiate => {
            let start =
                Instantiate::new().unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || start.run());
        }
        Scenario::Compile(plugin) => {
            let compile =
                Compile::new(plugin).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || compile.run().map(|_module| ()));
        }
        Scenario::Load(plugin) => {
            let load =
                Load::new(plugin).unwrap_or_else(|error| panic!("{id}: setting up: {error}"));
            repeats(scenario, || load.run().map(|_module| ()));
        }
    }
}

#[test]
fn frames_repeat() {
    check(|scenario| matches!(scenario, Scenario::Frame { .. }));
}

#[test]
fn crosshair_moves_repeat() {
    check(|scenario| {
        matches!(
            scenario,
            Scenario::Crosshair { .. } | Scenario::LinkedCrosshair { .. }
        )
    });
}

#[test]
fn inspect_queries_repeat() {
    check(|scenario| matches!(scenario, Scenario::Inspect { .. }));
}

#[test]
fn workspace_open_and_save_repeat() {
    check(|scenario| matches!(scenario, Scenario::WorkspaceOpen | Scenario::WorkspaceSave));
}

#[test]
fn graph_steps_repeat() {
    check(|scenario| matches!(scenario, Scenario::GraphStep { .. }));
}

#[test]
fn dataset_edits_repeat() {
    check(|scenario| matches!(scenario, Scenario::DatasetEdit { .. }));
}

#[test]
fn settings_resolution_repeats() {
    check(|scenario| matches!(scenario, Scenario::Resolve(_)));
}

#[test]
fn series_repeat() {
    check(|scenario| matches!(scenario, Scenario::Series { .. }));
}

#[test]
fn frontends_repeat() {
    check(|scenario| matches!(scenario, Scenario::WgpuMesh(_) | Scenario::Canvas(_)));
}

#[test]
fn abi_messages_repeat() {
    check(|scenario| {
        matches!(
            scenario,
            Scenario::AbiEncode(_)
                | Scenario::AbiDecode(_)
                | Scenario::ToolAbiEncode(_)
                | Scenario::ToolAbiDecode(_)
                | Scenario::SeriesAbiEncode(_)
                | Scenario::SeriesAbiDecode(_)
        )
    });
}

#[test]
fn plugin_calls_repeat() {
    check(|scenario| {
        matches!(
            scenario,
            Scenario::PluginCall(_)
                | Scenario::ToolCall(_)
                | Scenario::SeriesCall(_)
                | Scenario::PanelCall(_)
                | Scenario::OrderStep { .. }
                | Scenario::Instantiate
                | Scenario::Compile(_)
                | Scenario::Load(_)
        )
    });
}

#[test]
fn ids_are_unique() {
    let ids: Vec<String> = all().into_iter().map(Scenario::id).collect();
    let unique: BTreeSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "every id once: {ids:?}");
}

/// Each id in `budgets.toml`'s `benchmarks` lists: the quoted strings between each
/// `benchmarks = [` and the `]` after it.
fn budget_benchmarks() -> Vec<String> {
    include_str!("../../budgets.toml")
        .split("benchmarks = [")
        .skip(1)
        .filter_map(|rest| rest.split(']').next())
        .flat_map(|list| list.split(','))
        .map(|id| id.trim().trim_matches('"').to_owned())
        .filter(|id| !id.is_empty())
        .collect()
}

#[test]
fn budgets_name_benchmarks_that_exist() {
    let ids: BTreeSet<String> = all().into_iter().map(Scenario::id).collect();
    let named = budget_benchmarks();
    assert!(
        named.len() > 10,
        "the budgets name their benchmarks: {named:?}"
    );
    for id in named {
        assert!(
            ids.contains(&id),
            "budgets.toml names `{id}`, which times.rs doesn't have"
        );
    }
}

/// Each benchmark function of `benches/counts.rs` and the names of its cases, read from the
/// `#[bench::name(` lines above each `fn name(`.
fn counted() -> BTreeSet<(String, String)> {
    let mut cases = Vec::new();
    let mut counted = BTreeSet::new();
    for line in include_str!("../../benches/counts.rs").lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#[bench::") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            cases.push(name);
        } else if let Some(rest) = line.strip_prefix("fn ") {
            let function: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            for case in cases.drain(..) {
                counted.insert((function.clone(), case));
            }
        }
    }
    counted
}

#[test]
fn counts_count_every_scenario_times_times_on_the_cpu() {
    let counted = counted();
    let mut expected: BTreeSet<(String, String)> = all()
        .into_iter()
        .filter_map(Scenario::count_id)
        .map(|(function, case)| (function.to_owned(), case))
        .collect();
    // The memory scenario has no time: its budgets are profiled (ADR 0070).
    expected.insert(("memory_chart".into(), "plugin_chart_100000".into()));
    let missing: Vec<_> = expected.difference(&counted).collect();
    let extra: Vec<_> = counted.difference(&expected).collect();
    assert!(missing.is_empty(), "counts.rs lacks {missing:?}");
    assert!(
        extra.is_empty(),
        "counts.rs counts what times.rs doesn't: {extra:?}"
    );
}
