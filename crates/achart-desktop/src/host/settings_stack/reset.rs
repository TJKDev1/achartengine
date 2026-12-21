//! Resetting a chart: removing every settings value that applies to one chart, in the
//! workspace's layers and in your defaults, as one undo step (ADR 0062, #617).
//!
//! The values a chart reset removes are the chart's own layers, the own layers of each node and
//! series the chart owns, all with every variant, and the rules for the chart's symbol, its
//! timeframe or both in the scopes above it: the workspace's copy of your defaults, the
//! workspace and the chart's window. Those rules also reach the other charts with that symbol
//! or timeframe, which [`ChartReset::other_charts`] lists.
//!
//! Your defaults' rules for a symbol or a timeframe also live in the preferences file, and the
//! reset takes them out of it in the same step, as [`Host::set_your_defaults`] edits it: an app
//! edit in the group holds what changed, so [`Host::undo_with_preferences`] puts it back.

use std::collections::BTreeSet;

use achart_core::{ChartId, ChartState, LayerScope};

use super::defaults::{DefaultsError, record};
use super::{LayerTarget, Pending, StackError, Subject, TargetScope, Variant, own_target};
use crate::host::Host;
use crate::settings::Preferences;
use crate::windows::edit::next;
use achart_workspace::share::DefaultsVariant;

/// The undo step's label.
const LABEL: &str = "Reset chart";

/// What resetting a chart removes, for the app's preview and its toast.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChartReset {
    /// Each layer it removes, in the order of their keys. A node's or series' own layer that
    /// the graph doesn't hold yet but its description gives is listed too.
    pub layers: Vec<LayerTarget>,
    /// The other charts that the removed rules for a symbol or a timeframe also reach, which
    /// the reset may change too.
    pub other_charts: Vec<ChartId>,
}

impl ChartReset {
    /// Whether the reset removes nothing, so the app can disable it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

impl Host {
    /// What [`reset_chart`](Self::reset_chart) would remove for `chart`, without removing it.
    ///
    /// # Errors
    ///
    /// [`StackError::Chart`] if the graph has no such chart.
    pub fn chart_reset(&self, chart: ChartId) -> Result<ChartReset, StackError> {
        let resetting = Resetting {
            chart,
            state: self.chart_state(chart)?,
            owned: self.owned_by_chart(chart),
        };
        let mut layers: Vec<LayerTarget> = self
            .graph
            .layers()
            .filter_map(|(key, layer)| resetting.removes(key, layer.scope))
            .collect();
        layers.extend(self.unheld_own_layers(&resetting.owned));
        layers.sort_by_key(LayerTarget::key);
        let other_charts = self.also_reached(&layers, chart);
        Ok(ChartReset {
            layers,
            other_charts,
        })
    }

    /// Removes every settings value that applies to `chart`, as [`chart_reset`](Self::chart_reset)
    /// lists them, and replaces every node and sets every series whose settings that changes, on
    /// this chart and any other, in one undo step labelled "Reset chart". Returns what it
    /// removed.
    ///
    /// The step's changes to the preferences file are made and taken back as those of
    /// [`set_your_defaults`](Self::set_your_defaults), so undo it with
    /// [`undo_with_preferences`](Self::undo_with_preferences). A reset that removes nothing
    /// leaves no step.
    ///
    /// # Errors
    ///
    /// [`DefaultsError::Stack`] if there is no such chart or a node doesn't build with its new
    /// settings, and [`DefaultsError::Preferences`] if the host holds no preferences or the file
    /// can't be written. The host then makes no edit, except with
    /// [`DefaultsError::NotTakenBack`].
    pub fn reset_chart(&mut self, chart: ChartId) -> Result<ChartReset, DefaultsError> {
        let reset = self.chart_reset(chart).map_err(DefaultsError::Stack)?;
        let state = self.chart_state(chart).map_err(DefaultsError::Stack)?;
        self.with_preferences(DefaultsError::Preferences, |host, preferences| {
            host.make_reset(preferences, &reset, rules_for_chart(&state))
        })?;
        Ok(reset)
    }

    /// Removes `reset`'s layers from the graph and the rules `file` picks from your defaults in
    /// the preferences file, in one undo group, with the replaces and series edits that causes.
    fn make_reset(
        &mut self,
        preferences: &mut Preferences,
        reset: &ChartReset,
        file: impl Fn(&DefaultsVariant) -> bool,
    ) -> Result<(), DefaultsError> {
        let mut pending = Pending::default();
        let mut subjects = Vec::new();
        for target in &reset.layers {
            pending.layers.insert(target.key(), None);
            subjects.extend(self.reached(target));
        }
        subjects.sort_unstable();
        subjects.dedup();
        let plan = self.plan(pending, subjects).map_err(DefaultsError::Stack)?;
        self.graph.begin_group_with_label(LABEL);
        let made = self
            .apply_grouped(plan, |graph| {
                for target in &reset.layers {
                    // An own layer that only a description gives isn't in the graph.
                    drop(graph.remove_layer(&target.key()));
                }
                Ok(())
            })
            .map_err(DefaultsError::Stack)
            .and_then(|()| self.remove_from_your_defaults(preferences, file))
            .map_err(|error| self.abandon_defaults(error));
        self.graph.end_group();
        made
    }

    /// Takes the rules `file` picks out of your defaults in the preferences file, of each loaded
    /// plugin, and records what changed in the graph's open group. Does nothing if the file
    /// held no such rule when last read, so a reset works while the file can't be read.
    fn remove_from_your_defaults(
        &mut self,
        preferences: &mut Preferences,
        file: impl Fn(&DefaultsVariant) -> bool,
    ) -> Result<(), DefaultsError> {
        if !preferences.has_rules(&file) {
            return Ok(());
        }
        let host: &Self = self;
        let changes = preferences
            .remove_rules(file, |plugin| host.schema_of(plugin).ok())
            .map_err(DefaultsError::Preferences)?;
        record(&mut self.graph, &changes);
        Ok(())
    }

    /// The own layers of `owned` for every symbol and timeframe that the graph doesn't hold but
    /// their descriptions give, which hold the values they were added with.
    fn unheld_own_layers(&self, owned: &[Subject]) -> Vec<LayerTarget> {
        let pending = Pending::default();
        owned
            .iter()
            .filter_map(|&subject| {
                let (kind, _) = self.subject_of(subject, &pending).ok()?;
                let own = own_target(kind, subject);
                let unheld = self.graph.layer(&own.key()).is_none();
                (unheld && self.seed(&own).is_some()).then_some(own)
            })
            .collect()
    }

    /// The charts other than `chart` that the rules for a symbol or a timeframe among `layers`
    /// reach, in order.
    fn also_reached(&self, layers: &[LayerTarget], chart: ChartId) -> Vec<ChartId> {
        let mut charts = BTreeSet::new();
        for target in layers {
            let window = match target.scope {
                TargetScope::Defaults | TargetScope::Workspace => None,
                TargetScope::Window(window) => Some(window),
                // A chart's, a node's and a series' layers reach only this chart.
                TargetScope::Preset(..)
                | TargetScope::Chart(_)
                | TargetScope::Node(_)
                | TargetScope::Series(_) => continue,
            };
            charts.extend(
                self.graph
                    .charts()
                    .filter(|&(other, state)| {
                        other != chart
                            && window.is_none_or(|window| state.window == window)
                            && is_rule_for(&target.variant, state)
                    })
                    .map(|(other, _)| other),
            );
        }
        charts.into_iter().collect()
    }
}

/// The chart a reset is for: its id, what it shows and the nodes and series it owns.
struct Resetting {
    chart: ChartId,
    state: ChartState,
    owned: Vec<Subject>,
}

impl Resetting {
    /// The target of the graph's layer under `key`, scoped to `scope`, if the reset removes it.
    fn removes(&self, key: &[u8], scope: LayerScope) -> Option<LayerTarget> {
        let owns = |subject| self.owned.contains(&subject);
        match scope {
            LayerScope::Chart(chart) if chart == self.chart => {
                target_in(key, TargetScope::Chart(chart))
            }
            LayerScope::Node(node) if owns(Subject::Node(node)) => {
                target_in(key, TargetScope::Node(node)).or_else(|| {
                    let mut rest = key;
                    let plugin = std::str::from_utf8(next(&mut rest)?).ok()?;
                    let id = achart_host::PresetId::from_key(key, plugin, node)?;
                    Some(LayerTarget {
                        plugin: plugin.into(),
                        scope: TargetScope::Preset(node, Box::new(id)),
                        variant: Variant::All,
                    })
                })
            }
            LayerScope::Series(series) if owns(Subject::Series(series)) => {
                target_in(key, TargetScope::Series(series))
            }
            LayerScope::Workspace => target_in(key, TargetScope::Defaults)
                .or_else(|| target_in(key, TargetScope::Workspace))
                .filter(|target| is_rule_for(&target.variant, &self.state)),
            LayerScope::Window(window) if window == self.state.window => {
                target_in(key, TargetScope::Window(window))
                    .filter(|target| is_rule_for(&target.variant, &self.state))
            }
            LayerScope::Chart(_)
            | LayerScope::Node(_)
            | LayerScope::Series(_)
            | LayerScope::Window(_) => None,
        }
    }
}

/// Whether a reset of the chart showing `state` removes a rule of your defaults in the
/// preferences file: the rules for its symbol, its timeframe or both, in every plugin. The
/// workspace's copy of the same rules is in [`ChartReset::layers`].
fn rules_for_chart(state: &ChartState) -> impl Fn(&DefaultsVariant) -> bool + '_ {
    |variant| is_rule_for(&Variant::from(variant), state)
}

/// Whether `variant` is a rule for `state`'s symbol, its timeframe or both. A layer for every
/// symbol and timeframe isn't one.
fn is_rule_for(variant: &Variant, state: &ChartState) -> bool {
    match variant {
        Variant::All => false,
        Variant::Timeframe(timeframe) => *timeframe == state.timeframe,
        Variant::Symbol(symbol) => *symbol == state.symbol,
        Variant::Both { symbol, timeframe } => {
            *symbol == state.symbol && *timeframe == state.timeframe
        }
    }
}

/// The target of `scope` whose key is `key`, or `None` if `key` isn't the key of one, such as
/// one of another scope or one edited by hand.
pub(super) fn target_in(key: &[u8], scope: TargetScope) -> Option<LayerTarget> {
    let mut rest = key;
    let plugin = std::str::from_utf8(next(&mut rest)?).ok()?.to_owned();
    let variant = variant_after(key, &plugin, scope.clone())?;
    let target = LayerTarget {
        plugin,
        scope,
        variant,
    };
    (target.key() == key).then_some(target)
}

/// The variant that `key` names after its plugin and scope, if those are `plugin` and `scope`.
fn variant_after(key: &[u8], plugin: &str, scope: TargetScope) -> Option<Variant> {
    let all = LayerTarget {
        plugin: plugin.to_owned(),
        scope,
        variant: Variant::All,
    }
    .key();
    let mut rest = all
        .strip_suffix(b"3:all,")
        .and_then(|start| key.strip_prefix(start))?;
    let mut text = || {
        next(&mut rest)
            .and_then(|part| std::str::from_utf8(part).ok())
            .map(str::to_owned)
    };
    match text()?.as_str() {
        "all" => Some(Variant::All),
        "timeframe" => Some(Variant::Timeframe(text()?)),
        "symbol" => Some(Variant::Symbol(text()?)),
        "both" => Some(Variant::Both {
            symbol: text()?,
            timeframe: text()?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
