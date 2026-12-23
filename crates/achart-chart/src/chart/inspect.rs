//! Inspect: which part of a chart drew a point, with the command and its tokens (ADR 0093).
//!
//! A normal draw builds its list with no record of who emitted what. [`ChartView::inspect`]
//! draws the chart again with a [`DrawList`] that marks where each part's commands start, finds the
//! command on top at the point with [`achart_draw::inspect::topmost`], and names the part whose
//! commands hold it.

use achart_core::SeriesId;
use achart_core::settings::{Setting, Settings};
use achart_draw::inspect::{Probe, tokens, topmost};
use achart_draw::text::Measure;
use achart_draw::theme::{Theme, Token};
use achart_draw::{Command, Dash, Paint, Point};
use achart_view::{Area, Chart, PaneId};
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{ChartView, LabelMeasure};
use crate::ChartError;
use crate::series::SeriesInstances;
use achart_core::{ChartId, Graph};

/// How many pixels beyond a line's edge still count as the line when inspecting. Smaller than
/// the 4 pixels a series' row is hit within, so a line drawn over a candle doesn't take the
/// candle's pixels next to it.
const INSPECT_TOLERANCE: f32 = 2.0;

/// A part of a chart's draw list (ADR 0093).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The fill behind the whole chart.
    Background,
    /// The lines behind the series at the axes' ticks.
    Grid,
    /// A series' list, clipped to its pane.
    Series(SeriesId),
    /// The line at the main series' last value.
    LastPriceLine(SeriesId),
    /// The value labels of a pane's axes.
    ValueLabels(PaneId),
    /// The tag on the value axis with a series' last value.
    ValueTag(SeriesId),
    /// The lines between panes.
    PaneDividers,
    /// The time labels under the plot.
    TimeLabels,
    /// A series' line of its pane's legend.
    Legend(SeriesId),
}

impl Part {
    /// The series whose list or value the part draws, or `None` for a part of the whole chart.
    #[must_use]
    pub const fn series(self) -> Option<SeriesId> {
        match self {
            Self::Series(series)
            | Self::LastPriceLine(series)
            | Self::ValueTag(series)
            | Self::Legend(series) => Some(series),
            Self::Background
            | Self::Grid
            | Self::ValueLabels(_)
            | Self::PaneDividers
            | Self::TimeLabels => None,
        }
    }
}

/// What drew a point of a chart, from [`ChartView::inspect`].
#[derive(Clone, Debug, PartialEq)]
pub struct Inspected {
    /// The part of the chart.
    pub part: Part,
    /// The command on top at the point, inside the part's clip for a series.
    pub command: Command,
    /// The theme tokens the command draws with, its colour first
    /// ([`achart_draw::inspect::tokens`]).
    pub tokens: Vec<Token>,
}

impl ChartView {
    /// What drew `point` of `chart` drawn in `area` as
    /// [`draw_in_measured`](Self::draw_in_measured) draws it with `theme` and `measure`: the
    /// part, the command on top there and its tokens. `None` if no command covers the point,
    /// such as outside `area`.
    ///
    /// It draws the chart again, recording where each part's commands start, which a normal
    /// draw doesn't, and leaving out the crosshair, which follows the pointer to every point
    /// inspected (ADR 0093). The series aren't run again while their frames, rows and settings
    /// stay the same, and the view's caches move on as after any draw.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn inspect(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        chart: (ChartId, &Chart),
        (area, point): (Area, Point),
        (theme, measure): (&Theme, &dyn Measure),
    ) -> Result<Option<Inspected>, ChartError> {
        let kept = RefCell::default();
        let labels = LabelMeasure {
            theme,
            measure,
            kept: &kept,
        };
        let mut out = DrawList::inspecting();
        self.draw_frame(
            (graph, series),
            chart,
            (area, Some(labels)),
            (None, &mut out),
        )?;
        let probe = Probe {
            theme,
            measure,
            tolerance: INSPECT_TOLERANCE,
        };
        let Some(found) = topmost(&out.commands, point, &probe) else {
            return Ok(None);
        };
        Ok(out.part_at(found.index).map(|part| Inspected {
            part,
            tokens: tokens(found.command),
            command: found.command.clone(),
        }))
    }
}

/// The names of the settings in `settings` whose value reads as the colour or the dashes of
/// `command`, in name order: a colour setting that reads as its [`Paint`] with
/// [`Paint::from_setting`], or a line style that reads as its [`Dash`] with
/// [`Dash::from_setting`] (ADR 0093).
///
/// A series that turns a setting into a paint some other way, such as at half its alpha, has
/// none, and two settings that hold the same value both match. A solid line names no line
/// style, since most strokes are solid whatever any style setting says.
#[must_use]
pub fn naming_settings(command: &Command, settings: &Settings) -> Vec<String> {
    let (paint, dash) = style_of(command);
    let dash = dash.filter(|dash| *dash != Dash::SOLID);
    settings
        .iter()
        .filter(|(_, value)| {
            let Setting::Str(value) = value else {
                return false;
            };
            let reads_as_paint = paint.is_some() && Paint::from_setting(value) == paint;
            let reads_as_dash = dash.is_some() && Dash::from_setting(value) == dash;
            reads_as_paint || reads_as_dash
        })
        .map(|(name, _)| String::from(name))
        .collect()
}

/// The paint and dashes `command` draws with. A clip has neither.
fn style_of(command: &Command) -> (Option<Paint>, Option<Dash>) {
    match command {
        Command::FillRects { color, .. }
        | Command::FillTriangles { color, .. }
        | Command::Text { color, .. }
        | Command::Shadow { color, .. } => (Some(*color), None),
        Command::Segments { stroke, .. }
        | Command::Polyline { stroke, .. }
        | Command::StrokeRects { stroke, .. } => (Some(stroke.color), Some(stroke.dash)),
        Command::Clip { .. } => (None, None),
    }
}

/// A chart's draw list as it is built, and where each part's commands start on an inspect
/// draw.
pub(super) struct DrawList {
    pub(super) commands: Vec<Command>,
    /// The index of each part's first command, in the order the parts were drawn, or `None` on
    /// a normal draw, which records nothing.
    pub(super) marks: Option<Vec<(usize, Part)>>,
}

impl DrawList {
    /// A list for a normal draw, which records no parts.
    pub(super) const fn drawing() -> Self {
        Self {
            commands: Vec::new(),
            marks: None,
        }
    }

    /// Whether the list records parts: whether this is an inspect draw.
    pub(super) const fn records_parts(&self) -> bool {
        self.marks.is_some()
    }

    /// A list for an inspect draw, which records parts.
    const fn inspecting() -> Self {
        Self {
            commands: Vec::new(),
            marks: Some(Vec::new()),
        }
    }

    /// Notes that the commands added from now on are `part`'s, if the list records parts.
    pub(super) fn mark(&mut self, part: Part) {
        if let Some(marks) = &mut self.marks {
            marks.push((self.commands.len(), part));
        }
    }

    /// The part whose commands hold the command at `index`: the last one marked at or before
    /// it. A part that added nothing is followed by one marked at the same index, which wins.
    fn part_at(&self, index: usize) -> Option<Part> {
        let marks = self.marks.as_ref()?;
        marks
            .iter()
            .rev()
            .find(|(start, _)| *start <= index)
            .map(|(_, part)| *part)
    }
}

#[cfg(test)]
mod tests;
