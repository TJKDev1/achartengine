//! Python bindings of AChartEngine (DESIGN D11, T11): load bars from CSV, add simple moving
//! averages and export the chart as a PNG, with no window.
//!
//! ```python
//! import achart
//!
//! chart = achart.load_csv("bars.csv")
//! chart.add_sma(20)
//! chart.save_png("chart.png", 800, 450)
//! ```
//!
//! The Python module is a thin layer over [`Chart`], plain Rust that builds the chart as the
//! desktop and web hosts do: a graph with the CSV reader of `achart-sources`, the native SMA of
//! `achart-indicators`, and the native candle and line series drawn by `achart-chart`, rendered
//! by `achart-render-cpu`. On one machine, the same bars, SMAs, size, scale and mode give the
//! same PNG bytes.

mod chart;
mod kinds;

pub use chart::{Chart, ChartError};

use achart_draw::theme::Mode;
use achart_render_cpu::{RenderError, Size};
use pyo3::PyErr;
use pyo3::exceptions::{PyRuntimeError, PyValueError};

/// The `achart` Python module.
#[pyo3::pymodule]
mod achart {
    use std::path::PathBuf;

    use pyo3::prelude::*;
    use pyo3::types::PyBytes;

    use pyo3::exceptions::PyValueError;

    use super::{Chart, ChartError, py_error, size_and_mode};

    /// A chart of bars drawn as candles, with each SMA drawn over them as a line.
    #[pyclass(name = "Chart", unsendable)]
    struct PyChart {
        chart: Chart,
    }

    /// Reads bars from the CSV file at `path`.
    ///
    /// The header names the columns; `time` (or `date`), `open`, `high`, `low`, `close` and
    /// `volume` must be among them. A time is a UTC date such as `2024-01-02`, optionally with
    /// a time of day: `2024-01-02 09:30`. Rows must be in time order.
    ///
    /// Raises `OSError` if the file can't be read, and `ValueError` if it isn't UTF-8 text or
    /// isn't bars.
    #[pyfunction]
    fn load_csv(path: PathBuf) -> PyResult<PyChart> {
        let bytes = std::fs::read(path)?;
        let text = String::from_utf8(bytes).map_err(|error| {
            let message = format!("can't read the bars: the file isn't UTF-8 text ({error})");
            PyValueError::new_err(message)
        })?;
        read_csv(&text)
    }

    /// Reads bars from CSV text, as `load_csv` reads a file.
    ///
    /// Raises `ValueError` if the text isn't bars.
    #[pyfunction]
    fn read_csv(text: &str) -> PyResult<PyChart> {
        let chart = Chart::from_csv(text).map_err(|error| py_error(&error))?;
        Ok(PyChart { chart })
    }

    #[pymethods]
    impl PyChart {
        /// Adds the simple moving average of the closes over `period` bars, drawn as a line.
        ///
        /// Raises `ValueError` if `period` isn't from 1 to 10,000, and `OverflowError` if it's
        /// negative.
        fn add_sma(&mut self, period: u32) -> PyResult<()> {
            self.chart.add_sma(period).map_err(|error| py_error(&error))
        }

        /// The chart as PNG bytes, `width` by `height` pixels times `scale`, in the `"dark"`
        /// or `"light"` theme.
        ///
        /// Raises `ValueError` for a size that is empty or more than 8192 by 8192 pixels once
        /// scaled, a scale that isn't above 0, or another mode, and `OverflowError` for a
        /// negative size.
        #[pyo3(signature = (width, height, *, scale = 1.0, mode = "dark"))]
        #[expect(
            clippy::too_many_arguments,
            reason = "Python's keyword arguments, which pyo3 passes one by one"
        )]
        fn png<'py>(
            &mut self,
            py: Python<'py>,
            width: u32,
            height: u32,
            scale: f64,
            mode: &str,
        ) -> PyResult<Bound<'py, PyBytes>> {
            let png = self.render(width, height, scale, mode)?;
            Ok(PyBytes::new(py, &png))
        }

        /// Writes the chart to `path` as a PNG file, as `png` draws it.
        ///
        /// Raises `OSError` if the file can't be written.
        #[pyo3(signature = (path, width, height, *, scale = 1.0, mode = "dark"))]
        #[expect(
            clippy::too_many_arguments,
            reason = "Python's keyword arguments, which pyo3 passes one by one"
        )]
        fn save_png(
            &mut self,
            path: PathBuf,
            width: u32,
            height: u32,
            scale: f64,
            mode: &str,
        ) -> PyResult<()> {
            let png = self.render(width, height, scale, mode)?;
            std::fs::write(path, png)?;
            Ok(())
        }
    }

    impl PyChart {
        fn render(&mut self, width: u32, height: u32, scale: f64, mode: &str) -> PyResult<Vec<u8>> {
            let (size, mode) = size_and_mode(width, height, scale, mode)?;
            let image = self
                .chart
                .render(size, mode)
                .map_err(|error| py_error(&error))?;
            image
                .to_png()
                .map_err(|error| py_error(&ChartError::Render(error)))
        }
    }
}

/// The surface and mode a Python caller asks for.
fn size_and_mode(width: u32, height: u32, scale: f64, mode: &str) -> Result<(Size, Mode), PyErr> {
    let mode = match mode {
        "dark" => Mode::Dark,
        "light" => Mode::Light,
        other => {
            let message = format!("a mode is \"dark\" or \"light\", not {other:?}");
            return Err(PyValueError::new_err(message));
        }
    };
    let size = Size {
        width,
        height,
        scale,
    };
    Ok((size, mode))
}

/// `error` as the Python exception for it: `ValueError` for what the caller passed, and
/// `RuntimeError` for the engine failing.
fn py_error(error: &ChartError) -> PyErr {
    let message = error.to_string();
    match error {
        ChartError::Csv(_)
        | ChartError::Period
        | ChartError::Render(RenderError::Scale | RenderError::Size { .. }) => {
            PyValueError::new_err(message)
        }
        ChartError::Graph(_)
        | ChartError::Draw(_)
        | ChartError::Series(_)
        | ChartError::Render(RenderError::FontUnreadable | RenderError::Png(_)) => {
            PyRuntimeError::new_err(message)
        }
    }
}

#[cfg(test)]
mod tests;
