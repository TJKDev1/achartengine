//! Loading a chart's source in another timeframe, which names the chart by it too, as one undo
//! group (ADR 0064).

use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_core::{ChartId, ChartState, NodeId};
use achart_host::LayerValues;

use super::{EntryError, OpenedEntry, Place, StackError, Subject, YourDefaults, own_target};
use crate::host::Host;

/// What came of setting a chart's timeframe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimeframeSet {
    /// The chart shows that timeframe already, so nothing changed.
    Unchanged,
    /// The chart's source loads the timeframe now, and the chart is named by it.
    Loaded {
        /// The chart's timeframe before.
        old: String,
        /// The source that loads it: the one the chart had, or a copy of it if another chart
        /// draws that one too.
        opened: OpenedEntry,
    },
    /// The chart has no source, or one whose settings don't say which of them picks the
    /// timeframe. Nothing changed: what the chart should load is for the app to say.
    LeftToApp,
    /// The chart's source doesn't come in that timeframe. Nothing changed.
    NotOffered,
}

impl Host {
    /// Loads `source`, the source of `chart`, in `timeframe`, and names the chart by it, in one
    /// undo group. The setting that picks the timeframe goes into the source's own layer, beside
    /// the values that layer has. If another chart owns or draws the source, `chart` gets a copy
    /// of it, as for [`open_entry`](Self::open_entry).
    ///
    /// # Errors
    ///
    /// [`EntryError::Stack`] and [`EntryError::NotTakenBack`] as for
    /// [`open_entry`](Self::open_entry).
    pub(crate) fn load_timeframe(
        &mut self,
        chart: ChartId,
        source: Option<NodeId>,
        timeframe: &str,
    ) -> Result<TimeframeSet, EntryError> {
        let before = self.chart_state(chart)?;
        let named = before.timeframe == timeframe;
        let timed = source.and_then(|source| Some((source, self.timed_schema(source)?)));
        let Some((source, (schema, field))) = timed else {
            return Ok(if named {
                TimeframeSet::Unchanged
            } else {
                TimeframeSet::LeftToApp
            });
        };
        if !schema.timeframes().any(|offered| offered == timeframe) {
            return Ok(TimeframeSet::NotOffered);
        }
        let subject = Subject::Node(source);
        let loaded = self.graph.description(source);
        let loaded = loaded.ok_or(StackError::NoSuchSubject(subject))?;
        let value = Setting::from(timeframe);
        let loads = Settings::decode(&loaded.settings)
            .is_ok_and(|settings| settings.get(&field.name) == Some(&value));
        if named && loads {
            return Ok(TimeframeSet::Unchanged);
        }
        let plugin = loaded.kind.clone();
        let own = own_target(plugin.clone(), subject);
        let values = match self.layer_values(schema, &own) {
            None => Settings::new(),
            Some(LayerValues::Applied(values)) => values,
            Some(LayerValues::Newer(_) | LayerValues::Unreadable) => {
                return Err(StackError::Unwritable(own).into());
            }
        };
        let values = values.with(field.name.as_str(), value);
        let place = Place {
            plugin: &plugin,
            chart,
            source: Some(source),
            linked: &[],
            // The workspace has a node of the plugin, so it took its copy already.
            your_defaults: YourDefaults::none(),
            pane: None,
        };
        let old = before.timeframe.clone();
        let after = ChartState {
            timeframe: timeframe.to_owned(),
            ..before.clone()
        };
        let opened = self.load(&place, values, vec![(chart, before, after)])?;
        Ok(TimeframeSet::Loaded { old, opened })
    }
}
