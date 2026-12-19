//! An Inspect query on the standard chart: the inspect draw and the hit test of
//! [`ChartView::inspect`](achart_chart::ChartView::inspect) (ADR 0093), as the desktop runs one on
//! a right-click.
//!
//! The host draws the chart before the user inspects it, so setup draws it once with the frontend's
//! text measurer, as the desktop does, and the series have their last lists. The query draws the
//! chart again recording its parts, reusing those lists, and walks the list from the top for the
//! command under the point. A normal frame with Inspect off is the frame benchmarks of
//! [`frame`](crate::frame): its cost is what they time and count.

use achart_chart::Inspected;
use achart_draw::Point;
use achart_draw::theme::{Mode, Theme};
use achart_frontend_wgpu::TextMeasurer;

use crate::Error;
use crate::chart::StandardChart;
use crate::frame::Shown;
use crate::standard::Build;

/// An Inspect query on the standard chart.
#[derive(Debug)]
pub struct InspectQuery {
    standard: StandardChart,
    shown: Shown,
    theme: Theme,
    measurer: TextMeasurer,
    point: Point,
}

impl InspectQuery {
    /// The standard chart of `rows` bars in the native build, every bar in view, drawn once,
    /// with the point to inspect in the middle of the chart. No mark covers it, so the hit test
    /// walks every command of the list down to the background: the slowest query there is.
    ///
    /// # Errors
    ///
    /// If the chart can't be built or drawn, the font doesn't load, or nothing drew the point.
    pub fn new(rows: usize) -> Result<Self, Error> {
        let standard = StandardChart::new(Build::Native, rows, 1)?;
        let shown = Shown::whole(&standard)?;
        let measurer = TextMeasurer::new().map_err(|error| Error::context("measurer", error))?;
        let point = shown.middle();
        let mut query = Self {
            standard,
            shown,
            theme: Theme::new(Mode::Dark),
            measurer,
            point,
        };
        query.standard.before_frame();
        query
            .shown
            .draw_measured(&mut query.standard, (&query.theme, &query.measurer))?;
        query.run()?;
        Ok(query)
    }

    /// Inspects the point: draws the chart again recording its parts, and finds the command on
    /// top there.
    ///
    /// # Errors
    ///
    /// If the chart can't be drawn, or nothing drew the point.
    pub fn run(&mut self) -> Result<Inspected, Error> {
        self.shown
            .inspect(
                &mut self.standard,
                self.point,
                (&self.theme, &self.measurer),
            )?
            .ok_or_else(|| Error::new("nothing drew the inspected point"))
    }
}

#[cfg(test)]
mod tests;
