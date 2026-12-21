use std::error::Error as _;
use std::fs;
use std::path::PathBuf;

use achart_chart::ChartError;
use achart_core::{NodeError, SeriesError, SeriesId, Timestamp};
use achart_frontend_wgpu::RendererError;
use achart_host::{InvokeError, PluginError};
use achart_view::ScaleError;

use crate::{DesktopError, PreferencesError, step_time};
use achart_host::Bus;

/// Delivers what `bus` holds, for a test that only moves messages.
pub(crate) fn deliver_all(bus: &Bus) {
    let _unreached = bus.deliver();
}

/// An empty folder for one test, under the system's temporary folder. It doesn't exist yet.
pub(crate) fn empty_folder(test: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("achart-desktop-{test}-{}", std::process::id()));
    // Left over from an earlier run that stopped before cleaning up.
    let _missing = fs::remove_dir_all(&folder);
    folder
}

#[test]
fn errors_explain_themselves() {
    let node = || NodeError {
        message: "no".into(),
    };
    let cases = [
        (
            DesktopError::Plugin(PluginError::OutOfFuel),
            "plugin error: plugin ran out of fuel",
            true,
        ),
        (DesktopError::Node(node()), "node error: no", true),
        (
            DesktopError::NotANode("a.b".into()),
            "`a.b` is none of a compute, a sink and a panel plugin",
            false,
        ),
        (
            DesktopError::NotAPanel("a.b".into()),
            "`a.b` isn't a panel plugin",
            false,
        ),
        (
            DesktopError::AlreadyLoaded("a.b".into()),
            "`a.b` is loaded already",
            false,
        ),
        (
            DesktopError::UnknownPlugin("a.b".into()),
            "no plugin `a.b` is loaded",
            false,
        ),
        (DesktopError::Step(Vec::new()), "the step failed: ", false),
        (
            DesktopError::NotASeries("a.b".into()),
            "`a.b` isn't a series plugin",
            false,
        ),
        (
            DesktopError::Series(SeriesError::NoSuchSeries(SeriesId(3))),
            "series error: the graph has no series 3",
            true,
        ),
        (
            DesktopError::Chart(ChartError::Scale(ScaleError::EmptyDomain)),
            "can't scale the chart: the domain starts and ends at the same value",
            true,
        ),
        (
            DesktopError::Renderer(RendererError::SurfaceLost),
            "renderer error: the window's surface was lost",
            true,
        ),
    ];
    for (error, message, has_source) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
        assert_eq!(error.source().is_some(), has_source, "source of {error:?}");
    }
}

#[test]
fn errors_of_keys_and_preferences_explain_themselves() {
    let cases = [
        (
            DesktopError::Invoke(InvokeError::Full),
            "couldn't run the command: the bus holds as many messages as it may until the next \
             delivery",
            true,
        ),
        (
            DesktopError::Preferences(PreferencesError::TooLarge { path: "p".into() }),
            "preferences error: preferences for p exceed the size limit (1048576 bytes)",
            true,
        ),
    ];
    for (error, message, has_source) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
        assert_eq!(error.source().is_some(), has_source, "source of {error:?}");
    }
}

#[test]
fn errors_convert_from_their_causes() {
    let node = NodeError {
        message: "no".into(),
    };
    assert!(matches!(
        DesktopError::from(PluginError::OutOfFuel),
        DesktopError::Plugin(PluginError::OutOfFuel)
    ));
    assert!(matches!(DesktopError::from(node), DesktopError::Node(_)));
    assert!(matches!(
        DesktopError::from(ChartError::Scale(ScaleError::NotFinite)),
        DesktopError::Chart(ChartError::Scale(ScaleError::NotFinite))
    ));
    assert!(matches!(
        DesktopError::from(RendererError::SurfaceLost),
        DesktopError::Renderer(RendererError::SurfaceLost)
    ));
    assert!(matches!(
        DesktopError::from(InvokeError::UnknownCommand),
        DesktopError::Invoke(InvokeError::UnknownCommand)
    ));
    let version = PreferencesError::Version {
        path: "p".into(),
        line: 1,
    };
    assert!(matches!(
        DesktopError::from(version),
        DesktopError::Preferences(PreferencesError::Version { line: 1, .. })
    ));
}

#[test]
fn steps_never_go_back_in_time() {
    let cases = [
        ("the first step", 100, None, 100),
        ("a later step", 100, Some(50), 100),
        ("the clock stood still", 100, Some(100), 101),
        ("the clock went back", 90, Some(100), 101),
        ("at the end of time", 5, Some(i64::MAX), i64::MAX),
    ];
    for (case, wall, last, expected) in cases {
        assert_eq!(
            step_time(wall, last.map(Timestamp)),
            Timestamp(expected),
            "{case}"
        );
    }
}
