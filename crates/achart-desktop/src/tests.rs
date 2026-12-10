use std::error::Error as _;
use std::fs;
use std::path::PathBuf;

use achart_core::{NodeError, Timestamp};
use achart_frontend_wgpu::RendererError;
use achart_host::PluginError;
use achart_series::SeriesError;
use achart_view::ScaleError;

use crate::{DesktopError, step_time};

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
            "`a.b` is neither a compute nor a sink plugin",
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
            DesktopError::Series(SeriesError::NoTimeKey),
            "can't plot: the dataset isn't keyed by time",
            true,
        ),
        (
            DesktopError::Scale(ScaleError::EmptyDomain),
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
        DesktopError::from(SeriesError::NoTimeKey),
        DesktopError::Series(SeriesError::NoTimeKey)
    ));
    assert!(matches!(
        DesktopError::from(ScaleError::NotFinite),
        DesktopError::Scale(ScaleError::NotFinite)
    ));
    assert!(matches!(
        DesktopError::from(RendererError::SurfaceLost),
        DesktopError::Renderer(RendererError::SurfaceLost)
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
