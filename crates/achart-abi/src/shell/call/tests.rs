use achart_core::{ChartId, WindowId};
use achart_draw::Rect;
use achart_view::{Direction, LinkGroup, Place};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    CommandName, FormView, MAX_SYMBOL_BYTES, MAX_TIMEFRAME_BYTES, SettingsTarget, SettingsVariant,
    ShellCall, ShellCallAnswer,
};
use crate::palette::Scope;
use crate::read::Reader;
use crate::shell::KeyboardTarget;
use crate::{ErrorKind, HostRequest};

/// Every call, and every value of each field that is one of a few.
#[expect(clippy::too_many_lines, reason = "one short case per kind of call")]
fn calls() -> Vec<ShellCall<'static>> {
    let mut calls = vec![
        ShellCall::OpenWindow,
        ShellCall::SetActiveTool(Some("achart.trendline")),
        ShellCall::SetActiveTool(None),
        ShellCall::CloseWindow(WindowId(4)),
        ShellCall::KeyboardTarget {
            window: WindowId(1),
            target: KeyboardTarget::Shell,
        },
        ShellCall::KeyboardTarget {
            window: WindowId(1),
            target: KeyboardTarget::Chart(ChartId(2)),
        },
        ShellCall::KeyboardTarget {
            window: WindowId(1),
            target: KeyboardTarget::Panel(3),
        },
        ShellCall::OpenPanel {
            window: WindowId(1),
            plugin: "achart.watchlist",
        },
        ShellCall::ClosePanel { node: 9 },
        ShellCall::MovePanel {
            node: 9,
            window: WindowId(2),
        },
        ShellCall::RemoveChart(ChartId(5)),
        ShellCall::MoveChart {
            chart: ChartId(5),
            window: WindowId(2),
        },
        ShellCall::SetSymbol {
            chart: ChartId(5),
            symbol: "BTCUSDT",
        },
        ShellCall::SetTimeframe {
            chart: ChartId(5),
            timeframe: "4h",
        },
        ShellCall::SetLinkGroup {
            chart: ChartId(5),
            group: Some(LinkGroup(3)),
        },
        ShellCall::SetLinkGroup {
            chart: ChartId(5),
            group: None,
        },
        ShellCall::RunCommand {
            window: WindowId(1),
            command: CommandName {
                plugin: None,
                id: "save",
            },
            node: None,
        },
        ShellCall::RunCommand {
            window: WindowId(1),
            command: CommandName {
                plugin: Some("achart.marks"),
                id: "mark",
            },
            node: Some(7),
        },
        ShellCall::PluginManager,
        ShellCall::Install,
        ShellCall::OpenPalette {
            window: WindowId(1),
            scope: None,
            anchor: None,
        },
        ShellCall::OpenPalette {
            window: WindowId(2),
            scope: Some(Scope::Commands),
            anchor: Some(Rect {
                x: -12.5,
                y: -4.0,
                width: 0.0,
                height: 0.0,
            }),
        },
        ShellCall::SetChartType {
            chart: ChartId(5),
            kind: "chart.line",
        },
    ];
    for scope in Scope::ALL {
        calls.push(ShellCall::OpenPalette {
            window: WindowId(3),
            scope: Some(scope),
            anchor: Some(Rect {
                x: 20.0,
                y: 32.0,
                width: 180.0,
                height: 28.0,
            }),
        });
    }
    for direction in super::DIRECTIONS {
        for place in super::PLACES {
            calls.push(ShellCall::SplitChart {
                chart: ChartId(5),
                direction: *direction,
                place: *place,
            });
        }
    }
    for (target, variant) in super::TARGETS.iter().zip(super::VARIANTS.iter().cycle()) {
        for view in super::VIEWS {
            calls.push(ShellCall::OpenSettings {
                node: 8,
                target: *target,
                variant: *variant,
                view: *view,
            });
        }
    }
    calls
}

#[test]
fn calls_round_trip() {
    for call in calls() {
        let request = HostRequest::Shell(call);
        let bytes = request.encode().unwrap();
        assert_eq!(HostRequest::decode(&bytes), Ok(request), "{call:?}");
    }
}

fn encoded(call: ShellCall<'_>) -> Vec<u8> {
    HostRequest::Shell(call).encode().unwrap()
}

#[expect(clippy::too_many_lines, reason = "one short case per kind of call")]
#[test]
fn the_layouts_are_fixed() {
    let cases: [(ShellCall<'_>, &[u8]); 20] = [
        (ShellCall::OpenWindow, &[0x91, 17]),
        (ShellCall::CloseWindow(WindowId(4)), &[0x92, 18, 4]),
        (
            ShellCall::KeyboardTarget {
                window: WindowId(1),
                target: KeyboardTarget::Panel(3),
            },
            &[0x93, 19, 1, 0x92, 2, 3],
        ),
        (
            ShellCall::OpenPanel {
                window: WindowId(1),
                plugin: "p",
            },
            &[0x93, 20, 1, 0xa1, b'p'],
        ),
        (ShellCall::ClosePanel { node: 9 }, &[0x92, 21, 9]),
        (
            ShellCall::MovePanel {
                node: 9,
                window: WindowId(2),
            },
            &[0x93, 22, 9, 2],
        ),
        (
            ShellCall::SplitChart {
                chart: ChartId(5),
                direction: Direction::TopToBottom,
                place: Place::Before,
            },
            &[0x94, 23, 5, 1, 0],
        ),
        (ShellCall::RemoveChart(ChartId(5)), &[0x92, 24, 5]),
        (
            ShellCall::MoveChart {
                chart: ChartId(5),
                window: WindowId(2),
            },
            &[0x93, 25, 5, 2],
        ),
        (
            ShellCall::SetSymbol {
                chart: ChartId(5),
                symbol: "s",
            },
            &[0x93, 26, 5, 0xa1, b's'],
        ),
        (
            ShellCall::SetTimeframe {
                chart: ChartId(5),
                timeframe: "t",
            },
            &[0x93, 27, 5, 0xa1, b't'],
        ),
        (
            ShellCall::SetLinkGroup {
                chart: ChartId(5),
                group: Some(LinkGroup(3)),
            },
            &[0x93, 28, 5, 3],
        ),
        (
            ShellCall::RunCommand {
                window: WindowId(1),
                command: CommandName {
                    plugin: Some("p"),
                    id: "m",
                },
                node: Some(7),
            },
            &[0x94, 29, 1, 0x92, 0xa1, b'p', 0xa1, b'm', 7],
        ),
        (
            ShellCall::OpenSettings {
                node: 8,
                target: SettingsTarget::Preset,
                variant: SettingsVariant::SymbolAndTimeframe,
                view: FormView::Full,
            },
            &[0x95, 30, 8, 5, 3, 1],
        ),
        (ShellCall::PluginManager, &[0x91, 31]),
        (ShellCall::SetActiveTool(Some("t")), &[0x92, 39, 0xa1, b't']),
        (ShellCall::SetActiveTool(None), &[0x92, 39, 0xc0]),
        (ShellCall::Install, &[0x91, 32]),
        (
            ShellCall::OpenPalette {
                window: WindowId(1),
                scope: None,
                anchor: None,
            },
            &[0x94, 33, 1, 0xc0, 0xc0],
        ),
        (
            ShellCall::SetChartType {
                chart: ChartId(5),
                kind: "k",
            },
            &[0x93, 36, 5, 0xa1, b'k'],
        ),
    ];
    for (call, expected) in cases {
        assert_eq!(encoded(call), expected, "{call:?}");
    }
    let mut anchored = vec![0x94, 33, 1, 5, 0x94];
    for value in [1.0_f32, 2.0, 3.0, 4.0] {
        anchored.push(0xca);
        anchored.extend(value.to_be_bytes());
    }
    assert_eq!(
        encoded(ShellCall::OpenPalette {
            window: WindowId(1),
            scope: Some(Scope::Ask),
            anchor: Some(Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            }),
        }),
        anchored,
        "anchored OpenPalette layout"
    );
    assert_eq!(
        encoded(ShellCall::SetLinkGroup {
            chart: ChartId(5),
            group: None,
        }),
        [0x93, 28, 5, 0xc0]
    );
    assert_eq!(
        encoded(ShellCall::RunCommand {
            window: WindowId(1),
            command: CommandName {
                plugin: None,
                id: "m",
            },
            node: None,
        }),
        [0x94, 29, 1, 0x92, 0xc0, 0xa1, b'm', 0xc0]
    );
}

#[test]
fn each_enum_has_the_tag_of_its_place() {
    for (place, direction) in (0..).zip(super::DIRECTIONS) {
        assert_eq!(super::direction_tag(*direction), place, "{direction:?}");
    }
    for (number, place) in (0..).zip(super::PLACES) {
        assert_eq!(super::place_tag(*place), number, "{place:?}");
    }
    for (place, target) in (0..).zip(super::TARGETS) {
        assert_eq!(super::target_tag(*target), place, "{target:?}");
    }
    for (place, variant) in (0..).zip(super::VARIANTS) {
        assert_eq!(super::variant_tag(*variant), place, "{variant:?}");
    }
    for (place, view) in (0..).zip(super::VIEWS) {
        assert_eq!(super::view_tag(*view), place, "{view:?}");
    }
}

#[test]
fn opening_and_splitting_answer_an_id() {
    for call in calls() {
        let expected = match call {
            ShellCall::OpenWindow => ShellCallAnswer::Window(WindowId(0)),
            ShellCall::OpenPanel { .. } => ShellCallAnswer::Node(0),
            ShellCall::SplitChart { .. } => ShellCallAnswer::Chart(ChartId(0)),
            ShellCall::CloseWindow(_)
            | ShellCall::KeyboardTarget { .. }
            | ShellCall::ClosePanel { .. }
            | ShellCall::MovePanel { .. }
            | ShellCall::RemoveChart(_)
            | ShellCall::MoveChart { .. }
            | ShellCall::SetSymbol { .. }
            | ShellCall::SetTimeframe { .. }
            | ShellCall::SetLinkGroup { .. }
            | ShellCall::RunCommand { .. }
            | ShellCall::OpenSettings { .. }
            | ShellCall::PluginManager
            | ShellCall::Install
            | ShellCall::OpenPalette { .. }
            | ShellCall::SetChartType { .. }
            | ShellCall::SetActiveTool(_) => ShellCallAnswer::Done,
        };
        assert_eq!(call.answer(), expected, "{call:?}");
    }
}

/// Asserts that `bytes` is refused as malformed, with a message that names `what`.
fn assert_malformed(bytes: &[u8], what: &str) {
    let error = HostRequest::decode(bytes).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{bytes:x?}");
    assert!(
        error.message.contains(what),
        "{bytes:x?}: {}",
        error.message
    );
}

#[test]
fn a_call_with_the_wrong_fields_is_malformed() {
    for call in calls() {
        let bytes = encoded(call);
        let fields = bytes.first().unwrap() & 0x0f;
        for wrong in [fields - 1, fields + 1] {
            let mut changed = bytes.clone();
            *changed.first_mut().unwrap() = 0x90 | wrong;
            assert_malformed(&changed, "a shell call: an array of its tag and fields");
        }
    }
}

#[test]
fn values_out_of_range_are_malformed() {
    let two_to_53 = [0xcf, 0, 0x20, 0, 0, 0, 0, 0, 0];
    let mut window = vec![0x92, 18];
    window.extend(two_to_53);
    assert_malformed(&window, "a window: an integer below 2^53");
    let mut chart = vec![0x92, 24];
    chart.extend(two_to_53);
    assert_malformed(&chart, "a chart: an integer below 2^53");
    assert_malformed(&[0x93, 20, 1, 0xa1, b'P'], "a plugin's id");
    assert_malformed(&[0x93, 20, 1, 0xa0], "a plugin's id");
    assert_malformed(&[0x93, 26, 5, 0xa0], "a symbol: a str of 1 to 64 bytes");
    assert_malformed(&[0x93, 27, 5, 0xa0], "a timeframe: a str of 1 to 16 bytes");
    assert_malformed(&[0x93, 36, 5, 0xa1, b'K'], "a plugin's id");
    assert_malformed(&[0x92, 39, 0xa0], "a plugin's id");
    assert_malformed(&[0x92, 39, 0xa1, b'T'], "a plugin's id");
    assert_malformed(&[0x93, 36, 5, 0xa0], "a plugin's id");
    assert_malformed(&[0x94, 23, 5, 2, 0], "a direction");
    assert_malformed(&[0x94, 23, 5, 0, 2], "a place");
    assert_malformed(&[0x95, 30, 8, 6, 0, 0], "a settings target");
    assert_malformed(&[0x95, 30, 8, 0, 4, 0], "a settings variant");
    assert_malformed(&[0x95, 30, 8, 0, 0, 2], "a form's view");
    assert_malformed(&[0x93, 19, 1, 0x91, 3], "a keyboard target");
    assert_malformed(&[0x94, 29, 1, 0x91, 0xc0, 0xc0], "a command: [plugin");
    assert_malformed(
        &[0x94, 29, 1, 0x92, 0xc0, 0xa1, b'M', 0xc0],
        "a command's id",
    );
    let mut palette_window = vec![0x94, 33];
    palette_window.extend(two_to_53);
    palette_window.extend([0xc0, 0xc0]);
    assert_malformed(&palette_window, "a window: an integer below 2^53");
    assert_malformed(&[0x94, 33, 1, 6, 0xc0], "a palette scope: 0 to 5");
    assert_malformed(&[0x94, 33, 1, 0xa1, b'a', 0xc0], "a palette scope: 0 to 5");
    assert_malformed(
        &[0x94, 33, 1, 0xc0, 0xa4, b't', b'e', b'x', b't'],
        "a rectangle: an array of 4 f32s",
    );
    assert_malformed(
        &[0x95, 33, 1, 0xc0, 0xc0, 0xa4, b't', b'e', b'x', b't'],
        "a shell call: an array of its tag and fields",
    );
}

#[test]
fn open_palette_rejects_non_finite_or_negative_size_anchors() {
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let bad_anchors = [
        ("nan x", rect(f32::NAN, 0.0, 10.0, 10.0)),
        ("nan y", rect(0.0, f32::NAN, 10.0, 10.0)),
        ("nan width", rect(0.0, 0.0, f32::NAN, 10.0)),
        ("nan height", rect(0.0, 0.0, 10.0, f32::NAN)),
        ("inf x", rect(f32::INFINITY, 0.0, 10.0, 10.0)),
        ("neg inf y", rect(0.0, f32::NEG_INFINITY, 10.0, 10.0)),
        ("inf width", rect(0.0, 0.0, f32::INFINITY, 10.0)),
        ("inf height", rect(0.0, 0.0, 10.0, f32::INFINITY)),
        ("negative width", rect(0.0, 0.0, -0.5, 10.0)),
        ("negative height", rect(0.0, 0.0, 10.0, -0.5)),
    ];
    for (case, anchor) in bad_anchors {
        let bytes = encoded(ShellCall::OpenPalette {
            window: WindowId(1),
            scope: Some(Scope::Commands),
            anchor: Some(anchor),
        });
        let error = HostRequest::decode(&bytes).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{case}");
        assert!(
            error
                .message
                .contains("an anchor: nil or [x, y, width, height]"),
            "{case}: {}",
            error.message
        );
    }
}

#[test]
fn symbols_and_timeframes_have_a_longest() {
    let longest_symbol = "S".repeat(MAX_SYMBOL_BYTES);
    let longest_timeframe = "1".repeat(MAX_TIMEFRAME_BYTES);
    for call in [
        ShellCall::SetSymbol {
            chart: ChartId(5),
            symbol: &longest_symbol,
        },
        ShellCall::SetTimeframe {
            chart: ChartId(5),
            timeframe: &longest_timeframe,
        },
    ] {
        let bytes = HostRequest::Shell(call).encode().unwrap();
        assert_eq!(
            HostRequest::decode(&bytes).unwrap(),
            HostRequest::Shell(call),
            "{call:?}"
        );
    }
    let longer_symbol = "S".repeat(MAX_SYMBOL_BYTES + 1);
    let longer_timeframe = "1".repeat(MAX_TIMEFRAME_BYTES + 1);
    for (call, what) in [
        (
            ShellCall::SetSymbol {
                chart: ChartId(5),
                symbol: &longer_symbol,
            },
            "a symbol: a str of 1 to 64 bytes",
        ),
        (
            ShellCall::SetTimeframe {
                chart: ChartId(5),
                timeframe: &longer_timeframe,
            },
            "a timeframe: a str of 1 to 16 bytes",
        ),
    ] {
        assert_malformed(&HostRequest::Shell(call).encode().unwrap(), what);
    }
}

#[test]
fn only_tags_17_to_33_36_and_39_are_shell_calls() {
    assert!(!super::is_shell_call(16));
    assert!(super::is_shell_call(17));
    assert!(super::is_shell_call(33));
    assert!(!super::is_shell_call(34));
    assert!(!super::is_shell_call(35));
    assert!(super::is_shell_call(36));
    assert!(!super::is_shell_call(37));
    assert!(super::is_shell_call(39));
    for tag in [16, 34, 35, 37, 38, 40] {
        let mut reader = Reader::new(&[]);
        assert!(ShellCall::read(&mut reader, tag, 1).is_err(), "{tag}");
    }
    let command_state_call = HostRequest::decode(&[0x91, 34]).unwrap_err();
    assert_eq!(
        command_state_call.kind,
        ErrorKind::Malformed,
        "34 is the command state call (ADR 0078)"
    );
}
