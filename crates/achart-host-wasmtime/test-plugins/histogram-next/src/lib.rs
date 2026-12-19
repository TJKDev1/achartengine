//! The next build of the histogram test plugin, for the desktop host's reload tests: the same
//! id, role and settings, and a Draw that makes its bars half as wide as `bar_fraction` asks.
//!
//! A test that reloads the histogram with it sees the bars `achart-series`' [`Histogram`] draws
//! with half the bar width.

use achart_sdk::Settings;
use achart_sdk::core::Dataset;
use achart_sdk::series::{Bound, Drawn, Histogram, Series, SeriesError};
use achart_sdk::settings_schema::SettingsSchema;
use achart_sdk::view::Frame;

/// [`Histogram`] with bars half as wide.
struct HalfHistogram;

impl Series for HalfHistogram {
    fn settings(&self) -> SettingsSchema {
        Histogram::SETTINGS
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        Histogram.bind(settings)
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        let fraction = settings.f64("bar_fraction")?;
        let half = settings.clone().with("bar_fraction", fraction / 2.0);
        Histogram.draw(&half, inputs, frame)
    }
}

achart_sdk::series_plugin!(
    HalfHistogram,
    id = "test.histogram",
    settings = Histogram::SETTINGS
);

#[cfg(test)]
mod tests;
