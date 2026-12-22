//! The grid behind a chart's series: a line at each axis tick (#826).

use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, DashToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Stroke};
use achart_view::{Span, Tick};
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

/// Everything the grid's command depends on: the plot's pixels, and where the lines are in them.
#[derive(Clone, Debug, PartialEq)]
struct GridInputs {
    plot_x: Span,
    plot_y: Span,
    /// The x of each line down the plot.
    down: Vec<f64>,
    /// The y of each line across it.
    across: Vec<f64>,
}

impl GridInputs {
    fn command(&self) -> Option<Command> {
        let mut segments = Vec::with_capacity(self.down.len() + self.across.len());
        for &x in &self.down {
            segments.push([point(x, self.plot_y.min()), point(x, self.plot_y.max())]);
        }
        for &y in &self.across {
            segments.push([point(self.plot_x.min(), y), point(self.plot_x.max(), y)]);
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
        let mut inputs = GridInputs {
            plot_x: plot.x,
            plot_y: plot.y,
            down: Vec::new(),
            across: Vec::new(),
        };
        if self.grid_lines.vertical {
            for tick in time_ticks {
                inputs.down.push(plot.scale.pixel_of(tick.value));
            }
        }
        if self.grid_lines.horizontal {
            for axis in panes.iter().filter_map(first_labelled_axis) {
                for (tick, _) in &axis.ticks {
                    inputs.across.push(axis.scale.pixel_of(tick.value));
                }
            }
        }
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
