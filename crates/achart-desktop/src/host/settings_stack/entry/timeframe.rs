//! Loading a chart's source in another timeframe, which names the chart by it too, as one undo
//! group (ADR 0064).

use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_core::{ChartId, ChartState, NodeId, Owner};

use super::{EntryError, OpenedEntry, Pending, Subject, own_target};
use crate::host::Host;

/// What came of setting a chart's timeframe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimeframeOutcome {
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
    /// timeframe, or one that doesn't read that setting as its others are now. Nothing changed:
    /// what the chart should load is for the app to say.
    LeftToApp,
    /// The chart's source doesn't offer that timeframe. Nothing changed.
    NotOffered,
}

impl Host {
    /// Loads `source`, the source of `chart`, in `timeframe`, and names the chart by it, in one
    /// undo group labelled "Timeframe changed". Of the source's own settings only the one that
    /// picks the timeframe changes. If another chart owns or draws the source, `chart` gets a copy
    /// of it and owns the copy, as for [`open_entry`](Self::open_entry). A source that nothing owns
    /// and no other chart draws stays without an owner, since its other settings are the same.
    ///
    /// # Errors
    ///
    /// [`EntryError::Stack`] and [`EntryError::NotTakenBack`] as for
    /// [`open_entry`](Self::open_entry). Of the source's symbol and timeframe layers, only one that
    /// sets the timeframe refuses it.
    pub(crate) fn load_timeframe(
        &mut self,
        chart: ChartId,
        source: Option<NodeId>,
        timeframe: &str,
    ) -> Result<TimeframeOutcome, EntryError> {
        let state = self.chart_state(chart)?;
        let named = state.timeframe == timeframe;
        let marked = source.and_then(|source| Some((source, self.timed_schema(source)?)));
        let Some((source, (schema, field))) = marked else {
            return Ok(if named {
                TimeframeOutcome::Unchanged
            } else {
                TimeframeOutcome::LeftToApp
            });
        };
        if !schema.timeframes().any(|offered| offered == timeframe) {
            return Ok(TimeframeOutcome::NotOffered);
        }
        let field = field.name.clone();
        let value = Setting::from(timeframe);
        if named && self.runs_with(source, &field, &value) {
            return Ok(TimeframeOutcome::Unchanged);
        }
        let old = state.timeframe.clone();
        // A symbol or timeframe layer of the source that sets the timeframe refuses it here, before
        // any edit.
        let mut pending = Pending::default();
        let after = ChartState {
            timeframe: timeframe.to_owned(),
            ..state
        };
        pending.charts.insert(chart, after);
        let picked = Settings::new().with(field.as_str(), value.clone());
        let stays_free =
            self.graph.owner(source).is_none() && !self.is_drawn_elsewhere(source, &[chart]);
        let owner = (!stays_free).then_some(Owner::Chart(chart));
        self.layer_in_place(source, owner, &picked, &mut pending)?;
        let opened = self.labelled("Timeframe changed", |host| {
            let (node, mut dropped) = if stays_free {
                (source, Vec::new())
            } else {
                host.source_apart(source, chart, &[chart])?
            };
            let subject = Subject::Node(node);
            let (plugin, _) = host.subject_of(subject, &Pending::default())?;
            let own = own_target(plugin, subject);
            host.set_layer_value(&own, &field, Some(value))?;
            host.set_chart_timeframe(chart, timeframe.to_owned())?;
            dropped.extend(host.graph.take_dropped());
            Ok(OpenedEntry { node, dropped })
        })?;
        Ok(TimeframeOutcome::Loaded { old, opened })
    }

    /// Whether `source` runs with `value` for `field`.
    fn runs_with(&self, source: NodeId, field: &str, value: &Setting) -> bool {
        self.graph
            .description(source)
            .and_then(|running| Settings::decode(&running.settings).ok())
            .is_some_and(|settings| settings.get(field) == Some(value))
    }
}
