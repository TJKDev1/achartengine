//! Running an Ask plan as one undo group (ADR 0075).
//!
//! An Ask provider proposes a plan, and `achart-palette` checks each step against what
//! [`PlanSources`] gathers from the host and titles it from host text alone. The user switches
//! steps off in the answer card and picks "Run N steps", which gives
//! [`PaletteEffect::RunPlan`]. [`PaletteLayer::apply_plan`] checks the steps again, since a
//! plugin may have been unloaded or a node removed while the card was open, then runs them in
//! one undo group labelled from their titles. If a step fails, it abandons the group, which
//! takes back every step before it, the windows' layout among them, and puts back the steps to
//! redo there were before.
//!
//! A plan's Command step is one of the app's own commands, which the app runs through
//! [`PalettePlan::run_app_command`]. A plugin command step runs a plugin's plannable toggle on
//! the plugin's nodes on the chart, which `host/toggle.rs` takes back by running it again (#512).

use core::fmt;

use achart_abi::commands::Invocation;
use achart_abi::palette::PlanStep;
use achart_chart::ChartView;
use achart_core::{AbandonError, ChartId, NodeId, Owner, Setting, Settings, Walked};
use achart_host::{Commands, InvokeError, InvokedBy};
use achart_palette::{
    CheckedStep, PaletteEffect, PlanEnvironment, PlanNode, PlanPlugin, StepRejection, StepStatus,
    check_plan, format_partial_stop,
};

use super::PaletteLayer;
use super::preview::to_chart;
use crate::{
    AddToChartError, Host, LayerTarget, PaletteAdd, PaletteAddError, StackError, Subject,
    TargetScope, Variant, Windows,
};

/// Runs one of the app's own commands for a plan's Command step, with its checked arguments.
/// It makes its changes as host edits and app edits, which go in the plan's undo group, and
/// returns a few words saying why it failed.
pub type RunAppCommand<'a> =
    dyn FnMut(&mut Windows, &mut Host, &str, Option<&Settings>) -> Result<(), String> + 'a;

/// What the app gives the layer to run a plan.
pub struct PalettePlan<'a, 'f> {
    /// What an Add step needs, as for the palette's Add rows.
    pub add: PaletteAdd<'a>,
    /// The app's commands, whose flags say which may be a step.
    pub app: &'a Commands,
    /// Runs the app's command of a Command step.
    pub run_app_command: &'a mut RunAppCommand<'f>,
}

impl fmt::Debug for PalettePlan<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PalettePlan")
            .field("add", &self.add)
            .field("app", &self.app)
            .finish_non_exhaustive()
    }
}

/// What [`PaletteLayer::apply_plan`] ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanRan {
    /// The titles of the steps that ran, in order.
    pub steps: Vec<String>,
    /// The label of the one undo step they make.
    pub label: String,
}

/// Why a plan didn't run, or stopped.
#[derive(Debug)]
pub enum PlanError {
    /// Every step is switched off or was refused.
    NothingToRun,
    /// The palette isn't over a window that shows a chart.
    NoChart,
    /// The palette's preview couldn't be taken back, so nothing ran.
    Preview(Box<AbandonError>),
    /// A step no longer passes the checks, so nothing ran.
    Refused {
        /// The step's title.
        step: String,
        /// Why it was refused.
        rejection: StepRejection,
    },
    /// A step failed, and the steps before it were taken back.
    Failed {
        /// The failed step's title.
        step: String,
        /// Why it failed.
        cause: StepError,
        /// The app edits the take-back returned that aren't the windows', for the app to
        /// apply as after an undo.
        app_edits: Vec<Vec<u8>>,
    },
    /// A step failed, and the steps before it couldn't be taken back, so they stay made as one
    /// undo step.
    Partway {
        /// The failed step's title.
        step: String,
        /// Why it failed.
        cause: StepError,
        /// Why the take-back failed.
        abandon: Box<AbandonError>,
        /// The titles of the steps that stay made.
        made: Vec<String>,
    },
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NothingToRun => write!(f, "No steps to run"),
            Self::NoChart => write!(f, "No chart"),
            Self::Preview(error) => write!(f, "The preview stays added: {error}"),
            Self::Refused { step, rejection } => {
                write!(f, "\"{step}\" can't run: {}", rejection.reason())
            }
            Self::Failed { step, cause, .. } => {
                write!(f, "\"{step}\" failed: {cause}. Nothing changed.")
            }
            Self::Partway {
                step, cause, made, ..
            } => f.write_str(&format_partial_stop(made, step, &cause.to_string())),
        }
    }
}

impl std::error::Error for PlanError {}

/// Why one step of a plan failed.
#[derive(Debug)]
pub enum StepError {
    /// The add was refused.
    Add(Box<AddToChartError>),
    /// The value couldn't be set.
    Set(Box<StackError>),
    /// The app's command failed, with its words.
    App(String),
    /// The plugin has no node on the chart, as when the user switched off the Add before it.
    NotOnChart,
    /// The bus refused the plugin's command.
    Invoke(InvokeError),
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Add(error) => write!(f, "{error}"),
            Self::Set(error) => write!(f, "{error}"),
            Self::App(words) => f.write_str(words),
            Self::NotOnChart => f.write_str("the plugin has no node on the chart"),
            Self::Invoke(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for StepError {}

/// What a plan is checked against, gathered from the host: the app's commands, the loaded
/// compute plugins and the nodes the chart owns. Give its [`environment`](Self::environment)
/// to the palette with an Ask answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanSources {
    app_commands: Vec<achart_abi::commands::Command>,
    plugins: Vec<PlanPlugin>,
    chart_nodes: Vec<PlanNode>,
}

impl PlanSources {
    /// The sources for a plan on `chart`, or with no nodes to set when it's `None`.
    ///
    /// Each name is the plugin's from its manifest, and each command's title is from its
    /// `achart.commands` section, never the provider's text. A node whose plugin isn't loaded is
    /// listed under its plugin's id, and the checks refuse a Set on it.
    #[must_use]
    pub fn gather(host: &Host, app: &Commands, chart: Option<ChartId>) -> Self {
        let plugins = host
            .compute_plugins()
            .map(|(id, manifest, schema)| PlanPlugin {
                id: id.to_owned(),
                name: manifest.display_name().to_owned(),
                manifest: manifest.clone(),
                schema: schema.cloned().unwrap_or_default(),
                commands: host
                    .plugin_commands(id)
                    .map(|commands| commands.commands.clone())
                    .unwrap_or_default(),
            })
            .collect();
        Self {
            app_commands: app.commands.clone(),
            plugins,
            chart_nodes: chart
                .map(|chart| chart_nodes(host, chart))
                .unwrap_or_default(),
        }
    }

    /// The sources as the palette's checks take them.
    #[must_use]
    pub fn environment(&self) -> PlanEnvironment<'_> {
        PlanEnvironment {
            app_commands: &self.app_commands,
            plugins: &self.plugins,
            chart_nodes: &self.chart_nodes,
        }
    }
}

/// The nodes `chart` owns, named after their plugins.
fn chart_nodes(host: &Host, chart: ChartId) -> Vec<PlanNode> {
    let graph = host.graph();
    graph
        .owned_by(Owner::Chart(chart))
        .into_iter()
        .filter_map(|node| {
            let kind = &graph.description(node)?.kind;
            let name = host
                .manifest(kind)
                .map_or(kind.as_str(), |manifest| manifest.display_name());
            Some(PlanNode {
                node: u64::try_from(node.index()).ok()?,
                plugin_id: kind.clone(),
                name: name.to_owned(),
            })
        })
        .collect()
}

impl PaletteLayer {
    /// Runs the plan of [`PaletteEffect::RunPlan`] on the chart the palette opened over, and
    /// returns `None` for any other effect.
    ///
    /// The steps are checked again against the host as it is now, and a step switched off or
    /// refused is left out. If one that was allowed is now refused, nothing runs. The rest run
    /// in order in one undo group with the effect's label, which the palette makes from their
    /// titles, such as `Add RSI (Period 21, new pane) + 1 more`, so one undo takes the plan
    /// back. An open preview is taken back first.
    ///
    /// # Errors
    ///
    /// - [`PlanError::NothingToRun`] if no step will run, and [`PlanError::NoChart`] if the
    ///   palette's window shows no chart.
    /// - [`PlanError::Preview`] if the open preview couldn't be taken back.
    /// - [`PlanError::Refused`] if a step fails the checks now.
    /// - [`PlanError::Failed`] if a step failed. The graph, the windows' layout and the steps
    ///   to redo are as before the plan, once the app applies the returned app edits.
    /// - [`PlanError::Partway`] if a step failed and the take-back failed too.
    pub fn apply_plan(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        effect: &PaletteEffect,
        plan: &mut PalettePlan<'_, '_>,
    ) -> Option<Result<PlanRan, PlanError>> {
        match effect {
            PaletteEffect::RunPlan { steps, undo_title } => {
                let steps = (steps.as_slice(), undo_title.as_str());
                Some(host.without_input(|host| self.run_plan(windows, host, steps, plan)))
            }
            PaletteEffect::Close
            | PaletteEffect::Activate(_)
            | PaletteEffect::QueryChanged { .. }
            | PaletteEffect::DisableSearchAsYouType { .. }
            | PaletteEffect::UpdatePreview { .. }
            | PaletteEffect::PreviewRow { .. }
            | PaletteEffect::AbandonPreview
            | PaletteEffect::SubmitAsk { .. }
            | PaletteEffect::SymbolSearchChanged(_)
            | PaletteEffect::Rebind(_)
            | PaletteEffect::TogglePin { .. } => None,
        }
    }

    fn run_plan(
        &mut self,
        windows: &mut Windows,
        host: &mut Host,
        (steps, label): (&[CheckedStep], &str),
        plan: &mut PalettePlan<'_, '_>,
    ) -> Result<PlanRan, PlanError> {
        let chart = self.chart(windows).map_err(|_none| PlanError::NoChart)?;
        let runnable = recheck(host, plan.app, chart, steps)?;
        if runnable.is_empty() {
            return Err(PlanError::NothingToRun);
        }
        // Taking a preview back fails only with `NotTakenBack`.
        self.abandon(windows, host).map_err(|error| match error {
            PaletteAddError::NotTakenBack(abandon) => PlanError::Preview(Box::new(abandon)),
            PaletteAddError::NoChart
            | PaletteAddError::NotContained(_)
            | PaletteAddError::Add(_) => PlanError::NoChart,
        })?;
        host.graph_mut().begin_group_with_label(label);
        let mut made = Vec::new();
        for (title, step) in runnable {
            if let Err(cause) = run_step(windows, host, chart, &step, plan) {
                return Err(abandon_plan(windows, host, title, cause, made));
            }
            made.push(title);
        }
        host.graph_mut().end_group();
        Ok(PlanRan {
            steps: made,
            label: label.to_owned(),
        })
    }
}

/// The steps of `steps` that will run, each with the title the user saw, checked again
/// against the host as it is now. The step is the one the check gives, with its defaults
/// filled in.
fn recheck(
    host: &Host,
    app: &Commands,
    chart: ChartId,
    steps: &[CheckedStep],
) -> Result<Vec<(String, PlanStep)>, PlanError> {
    let will_run: Vec<&CheckedStep> = steps.iter().filter(|step| step.will_run()).collect();
    let proposed: Vec<PlanStep> = will_run.iter().map(|step| step.step.clone()).collect();
    let sources = PlanSources::gather(host, app, Some(chart));
    let checked = check_plan(&proposed, &sources.environment());
    let mut runnable = Vec::new();
    for (seen, now) in will_run.into_iter().zip(checked.steps) {
        match now.status {
            StepStatus::Allowed => runnable.push((seen.title.clone(), now.step)),
            StepStatus::Rejected(rejection) => {
                return Err(PlanError::Refused {
                    step: seen.title.clone(),
                    rejection,
                });
            }
        }
    }
    Ok(runnable)
}

/// Makes one checked step inside the plan's group.
fn run_step(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
    step: &PlanStep,
    plan: &mut PalettePlan<'_, '_>,
) -> Result<(), StepError> {
    match step {
        PlanStep::Command { command, arguments } => {
            (plan.run_app_command)(windows, host, command, arguments.as_ref())
                .map_err(StepError::App)
        }
        PlanStep::Add {
            plugin,
            inputs,
            place,
        } => {
            let defaults = host.saved_defaults(plugin);
            let add = to_chart(&plan.add, chart, (plugin, inputs, *place), &defaults);
            windows
                .add_to_chart(host, &add)
                .map(|_added| ())
                .map_err(|error| StepError::Add(Box::new(error)))
        }
        PlanStep::Set { node, field, value } => set_input(host, *node, field, value),
        PlanStep::PluginCommand {
            plugin,
            command,
            arguments,
        } => {
            let invocation = Invocation {
                command: command.clone(),
                point: None,
                arguments: arguments.clone(),
            };
            run_toggle_step(host, chart, plugin, &invocation)
        }
    }
}

/// Runs a plugin's toggle on each of its nodes on `chart`, including a node an earlier step's
/// Add made.
fn run_toggle_step(
    host: &mut Host,
    chart: ChartId,
    plugin: &str,
    invocation: &Invocation,
) -> Result<(), StepError> {
    let graph = host.graph();
    let nodes: Vec<NodeId> = graph
        .owned_by(Owner::Chart(chart))
        .into_iter()
        .filter(|&node| {
            graph
                .description(node)
                .is_some_and(|description| description.kind == plugin)
        })
        .collect();
    if nodes.is_empty() {
        return Err(StepError::NotOnChart);
    }
    host.run_toggle_step(plugin, invocation, &nodes)
        .map_err(StepError::Invoke)
}

/// Sets `field` of `node`'s own layer to `value`, as the node's settings form does.
fn set_input(host: &mut Host, node: u64, field: &str, value: &Setting) -> Result<(), StepError> {
    // The checks found the node on the chart, so its id fits.
    let node = NodeId::from_index(usize::try_from(node).unwrap_or(usize::MAX));
    let Some(description) = host.graph().description(node) else {
        return Err(StepError::Set(Box::new(StackError::NoSuchSubject(
            Subject::Node(node),
        ))));
    };
    let target = LayerTarget {
        plugin: description.kind.clone(),
        scope: TargetScope::Node(node),
        variant: Variant::All,
    };
    host.set_layer_value(&target, field, Some(value.clone()))
        .map_err(|error| StepError::Set(Box::new(error)))
}

/// Takes back the plan's group after `failed` failed with `cause`, and lays the windows out
/// again as an undo does.
fn abandon_plan(
    windows: &mut Windows,
    host: &mut Host,
    failed: String,
    cause: StepError,
    made: Vec<String>,
) -> PlanError {
    let walked = match host.with_factory(|graph, factory| graph.abandon_group(factory)) {
        Ok(walked) => walked,
        Err(abandon) => {
            // A take-back that diverged made some app edits, and a toggle among them runs again
            // as in an undo.
            let abandon = match abandon {
                AbandonError::Undo(error) => {
                    AbandonError::Undo(host.rerun_failed_walk_toggles(error, InvokedBy::App))
                }
                AbandonError::Untracked => AbandonError::Untracked,
            };
            return PlanError::Partway {
                step: failed,
                cause,
                abandon: Box::new(abandon),
                made,
            };
        }
    };
    let app_edits = if let Walked::Step { app_edits, .. } = walked {
        // The toggles the plan ran are taken back by running them again, as an undo does.
        let app_edits = host.rerun_toggles(app_edits, InvokedBy::App);
        // A chart that comes back after a step closed it shows its rows from the start.
        windows.walked(host, &app_edits, |_, _, _| ChartView::new())
    } else {
        Vec::new()
    };
    PlanError::Failed {
        step: failed,
        cause,
        app_edits,
    }
}

#[cfg(test)]
mod tests;
