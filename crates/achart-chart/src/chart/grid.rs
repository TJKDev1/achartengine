//! The grid behind a chart's series: a line at each axis tick (#826).

use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, DashToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Stroke};
use achart_view::{Span, Tick, XScale, YScale};
use alloc::vec::Vec;

use super::{AxisTicks, ChartView, Plot, PreparedPane, point};

pub(super) const GRID_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Grid),
    width: Length::Token(LengthToken::ThinLineWidth),
    dash: Dash::Token(DashToken::Grid),
};

/// Which of its grid lines a chart draws. Both by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridLines {
    /// The lines across each pane, one at each value tick of the pane's first labelled axis.
    pub horizontal: bool,
    /// The lines down the plot through every pane, one at each time tick. A tick whose label is
    /// left out for lack of room still has its line.
    pub vertical: bool,
}

impl Default for GridLines {
    fn default() -> Self {
        Self {
            horizontal: true,
            vertical: true,
        }
    }
}

/// The grid of the last draw, kept so that a frame that moves only the crosshair doesn't build
/// it again.
#[derive(Clone, Debug)]
pub(super) struct KeptGrid {
    inputs: GridInputs,
    /// `None` when there are no lines to draw.
    command: Option<Command>,
}

/// Everything the grid's command depends on.
#[derive(Clone, Debug, PartialEq)]
struct GridInputs {
    lines: GridLines,
    plot_x: Span,
    plot_y: Span,
    time_scale: XScale,
    time_ticks: Vec<Timestamp>,
    /// For each pane with a labelled axis, the axis's scale, which holds the pane's pixels, and
    /// the values of its ticks.
    value_ticks: Vec<(YScale, Vec<f64>)>,
}

impl GridInputs {
    fn new(
        lines: GridLines,
        plot: &Plot,
        time_ticks: &[Tick<Timestamp>],
        panes: &[PreparedPane<'_>],
    ) -> Self {
        Self {
            lines,
            plot_x: plot.x,
            plot_y: plot.y,
            time_scale: plot.scale.clone(),
            time_ticks: time_ticks.iter().map(|tick| tick.value).collect(),
            value_ticks: panes
                .iter()
                .filter_map(first_labelled_axis)
                .map(|axis| {
                    let values = axis.ticks.iter().map(|(tick, _)| tick.value);
                    (axis.scale, values.collect())
                })
                .collect(),
        }
    }

    fn command(&self) -> Option<Command> {
        let mut segments = Vec::new();
        if self.lines.vertical {
            for &time in &self.time_ticks {
                let x = self.time_scale.pixel_of(time);
                segments.push([point(x, self.plot_y.min()), point(x, self.plot_y.max())]);
            }
        }
        if self.lines.horizontal {
            for (scale, values) in &self.value_ticks {
                for &value in values {
                    let y = scale.pixel_of(value);
                    segments.push([point(self.plot_x.min(), y), point(self.plot_x.max(), y)]);
                }
            }
        }
        (!segments.is_empty()).then_some(Command::Segments {
            stroke: GRID_STROKE,
            segments,
        })
    }
}

impl ChartView {
    /// Which grid lines the chart draws. Both by default.
    #[must_use]
    pub const fn grid_lines(&self) -> GridLines {
        self.grid_lines
    }

    /// Sets which grid lines the chart draws, and says whether that changed. The change alone
    /// makes no series draw again.
    pub fn set_grid_lines(&mut self, lines: GridLines) -> bool {
        let changed = self.grid_lines != lines;
        self.grid_lines = lines;
        changed
    }

    /// The grid of `plot`, from the last draw if nothing it depends on changed.
    pub(super) fn grid(
        &mut self,
        plot: &Plot,
        time_ticks: &[Tick<Timestamp>],
        panes: &[PreparedPane<'_>],
    ) -> Option<Command> {
        let inputs = GridInputs::new(self.grid_lines, plot, time_ticks, panes);
        if let Some(kept) = &self.kept_grid
            && kept.inputs == inputs
        {
            return kept.command.clone();
        }
        #[cfg(test)]
        {
            self.grids_built += 1;
        }
        let command = inputs.command();
        self.kept_grid = Some(KeptGrid {
            inputs,
            command: command.clone(),
        });
        command
    }
}

/// The axis of `pane` whose ticks get lines: the first one with labels. The lines of a second
/// axis would fall between them and read as ticks of the first.
fn first_labelled_axis<'p>(pane: &'p PreparedPane<'_>) -> Option<&'p AxisTicks> {
    pane.axis_ticks.iter().find(|axis| !axis.ticks.is_empty())
}
