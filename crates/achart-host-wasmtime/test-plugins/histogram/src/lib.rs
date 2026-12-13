//! A series plugin for `achart-host-wasmtime`'s tests: `achart-series`' [`Histogram`], built
//! with `series_plugin!` (ADR 0065).
//!
//! It binds and draws as the native histogram does, so a test can check the plugin against it
//! to the bit. With the setting `call_host` set to true, Bind instead tries a host call and
//! fails with the host's answer in the error, so a test can see the host refuse it.

use achart_sdk::Settings;
use achart_sdk::core::Dataset;
use achart_sdk::host::storage;
use achart_sdk::series::{Bound, Drawn, Histogram, Series, SeriesError};
use achart_sdk::settings_schema::SettingsSchema;
use achart_sdk::view::Frame;

/// [`Histogram`], with a host call on request.
struct TestHistogram;

impl Series for TestHistogram {
    fn settings(&self) -> SettingsSchema {
        Histogram::SETTINGS
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        if settings.bool("call_host") == Ok(true) {
            // A series' errors carry no message of their own, so the host's answer rides in
            // the name of a column.
            let answer = match storage::get("key") {
                Ok(_token) => "the host took the call".into(),
                Err(error) => format!("the host refused: {error}"),
            };
            return Err(SeriesError::MissingColumn(answer));
        }
        Histogram.bind(settings)
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        Histogram.draw(settings, inputs, frame)
    }
}

achart_sdk::series_plugin!(
    TestHistogram,
    id = "test.histogram",
    settings = Histogram::SETTINGS
);

#[cfg(test)]
mod tests;
