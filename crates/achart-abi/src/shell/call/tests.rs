use achart_core::{ChartId, WindowId};
use achart_view::{Direction, LinkGroup, Place};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    CommandName, FormView, MAX_SYMBOL_BYTES, MAX_TIMEFRAME_BYTES, SettingsTarget, SettingsVariant,
    ShellCall, ShellCallAnswer,
};
use crate::read::Reader;
use crate::shell::KeyboardTarget;
use crate::{ErrorKind, HostRequest};

/// Every call, and every value of each field that is one of a few.
#[expect(clippy::too_many_lines, reason = "one short case per kind of call")]
fn calls() -> Vec<ShellCall<'static>> {
    let mut calls = vec![
        ShellCall::OpenWindow,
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
    ];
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
    let cases: [(ShellCall<'_>, &[u8]); 16] = [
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
        (ShellCall::Install, &[0x91, 32]),
    ];
    for (call, expected) in cases {
        assert_eq!(encoded(call), expected, "{call:?}");
    }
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
            | ShellCall::Install => ShellCallAnswer::Done,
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
fn only_tags_17_to_32_are_shell_calls() {
    assert!(!super::is_shell_call(16));
    assert!(super::is_shell_call(17));
    assert!(super::is_shell_call(32));
    assert!(!super::is_shell_call(33));
    for tag in [16, 33] {
        let mut reader = Reader::new(&[]);
        assert!(ShellCall::read(&mut reader, tag, 1).is_err(), "{tag}");
    }
    let unknown = HostRequest::decode(&[0x91, 33]).unwrap_err();
    assert_eq!(unknown.kind, ErrorKind::UnknownCall);
}
