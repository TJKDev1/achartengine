//! Every benchmark `benches/times.rs` times, by its id, so the release check and the tests can
//! name them without running criterion.
//!
//! `benches/times.rs` matches on each [`Scenario`] to time it, so a scenario added here without
//! a benchmark doesn't build. `bench/budgets.toml` names benchmarks by [`Scenario::id`], and a
//! test checks that each id it names is here.

use crate::abi::Message;
use crate::calls::Role;
use crate::data::{EditKind, StepKind};
use crate::frame::{Gesture, Output};
use crate::frontends::Kind;
use crate::orders::Answers;
use crate::panels::PanelMessage;
use crate::plugins::Plugin;
use crate::series::{self, Stage};
use crate::series_plugin::SeriesMessage;
use crate::settings::Variant;
use crate::standard::Build;
use crate::tools::ToolMessage;
use crate::{HUNDRED_THOUSAND, ROW_COUNTS, THOUSAND};

/// A benchmark of `benches/times.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// A pan or zoom frame of the standard chart.
    Frame {
        /// The native or the plugin build.
        build: Build,
        /// The rows in view.
        rows: usize,
        /// A pan or a zoom.
        gesture: Gesture,
        /// Where the frame stops.
        output: Output,
    },
    /// A crosshair move over the standard chart.
    Crosshair {
        /// The rows in view.
        rows: usize,
        /// Where the frame stops.
        output: Output,
    },
    /// A crosshair move over a 2 by 2 layout of linked standard charts.
    LinkedCrosshair {
        /// The rows in view in each chart.
        rows: usize,
        /// Where the frame stops.
        output: Output,
    },
    /// An Inspect query on the standard chart: the inspect draw and its hit test.
    Inspect {
        /// The rows in view.
        rows: usize,
    },
    /// Opening the large workspace.
    WorkspaceOpen,
    /// Saving the large workspace.
    WorkspaceSave,
    /// A step of the standard chart's graph.
    GraphStep {
        /// Full or incremental.
        kind: StepKind,
        /// The rows of the source.
        rows: usize,
    },
    /// Edits of a dataset of bars.
    DatasetEdit {
        /// What edits it.
        kind: EditKind,
        /// The rows of the dataset.
        rows: usize,
    },
    /// Settings resolving through their layers.
    Resolve(Variant),
    /// A series of the standard chart, fitted or drawn.
    Series {
        /// Candles or a line.
        kind: series::Kind,
        /// Fit or draw.
        stage: Stage,
        /// The rows in view.
        rows: usize,
    },
    /// The wgpu frontend's work on one kind of command.
    WgpuMesh(Kind),
    /// The Canvas2D frontend's work on one kind of command.
    Canvas(Kind),
    /// Encoding a role's hot message.
    AbiEncode(Message),
    /// Decoding a role's hot message.
    AbiDecode(Message),
    /// Encoding a tool message and its answer.
    ToolAbiEncode(ToolMessage),
    /// Decoding a tool message and its answer.
    ToolAbiDecode(ToolMessage),
    /// A call into a node plugin.
    PluginCall(Role),
    /// A call into the trendline plugin.
    ToolCall(ToolMessage),
    /// Encoding a series message and its answer.
    SeriesAbiEncode(SeriesMessage),
    /// Decoding a series message and its answer.
    SeriesAbiDecode(SeriesMessage),
    /// A call into the candle plugin.
    SeriesCall(SeriesMessage),
    /// A call into the panel test plugin.
    PanelCall(PanelMessage),
    /// A step in which a paper broker answers a strategy's orders.
    OrderStep {
        /// How it sends its fills.
        answers: Answers,
        /// How many fills it sends.
        rows: usize,
    },
    /// Starting the SMA plugin from its compiled module.
    Instantiate,
    /// Compiling a plugin.
    Compile(Plugin),
    /// Loading a plugin's module from the host's module cache.
    Load(Plugin),
}

impl Scenario {
    /// The benchmark's id, as criterion reports it and `budgets.toml` names it.
    #[must_use]
    pub fn id(self) -> String {
        match self {
            Self::Frame {
                build,
                rows,
                gesture,
                output,
            } => format!(
                "{}/{}/{}/{rows}",
                frame_group("frame", output),
                build.name(),
                gesture.name()
            ),
            Self::Crosshair { rows, output } => {
                format!("{}/{rows}", frame_group("crosshair", output))
            }
            Self::LinkedCrosshair { rows, output } => {
                format!("{}/linked_2x2/{rows}", frame_group("crosshair", output))
            }
            Self::Inspect { rows } => format!("inspect/{rows}"),
            Self::WorkspaceOpen => "workspace/open".into(),
            Self::WorkspaceSave => "workspace/save".into(),
            Self::GraphStep { kind, rows } => format!("graph_step/{}/{rows}", kind.name()),
            Self::DatasetEdit { kind, rows } => format!("dataset/{}/{rows}", kind.name()),
            Self::Resolve(variant) => format!("settings/resolve/{}", variant.name()),
            Self::Series { kind, stage, rows } => {
                format!("series/{}/{}/{rows}", kind.name(), stage.name())
            }
            Self::WgpuMesh(kind) => format!("wgpu_mesh/{}", kind.name()),
            Self::Canvas(kind) => format!("canvas/{}", kind.name()),
            Self::AbiEncode(message) => format!("abi/{}/encode", message.name()),
            Self::AbiDecode(message) => format!("abi/{}/decode", message.name()),
            Self::ToolAbiEncode(message) => format!("abi/tool_{}/encode", message.name()),
            Self::ToolAbiDecode(message) => format!("abi/tool_{}/decode", message.name()),
            Self::PluginCall(role) => format!("plugin_call/{}", role.name()),
            Self::ToolCall(message) => format!("plugin_call/tool_{}", message.name()),
            Self::SeriesAbiEncode(message) => format!("abi/series_{}/encode", message.name()),
            Self::SeriesAbiDecode(message) => format!("abi/series_{}/decode", message.name()),
            Self::SeriesCall(message) => format!("plugin_call/series_{}", message.name()),
            Self::PanelCall(message) => format!("plugin_call/panel_{}", message.name()),
            Self::OrderStep { answers, rows } => format!("orders/{}/{rows}", answers.name()),
            Self::Instantiate => "plugin/instantiate".into(),
            Self::Compile(plugin) => format!("plugin/compile/{}", plugin.name()),
            Self::Load(plugin) => format!("plugin/load/{}", plugin.name()),
        }
    }

    /// Where `benches/counts.rs` counts the scenario: its benchmark function and the name of
    /// its case, or `None` for a frame that stops on the GPU, which Valgrind can't run. A test
    /// checks that `counts.rs` has each one, so the two harnesses run the same scenarios.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "an arm for every scenario keeps the match exhaustive, so none is left out"
    )]
    pub fn count_id(self) -> Option<(&'static str, String)> {
        Some(match self {
            Self::Frame {
                output: Output::Gpu,
                ..
            }
            | Self::Crosshair {
                output: Output::Gpu,
                ..
            }
            | Self::LinkedCrosshair {
                output: Output::Gpu,
                ..
            } => return None,
            Self::Frame {
                build,
                rows,
                gesture,
                output: Output::Cpu,
            } => (
                "frame_cpu",
                format!("{}_{}_{rows}", build.name(), gesture.name()),
            ),
            Self::Crosshair {
                rows,
                output: Output::Cpu,
            } => ("crosshair_cpu", format!("rows_{rows}")),
            Self::LinkedCrosshair {
                rows,
                output: Output::Cpu,
            } => ("linked_crosshair_cpu", format!("rows_{rows}")),
            Self::Inspect { rows } => ("inspect", format!("rows_{rows}")),
            Self::WorkspaceOpen => ("workspace_open", "large".into()),
            Self::WorkspaceSave => ("workspace_save", "large".into()),
            Self::GraphStep { kind, rows } => ("graph_step", format!("{}_{rows}", kind.name())),
            Self::DatasetEdit { kind, .. } => ("dataset", kind.name().into()),
            Self::Resolve(variant) => ("settings_resolve", variant.name().into()),
            Self::Series {
                kind,
                stage: Stage::Bind,
                ..
            } => ("series", format!("{}_bind", kind.name())),
            Self::Series { kind, stage, rows } => {
                ("series", format!("{}_{}_{rows}", kind.name(), stage.name()))
            }
            Self::WgpuMesh(kind) => ("wgpu_mesh", kind.name().into()),
            Self::Canvas(kind) => ("canvas", kind.name().into()),
            Self::AbiEncode(message) => ("abi_encode", message.name().into()),
            Self::AbiDecode(message) => ("abi_decode", message.name().into()),
            Self::ToolAbiEncode(message) => ("abi_tool_encode", message.name().into()),
            Self::ToolAbiDecode(message) => ("abi_tool_decode", message.name().into()),
            Self::SeriesAbiEncode(message) => ("abi_series_encode", message.name().into()),
            Self::SeriesAbiDecode(message) => ("abi_series_decode", message.name().into()),
            Self::PluginCall(role) => ("plugin_call", role.name().into()),
            Self::ToolCall(message) => ("tool_call", message.name().into()),
            Self::SeriesCall(message) => ("series_call", message.name().into()),
            Self::PanelCall(message) => ("panel_call", message.name().into()),
            Self::OrderStep { answers, rows } => {
                ("order_step", format!("{}_{rows}", answers.name()))
            }
            Self::Instantiate => ("plugin_instantiate", "sma".into()),
            Self::Compile(plugin) => ("plugin_compile", plugin.name().into()),
            Self::Load(plugin) => ("plugin_load", plugin.name().into()),
        })
    }

    /// The same scenario at most 1,000 rows and on the CPU, which a test can run in a debug
    /// build on a machine without a GPU.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "an arm for every scenario keeps the match exhaustive, so none is left out"
    )]
    pub fn small(self) -> Self {
        let rows = |rows: usize| rows.min(THOUSAND);
        match self {
            Self::Frame {
                build,
                rows: all,
                gesture,
                ..
            } => Self::Frame {
                build,
                rows: rows(all),
                gesture,
                output: Output::Cpu,
            },
            Self::Crosshair { rows: all, .. } => Self::Crosshair {
                rows: rows(all),
                output: Output::Cpu,
            },
            Self::LinkedCrosshair { rows: all, .. } => Self::LinkedCrosshair {
                rows: rows(all),
                output: Output::Cpu,
            },
            Self::Inspect { rows: all } => Self::Inspect { rows: rows(all) },
            Self::GraphStep { kind, rows: all } => Self::GraphStep {
                kind,
                rows: rows(all),
            },
            Self::DatasetEdit { kind, rows: all } => Self::DatasetEdit {
                kind,
                rows: rows(all),
            },
            Self::Series {
                kind,
                stage,
                rows: all,
            } => Self::Series {
                kind,
                stage,
                rows: rows(all),
            },
            Self::OrderStep { answers, rows: all } => Self::OrderStep {
                answers,
                rows: rows(all),
            },
            Self::WorkspaceOpen
            | Self::WorkspaceSave
            | Self::Resolve(_)
            | Self::WgpuMesh(_)
            | Self::Canvas(_)
            | Self::AbiEncode(_)
            | Self::AbiDecode(_)
            | Self::ToolAbiEncode(_)
            | Self::ToolAbiDecode(_)
            | Self::PluginCall(_)
            | Self::ToolCall(_)
            | Self::SeriesAbiEncode(_)
            | Self::SeriesAbiDecode(_)
            | Self::SeriesCall(_)
            | Self::PanelCall(_)
            | Self::Instantiate
            | Self::Compile(_)
            | Self::Load(_) => self,
        }
    }
}

/// The group of a frame's id: `frame` for a frame that stops at `Queue::submit`, as the budgets
/// are checked, and `frame_cpu` for one that stops at the vertex bytes, as Valgrind counts it.
fn frame_group(group: &str, output: Output) -> String {
    match output {
        Output::Gpu => group.into(),
        Output::Cpu => format!("{group}_cpu"),
    }
}

/// Every benchmark, in the order `benches/times.rs` runs them.
#[must_use]
pub fn all() -> Vec<Scenario> {
    let mut all = Vec::new();
    all.extend(frames());
    all.extend([Scenario::WorkspaceOpen, Scenario::WorkspaceSave]);
    all.extend(data());
    all.extend(drawing());
    all.extend(plugins());
    all
}

fn frames() -> Vec<Scenario> {
    let mut frames = Vec::new();
    for output in [Output::Gpu, Output::Cpu] {
        for gesture in [Gesture::Pan, Gesture::Zoom] {
            let native = ROW_COUNTS.map(|rows| Scenario::Frame {
                build: Build::Native,
                rows,
                gesture,
                output,
            });
            frames.extend(native);
            frames.push(Scenario::Frame {
                build: Build::Plugin,
                rows: HUNDRED_THOUSAND,
                gesture,
                output,
            });
        }
        frames.extend(ROW_COUNTS.map(|rows| Scenario::Crosshair { rows, output }));
        frames.push(Scenario::LinkedCrosshair {
            rows: THOUSAND,
            output,
        });
    }
    frames.extend([THOUSAND, HUNDRED_THOUSAND].map(|rows| Scenario::Inspect { rows }));
    frames
}

fn data() -> Vec<Scenario> {
    let mut data = Vec::new();
    for kind in [StepKind::Full, StepKind::Incremental] {
        data.extend(ROW_COUNTS.map(|rows| Scenario::GraphStep { kind, rows }));
    }
    data.extend(EditKind::ALL.map(|kind| Scenario::DatasetEdit {
        kind,
        rows: HUNDRED_THOUSAND,
    }));
    data.extend(Variant::ALL.map(Scenario::Resolve));
    data
}

fn drawing() -> Vec<Scenario> {
    let mut drawing = Vec::new();
    for kind in [series::Kind::Candles, series::Kind::Line] {
        // Bind reads no rows, so it runs at one size.
        drawing.push(Scenario::Series {
            kind,
            stage: Stage::Bind,
            rows: THOUSAND,
        });
        for stage in [Stage::Fit, Stage::Draw] {
            drawing.extend(ROW_COUNTS.map(|rows| Scenario::Series { kind, stage, rows }));
        }
    }
    for kind in Kind::ALL {
        drawing.extend([Scenario::WgpuMesh(kind), Scenario::Canvas(kind)]);
    }
    drawing
}

fn plugins() -> Vec<Scenario> {
    let mut plugins = Vec::new();
    for message in Message::ALL {
        plugins.extend([Scenario::AbiEncode(message), Scenario::AbiDecode(message)]);
    }
    for message in ToolMessage::ALL {
        plugins.extend([
            Scenario::ToolAbiEncode(message),
            Scenario::ToolAbiDecode(message),
        ]);
    }
    for message in SeriesMessage::ALL {
        plugins.extend([
            Scenario::SeriesAbiEncode(message),
            Scenario::SeriesAbiDecode(message),
        ]);
    }
    plugins.extend(Role::ALL.map(Scenario::PluginCall));
    plugins.extend(ToolMessage::ALL.map(Scenario::ToolCall));
    plugins.extend(SeriesMessage::ALL.map(Scenario::SeriesCall));
    plugins.extend(PanelMessage::ALL.map(Scenario::PanelCall));
    plugins.extend([
        Scenario::OrderStep {
            answers: Answers::Burst,
            rows: THOUSAND,
        },
        Scenario::OrderStep {
            answers: Answers::WholeFills,
            rows: HUNDRED_THOUSAND,
        },
    ]);
    plugins.push(Scenario::Instantiate);
    plugins.extend(Plugin::ALL.map(Scenario::Compile));
    plugins.extend(Plugin::ALL.map(Scenario::Load));
    plugins
}

#[cfg(test)]
mod tests;
