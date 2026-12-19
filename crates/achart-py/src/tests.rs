use core::ffi::CStr;
use core::fmt::Write as _;

use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::achart;

/// `count` daily bars from 2024-01-01 in CSV, rising and falling in turn around a slow climb,
/// so a chart has candles of both colours.
pub(crate) fn bars_csv(count: u32) -> String {
    let mut csv = String::from("time,open,high,low,close,volume\n");
    for day in 0..count {
        let base = 100.0 + f64::from(day);
        let (open, close) = if day % 3 == 0 {
            (base + 2.0, base - 1.0)
        } else {
            (base - 1.0, base + 2.0)
        };
        let (month, day_of_month) = (1 + day / 28, 1 + day % 28);
        writeln!(
            csv,
            "2024-{month:02}-{day_of_month:02},{open},{},{},{close},1000",
            base + 4.0,
            base - 3.0
        )
        .unwrap();
    }
    csv
}

/// Runs the module from Python, as a user would after `pip install`: load a CSV file, add an
/// SMA, export a PNG, and get the errors a Python caller expects.
#[test]
fn python_loads_a_csv_runs_an_sma_and_exports_a_png() {
    let folder = std::env::temp_dir().join(format!("achart-py-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let csv = folder.join("bars.csv");
    std::fs::write(&csv, bars_csv(40)).unwrap();
    let png = folder.join("chart.png");
    pyo3::append_to_inittab!(achart);
    let result = Python::attach(|py| {
        // Globals rather than locals, so the script's lambdas see its names.
        let globals = PyDict::new(py);
        globals.set_item("csv_path", &csv)?;
        globals.set_item("png_path", &png)?;
        globals.set_item("missing_path", folder.join("missing.csv"))?;
        py.run(SCRIPT, Some(&globals), None)
    });
    let written = std::fs::read(&png);
    std::fs::remove_dir_all(&folder).unwrap();
    if let Err(error) = result {
        panic!("the script failed: {error}");
    }
    let written = written.unwrap();
    assert!(
        written.starts_with(b"\x89PNG\r\n\x1a\n"),
        "save_png wrote a PNG"
    );
}

const SCRIPT: &CStr = cr#"
import achart

chart = achart.load_csv(csv_path)
chart.add_sma(5)
png = chart.png(320, 200)
assert isinstance(png, bytes)
assert png.startswith(b"\x89PNG\r\n\x1a\n"), png[:8]

with open(csv_path) as file:
    again = achart.read_csv(file.read())
again.add_sma(5)
assert again.png(320, 200) == png, "the same bars and SMA give the same bytes"
assert again.png(320, 200, mode="light") != png, "light differs from dark"
assert len(again.png(320, 200, scale=2.0)) > len(png), "twice the pixels"

chart.save_png(png_path, 320, 200, scale=2.0, mode="light")

def raises(error, call):
    try:
        call()
    except error as raised:
        return str(raised)
    raise AssertionError(f"expected {error.__name__}")

assert "period" in raises(ValueError, lambda: chart.add_sma(period=0))
raises(OverflowError, lambda: chart.add_sma(-1))
raises(FileNotFoundError, lambda: achart.load_csv(missing_path))
assert "UTF-8" in raises(ValueError, lambda: achart.load_csv(png_path)), "a PNG isn't text"
assert "bars" in raises(ValueError, lambda: achart.read_csv(""))
assert "empty" in raises(ValueError, lambda: chart.png(0, 200))
assert "8192" in raises(ValueError, lambda: chart.png(9000, 9000))
raises(OverflowError, lambda: chart.png(-1, 200))
assert "scale" in raises(ValueError, lambda: chart.png(320, 200, scale=0.0))
assert "sepia" in raises(ValueError, lambda: chart.png(320, 200, mode="sepia"))
raises(TypeError, lambda: chart.png(320, 200, 2.0))
"#;
