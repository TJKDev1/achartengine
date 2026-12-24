use achart_core::{ChartId, WindowId};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, TextEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::{Point, Rect};
use achart_view::{ChangeDirection, ChangeSince, LinkGroup, Readout, ReadoutChange};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    ChartHeader, ChartSource, Installed, InstalledCommand, Item, KeyboardTarget, LayoutPart,
    MAX_SHELL_STATE_BYTES, PanelPlugin, ShellCommand, ShellInput, ShellRequest, ShellResponse,
    ShellViewed, ToolPlugin, WindowChart, WindowPanel, WindowView, ZoneLabel,
};
use crate::commands::{Availability, Chord, ChordKey, MenuContext};
use crate::panel::tests::{events, fill, pointer, rect, theme_values};
use crate::panel::{Cursor, Event, Handled, PanelRequest, PanelResponse, TextArea, ThemeValues};
use crate::{ConnectionState, DecodeError};

mod layout_part;

fn input(event: Event) -> ShellRequest {
    ShellRequest::Input(ShellInput {
        window: WindowId(3),
        event,
        chart: None,
    })
}

fn secondary_press() -> Event {
    pointer(PointerAction::Pressed(Button::Secondary))
}

fn installed() -> Installed {
    Installed {
        panels: vec![PanelPlugin {
            plugin: "achart.watchlist".into(),
            name: "Watchlist".into(),
        }],
        commands: vec![
            InstalledCommand {
                plugin: None,
                id: "save".into(),
                title: "Save".into(),
                chords: vec![Chord {
                    modifiers: Modifiers::NONE,
                    primary: true,
                    key: ChordKey::Character("s".into()),
                }],
                chord_labels: vec!["⌘S".into()],
                menus: Vec::new(),
                on: None,
                availability: Availability::Enabled,
            },
            InstalledCommand {
                plugin: Some("achart.marks".into()),
                id: "mark".into(),
                title: "Mark the crosshair".into(),
                chords: vec![
                    Chord {
                        modifiers: Modifiers::ALT,
                        primary: false,
                        key: ChordKey::Named(NamedKey::Enter),
                    },
                    Chord {
                        modifiers: Modifiers::SHIFT,
                        primary: false,
                        key: ChordKey::Character("m".into()),
                    },
                ],
                chord_labels: vec!["⌥↩".into(), "⇧M".into()],
                menus: vec![MenuContext::Chart, MenuContext::Node],
                on: Some(true),
                availability: Availability::Disabled,
            },
        ],
        tools: vec![
            ToolPlugin {
                plugin: "achart.trendline".into(),
                name: "Trend line".into(),
                icon: Some("trend-line".into()),
            },
            ToolPlugin {
                plugin: "achart.ray".into(),
                name: "achart.ray".into(),
                icon: None,
            },
        ],
        active_tool: Some("achart.ray".into()),
    }
}

#[test]
fn only_the_matching_app_command_can_disable_a_listed_tool() {
    let mut list = installed();
    let ray = "achart.ray";
    assert_eq!(list.tool_availability("missing"), Availability::Hidden);
    list.commands[1].id = "tool.use.achart.ray".into();
    assert_eq!(list.tool_availability(ray), Availability::Enabled);
    list.commands[1].plugin = None;
    assert_eq!(list.tool_availability(ray), Availability::Disabled);
    assert_eq!(
        list.tool_availability("achart.trendline"),
        Availability::Enabled
    );
}

fn window_view() -> WindowView {
    WindowView {
        window: WindowId(7),
        width: 1280.0,
        height: 800.5,
        content: rect(0.0),
        title_bar: Some(rect(40.0)),
        charts: vec![
            WindowChart {
                id: ChartId(1),
                symbol: "BTCUSDT".into(),
                timeframe: "1h".into(),
                link: Some(LinkGroup(2)),
                readout: Some(Readout {
                    value: "97 512.40".into(),
                    change: Some(ReadoutChange {
                        amount: "+1 822.20".into(),
                        percent: Some("+1.92%".into()),
                        direction: ChangeDirection::Up,
                        since: ChangeSince::SessionClose,
                    }),
                }),
                source: Some(ChartSource {
                    name: "Kraken".into(),
                    connection: Some(ConnectionState::Reconnecting),
                    timeframes: vec!["1m".into(), "4h".into()],
                }),
                part: LayoutPart {
                    right: 0.375,
                    ..LayoutPart::WHOLE
                },
            },
            WindowChart {
                id: ChartId(4),
                symbol: "ETHUSDT".into(),
                timeframe: "5m".into(),
                link: None,
                readout: None,
                source: Some(ChartSource {
                    name: "achart.csv".into(),
                    connection: None,
                    timeframes: Vec::new(),
                }),
                part: LayoutPart {
                    left: 0.375,
                    ..LayoutPart::WHOLE
                },
            },
        ],
        panels: vec![WindowPanel {
            node: 12,
            plugin: "achart.watchlist".into(),
            title: "Watchlist".into(),
        }],
        active: Some(ChartId(4)),
        hovered: Some(ChartId(4)),
        keyboard: KeyboardTarget::Panel(12),
        zone: ZoneLabel::utc(),
    }
}

/// One request of each kind, each keyboard target and each event.
fn requests() -> Vec<ShellRequest> {
    let mut requests = vec![
        ShellRequest::Theme(theme_values()),
        ShellRequest::Theme(ThemeValues::default()),
        ShellRequest::Start(None),
        ShellRequest::Start(Some(vec![0x93, 1, 2, 3])),
        ShellRequest::Start(Some(Vec::new())),
        ShellRequest::Installed(installed()),
        ShellRequest::Installed(Installed {
            active_tool: None,
            ..installed()
        }),
        ShellRequest::Installed(Installed::default()),
        ShellRequest::View(window_view()),
        ShellRequest::View(WindowView {
            title_bar: None,
            charts: Vec::new(),
            panels: Vec::new(),
            active: None,
            hovered: None,
            keyboard: KeyboardTarget::Shell,
            ..window_view()
        }),
        ShellRequest::View(WindowView {
            keyboard: KeyboardTarget::Chart(ChartId(4)),
            ..window_view()
        }),
        ShellRequest::Command(ShellCommand {
            command: "focus-mode".into(),
            window: WindowId(0),
        }),
        ShellRequest::Save,
        ShellRequest::Input(ShellInput {
            window: WindowId(1),
            event: secondary_press(),
            chart: Some(ChartId(4)),
        }),
    ];
    requests.extend(events().into_iter().map(input));
    requests
}

fn header(chart: u64, legend: Option<Point>, header_width: Option<f32>) -> ChartHeader {
    ChartHeader {
        chart: ChartId(chart),
        legend,
        header_width,
    }
}

fn viewed() -> ShellViewed {
    ShellViewed {
        items: vec![
            Item::Drawing {
                step: 1,
                commands: vec![fill(0.0)],
                regions: vec![rect(1.0), rect(2.0)],
            },
            Item::Charts {
                area: rect(3.0),
                chart: None,
                legend: Some(Point::new(16.0, 64.5)),
                header_width: Some(210.5),
                by_chart: vec![
                    header(4, Some(Point::new(16.0, 40.0)), Some(90.5)),
                    header(1, None, None),
                ],
            },
            Item::Panel {
                node: 12,
                area: rect(4.0),
                step: 2,
            },
            Item::Drawing {
                step: 3,
                commands: Vec::new(),
                regions: Vec::new(),
            },
        ],
        text_area: Some(TextArea {
            field: rect(5.0),
            caret: rect(6.0),
        }),
    }
}

/// One response of each kind, and each item.
fn responses() -> Vec<ShellResponse> {
    let mut responses = vec![
        ShellResponse::Done,
        ShellResponse::Error("no layout".into()),
        ShellResponse::Saved(vec![1, 2, 3]),
        ShellResponse::Saved(Vec::new()),
        ShellResponse::Viewed(ShellViewed::default()),
        ShellResponse::Viewed(viewed()),
        ShellResponse::Viewed(ShellViewed {
            items: vec![
                Item::Charts {
                    area: rect(0.0),
                    chart: Some(ChartId(1)),
                    legend: None,
                    header_width: None,
                    by_chart: Vec::new(),
                },
                Item::Charts {
                    area: rect(0.0),
                    chart: Some(ChartId(4)),
                    legend: None,
                    header_width: None,
                    by_chart: Vec::new(),
                },
            ],
            text_area: None,
        }),
    ];
    responses.extend(Cursor::ALL.into_iter().map(|cursor| {
        ShellResponse::Handled(Handled {
            used: true,
            redraw: true,
            wake: false,
            cursor,
        })
    }));
    responses
}

#[test]
fn requests_and_responses_round_trip() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        assert_eq!(
            ShellRequest::decode(&bytes),
            Ok(request.clone()),
            "{request:?}"
        );
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        assert_eq!(
            ShellResponse::decode(&bytes),
            Ok(response.clone()),
            "{response:?}"
        );
    }
}

#[test]
fn theme_handled_and_done_are_the_panels_bytes() {
    let theme = theme_values();
    assert_eq!(
        ShellRequest::Theme(theme.clone()).encode(),
        PanelRequest::Theme(theme).encode()
    );
    let handled = Handled {
        used: true,
        redraw: false,
        wake: false,
        cursor: Cursor::Hand,
    };
    assert_eq!(
        ShellResponse::Handled(handled).encode(),
        PanelResponse::Handled(handled).encode()
    );
    assert_eq!(ShellResponse::Done.encode(), PanelResponse::Done.encode());
    assert_eq!(
        ShellResponse::Error("x".into()).encode(),
        PanelResponse::Error("x".into()).encode()
    );
}

#[test]
fn an_input_is_the_panels_with_a_window_and_a_chart() {
    let event = Event::Text(TextEvent::Commit("x".into()));
    let panel = PanelRequest::Input(event.clone()).encode().unwrap();
    // A panel's `[11, nil, event]` and the shell's `[11, 3, event, nil]`.
    let mut expected = vec![0x94, 11, 3];
    expected.extend(panel.get(3..).unwrap());
    expected.push(0xc0);
    assert_eq!(input(event).encode().unwrap(), expected);

    let press = ShellRequest::Input(ShellInput {
        window: WindowId(1),
        event: secondary_press(),
        chart: Some(ChartId(9)),
    });
    let bytes = press.encode().unwrap();
    assert_eq!(bytes.get(..3), Some(&[0x94, 11, 1][..]));
    assert_eq!(bytes.last(), Some(&9));
}

#[test]
fn the_request_layouts_are_fixed() {
    assert_eq!(
        ShellRequest::Start(None).encode().unwrap(),
        [0x92, 12, 0xc0]
    );
    assert_eq!(
        ShellRequest::Start(Some(vec![7])).encode().unwrap(),
        [0x92, 12, 0xc4, 1, 7]
    );
    assert_eq!(ShellRequest::Save.encode().unwrap(), [0x91, 16]);
    let command = ShellRequest::Command(ShellCommand {
        command: "m".into(),
        window: WindowId(3),
    });
    assert_eq!(command.encode().unwrap(), [0x93, 15, 0xa1, b'm', 3]);

    let installed = ShellRequest::Installed(Installed {
        panels: vec![PanelPlugin {
            plugin: "p".into(),
            name: "P".into(),
        }],
        commands: vec![InstalledCommand {
            plugin: None,
            id: "m".into(),
            title: "M".into(),
            chords: vec![Chord {
                modifiers: Modifiers::SHIFT,
                primary: true,
                key: ChordKey::Character("k".into()),
            }],
            chord_labels: vec!["K".into()],
            menus: vec![MenuContext::Node],
            on: Some(false),
            availability: Availability::Hidden,
        }],
        tools: vec![ToolPlugin {
            plugin: "t".into(),
            name: "T".into(),
            icon: Some("i".into()),
        }],
        active_tool: Some("t".into()),
    });
    assert_eq!(
        installed.encode().unwrap(),
        [
            0x95, 13, // Installed
            0x91, 0x92, 0xa1, b'p', 0xa1, b'P', // [["p", "P"]]
            0x91, 0x98, 0xc0, 0xa1, b'm', 0xa1, b'M', // [[nil, "m", "M",
            0x91, 0x92, 17, 0x92, 1, 0xa1, b'k', // [[shift + primary, [1, "k"]]],
            0x91, 0xa1, b'K', // ["K"],
            0x91, 1,    // [node],
            0xc2, // off,
            2,    // hidden]]
            0x91, 0x93, 0xa1, b't', 0xa1, b'T', 0xa1, b'i', // [["t", "T", "i"]]
            0xa1, b't', // "t"
        ]
    );
}

/// The bytes of an f32.
fn f32_bytes(value: f32) -> Vec<u8> {
    let mut bytes = vec![0xca];
    bytes.extend(value.to_be_bytes());
    bytes
}

/// The bytes of `Rect { x, y: 0, width: 0, height: 0 }`.
fn rect_bytes(x: f32) -> Vec<u8> {
    let mut bytes = vec![0x94];
    bytes.extend(f32_bytes(x));
    for _ in 0..3 {
        bytes.extend(f32_bytes(0.0));
    }
    bytes
}

fn flat(x: f32) -> Rect {
    Rect {
        x,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    }
}

/// The bytes of [`ZoneLabel::utc`], the last field of a View: `["UTC", "UTC"]`.
const UTC_BYTES: &[u8] = &[0x92, 0xa3, b'U', b'T', b'C', 0xa3, b'U', b'T', b'C'];

/// The bytes of a chart's part of the layout: left, top, right and bottom.
fn part_bytes(part: [f64; 4]) -> Vec<u8> {
    let mut bytes = vec![0x94];
    for share in part {
        bytes.push(0xcb);
        bytes.extend(share.to_be_bytes());
    }
    bytes
}

#[test]
fn the_view_layout_is_fixed() {
    let view = ShellRequest::View(WindowView {
        window: WindowId(2),
        width: 1.0,
        height: 2.0,
        content: flat(3.0),
        title_bar: None,
        charts: vec![WindowChart {
            id: ChartId(4),
            symbol: "s".into(),
            timeframe: "t".into(),
            link: None,
            readout: Some(Readout {
                value: "9".into(),
                change: Some(ReadoutChange {
                    amount: "-1".into(),
                    percent: None,
                    direction: ChangeDirection::Down,
                    since: ChangeSince::SessionClose,
                }),
            }),
            source: Some(ChartSource {
                name: "k".into(),
                connection: Some(ConnectionState::Offline),
                timeframes: vec!["1d".into()],
            }),
            part: LayoutPart {
                left: 0.25,
                top: 0.0,
                right: 1.0,
                bottom: 0.5,
            },
        }],
        panels: vec![WindowPanel {
            node: 6,
            plugin: "p".into(),
            title: "T".into(),
        }],
        active: Some(ChartId(4)),
        hovered: Some(ChartId(4)),
        keyboard: KeyboardTarget::Chart(ChartId(4)),
        zone: ZoneLabel {
            name: "z".into(),
            offset: "o".into(),
        },
    });
    let mut expected = vec![0x9c, 14, 2, 0x92];
    expected.extend(f32_bytes(1.0));
    expected.extend(f32_bytes(2.0));
    expected.extend(rect_bytes(3.0));
    expected.push(0xc0);
    expected.extend([0x91, 0x97, 4, 0xa1, b's', 0xa1, b't', 0xc0]);
    // The readout: ["9", ["-1", nil, down, session close]].
    expected.extend([0x92, 0xa1, b'9', 0x94, 0xa2, b'-', b'1', 0xc0, 1, 1]);
    // The source: ["k", offline, ["1d"]].
    expected.extend([0x93, 0xa1, b'k', 3, 0x91, 0xa2, b'1', b'd']);
    expected.extend(part_bytes([0.25, 0.0, 1.0, 0.5]));
    expected.extend([0x91, 0x93, 6, 0xa1, b'p', 0xa1, b'T']);
    // The active chart, the hovered one, then the keyboard target.
    expected.extend([4, 4]);
    expected.extend([0x92, 1, 4]);
    expected.extend([0x92, 0xa1, b'z', 0xa1, b'o']);
    assert_eq!(view.encode().unwrap(), expected);
}

#[test]
fn a_view_writes_a_link_group_and_each_keyboard_target() {
    let linked = ShellRequest::View(WindowView {
        title_bar: Some(flat(5.0)),
        charts: vec![WindowChart {
            id: ChartId(4),
            symbol: String::new(),
            timeframe: String::new(),
            link: Some(LinkGroup(8)),
            readout: None,
            source: None,
            part: LayoutPart::WHOLE,
        }],
        panels: Vec::new(),
        active: None,
        hovered: None,
        keyboard: KeyboardTarget::Shell,
        ..window_view()
    });
    let bytes = linked.encode().unwrap();
    let mut tail = rect_bytes(5.0);
    tail.extend([0x91, 0x97, 4, 0xa0, 0xa0, 8, 0xc0, 0xc0]);
    tail.extend(part_bytes([0.0, 0.0, 1.0, 1.0]));
    tail.extend([0x90, 0xc0, 0xc0, 0x91, 0]);
    tail.extend(UTC_BYTES);
    assert!(bytes.ends_with(&tail), "{bytes:x?}");
    let panel = ShellRequest::View(WindowView {
        keyboard: KeyboardTarget::Panel(12),
        ..window_view()
    });
    assert!(
        panel
            .encode()
            .unwrap()
            .strip_suffix(UTC_BYTES)
            .unwrap()
            .ends_with(&[0x92, 2, 12]),
        "a panel's target"
    );
}

#[test]
fn the_response_layouts_are_fixed() {
    assert_eq!(ShellResponse::Done.encode().unwrap(), [0x91, 10]);
    assert_eq!(
        ShellResponse::Saved(vec![9]).encode().unwrap(),
        [0x92, 14, 0xc4, 1, 9]
    );
    let viewed = ShellResponse::Viewed(ShellViewed {
        items: vec![
            Item::Drawing {
                step: 1,
                commands: Vec::new(),
                regions: vec![flat(1.0)],
            },
            Item::Charts {
                area: flat(2.0),
                chart: Some(ChartId(5)),
                legend: None,
                header_width: None,
                by_chart: Vec::new(),
            },
            Item::Panel {
                node: 6,
                area: flat(3.0),
                step: 2,
            },
        ],
        text_area: None,
    });
    let mut expected = vec![0x93, 13, 0x93, 0x94, 0, 1, 0x90, 0x91];
    expected.extend(rect_bytes(1.0));
    expected.extend([0x94, 1]);
    expected.extend(rect_bytes(2.0));
    expected.extend([5, 0xc0, 0x94, 2, 6]);
    expected.extend(rect_bytes(3.0));
    expected.extend([2, 0xc0]);
    assert_eq!(viewed.encode().unwrap(), expected);
}

#[test]
fn a_charts_item_says_where_its_legends_start_and_how_wide_the_header_is() {
    let layout = ShellResponse::Viewed(ShellViewed {
        items: vec![Item::Charts {
            area: flat(0.0),
            chart: None,
            legend: None,
            header_width: None,
            by_chart: Vec::new(),
        }],
        text_area: None,
    });
    // As before the header had a width.
    let mut expected = vec![0x93, 13, 0x91, 0x94, 1];
    expected.extend(rect_bytes(0.0));
    expected.extend([0xc0, 0xc0, 0xc0]);
    assert_eq!(layout.encode().unwrap(), expected, "the whole layout");
    let mut with_nil = vec![0x93, 13, 0x91, 0x95, 1];
    with_nil.extend(rect_bytes(0.0));
    with_nil.extend([0xc0, 0xc0, 0xc0, 0xc0]);
    assert_eq!(ShellResponse::decode(&with_nil), Ok(layout), "a nil width");

    let moved = ShellResponse::Viewed(ShellViewed {
        items: vec![Item::Charts {
            area: flat(0.0),
            chart: None,
            legend: Some(Point::new(16.0, 0.0)),
            header_width: Some(16.0),
            by_chart: Vec::new(),
        }],
        text_area: None,
    });
    let mut expected = vec![0x93, 13, 0x91, 0x95, 1];
    expected.extend(rect_bytes(0.0));
    expected.extend([0xc0, 0x92, 0xca, 0x41, 0x80, 0, 0, 0xca, 0, 0, 0, 0]);
    expected.extend([0xca, 0x41, 0x80, 0, 0, 0xc0]);
    let message = "the legend as [x, y], then the header's width";
    assert_eq!(moved.encode().unwrap(), expected, "{message}");
}

#[test]
fn a_charts_item_can_give_each_chart_its_own_legend_and_header() {
    let with = |header_width, by_chart| Item::Charts {
        area: flat(0.0),
        chart: None,
        legend: None,
        header_width,
        by_chart,
    };
    let own = with(
        None,
        vec![
            header(5, Some(Point::new(16.0, 0.0)), Some(16.0)),
            header(2, None, None),
        ],
    );
    let bytes = ShellResponse::Viewed(ShellViewed {
        items: vec![own.clone()],
        text_area: None,
    })
    .encode()
    .unwrap();
    let mut expected = vec![0x93, 13, 0x91, 0x96, 1];
    expected.extend(rect_bytes(0.0));
    // No chart alone, no legend and no width for the others, then the entries.
    expected.extend([0xc0, 0xc0, 0xc0, 0x92]);
    expected.extend([0x93, 5, 0x92, 0xca, 0x41, 0x80, 0, 0, 0xca, 0, 0, 0, 0]);
    expected.extend([0xca, 0x41, 0x80, 0, 0]);
    expected.extend([0x93, 2, 0xc0, 0xc0, 0xc0]);
    assert_eq!(bytes, expected, "[chart, [x, y], width] for each");
    for items in [
        vec![own],
        // An entry for a chart the item doesn't show decodes. The host checks later that the View
        // listed the chart.
        vec![Item::Charts {
            area: flat(0.0),
            chart: Some(ChartId(1)),
            legend: Some(Point::new(1.0, 2.0)),
            header_width: Some(3.0),
            by_chart: vec![header(2, None, Some(0.0))],
        }],
    ] {
        let decoded = decode_items(items.clone()).unwrap();
        let viewed = ShellViewed {
            items,
            text_area: None,
        };
        assert_eq!(decoded, ShellResponse::Viewed(viewed));
    }

    // An empty list says the same as none.
    let mut empty = vec![0x93, 13, 0x91, 0x96, 1];
    empty.extend(rect_bytes(0.0));
    empty.extend([0xc0, 0xc0, 0xc0, 0x90, 0xc0]);
    let none = ShellResponse::Viewed(ShellViewed {
        items: vec![with(None, Vec::new())],
        text_area: None,
    });
    assert_eq!(ShellResponse::decode(&empty), Ok(none));
}

#[test]
fn a_chart_with_two_headers_or_a_wrong_one_is_refused() {
    let refused = |by_chart: Vec<ChartHeader>, expected: &str| {
        let item = Item::Charts {
            area: flat(0.0),
            chart: None,
            legend: None,
            header_width: None,
            by_chart,
        };
        let Err(DecodeError::Malformed { expected: why, .. }) = decode_items(vec![item]) else {
            panic!("decoded, and not refused with: {expected}");
        };
        assert_eq!(why, expected);
    };
    refused(
        vec![
            header(1, None, None),
            header(2, None, None),
            header(1, None, Some(4.0)),
        ],
        "a chart with one header at most",
    );
    for bad in [-1.0, f32::NAN, f32::INFINITY] {
        refused(
            vec![header(1, None, None), header(2, None, Some(bad))],
            "a header width: nil or a finite f32 of at least 0",
        );
        refused(
            vec![header(1, Some(Point::new(0.0, bad)), None)],
            "a legend origin: nil or 2 finite f32s, each at least 0",
        );
    }
}

#[test]
fn a_legend_origin_that_is_negative_or_not_finite_is_refused() {
    for origin in [
        Point::new(-1.0, 0.0),
        Point::new(0.0, -0.5),
        Point::new(f32::NAN, 0.0),
        Point::new(0.0, f32::INFINITY),
    ] {
        let bytes = ShellResponse::Viewed(ShellViewed {
            items: vec![Item::Charts {
                area: flat(0.0),
                chart: None,
                legend: Some(origin),
                header_width: None,
                by_chart: Vec::new(),
            }],
            text_area: None,
        })
        .encode()
        .unwrap();
        assert_eq!(
            ShellResponse::decode(&bytes),
            Err(DecodeError::Malformed {
                expected: "a legend origin: nil or 2 finite f32s, each at least 0",
                at: 27
            }),
            "{origin:?}"
        );
    }
    let edge = ShellResponse::Viewed(ShellViewed {
        items: vec![Item::Charts {
            area: flat(0.0),
            chart: None,
            legend: Some(Point::new(0.0, 0.0)),
            header_width: None,
            by_chart: Vec::new(),
        }],
        text_area: None,
    });
    assert_eq!(
        ShellResponse::decode(&edge.encode().unwrap()),
        Ok(edge),
        "0 is allowed"
    );
}

#[test]
fn a_header_width_is_finite_and_not_negative() {
    let shown = |width: f32| {
        ShellResponse::Viewed(ShellViewed {
            items: vec![Item::Charts {
                area: flat(0.0),
                chart: None,
                legend: None,
                header_width: Some(width),
                by_chart: Vec::new(),
            }],
            text_area: None,
        })
    };
    for width in [-1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            ShellResponse::decode(&shown(width).encode().unwrap()),
            Err(DecodeError::Malformed {
                expected: "a header width: nil or a finite f32 of at least 0",
                at: 28
            }),
            "{width}"
        );
    }
    let none = shown(0.0);
    assert_eq!(ShellResponse::decode(&none.encode().unwrap()), Ok(none));
}

#[test]
fn a_handled_input_that_wakes_is_refused() {
    let wakes = PanelResponse::Handled(Handled {
        wake: true,
        ..Handled::default()
    })
    .encode()
    .unwrap();
    assert_eq!(
        ShellResponse::decode(&wakes),
        Err(DecodeError::Malformed {
            expected: "a shell's handled input: wake false",
            at: 2
        })
    );
}

fn decode_items(items: Vec<Item>) -> Result<ShellResponse, DecodeError> {
    let bytes = ShellResponse::Viewed(ShellViewed {
        items,
        text_area: None,
    })
    .encode()
    .unwrap();
    ShellResponse::decode(&bytes)
}

fn charts(chart: Option<u64>) -> Item {
    Item::Charts {
        area: flat(0.0),
        chart: chart.map(ChartId),
        legend: None,
        header_width: None,
        by_chart: Vec::new(),
    }
}

fn panel(node: u64) -> Item {
    Item::Panel {
        node,
        area: flat(0.0),
        step: 1,
    }
}

#[test]
fn a_view_shows_each_chart_layout_and_panel_once() {
    for (items, what) in [
        (vec![charts(None), charts(None)], "the layout twice"),
        (
            vec![charts(Some(1)), charts(None)],
            "a chart, then the layout",
        ),
        (
            vec![charts(None), charts(Some(1))],
            "the layout, then a chart",
        ),
        (vec![charts(Some(1)), charts(Some(1))], "a chart twice"),
        (vec![panel(2), panel(2)], "a panel twice"),
    ] {
        let at = {
            let first = ShellResponse::Viewed(ShellViewed {
                items: items.get(..1).unwrap().to_vec(),
                text_area: None,
            })
            .encode()
            .unwrap();
            // The second item starts where the first answer's text area did.
            first.len() - 1
        };
        assert_eq!(
            decode_items(items),
            Err(DecodeError::Malformed {
                expected: "an item that shows no chart, layout or panel twice, and no chart \
                           alone with the layout",
                at
            }),
            "{what}"
        );
    }
    for items in [
        vec![charts(Some(1)), charts(Some(2)), panel(1), panel(2)],
        vec![charts(None), panel(1)],
        vec![panel(1), charts(None)],
    ] {
        assert!(decode_items(items.clone()).is_ok(), "{items:?}");
    }
}

#[test]
fn only_a_secondary_press_names_a_chart() {
    for event in events() {
        let request = ShellRequest::Input(ShellInput {
            window: WindowId(1),
            event: event.clone(),
            chart: Some(ChartId(2)),
        });
        let bytes = request.encode().unwrap();
        let decoded = ShellRequest::decode(&bytes);
        if event == secondary_press() {
            assert_eq!(decoded, Ok(request), "{event:?}");
        } else {
            assert_eq!(
                decoded,
                Err(DecodeError::Malformed {
                    expected: "the chart under a secondary-button press: nil for any other \
                               event",
                    at: bytes.len() - 1
                }),
                "{event:?}"
            );
        }
    }
}

#[test]
fn presses_key_presses_and_typed_text_act() {
    let acts = |event: Event| {
        ShellInput {
            window: WindowId(0),
            event,
            chart: None,
        }
        .acts()
    };
    assert!(acts(pointer(PointerAction::Pressed(Button::Primary))));
    assert!(acts(pointer(PointerAction::Released(Button::Secondary))));
    for (state, expected) in [
        (KeyState::Pressed, true),
        (KeyState::Repeated, true),
        (KeyState::Released, false),
    ] {
        assert_eq!(
            acts(Event::Input(Input::Key(KeyEvent {
                key: Key::Other,
                unmodified: Key::Other,
                state,
                modifiers: Modifiers::NONE,
            }))),
            expected,
            "{state:?}"
        );
    }
    assert!(acts(Event::Text(TextEvent::Commit("a".into()))));
    assert!(acts(Event::Text(TextEvent::Preedit {
        text: "a".into(),
        cursor: None
    })));

    assert!(!acts(pointer(PointerAction::Moved)));
    assert!(!acts(pointer(PointerAction::Left)));
    assert!(!acts(Event::Input(Input::Wheel(WheelEvent {
        point: Point::new(0.0, 0.0),
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    }))));
    for phase in [
        TouchPhase::Started,
        TouchPhase::Moved,
        TouchPhase::Ended,
        TouchPhase::Cancelled,
    ] {
        assert!(
            !acts(Event::Input(Input::Touch(TouchEvent {
                phase,
                finger: 0,
                point: Point::new(0.0, 0.0),
            }))),
            "{phase:?}"
        );
    }
    assert!(!acts(Event::Text(TextEvent::FocusGained)));
    assert!(!acts(Event::Text(TextEvent::FocusLost)));
}

#[test]
fn messages_of_the_wrong_shape_are_refused() {
    let request = "a shell request: tag 9 or 11 to 16, with its fields";
    for bytes in [
        &[0x92, 9, 0x90][..],       // a theme of 2 fields
        &[0x93, 11, 0xc0, 0x91],    // an input of 3 fields, as a panel's
        &[0x91, 12],                // a start of 1 field
        &[0x92, 13, 0x90],          // installed of 2 fields
        &[0x92, 14, 0x90],          // a view of 2 fields
        &[0x92, 15, 0xa1],          // a command of 2 fields
        &[0x92, 16, 0xc0],          // a save of 2 fields
        &[0x94, 10, 0x90, 0, 0xc3], // a panel's view
        &[0x91, 17],                // a catalog's init
    ] {
        assert_eq!(
            ShellRequest::decode(bytes),
            Err(DecodeError::Malformed {
                expected: request,
                at: 0
            }),
            "{bytes:x?}"
        );
    }
    let response = "a shell response: tag 2, 10 or 12 to 14, with its fields";
    for bytes in [
        &[0x92, 10, 0x90][..], // done of 2 fields
        &[0x92, 13, 0x90],     // viewed of 2 fields
        &[0x91, 14],           // saved of 1 field
        &[0x92, 12, 0xc3],     // handled of 2 fields
        &[0x93, 2, 0xa0, 0],   // an error of 3 fields
        &[0x91, 11],           // a panel's viewed
    ] {
        assert_eq!(
            ShellResponse::decode(bytes),
            Err(DecodeError::Malformed {
                expected: response,
                at: 0
            }),
            "{bytes:x?}"
        );
    }
}

#[test]
fn values_out_of_range_are_refused_where_they_are() {
    let refused = |bytes: &[u8], expected: &'static str, at: usize| {
        assert_eq!(
            ShellRequest::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{bytes:x?}"
        );
    };
    // A window of 2^53.
    refused(
        &[0x93, 15, 0xa1, b'm', 0xcf, 0, 0x20, 0, 0, 0, 0, 0, 0],
        "a window: an integer below 2^53",
        4,
    );
    refused(
        &[0x93, 15, 0xa1, b'M', 0],
        "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
        2,
    );
    // An input's chart of 2^53.
    let mut press = input(secondary_press()).encode().unwrap();
    press.pop();
    let at = press.len();
    press.extend([0xcf, 0, 0x20, 0, 0, 0, 0, 0, 0]);
    refused(&press, "a chart: an integer below 2^53", at);
    // A panel plugin whose id has a capital.
    refused(
        &[0x95, 13, 0x91, 0x92, 0xa1, b'P', 0xa0, 0x90],
        "a plugin's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
        4,
    );
    // A command in a context menu 2.
    refused(
        &[
            0x95, 13, 0x90, 0x91, 0x98, 0xc0, 0xa1, b'm', 0xa0, 0x90, 0x90, 0x91, 2, 0xc0, 0,
        ],
        "a context menu: 0 a chart's plot or 1 a node",
        12,
    );
    // A drawing on step 4.
    assert_eq!(
        ShellResponse::decode(&[0x93, 13, 0x91, 0x94, 0, 4, 0x90, 0x90, 0xc0]),
        Err(DecodeError::Malformed {
            expected: "a surface step: 0 to 3",
            at: 5
        })
    );
    // An item tagged 3.
    assert_eq!(
        ShellResponse::decode(&[0x93, 13, 0x91, 0x91, 3, 0xc0]),
        Err(DecodeError::Malformed {
            expected: "an item: [0, step, commands, regions], [1, area, chart or nil, legend \
                       or nil, header width or nil, headers by chart] or [2, node, area, step]",
            at: 3
        })
    );
}

#[test]
fn every_truncated_message_is_an_error_and_trailing_bytes_are_refused() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                ShellRequest::decode(bytes.get(..len).unwrap()).is_err(),
                "{request:?} at {len}"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            ShellRequest::decode(&longer),
            Err(DecodeError::TrailingBytes { at: bytes.len() })
        );
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                ShellResponse::decode(bytes.get(..len).unwrap()).is_err(),
                "{response:?} at {len}"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            ShellResponse::decode(&longer),
            Err(DecodeError::TrailingBytes { at: bytes.len() })
        );
    }
}

#[test]
fn a_chord_reads_back_as_written() {
    for command in installed().commands {
        for chord in command.chords {
            let mut writer = crate::write::Writer::new();
            chord.write(&mut writer);
            let bytes = writer.finish().unwrap();
            let mut reader = crate::read::Reader::new(&bytes);
            assert_eq!(Chord::read(&mut reader), Ok(chord));
            assert_eq!(reader.end(), Ok(()));
        }
    }
}

#[test]
fn a_shells_state_may_take_64_kib() {
    // ADR 0064 sets the cap, and the host and the SDK both enforce it, so a change to it is a
    // change to the ABI.
    assert_eq!(MAX_SHELL_STATE_BYTES, 65_536);
}

#[test]
fn an_installed_command_needs_its_toggle_state_and_availability() {
    let refused = |bytes: &[u8], expected: &'static str, at: usize| {
        assert_eq!(
            ShellRequest::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{bytes:x?}"
        );
    };
    // A command of the six fields Installed had before chord labels.
    refused(
        &[
            0x95, 13, 0x90, 0x91, 0x96, 0xc0, 0xa1, b'm', 0xa0, 0x90, 0x90, 0xc0, 0x90, 0xc0,
        ],
        COMMAND_FIELDS,
        4,
    );
    // A command of the seven fields Installed had before #698.
    refused(
        &[
            0x95, 13, 0x90, 0x91, 0x97, 0xc0, 0xa1, b'm', 0xa0, 0x90, 0x90, 0x90, 0xc0, 0x90, 0xc0,
        ],
        COMMAND_FIELDS,
        4,
    );
    // A toggle's state of 1, which isn't a bool.
    refused(
        &[
            0x95, 13, 0x90, 0x91, 0x98, 0xc0, 0xa1, b'm', 0xa0, 0x90, 0x90, 0x90, 1, 0, 0x90, 0xc0,
        ],
        "whether a toggle is on: a bool or nil",
        12,
    );
    // An availability of 3, past hidden.
    refused(
        &[
            0x95, 13, 0x90, 0x91, 0x98, 0xc0, 0xa1, b'm', 0xa0, 0x90, 0x90, 0x90, 0xc0, 3, 0x90,
            0xc0,
        ],
        "an availability: 0 enabled, 1 disabled or 2 hidden",
        13,
    );
}

/// What a command's fields are, as a decode error names them.
const COMMAND_FIELDS: &str = "a command: [plugin: str or nil, id: str, title: str, chords, chord \
                              labels, menus, on: bool or nil, availability]";

/// The bytes of an Installed with no panels or tools and one app command `m` bound to K, with
/// the chord labels `labels`, given with their array header.
fn installed_with_labels(labels: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x95, 13, 0x90, 0x91, 0x98, 0xc0, 0xa1, b'm', 0xa0];
    bytes.extend([0x91, 0x92, 0, 0x92, 1, 0xa1, b'k']);
    bytes.extend(labels);
    bytes.extend([0x90, 0xc0, 0, 0x90, 0xc0]);
    bytes
}

#[test]
fn an_installed_command_has_one_label_for_each_chord() {
    const EXPECTED: &str = "chord labels: an array of one str for each chord";
    let decoded = ShellRequest::decode(&installed_with_labels(&[0x91, 0xa1, b'K']));
    let Ok(ShellRequest::Installed(installed)) = decoded else {
        panic!("one label for one chord decodes: {decoded:?}");
    };
    assert_eq!(installed.commands[0].chord_labels, ["K"]);
    assert_eq!(installed.commands[0].shortcut(), Some("K"));
    // Offset 16 is the labels' array, and 17 its first label.
    for (labels, at, case) in [
        (&[0x90][..], 16, "no label for the chord"),
        (
            &[0x92, 0xa1, b'K', 0xa1, b'K'][..],
            16,
            "two labels for one chord",
        ),
        (&[0x91, 1][..], 17, "a label that isn't a str"),
    ] {
        assert_eq!(
            ShellRequest::decode(&installed_with_labels(labels)),
            Err(DecodeError::Malformed {
                expected: EXPECTED,
                at
            }),
            "{case}"
        );
    }
}

#[test]
fn a_command_without_chords_has_no_shortcut() {
    let mut command = installed().commands.remove(0);
    command.chords.clear();
    command.chord_labels.clear();
    assert_eq!(command.shortcut(), None);
}

#[test]
fn the_active_tool_is_one_of_the_tools() {
    const EXPECTED: &str = "the active tool: nil or the id of a listed tool plugin";
    // [13, [], [], [["t", "T", nil]], active], whose active tool starts at offset 11.
    let with_active = |active: &[u8]| {
        let mut bytes = vec![
            0x95, 13, 0x90, 0x90, 0x91, 0x93, 0xa1, b't', 0xa1, b'T', 0xc0,
        ];
        bytes.extend(active);
        bytes
    };
    let decoded = ShellRequest::decode(&with_active(&[0xa1, b't']));
    let Ok(ShellRequest::Installed(installed)) = decoded else {
        panic!("a listed tool decodes: {decoded:?}");
    };
    assert!(installed.is_active_tool("t"));
    assert!(!installed.is_active_tool("u"), "another tool isn't active");
    for (active, case) in [
        (&[0xa1, b'u'][..], "a tool that isn't listed"),
        (&[1][..], "an active tool that isn't a str"),
    ] {
        assert_eq!(
            ShellRequest::decode(&with_active(active)),
            Err(DecodeError::Malformed {
                expected: EXPECTED,
                at: 11
            }),
            "{case}"
        );
    }
    assert!(
        !Installed::default().is_active_tool(""),
        "no tool is active without one"
    );
    assert_eq!(
        ShellRequest::decode(&[
            0x95, 13, 0x90, 0x90, 0x91, 0x93, 0xa1, b'T', 0xa0, 0xc0, 0xc0
        ]),
        Err(DecodeError::Malformed {
            expected: "a plugin's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            at: 6
        }),
        "a tool plugin whose id has a capital"
    );
}

#[test]
fn a_tool_plugin_needs_its_icon_field() {
    // [13, [], [], [["t", "T"]], nil], whose tool starts at offset 5.
    assert_eq!(
        ShellRequest::decode(&[
            0x95, 13, 0x90, 0x90, 0x91, 0x92, 0xa1, b't', 0xa1, b'T', 0xc0
        ]),
        Err(DecodeError::Malformed {
            expected: "a tool plugin: [plugin: str, name: str, icon: str or nil]",
            at: 5
        })
    );
}

/// A View of [`window_view`] with its first chart's readout's bytes, from its array header to
/// what the change is since, replaced by `readout`, and where they start.
fn view_with_readout(readout: &[u8]) -> (Vec<u8>, usize) {
    let view = ShellRequest::View(window_view()).encode().unwrap();
    // The first readout is ["97 512.40", ["+1 822.20", "+1.92%", up, session close]].
    let start = view
        .windows(2)
        .position(|pair| pair == [0x92, 0xa9])
        .unwrap();
    let end = start + 2 + 9 + 1 + 1 + 9 + 1 + 6 + 1 + 1;
    assert_eq!(
        view.get(end - 2..end),
        Some(&[0, 1][..]),
        "the direction and what the change is since end the readout"
    );
    let mut bytes = view.get(..start).unwrap().to_vec();
    bytes.extend(readout);
    bytes.extend(view.get(end..).unwrap());
    (bytes, start)
}

#[test]
fn a_readouts_change_has_a_direction() {
    let decoded = |readout: &[u8]| ShellRequest::decode(&view_with_readout(readout).0);
    let Ok(ShellRequest::View(view)) = decoded(&[0x92, 0xa1, b'1', 0x94, 0xa0, 0xc0, 2, 0]) else {
        panic!("a flat change decodes");
    };
    let change = view.charts[0].readout.clone().unwrap().change.unwrap();
    assert_eq!(change.direction, ChangeDirection::Flat);
    assert_eq!(change.percent, None);
    let Ok(ShellRequest::View(view)) = decoded(&[0x92, 0xa1, b'1', 0xc0]) else {
        panic!("no change decodes");
    };
    assert_eq!(view.charts[0].readout.as_ref().unwrap().change, None);

    let (bytes, start) = view_with_readout(&[0x92, 0xa1, b'1', 0x94, 0xa0, 0xc0, 3, 0]);
    assert_eq!(
        ShellRequest::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "a change's direction: 0 up, 1 down or 2 flat",
            at: start + 6
        }),
        "a direction of 3"
    );
    let (bytes, start) = view_with_readout(&[0xa1, b'1']);
    assert_eq!(
        ShellRequest::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "a readout: [value: str, change or nil]",
            at: start
        }),
        "the string readout from before"
    );
}

#[test]
fn a_view_names_its_time_zone() {
    let view = ShellRequest::View(window_view()).encode().unwrap();
    let mut berlin = view.get(..view.len() - UTC_BYTES.len()).unwrap().to_vec();
    let at = berlin.len();
    berlin.extend([0x92, 0xa1, b'B', 0xa2, b'+', b'2']);
    let Ok(ShellRequest::View(decoded)) = ShellRequest::decode(&berlin) else {
        panic!("a zone decodes");
    };
    assert_eq!(
        decoded.zone,
        ZoneLabel {
            name: "B".into(),
            offset: "+2".into()
        }
    );
    berlin.truncate(at);
    berlin.extend([0x91, 0xa1, b'B']);
    assert_eq!(
        ShellRequest::decode(&berlin),
        Err(DecodeError::Malformed {
            expected: "a time zone: [name: str, offset: str]",
            at
        }),
        "a zone without its offset"
    );
}

/// A View of one chart, 4, with `part`, which is active.
fn view_of(part: LayoutPart) -> ShellRequest {
    let mut view = window_view();
    view.charts.remove(0);
    view.charts[0].part = part;
    ShellRequest::View(view)
}

#[test]
fn a_part_outside_the_layout_is_refused() {
    let whole = LayoutPart::WHOLE;
    let bytes = view_of(whole).encode().unwrap();
    let written = part_bytes([0.0, 0.0, 1.0, 1.0]);
    let at = bytes
        .windows(written.len())
        .position(|window| window == written)
        .unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.001, 1.001] {
        for part in [
            LayoutPart { left: bad, ..whole },
            LayoutPart { top: bad, ..whole },
            LayoutPart {
                right: bad,
                ..whole
            },
            LayoutPart {
                bottom: bad,
                ..whole
            },
        ] {
            assert_refused(part, at);
        }
    }
    let crossed = [
        LayoutPart {
            left: 0.6,
            right: 0.5,
            ..whole
        },
        LayoutPart {
            top: 0.6,
            bottom: 0.5,
            ..whole
        },
    ];
    for part in crossed {
        assert_refused(part, at);
    }
    // A chart may be too thin for a pixel, and even for an f64.
    let thin = view_of(LayoutPart {
        left: 0.5,
        right: 0.5,
        ..whole
    });
    assert_eq!(ShellRequest::decode(&thin.encode().unwrap()), Ok(thin));
    let mut short = bytes;
    short[at] = 0x93;
    assert_eq!(
        ShellRequest::decode(&short),
        Err(DecodeError::Malformed { expected: PART, at }),
        "3 edges"
    );
}

const PART: &str = "a part of a layout: [left, top, right, bottom], f64s from 0 to 1, \
     left <= right and top <= bottom";

#[track_caller]
fn assert_refused(part: LayoutPart, at: usize) {
    assert_eq!(
        ShellRequest::decode(&view_of(part).encode().unwrap()),
        Err(DecodeError::Malformed { expected: PART, at }),
        "{part:?}"
    );
}

#[test]
fn an_active_or_hovered_chart_the_view_doesnt_list_is_refused() {
    let refused = |view: WindowView| {
        let bytes = ShellRequest::View(view).encode().unwrap();
        let Err(DecodeError::Malformed { expected, .. }) = ShellRequest::decode(&bytes) else {
            panic!("decoded");
        };
        assert_eq!(
            expected,
            "the active or hovered chart: nil or one of the charts"
        );
    };
    refused(WindowView {
        active: Some(ChartId(2)),
        ..window_view()
    });
    refused(WindowView {
        hovered: Some(ChartId(2)),
        ..window_view()
    });
    refused(WindowView {
        charts: Vec::new(),
        ..window_view()
    });
}

#[test]
fn a_keyboard_target_of_3_is_refused() {
    let refused = |bytes: &[u8], expected: &'static str, at: usize| {
        assert_eq!(
            ShellRequest::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{bytes:x?}"
        );
    };
    // A keyboard target of 3.
    let view = ShellRequest::View(window_view()).encode().unwrap();
    let mut wrong = view
        .get(..view.len() - 3 - UTC_BYTES.len())
        .unwrap()
        .to_vec();
    let at = wrong.len();
    wrong.extend([0x91, 3]);
    wrong.extend(UTC_BYTES);
    refused(
        &wrong,
        "a keyboard target: [0] the shell, [1, chart] or [2, node]",
        at,
    );
}

#[test]
fn each_direction_decodes_from_its_tag_and_round_trips() {
    for (tag, direction) in [
        (0, ChangeDirection::Up),
        (1, ChangeDirection::Down),
        (2, ChangeDirection::Flat),
    ] {
        let (bytes, _) = view_with_readout(&[0x92, 0xa1, b'1', 0x94, 0xa0, 0xc0, tag, 0]);
        let Ok(ShellRequest::View(view)) = ShellRequest::decode(&bytes) else {
            panic!("direction {tag} decodes");
        };
        let readout = view.charts[0].readout.clone().unwrap();
        assert_eq!(
            readout.change.as_ref().map(|change| change.direction),
            Some(direction),
            "tag {tag}"
        );
        let request = ShellRequest::View(view);
        assert_eq!(
            ShellRequest::decode(&request.encode().unwrap()),
            Ok(request.clone()),
            "{direction:?} round-trips"
        );
    }
}

#[test]
fn a_charts_source_has_a_known_connection_state() {
    let view = ShellRequest::View(window_view()).encode().unwrap();
    // The first chart's source is ["Kraken", reconnecting, [...]].
    let kraken = [0x93, 0xa6, b'K', b'r', b'a', b'k', b'e', b'n', 2];
    let start = view
        .windows(kraken.len())
        .position(|window| window == kraken)
        .unwrap();
    let state = start + kraken.len() - 1;
    let mut unknown = view.clone();
    unknown[state] = 5;
    assert_eq!(
        ShellRequest::decode(&unknown),
        Err(DecodeError::Malformed {
            expected: "a connection state: 0 connected, 1 connecting, 2 reconnecting, 3 offline \
                       or 4 error, or nil",
            at: state
        })
    );
    let mut no_timeframes = view.clone();
    no_timeframes[start] = 0x92;
    assert_eq!(
        ShellRequest::decode(&no_timeframes),
        Err(DecodeError::Malformed {
            expected: "a chart's source: [name: str, connection state or nil, timeframes: \
                       [str, ...]]",
            at: start
        })
    );
}

#[test]
fn each_reference_decodes_from_its_tag_and_round_trips() {
    for (tag, since) in [
        (0, ChangeSince::Bar),
        (1, ChangeSince::SessionClose),
        (2, ChangeSince::Day),
    ] {
        let (bytes, _) = view_with_readout(&[0x92, 0xa1, b'1', 0x94, 0xa0, 0xc0, 0, tag]);
        let Ok(ShellRequest::View(view)) = ShellRequest::decode(&bytes) else {
            panic!("since {tag} decodes");
        };
        let change = view.charts[0].readout.clone().unwrap().change.unwrap();
        assert_eq!(change.since, since, "tag {tag}");
        let request = ShellRequest::View(view);
        assert_eq!(
            ShellRequest::decode(&request.encode().unwrap()),
            Ok(request.clone()),
            "{since:?} round-trips"
        );
    }
    let (bytes, start) = view_with_readout(&[0x92, 0xa1, b'1', 0x94, 0xa0, 0xc0, 0, 3]);
    assert_eq!(
        ShellRequest::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "what a change is since: 0 bar, 1 session close or 2 day",
            at: start + 7
        }),
        "a reference of 3"
    );
    let (bytes, start) = view_with_readout(&[0x92, 0xa1, b'1', 0x93, 0xa0, 0xc0, 0]);
    assert_eq!(
        ShellRequest::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "a change: [amount: str, percent: str or nil, direction: 0 up, 1 down or 2 \
                       flat, since: 0 bar, 1 session close or 2 day]",
            at: start + 3
        }),
        "the three-field change from before"
    );
}
