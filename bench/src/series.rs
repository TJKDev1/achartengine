//! The native candle and line series, alone, through the [`Series`] trait the host calls them
//! by (ADR 0065, ADR 0070): Bind, fitting the axis to what Bind declared, and Draw.
//!
//! Bind runs when a series is added or its settings change, and doesn't read any rows. The
//! host fits the axis to the rows in view on every frame, before it draws any series, and Draw
//! turns the rows in view into commands and hit shapes.

use achart_core::Dataset;
use achart_core::settings::Settings;
use achart_market_series::Candles;
use achart_series::{Line, Series};
use achart_view::{AxisFit, AxisScale, Frame as SeriesFrame, SeriesFit, Viewport};

use crate::Error;
use crate::chart::{SeriesSettings, price_frame};
use crate::standard::{Build, StandardGraph};

/// A series of the standard chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The candles of the bars.
    Candles,
    /// The line of the SMA.
    Line,
}

impl Kind {
    /// The kind's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Candles => "candles",
            Self::Line => "line",
        }
    }
}

/// What a scenario does with the series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Binds the series: what it reads, fits and shows in the legend.
    Bind,
    /// Fits the price axis to the series' rows in view.
    Fit,
    /// Draws the series.
    Draw,
}

impl Stage {
    /// The stage's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bind => "bind",
            Self::Fit => "fit",
            Self::Draw => "draw",
        }
    }
}

/// One series of the native standard chart, every bar in view.
#[derive(Debug)]
pub struct SeriesScenario {
    chart: StandardGraph,
    /// Every bar in view.
    viewport: Viewport,
    frame: SeriesFrame,
    kind: Kind,
    stage: Stage,
    settings: Settings,
    /// What the series' Bind declared its axis fits.
    fit: AxisFit,
}

impl SeriesScenario {
    /// The series `kind` of the standard chart of `rows` bars.
    ///
    /// # Errors
    ///
    /// If the chart can't be built, scaled or bound.
    pub fn new(kind: Kind, stage: Stage, rows: usize) -> Result<Self, Error> {
        let chart = StandardGraph::new(Build::Native, rows)?;
        let bars = chart.bars()?;
        let frame = price_frame(bars, PLOT_WIDTH, PRICE_HEIGHT)?;
        let viewport = every_bar(bars)?;
        let series_settings = SeriesSettings::new();
        let settings = match kind {
            Kind::Candles => series_settings.candles,
            Kind::Line => series_settings.sma,
        };
        let fit = series(kind)
            .bind(&settings)
            .map_err(|error| Error::context("bind", error))?
            .fit;
        Ok(Self {
            chart,
            viewport,
            frame,
            kind,
            stage,
            settings,
            fit,
        })
    }

    /// Binds, fits or draws the series. Returns how many inputs it bound, values it fitted, or
    /// commands and shapes it drew.
    ///
    /// # Errors
    ///
    /// If the series can't read its settings or columns.
    pub fn run(&self) -> Result<usize, Error> {
        let dataset = match self.kind {
            Kind::Candles => self.chart.bars()?,
            Kind::Line => self.chart.output(self.chart.sma)?,
        };
        let series = series(self.kind);
        let failed = |error| Error::context(self.kind.name(), error);
        match self.stage {
            Stage::Bind => Ok(series.bind(&self.settings).map_err(failed)?.inputs.len()),
            Stage::Fit => {
                let inputs = [Some(dataset)];
                let fit = SeriesFit {
                    fit: &self.fit,
                    inputs: &inputs,
                };
                Ok(usize::from(
                    fit.extent(&self.viewport, AxisScale::Linear).is_some(),
                ))
            }
            Stage::Draw => {
                let drawn = series
                    .draw(&self.settings, &[dataset], &self.frame)
                    .map_err(failed)?;
                Ok(drawn.commands.len() + drawn.shapes.len())
            }
        }
    }
}

/// The native series of `kind`.
fn series(kind: Kind) -> &'static dyn Series {
    match kind {
        Kind::Candles => &Candles,
        Kind::Line => &Line,
    }
}

/// The width of the plot a series draws on alone, in pixels (ADR 0070).
pub const PLOT_WIDTH: f64 = 2_000.0;
/// The height of the price pane, three quarters of a plot 1,000 pixels high.
pub const PRICE_HEIGHT: f64 = 750.0;

/// A viewport that shows every bar of `bars`.
///
/// # Errors
///
/// If the bars have no time key or fewer than two rows.
pub fn every_bar(bars: &Dataset) -> Result<Viewport, Error> {
    let times =
        achart_series::rows::time_key(bars).map_err(|error| Error::context("bars", error))?;
    let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
        return Err(Error::new("no bars"));
    };
    Viewport::new(first, last).map_err(|error| Error::context("viewport", error))
}
