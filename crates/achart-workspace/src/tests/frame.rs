//! Tests of each window's frame in `workspace.json`: its size, position, and whether it was
//! maximized or full screen (#334).

use alloc::format;
use alloc::string::{String, ToString};

use super::{clean, read_clean, saved_chart};
use achart_core::WindowId;

use crate::{FramePosition, FrameSize, ReadWarning, WindowFrame, Workspace};

/// A frame with every member set, on a monitor left of the primary one.
const FULL: WindowFrame = WindowFrame {
    size: Some(FrameSize {
        width: 1280,
        height: 720,
    }),
    position: Some(FramePosition { x: -1920, y: 40 }),
    maximized: true,
    full_screen: true,
};

/// [`saved_chart`]'s workspace with `frame` on its first window.
fn framed(frame: WindowFrame) -> Workspace {
    let mut workspace = saved_chart().1;
    workspace.windows[0].frame = frame;
    workspace
}

#[test]
fn a_frame_survives_a_round_trip() {
    let only_size = WindowFrame {
        size: FULL.size,
        ..WindowFrame::NONE
    };
    let only_position = WindowFrame {
        position: FULL.position,
        ..WindowFrame::NONE
    };
    let only_maximized = WindowFrame {
        maximized: true,
        ..WindowFrame::NONE
    };
    let only_full_screen = WindowFrame {
        full_screen: true,
        ..WindowFrame::NONE
    };
    for (case, frame) in [
        ("every member", FULL),
        ("a size alone", only_size),
        ("a position alone", only_position),
        ("maximized alone", only_maximized),
        ("full screen alone", only_full_screen),
        ("nothing", WindowFrame::NONE),
    ] {
        let workspace = framed(frame);
        let text = workspace.to_json();
        assert_eq!(
            Workspace::from_json(&text),
            Ok(clean(workspace)),
            "{case}: {text}"
        );
    }
}

/// [`FULL`]'s size as `to_json` writes it.
const SIZE: &str = r#""size": {
        "width": 1280,
        "height": 720
      }"#;

/// [`FULL`]'s position as `to_json` writes it.
const POSITION: &str = r#""position": {
        "x": -1920,
        "y": 40
      }"#;

#[test]
fn only_what_is_known_is_written() {
    let text = framed(FULL).to_json();
    for member in [
        SIZE,
        POSITION,
        r#""maximized": true"#,
        r#""full_screen": true"#,
    ] {
        assert_eq!(text.matches(member).count(), 1, "{member} in {text}");
    }
    let text = framed(WindowFrame::NONE).to_json();
    for name in ["size", "position", "maximized", "full_screen"] {
        let member = format!("\"{name}\"");
        assert!(
            !text.contains(&member),
            "no {member} without a frame: {text}"
        );
    }
}

#[test]
fn a_window_without_frame_members_opens_where_the_system_puts_it() {
    let read = read_clean(&saved_chart().1.to_json());
    for window in &read.windows {
        assert_eq!(window.frame, WindowFrame::NONE, "window {}", window.key);
    }
}

#[test]
fn false_and_null_read_as_unset() {
    let text = framed(FULL)
        .to_json()
        .replace(r#""maximized": true"#, r#""maximized": false"#)
        .replace(r#""full_screen": true"#, r#""full_screen": null"#)
        .replace(POSITION, r#""position": null"#);
    let expected = WindowFrame {
        size: FULL.size,
        ..WindowFrame::NONE
    };
    assert_eq!(read_clean(&text).windows[0].frame, expected, "{text}");
}

/// Frame members that don't fit: each case's name, the member's text in [`FULL`]'s file, what
/// replaces it, and the member's name.
const BAD_MEMBERS: [(&str, &str, &str, &str); 9] = [
    (
        "zero width",
        SIZE,
        r#""size": {"width": 0, "height": 720}"#,
        "size",
    ),
    (
        "negative height",
        SIZE,
        r#""size": {"width": 1, "height": -1}"#,
        "size",
    ),
    ("missing height", SIZE, r#""size": {"width": 1}"#, "size"),
    (
        "width above u32",
        SIZE,
        r#""size": {"width": 4294967296, "height": 1}"#,
        "size",
    ),
    ("size as an array", SIZE, r#""size": [1280, 720]"#, "size"),
    (
        "x above i32",
        POSITION,
        r#""position": {"x": 2147483648, "y": 0}"#,
        "position",
    ),
    (
        "fractional y",
        POSITION,
        r#""position": {"x": 0, "y": 0.5}"#,
        "position",
    ),
    (
        "maximized as a number",
        r#""maximized": true"#,
        r#""maximized": 1"#,
        "maximized",
    ),
    (
        "full screen as a string",
        r#""full_screen": true"#,
        r#""full_screen": "yes""#,
        "full_screen",
    ),
];

#[test]
fn a_bad_frame_member_reads_as_unknown_with_a_warning() {
    let text = framed(FULL).to_json();
    for (case, from, to, member) in BAD_MEMBERS {
        let bad = text.replacen(from, to, 1);
        assert_ne!(bad, text, "{case}: the text changed");
        let read = Workspace::from_json(&bad).unwrap();
        let warning = ReadWarning::Frame {
            window: WindowId(0),
            path: format!("layouts[0].{member}"),
        };
        assert_eq!(read.warnings, [warning], "{case}");
        let mut expected = FULL;
        match member {
            "size" => expected.size = None,
            "position" => expected.position = None,
            "maximized" => expected.maximized = false,
            _ => expected.full_screen = false,
        }
        let frame = read.workspace.windows[0].frame;
        assert_eq!(frame, expected, "{case}: the rest kept");
    }
}

#[test]
fn a_frame_warning_names_the_window_and_the_member() {
    let warning = ReadWarning::Frame {
        window: WindowId(3),
        path: String::from("layouts[1].size"),
    };
    let text = warning.to_string();
    assert!(text.contains("layouts[1].size"), "{text}");
    assert!(text.contains(&WindowId(3).to_string()), "{text}");
}

#[test]
fn versions_before_7_have_no_frame() {
    let text = framed(FULL)
        .to_json()
        .replacen("\"version\": 10", "\"version\": 6", 1);
    let read = Workspace::from_json(&text).unwrap();
    for window in &read.workspace.windows {
        assert_eq!(window.frame, WindowFrame::NONE, "window {}", window.key);
    }
}

#[test]
fn the_extremes_of_each_member_read_back() {
    let frame = WindowFrame {
        size: Some(FrameSize {
            width: u32::MAX,
            height: 1,
        }),
        position: Some(FramePosition {
            x: i32::MIN,
            y: i32::MAX,
        }),
        ..WindowFrame::NONE
    };
    let workspace = framed(frame);
    let text = workspace.to_json();
    assert_eq!(Workspace::from_json(&text), Ok(clean(workspace)), "{text}");
}
