//! Writes the seed corpus, `fuzz/corpus/<target>/<name>`, from messages like the ones in the
//! crates' tests. Run it from `fuzz/` with `cargo run --example seeds` after a layout change.

use std::fs;
use std::path::Path;

use achart_abi::catalog::{CatalogAnswer, Entry, EntryKind, Page, Problem, TimeUnit, Timeframe};
use achart_abi::commands::{Availability, Chord, ChordKey, MenuContext};
use achart_abi::manifest::{Orders, Role, SECTION, StaticManifest, StaticPermission};
use achart_abi::orders::{EncodedOrder, NewOrder, OrderName, OrderRequest};
use achart_abi::palette::{AskAnswer, PanePlace, PlanStep, Row, RowAction, Scope, SearchAnswer};
use achart_abi::panel::{
    AppData, Cursor, Event, Handled, PanelRequest, PanelResponse, Popover, TextArea, ThemeValues,
    View, Viewed,
};
use achart_abi::quotes::{EntryAnswer, Quote, QuoteAnswer, QuoteChange, QuoteSince, Report};
use achart_abi::settings_schema::{
    LineStyle, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema, encode_static,
    static_len,
};
use achart_abi::shell::{
    ChartHeader, ChartSource, CommandName, FormView, Installed, InstalledCommand, Item,
    KeyboardTarget, LayoutPart, PanelPlugin, SettingsTarget, SettingsVariant, ShellCall,
    ShellCommand, ShellInput, ShellRequest, ShellResponse, ShellViewed, ToolPlugin, WindowChart,
    WindowPanel, WindowView, ZoneLabel,
};
use achart_abi::{
    CallResult, ConnectionState, ErrorKind, HostError, HostRequest, HttpMethod, KeyForm, LogLevel,
    MacAlgorithm, MessagePart, Request, Response, SecretPlace, SecretUse, Setting, Settings,
    SettingsCodec, Signature, SignatureEncoding, SocketMessage,
};
use achart_core::{
    Change, ChartId, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, Licence,
    LicenceRule, Precision, Rng, Schema, StrValues, Timestamp, Unit, Validity, WindowId,
};

use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent, TextEvent,
};
use achart_draw::text::Run;
use achart_draw::theme::{ColorToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Color, Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};
use achart_series::{Bound, Histogram, LegendValue, RowShape, Series};
use achart_tools::{Drag, Drawn, Look, Part, PartShape, Tool, Trendline};
use achart_view::{
    AxisFit, ChangeDirection, ChangeSince, Direction, FitColumn, Frame, LinearScale, LinkGroup,
    LogScale, Place, Readout, ReadoutChange, Session, SessionScale, Sessions, Shape, Span,
    TimeScale, XScale, YScale,
};

type Seeds = Vec<(&'static str, Vec<u8>)>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus");
    let manifests = manifests();
    let targets: [(&str, Seeds); 12] = [
        ("request", requests()?),
        ("response", responses()?),
        ("host_call", host_calls()?),
        ("settings", settings()?),
        ("catalog_answer", catalog_answers()?),
        ("quotes_report", quotes_reports()?),
        ("palette_search_answer", palette_search_answers()?),
        ("palette_ask_answer", palette_ask_answers()?),
        ("settings_schema", settings_schemas()),
        ("module_manifest", modules(&manifests)),
        ("manifest", manifests),
        ("plugin_memory", plugin_memory()),
    ];
    for (target, seeds) in targets {
        let dir = corpus.join(target);
        fs::create_dir_all(&dir)?;
        for (name, bytes) in seeds {
            fs::write(dir.join(name), bytes)?;
        }
    }
    Ok(())
}

fn requests() -> Result<Seeds, Box<dyn std::error::Error>> {
    let init = Request::Init {
        abi_version: achart_abi::ABI_VERSION,
        settings: sma_settings().encode()?,
        orders: Some(Orders::Live),
    };
    let update = Request::Update {
        now: Timestamp(-60_000),
        starting_over: true,
        load_older: Some(Timestamp(-120_000)),
        rng: Rng::new(3),
        inputs: vec![vec![Change::Reset(closes(&[1.0, 2.0])?)], Vec::new()],
        results: Vec::new(),
    };
    let revise = Request::Update {
        now: Timestamp(i64::MAX),
        starting_over: false,
        load_older: None,
        rng: Rng::new(4),
        inputs: vec![vec![
            Change::Revise {
                rows: 0..1,
                with: closes(&[f64::NAN])?,
            },
            Change::Append(every_type()?),
        ]],
        results: vec![
            CallResult {
                id: 1,
                outcome: Ok(b"value".to_vec()),
            },
            CallResult {
                id: 2,
                outcome: Err(HostError {
                    kind: ErrorKind::Denied,
                    message: "refused".into(),
                }),
            },
        ],
    };
    let outputs_for = Request::OutputsFor {
        inputs: vec![every_type()?.schema(), orders_schema()],
    };
    let mut seeds = vec![
        ("init", init.encode()?),
        ("update", update.encode()?),
        ("revise", revise.encode()?),
        ("outputs_for", outputs_for.encode()?),
        (
            "draw_session_time",
            achart_abi::encode_draw(&trendline()?, &session_frame()?, Look::Plain)?,
        ),
        (
            "init_catalog",
            achart_abi::encode_init_catalog(&sma_settings().encode()?)?,
        ),
        (
            "init_palette",
            achart_abi::encode_init_palette(&sma_settings().encode()?)?,
        ),
        (
            "init_quotes",
            achart_abi::encode_init_quotes(&sma_settings().encode()?)?,
        ),
        (
            "create",
            achart_abi::encode_create(Point::new(12.5, 40.0), &linear_frame()?)?,
        ),
        (
            "drag",
            achart_abi::encode_drag(&trendline()?, &body_drag(), &log_frame()?)?,
        ),
        (
            "draw",
            achart_abi::encode_draw(&trendline()?, &log_frame()?, Look::Selected)?,
        ),
        ("bind", achart_abi::encode_bind(&histogram_settings()?)?),
        (
            "feed",
            achart_abi::encode_feed(&[
                vec![
                    Change::Reset(closes(&[1.0, 2.0])?),
                    Change::Revise {
                        rows: 1..2,
                        with: closes(&[f64::NAN])?,
                    },
                ],
                Vec::new(),
            ])?,
        ),
        (
            "draw_series",
            achart_abi::encode_draw_series(&histogram_settings()?, &session_frame()?)?,
        ),
        ("theme", PanelRequest::Theme(theme_values()).encode()?),
        (
            "app_data",
            PanelRequest::AppData(AppData {
                name: "watchlist.rows.1".into(),
                data: b"rows".to_vec(),
            })
            .encode()?,
        ),
        (
            "view",
            PanelRequest::View(View {
                width: 320.0,
                height: 480.5,
                step: 1,
                focused: true,
            })
            .encode()?,
        ),
        (
            "input_pointer",
            PanelRequest::Input(Event::Input(Input::Pointer(PointerEvent {
                action: PointerAction::Pressed(Button::Other(9)),
                point: Point::new(12.0, 30.5),
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::META
                },
            })))
            .encode()?,
        ),
        (
            "input_key",
            PanelRequest::Input(Event::Input(Input::Key(KeyEvent {
                key: Key::Character("A".into()),
                unmodified: Key::Character("a".into()),
                state: KeyState::Repeated,
                modifiers: Modifiers::SHIFT,
            })))
            .encode()?,
        ),
        (
            "input_preedit",
            PanelRequest::Input(Event::Text(TextEvent::Preedit {
                text: "にほん".into(),
                cursor: Some((3, 9)),
            }))
            .encode()?,
        ),
        (
            "shell_start",
            ShellRequest::Start(Some(vec![0x90])).encode()?,
        ),
        (
            "shell_installed",
            ShellRequest::Installed(Installed {
                panels: vec![PanelPlugin {
                    plugin: "achart.watchlist".into(),
                    name: "Watchlist".into(),
                }],
                commands: vec![InstalledCommand {
                    plugin: Some("achart.marks".into()),
                    id: "mark".into(),
                    title: "Mark the crosshair".into(),
                    chords: vec![Chord {
                        modifiers: Modifiers::SHIFT,
                        primary: true,
                        key: ChordKey::Character("m".into()),
                    }],
                    chord_labels: vec!["⇧⌘M".into()],
                    menus: vec![MenuContext::Chart],
                    on: Some(true),
                    availability: Availability::Disabled,
                }],
                tools: vec![ToolPlugin {
                    plugin: "achart.trendline".into(),
                    name: "Trend line".into(),
                    icon: Some("trend-line".into()),
                }],
                active_tool: Some("achart.trendline".into()),
            })
            .encode()?,
        ),
        ("shell_view", ShellRequest::View(window_view()).encode()?),
        (
            "shell_input",
            ShellRequest::Input(ShellInput {
                window: WindowId(1),
                event: Event::Input(Input::Pointer(PointerEvent {
                    action: PointerAction::Pressed(Button::Secondary),
                    point: Point::new(12.0, 30.5),
                    modifiers: Modifiers::NONE,
                })),
                chart: Some(ChartId(2)),
            })
            .encode()?,
        ),
        (
            "shell_command",
            ShellRequest::Command(ShellCommand {
                command: "focus-mode".into(),
                window: WindowId(1),
            })
            .encode()?,
        ),
        ("shell_save", ShellRequest::Save.encode()?),
    ];
    seeds.extend(shell_calls()?);
    Ok(seeds)
}

/// Each of the shell's host calls, 17 to 33, encoded for the `request` target.
fn shell_calls() -> Result<Seeds, Box<dyn std::error::Error>> {
    shell_call_requests()
        .into_iter()
        .map(|(name, call)| Ok((name, HostRequest::Shell(call).encode()?)))
        .collect()
}

/// One call for each shell host call tag, 17 to 33.
fn shell_call_requests() -> [(&'static str, ShellCall<'static>); 17] {
    [
        ("call_open_window", ShellCall::OpenWindow),
        ("call_close_window", ShellCall::CloseWindow(WindowId(1))),
        (
            "call_keyboard_target",
            ShellCall::KeyboardTarget {
                window: WindowId(1),
                target: KeyboardTarget::Panel(7),
            },
        ),
        (
            "call_open_panel",
            ShellCall::OpenPanel {
                window: WindowId(1),
                plugin: "achart.watchlist",
            },
        ),
        ("call_close_panel", ShellCall::ClosePanel { node: 7 }),
        (
            "call_move_panel",
            ShellCall::MovePanel {
                node: 7,
                window: WindowId(2),
            },
        ),
        (
            "call_split_chart",
            ShellCall::SplitChart {
                chart: ChartId(2),
                direction: Direction::TopToBottom,
                place: Place::Before,
            },
        ),
        ("call_remove_chart", ShellCall::RemoveChart(ChartId(2))),
        (
            "call_move_chart",
            ShellCall::MoveChart {
                chart: ChartId(2),
                window: WindowId(2),
            },
        ),
        (
            "call_set_symbol",
            ShellCall::SetSymbol {
                chart: ChartId(2),
                symbol: "BTCUSDT",
            },
        ),
        (
            "call_set_timeframe",
            ShellCall::SetTimeframe {
                chart: ChartId(2),
                timeframe: "4h",
            },
        ),
        (
            "call_set_link_group",
            ShellCall::SetLinkGroup {
                chart: ChartId(2),
                group: Some(LinkGroup(1)),
            },
        ),
        (
            "call_run_command",
            ShellCall::RunCommand {
                window: WindowId(1),
                command: CommandName {
                    plugin: Some("achart.marks"),
                    id: "mark",
                },
                node: Some(7),
            },
        ),
        (
            "call_open_settings",
            ShellCall::OpenSettings {
                node: 7,
                target: SettingsTarget::Chart,
                variant: SettingsVariant::Symbol,
                view: FormView::Full,
            },
        ),
        ("call_plugin_manager", ShellCall::PluginManager),
        ("call_install", ShellCall::Install),
        (
            "call_open_palette",
            ShellCall::OpenPalette {
                window: WindowId(1),
                scope: Some(Scope::Commands),
                anchor: Some(Rect {
                    x: 10.0,
                    y: 20.0,
                    width: 200.0,
                    height: 28.0,
                }),
            },
        ),
    ]
}

/// A window with a chart, a panel and a title-bar area, the shell's keyboard target.
fn window_view() -> WindowView {
    WindowView {
        window: WindowId(1),
        width: 1280.0,
        height: 800.0,
        content: area(0.0, 40.0),
        title_bar: Some(area(80.0, 0.0)),
        charts: vec![WindowChart {
            id: ChartId(2),
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            link: Some(LinkGroup(1)),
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
                connection: Some(ConnectionState::Connected),
                timeframes: vec!["1m".into(), "1h".into()],
            }),
            part: LayoutPart {
                right: 0.5,
                ..LayoutPart::WHOLE
            },
        }],
        panels: vec![WindowPanel {
            node: 3,
            plugin: "achart.watchlist".into(),
            title: "Watchlist".into(),
        }],
        active: Some(ChartId(2)),
        hovered: Some(ChartId(2)),
        keyboard: KeyboardTarget::Shell,
        zone: ZoneLabel {
            name: "Europe/Berlin".into(),
            offset: "UTC+01:00".into(),
        },
    }
}

fn area(x: f32, y: f32) -> Rect {
    Rect {
        x,
        y,
        width: 400.0,
        height: 300.0,
    }
}

/// Lengths and durations of the engine and a plugin, with a name this build doesn't know.
fn theme_values() -> ThemeValues {
    ThemeValues {
        lengths: vec![
            (LengthToken::MediumSpace.name().into(), 9.5),
            ("space.huge".into(), 40.0),
        ],
        durations: vec![("motion.fast".into(), 50)],
        plugin_lengths: vec![("row-gap".into(), 3.0)],
        plugin_durations: vec![("blink".into(), 500)],
    }
}

/// The histogram series' default settings, encoded.
fn histogram_settings() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    Ok(Histogram.settings().defaults().encode()?)
}

/// A frame on a linear y scale.
fn linear_frame() -> Result<Frame, Box<dyn std::error::Error>> {
    Ok(Frame {
        x: XScale::Time(TimeScale::new(
            Timestamp(0),
            Timestamp(60_000),
            Span::new(0.0, 640.0),
        )?),
        y: YScale::Linear(LinearScale::new(
            Span::new(90.0, 110.0),
            Span::new(480.0, 0.0),
        )?),
    })
}

/// A frame on a log y scale.
fn log_frame() -> Result<Frame, Box<dyn std::error::Error>> {
    Ok(Frame {
        x: XScale::Time(TimeScale::new(
            Timestamp(-60_000),
            Timestamp(0),
            Span::new(0.0, 640.0),
        )?),
        y: YScale::Log(LogScale::new(
            Span::new(1.0, 1000.0),
            Span::new(480.0, 0.0),
        )?),
    })
}

/// A frame on a session-time scale: sessions every 10,000 ns, cut to the range as a host cuts
/// them, so their origin isn't their first open.
fn session_frame() -> Result<Frame, Box<dyn std::error::Error>> {
    let every = (-3..10)
        .map(|n| Session {
            open: Timestamp(n * 10_000),
            close: Timestamp(n * 10_000 + 6_000),
        })
        .collect();
    let sessions = Sessions::new(every)?.between(Timestamp(0), Timestamp(60_000));
    Ok(Frame {
        x: XScale::Session(SessionScale::new(
            sessions,
            Timestamp(0),
            Timestamp(60_000),
            Span::new(0.0, 640.0),
        )?),
        y: YScale::Linear(LinearScale::new(
            Span::new(90.0, 110.0),
            Span::new(480.0, 0.0),
        )?),
    })
}

/// A trendline's state, made by the native tool.
fn trendline() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    Ok(Trendline
        .create(Point::new(10.0, 20.0), &linear_frame()?)?
        .state)
}

fn body_drag() -> Drag {
    Drag {
        part: Part::Body,
        from: Point::new(10.0, 20.0),
        to: Point::new(30.0, -5.0),
    }
}

fn responses() -> Result<Seeds, Box<dyn std::error::Error>> {
    let ports = Response::Ports {
        inputs: vec![orders_schema()],
        outputs: vec![every_type()?.schema()],
        optional_inputs: Vec::new(),
    };
    let changes = Response::Changes {
        outputs: vec![
            vec![
                Change::Append(closes(&[3.0])?),
                Change::UpdateLast(closes(&[4.0])?),
            ],
            vec![Change::Reset(every_type()?)],
        ],
        rng: Rng::new(5),
        update_again: false,
    };
    let changes_update_again = Response::Changes {
        outputs: vec![vec![Change::Reset(closes(&[1.0])?)]],
        rng: Rng::new(6),
        update_again: true,
    };
    let optional_input = Response::Ports {
        inputs: vec![every_type()?.schema(), orders_schema()],
        outputs: Vec::new(),
        optional_inputs: vec![0, 1],
    };
    let error = Response::Error("the period must be positive".into());
    let outputs = Response::Outputs(vec![every_type()?.schema(), orders_schema()]);
    Ok(vec![
        ("ports", ports.encode()?),
        ("ports_optional_input", optional_input.encode()?),
        ("changes", changes.encode()?),
        ("changes_update_again", changes_update_again.encode()?),
        ("error", error.encode()?),
        ("outputs", outputs.encode()?),
        (
            "created",
            Response::Created(Trendline.create(Point::new(1.0, 2.0), &log_frame()?)?).encode()?,
        ),
        ("dragged", Response::Dragged(trendline()?).encode()?),
        (
            "drawn",
            Response::Drawn(Trendline.draw(&trendline()?, &linear_frame()?, Look::Selected)?)
                .encode()?,
        ),
        (
            "drawn_other_commands",
            Response::Drawn(other_commands()).encode()?,
        ),
        ("bound", Response::Bound(volume_profile_bound()).encode()?),
        ("fed", Response::Fed.encode()?),
        (
            "series_drawn",
            Response::SeriesDrawn(achart_series::Drawn {
                commands: other_commands().commands,
                shapes: vec![
                    RowShape {
                        row: 0,
                        shape: Shape::Disc {
                            center: Point::new(1.0, 2.0),
                            radius: 3.0,
                        },
                    },
                    RowShape {
                        row: 99_999,
                        shape: Shape::Segment([Point::new(0.0, 0.0), Point::new(5.0, -5.0)]),
                    },
                ],
            })
            .encode()?,
        ),
        ("done", PanelResponse::Done.encode()?),
        (
            "viewed",
            PanelResponse::Viewed(Viewed {
                commands: other_commands().commands,
                title: "Watchlist".into(),
                text_area: Some(TextArea {
                    field: Rect {
                        x: 8.0,
                        y: 4.0,
                        width: 120.0,
                        height: 20.0,
                    },
                    caret: Rect {
                        x: 40.0,
                        y: 6.0,
                        width: 1.0,
                        height: 16.0,
                    },
                }),
                popover: Some(Popover {
                    rect: Rect {
                        x: 8.0,
                        y: 24.0,
                        width: 120.0,
                        height: 80.0,
                    },
                    commands: other_commands().commands,
                }),
            })
            .encode()?,
        ),
        (
            "handled",
            PanelResponse::Handled(Handled {
                used: true,
                redraw: true,
                wake: false,
                cursor: Cursor::Text,
            })
            .encode()?,
        ),
        (
            "shell_viewed",
            ShellResponse::Viewed(ShellViewed {
                items: vec![
                    Item::Drawing {
                        step: 1,
                        commands: other_commands().commands,
                        regions: vec![area(0.0, 0.0)],
                    },
                    Item::Charts {
                        area: area(0.0, 40.0),
                        chart: None,
                        legend: Some(Point::new(16.0, 64.0)),
                        header_width: Some(210.0),
                        by_chart: vec![ChartHeader {
                            chart: ChartId(1),
                            legend: None,
                            header_width: Some(90.0),
                        }],
                    },
                    Item::Panel {
                        node: 3,
                        area: area(400.0, 40.0),
                        step: 1,
                    },
                ],
                text_area: None,
            })
            .encode()?,
        ),
        ("shell_saved", ShellResponse::Saved(vec![0x90]).encode()?),
    ])
}

/// Every host call tag (0 to 33) and its sub-variants, verified to round-trip byte-for-byte.
fn host_calls() -> Result<Seeds, Box<dyn std::error::Error>> {
    let mut calls = log_and_storage_host_calls();
    calls.extend(network_host_calls());
    calls.extend(bus_service_and_text_host_calls());
    calls.extend(
        shell_call_requests()
            .into_iter()
            .map(|(name, call)| (name, HostRequest::Shell(call))),
    );
    calls.extend(extra_shell_host_calls());
    let mut seeds = Vec::with_capacity(calls.len());
    for (name, call) in calls {
        let bytes = call.encode()?;
        let decoded = HostRequest::decode(&bytes)?;
        assert_eq!(
            decoded.encode()?,
            bytes,
            "host_call seed {name} round-trips"
        );
        seeds.push((name, bytes));
    }
    Ok(seeds)
}

fn log_and_storage_host_calls() -> Vec<(&'static str, HostRequest<'static>)> {
    vec![
        (
            "log_error",
            HostRequest::Log {
                level: LogLevel::Error,
                message: "",
            },
        ),
        (
            "log_info",
            HostRequest::Log {
                level: LogLevel::Info,
                message: "warming up",
            },
        ),
        (
            "log_trace",
            HostRequest::Log {
                level: LogLevel::Trace,
                message: "tick",
            },
        ),
        ("storage_get", HostRequest::StorageGet { key: "cache" }),
        (
            "storage_set",
            HostRequest::StorageSet {
                key: "cache",
                value: &[1, 2, 3],
            },
        ),
        (
            "storage_set_empty",
            HostRequest::StorageSet {
                key: "",
                value: &[],
            },
        ),
        (
            "storage_delete",
            HostRequest::StorageDelete { key: "cache" },
        ),
        ("storage_keys", HostRequest::StorageKeys),
        ("forget_zero", HostRequest::Forget { id: 0 }),
        ("forget_max", HostRequest::Forget { id: u64::MAX }),
    ]
}

fn network_host_calls() -> Vec<(&'static str, HostRequest<'static>)> {
    vec![
        (
            "http_get",
            HostRequest::Http {
                method: HttpMethod::Get,
                url: "https://api.example.com/bars",
                headers: Vec::new(),
                body: &[],
                secrets: Vec::new(),
            },
        ),
        (
            "http_post_secrets",
            HostRequest::Http {
                method: HttpMethod::Post,
                url: "https://api.example.com/orders?limit=5",
                headers: vec![("accept", "application/json"), ("x-empty", "")],
                body: b"{}",
                secrets: all_secret_uses(),
            },
        ),
        (
            "http_delete",
            HostRequest::Http {
                method: HttpMethod::Delete,
                url: "",
                headers: Vec::new(),
                body: &[],
                secrets: Vec::new(),
            },
        ),
        (
            "connect",
            HostRequest::Connect {
                url: "wss://stream.example.com/trades",
                protocols: vec!["v2", "v1"],
                secrets: vec![SecretUse::Insert {
                    secret: "listen-key",
                    place: SecretPlace::Query("key"),
                }],
            },
        ),
        (
            "connect_empty",
            HostRequest::Connect {
                url: "",
                protocols: Vec::new(),
                secrets: Vec::new(),
            },
        ),
        (
            "send_text",
            HostRequest::Send {
                id: 3,
                message: SocketMessage::Text("subscribe $KEY"),
                secrets: vec![SecretUse::Insert {
                    secret: "api-key",
                    place: SecretPlace::Marker("$KEY"),
                }],
            },
        ),
        (
            "send_binary",
            HostRequest::Send {
                id: u64::MAX,
                message: SocketMessage::Binary(&[0, 255]),
                secrets: Vec::new(),
            },
        ),
        (
            "send_text_empty",
            HostRequest::Send {
                id: 0,
                message: SocketMessage::Text(""),
                secrets: Vec::new(),
            },
        ),
        (
            "event_stream",
            HostRequest::EventStream {
                url: "https://stream.example.com/events",
                headers: vec![("authorization", "Bearer t"), ("last-event-id", "41")],
                secrets: vec![SecretUse::Insert {
                    secret: "api-key",
                    place: SecretPlace::Header("x-api-key"),
                }],
            },
        ),
        (
            "event_stream_empty",
            HostRequest::EventStream {
                url: "",
                headers: Vec::new(),
                secrets: Vec::new(),
            },
        ),
    ]
}

/// Covers every `SecretUse`, `SecretPlace`, `KeyForm`, `MacAlgorithm`, `MessagePart` and
/// `SignatureEncoding` variant.
fn all_secret_uses() -> Vec<SecretUse<'static>> {
    vec![
        SecretUse::Insert {
            secret: "api-key",
            place: SecretPlace::Header("x-api-key"),
        },
        SecretUse::Insert {
            secret: "listen-key",
            place: SecretPlace::Query("apikey"),
        },
        SecretUse::Insert {
            secret: "body-key",
            place: SecretPlace::Marker("$KEY"),
        },
        SecretUse::Sign(Signature {
            key: "api-secret",
            key_form: KeyForm::Utf8,
            algorithm: MacAlgorithm::HmacSha256,
            message: vec![
                MessagePart::Bytes(b"POST/orders"),
                MessagePart::Token("api-key"),
            ],
            encoding: SignatureEncoding::LowerHex,
            place: SecretPlace::Header("x-sign"),
        }),
        SecretUse::Sign(Signature {
            key: "kraken-secret",
            key_form: KeyForm::Base64,
            algorithm: MacAlgorithm::HmacSha512,
            message: Vec::new(),
            encoding: SignatureEncoding::UpperHex,
            place: SecretPlace::Query("sig"),
        }),
        SecretUse::Sign(Signature {
            key: "b64-secret",
            key_form: KeyForm::Base64,
            algorithm: MacAlgorithm::HmacSha256,
            message: vec![MessagePart::Token("api-key")],
            encoding: SignatureEncoding::Base64,
            place: SecretPlace::Marker("$SIG"),
        }),
    ]
}

fn bus_service_and_text_host_calls() -> Vec<(&'static str, HostRequest<'static>)> {
    vec![
        (
            "publish",
            HostRequest::Publish {
                topic: "alert",
                message: &[0x92, 1, 0xa0],
            },
        ),
        (
            "publish_empty",
            HostRequest::Publish {
                topic: "",
                message: &[],
            },
        ),
        ("subscribe", HostRequest::Subscribe { topic: "alert" }),
        (
            "call_service",
            HostRequest::CallService {
                service: "symbols.search",
                request: &[0xa3, b'B', b'T', b'C'],
            },
        ),
        (
            "call_service_empty",
            HostRequest::CallService {
                service: "",
                request: &[],
            },
        ),
        (
            "serve",
            HostRequest::Serve {
                service: "symbols.search",
            },
        ),
        (
            "respond",
            HostRequest::Respond {
                request: 0,
                response: &[0x90],
            },
        ),
        (
            "respond_empty",
            HostRequest::Respond {
                request: u64::MAX,
                response: &[],
            },
        ),
        ("handle_commands", HostRequest::HandleCommands),
        (
            "command_state",
            HostRequest::CommandState {
                command: "show-marks",
                on: true,
            },
        ),
        (
            "command_availability",
            HostRequest::CommandAvailability {
                command: "toggle-tools",
                availability: Availability::Hidden,
            },
        ),
        (
            "write_clipboard",
            HostRequest::WriteClipboard { text: "BTCUSD" },
        ),
        (
            "connection_state",
            HostRequest::ConnectionState(ConnectionState::Reconnecting),
        ),
        ("quoted_entries", HostRequest::QuotedEntries),
        (
            "report_quotes",
            HostRequest::ReportQuotes { report: b"report" },
        ),
        (
            "request_order_replace",
            HostRequest::RequestOrder(EncodedOrder::new(
                OrderRequest::Replace {
                    order: OrderName {
                        strategy: false,
                        time: Timestamp(-1),
                        id: 1 << 32,
                    },
                    with: NewOrder {
                        limit: Some(90.0),
                        stop: Some(95.0),
                        until: Some(NewOrder::UNTIL_CANCELLED),
                        closes: true,
                        stop_loss: Some(80.0),
                        take_profit: Some(120.0),
                        ..NewOrder::market(-1.0)
                    },
                },
                Some(Rect {
                    x: 1.0,
                    y: 2.0,
                    width: 30.0,
                    height: 4.0,
                }),
            )),
        ),
        (
            "request_order_close",
            HostRequest::RequestOrder(EncodedOrder::new(OrderRequest::Close, None)),
        ),
        ("can_order", HostRequest::CanOrder),
        (
            "measure_text_mono",
            HostRequest::MeasureText(Run {
                content: "Buy 100 →",
                size: 13.0,
                font: Font::Token(FontToken::Mono),
                weight: Weight::Token(WeightToken::Strong),
            }),
        ),
        (
            "measure_text_ui",
            HostRequest::MeasureText(Run {
                content: "Close",
                size: 12.0,
                font: Font::Token(FontToken::Ui),
                weight: Weight::Token(WeightToken::Text),
            }),
        ),
        (
            "measure_text_label",
            HostRequest::MeasureText(Run {
                content: "EMA",
                size: 11.0,
                font: Font::Token(FontToken::Ui),
                weight: Weight::Token(WeightToken::Label),
            }),
        ),
        (
            "measure_text_axis",
            HostRequest::MeasureText(Run {
                content: "97 512.40",
                size: 11.5,
                font: Font::Token(FontToken::Axis),
                weight: Weight::Token(WeightToken::Selected),
            }),
        ),
        (
            "measure_text_number_nan",
            HostRequest::MeasureText(Run {
                content: "",
                size: f32::NAN,
                font: Font::Token(FontToken::Ui),
                weight: Weight::Number(650),
            }),
        ),
    ]
}

/// Additional shell call variants covering nil fields and alternate enum values.
fn extra_shell_host_calls() -> Vec<(&'static str, HostRequest<'static>)> {
    vec![
        (
            "call_keyboard_target_shell",
            HostRequest::Shell(ShellCall::KeyboardTarget {
                window: WindowId(1),
                target: KeyboardTarget::Shell,
            }),
        ),
        (
            "call_keyboard_target_chart",
            HostRequest::Shell(ShellCall::KeyboardTarget {
                window: WindowId(1),
                target: KeyboardTarget::Chart(ChartId(2)),
            }),
        ),
        (
            "call_split_chart_after",
            HostRequest::Shell(ShellCall::SplitChart {
                chart: ChartId(2),
                direction: Direction::LeftToRight,
                place: Place::After,
            }),
        ),
        (
            "call_set_link_group_none",
            HostRequest::Shell(ShellCall::SetLinkGroup {
                chart: ChartId(2),
                group: None,
            }),
        ),
        (
            "call_run_command_app",
            HostRequest::Shell(ShellCall::RunCommand {
                window: WindowId(1),
                command: CommandName {
                    plugin: None,
                    id: "save",
                },
                node: None,
            }),
        ),
        (
            "call_open_settings_preset",
            HostRequest::Shell(ShellCall::OpenSettings {
                node: 7,
                target: SettingsTarget::Preset,
                variant: SettingsVariant::SymbolAndTimeframe,
                view: FormView::Primary,
            }),
        ),
        (
            "call_open_palette_unscoped",
            HostRequest::Shell(ShellCall::OpenPalette {
                window: WindowId(1),
                scope: None,
                anchor: None,
            }),
        ),
    ]
}

/// What a volume profile binds: bars keyed by time and a profile keyed by price, with values
/// to fit and a legend.
fn volume_profile_bound() -> Bound {
    let profile = Schema {
        columns: vec![ColumnSpec::new("volume", ColumnType::F64)],
        key: Some(ColumnType::F64),
        tags: Vec::new(),
    };
    Bound {
        inputs: vec![orders_schema(), profile],
        fit: AxisFit {
            columns: vec![FitColumn {
                input: 1,
                column: "price".into(),
            }],
            include: vec![0.0, f64::INFINITY],
        },
        legend: vec![LegendValue {
            input: 0,
            column: "close".into(),
            label: "C".into(),
            paint: Paint::Raised(ColorToken::Line, 1),
        }],
    }
}

/// The commands and shapes a trendline doesn't draw, with the text in a clip.
fn other_commands() -> Drawn {
    let corner = Point::new(-1.5, 2.0);
    Drawn {
        commands: vec![
            Command::FillTriangles {
                color: Color::rgb(1, 2, 3).into(),
                triangles: vec![[corner, Point::new(4.0, 5.0), Point::new(6.0, -7.0)]],
            },
            Command::FillRects {
                color: Paint::Surface(1),
                rects: vec![Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 3.0,
                    height: 2.0,
                }],
            },
            Command::Polyline {
                stroke: Stroke {
                    color: Paint::Raised(ColorToken::Line, 2),
                    width: Length::Pixels(1.5),
                    dash: Dash::SOLID,
                },
                points: vec![corner, Point::new(f32::NAN, 0.0)],
            },
            Command::Clip {
                offset: corner,
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 40.0,
                    height: 12.0,
                },
                commands: vec![Command::Text {
                    origin: corner,
                    content: "label".into(),
                    size: LengthToken::TextMd.into(),
                    color: ColorToken::Text.into(),
                    font: FontToken::Ui.into(),
                    weight: WeightToken::Text.into(),
                }],
            },
        ],
        parts: vec![PartShape {
            part: Part::Handle(3),
            shape: Shape::Rect(Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: -8.0,
            }),
        }],
    }
}

/// A schema keyed by time, with both order tags.
fn orders_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: vec!["orders".into(), "orders-live".into()],
    }
}

fn settings() -> Result<Seeds, Box<dyn std::error::Error>> {
    let every_type = Settings::new()
        .with("on", true)
        .with("period", -3_i64)
        .with("big", i64::MAX)
        .with("start", 1.5)
        .with("column", "close");
    Ok(vec![
        ("sma", sma_settings().encode()?),
        ("every_type", every_type.encode()?),
    ])
}

fn quotes_reports() -> Result<Seeds, Box<dyn std::error::Error>> {
    let quote = Quote {
        price: 64_000.5,
        decimals: 1,
        change: Some(QuoteChange {
            amount: -120.5,
            since: QuoteSince::DayBefore,
        }),
        traded_at: Some(Timestamp(1_700_000_000_000_000_000)),
    };
    let refused = QuoteAnswer::Refused {
        message: "needs a key".into(),
    };
    let report = Report {
        licence: Licence::default(),
        answers: vec![
            EntryAnswer::new("BTC/USD", QuoteAnswer::Quote(quote)),
            EntryAnswer::new("GONE/USD", QuoteAnswer::Unknown),
            EntryAnswer::new("AAPLx/USD", refused),
        ],
    };
    Ok(vec![("report", report.encode()?)])
}

fn catalog_answers() -> Result<Seeds, Box<dyn std::error::Error>> {
    let symbol = Entry {
        id: "binance:BTCUSDT".into(),
        title: "BTC/USDT".into(),
        detail: "Spot".into(),
        kind: EntryKind::Symbol("BTCUSDT".into()),
        settings: Settings::new().with("symbol", "BTCUSDT"),
        timeframes: vec![
            Timeframe {
                count: 1,
                unit: TimeUnit::Minutes,
                settings: Settings::new().with("interval", "1m"),
            },
            Timeframe {
                count: 1,
                unit: TimeUnit::Months,
                settings: Settings::new().with("interval", "1M"),
            },
        ],
    };
    let file = Entry {
        id: "prices.csv".into(),
        title: "prices.csv".into(),
        detail: String::new(),
        kind: EntryKind::File,
        settings: Settings::new().with("path", "prices.csv"),
        timeframes: Vec::new(),
    };
    let metric = Entry {
        id: "tps".into(),
        title: "Ticks per second".into(),
        detail: String::new(),
        kind: EntryKind::Metric,
        settings: Settings::new().with("scale", 1.5),
        timeframes: vec![Timeframe {
            count: 100,
            unit: TimeUnit::Ticks,
            settings: Settings::new(),
        }],
    };
    let page = CatalogAnswer::Page(Page {
        entries: vec![symbol, file, metric],
        next: Some(b"cursor".to_vec()),
    });
    let last = CatalogAnswer::Page(Page {
        entries: Vec::new(),
        next: None,
    });
    let problem = CatalogAnswer::Problem {
        problem: Problem::Unavailable,
        message: "the exchange didn't answer".into(),
    };
    Ok(vec![
        ("page", page.encode()?),
        ("last_page", last.encode()?),
        ("problem", problem.encode()?),
    ])
}

fn palette_search_answers() -> Result<Seeds, Box<dyn std::error::Error>> {
    let command_args = Settings::new()
        .with("symbol", "BTCUSDT")
        .with("price", 97_500.5)
        .with("repeat", false)
        .with("offset", -10_i64)
        .with("drift", f64::NAN);
    let rows = SearchAnswer::Rows(vec![
        Row {
            id: "alert:btc-97500".into(),
            title: "Alert BTCUSDT at 97,500.5".into(),
            hint: "Alerts".into(),
            action: RowAction::Command {
                command: "create_alert".into(),
                arguments: Some(command_args),
            },
        },
        Row {
            id: "alert:clear".into(),
            title: "Clear alerts".into(),
            hint: "Alerts".into(),
            action: RowAction::Command {
                command: "clear-alerts".into(),
                arguments: None,
            },
        },
        Row {
            id: "sym:btcusdt".into(),
            title: "BTC/USDT".into(),
            hint: String::new(),
            action: RowAction::Symbol("BTCUSDT".into()),
        },
    ]);
    let empty = SearchAnswer::Rows(Vec::new());
    let denied = SearchAnswer::Problem {
        problem: Problem::Denied,
        message: "grant net access to search headlines".into(),
    };
    let unavailable = SearchAnswer::Problem {
        problem: Problem::Unavailable,
        message: String::new(),
    };
    let answers = [
        ("rows", rows),
        ("empty", empty),
        ("problem_denied", denied),
        ("problem_unavailable", unavailable),
    ];
    let mut seeds = Vec::with_capacity(answers.len());
    for (name, answer) in answers {
        let bytes = answer.encode()?;
        let decoded = SearchAnswer::decode(&bytes)?;
        assert_eq!(
            decoded.encode()?,
            bytes,
            "palette_search_answer seed {name} round-trips"
        );
        seeds.push((name, bytes));
    }
    Ok(seeds)
}

fn palette_ask_answers() -> Result<Seeds, Box<dyn std::error::Error>> {
    // Ask plan arguments allow strings past the 64-byte search-argument cap.
    let long_note = "a".repeat(80);
    let plan = AskAnswer::Answer {
        text: "Add an RSI pane, tighten the SMA and focus the chart.".into(),
        plan: Some(vec![
            PlanStep::Command {
                command: "toggle_crosshair".into(),
                arguments: Some(Settings::new().with("note", long_note).with("locked", true)),
            },
            PlanStep::Command {
                command: "reset-zoom".into(),
                arguments: None,
            },
            PlanStep::Add {
                plugin: "achart.sma".into(),
                inputs: Settings::new()
                    .with("period", 21_i64)
                    .with("column", "close")
                    .with("offset", -0.5)
                    .with("smooth", true),
                place: PanePlace::Price,
            },
            PlanStep::Add {
                plugin: "achart.rsi".into(),
                inputs: Settings::new(),
                place: PanePlace::New,
            },
            PlanStep::Set {
                node: 1,
                field: "period".into(),
                value: Setting::Int(14),
            },
            PlanStep::Set {
                node: 1,
                field: "factor".into(),
                value: Setting::F64(2.5),
            },
            PlanStep::Set {
                node: 1,
                field: "multiplier".into(),
                value: Setting::F64(f64::NAN),
            },
            PlanStep::Set {
                node: 2,
                field: "smooth".into(),
                value: Setting::Bool(false),
            },
            PlanStep::Set {
                node: 2,
                field: "column".into(),
                value: Setting::Str("close".into()),
            },
            PlanStep::PluginCommand {
                plugin: "achart.rsi".into(),
                command: "labels".into(),
                arguments: Some(Settings::new().with("size", 2_i64)),
            },
        ]),
    };
    let text_only = AskAnswer::Answer {
        text: "RSI measures the speed of recent price moves.".into(),
        plan: None,
    };
    let empty_plan = AskAnswer::Answer {
        text: String::new(),
        plan: Some(Vec::new()),
    };
    let failed = AskAnswer::Problem {
        problem: Problem::Failed,
        message: "the model returned no answer".into(),
    };
    let denied = AskAnswer::Problem {
        problem: Problem::Denied,
        message: String::new(),
    };
    let answers = [
        ("plan", plan),
        ("text_only", text_only),
        ("empty_plan", empty_plan),
        ("problem_failed", failed),
        ("problem_denied", denied),
    ];
    let mut seeds = Vec::with_capacity(answers.len());
    for (name, answer) in answers {
        let bytes = answer.encode()?;
        let decoded = AskAnswer::decode(&bytes)?;
        assert_eq!(
            decoded.encode()?,
            bytes,
            "palette_ask_answer seed {name} round-trips"
        );
        seeds.push((name, bytes));
    }
    Ok(seeds)
}

/// A schema with every kind of field, as the SDK writes it, with ADR 0062's other parts at
/// their defaults.
const SDK_SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::column("column", "Source", "close", &[ColumnType::F64]),
            StaticField::int("period", "Period", 20, 1..=500, 1),
            StaticField::choice(
                "average",
                "Average",
                "simple",
                &[
                    StaticChoice {
                        value: "simple",
                        label: "Simple",
                    },
                    StaticChoice {
                        value: "exponential",
                        label: "Exponential",
                    },
                ],
            ),
            StaticField::f64("offset", "Offset", -0.5, f64::NEG_INFINITY..=1.0, 0.25),
            StaticField::bool("smooth", "Smooth", true),
        ],
    ),
    StaticGroup::inputs(
        "Style",
        &[
            StaticField::colour("colour", "Colour", "#ff8800"),
            StaticField::colour("token_colour", "Token colour", "{color.series-2}"),
            StaticField::colour("oklch_colour", "OKLCH", "oklch(0.62 0.15 160 / 0.5)"),
            StaticField::line_style("line", "Line", LineStyle::Dashed),
            StaticField::line_style_token("dash", "Dash", "{dash.series-2}"),
            StaticField::text("title", "Title", "MA"),
        ],
    ),
]);

const SDK_SCHEMA_BYTES: [u8; static_len(&SDK_SCHEMA)] = match encode_static(&SDK_SCHEMA) {
    Ok(bytes) => bytes,
    Err(message) => panic!("{}", message),
};

/// Settings schemas in ADR 0062's layout, written by hand to cover dynamic edge cases beside
/// `SDK_SCHEMA`.
fn settings_schemas() -> Seeds {
    let mut average = Pack::default();
    average.array(4).uint(2);
    average.array(2);
    // An input group: a period with a slider and a unit, a bool, and a width while it is on.
    average.array(3).str("Inputs").uint(0).array(3);
    average.array(7).str("period").str("Period");
    average.array(7).uint(0).uint(14).uint(1).uint(100).uint(1);
    average.array(2).uint(2).uint(50).str("bars");
    average.uint(0).str("Bars in the average").nil().bool(false);
    average.array(7).str("bands").str("Bands");
    average.array(2).uint(2).bool(false);
    average.uint(1).str("").nil().bool(false);
    average.array(7).str("width").str("Width");
    average
        .array(7)
        .uint(1)
        .f64(2.0)
        .f64(0.0)
        .f64(f64::INFINITY)
        .f64(0.5);
    average.array(2).f64(0.5).f64(5.0).str("%");
    average
        .uint(2)
        .str("")
        .array(2)
        .str("bands")
        .array(1)
        .bool(true);
    average.bool(false);
    // A style group with a colour and a local title.
    average.array(3).str("Style").uint(1).array(2);
    average.array(7).str("colour").str("Colour");
    average.array(2).uint(5).str("#ff8800");
    average.uint(1).str("").nil().bool(false);
    average.array(7).str("title").str("Title");
    average.array(2).uint(3).str("SMA");
    average.uint(2).str("").nil().bool(true);
    // A preset and a step with every kind of change.
    average.array(1).array(3).str("fast").str("Fast");
    average.map(2).str("period").uint(7).str("bands").bool(true);
    average.array(1).array(4).uint(2);
    average.array(1).array(2).str("length").str("period");
    average.array(3);
    average
        .array(3)
        .uint(0)
        .str("bands")
        .array(1)
        .array(2)
        .str("on")
        .bool(true);
    average
        .array(5)
        .uint(1)
        .str("width")
        .f64(100.0)
        .f64(0.0)
        .bool(true);
    average.array(3).uint(2).str("slow").str("period");
    average.array(1).str("title");
    vec![
        ("average", average.0),
        ("empty", vec![0x94, 0x01, 0x90, 0x90, 0x90]),
        ("sdk", SDK_SCHEMA_BYTES.to_vec()),
    ]
}

/// A MessagePack writer of the small values a seed needs: arrays and maps of up to 15 items,
/// strs of up to 31 bytes and integers from 0 to 127, each in its one-byte form.
#[derive(Default)]
struct Pack(Vec<u8>);

impl Pack {
    fn array(&mut self, len: u8) -> &mut Self {
        assert!(len < 16, "a fixarray");
        self.0.push(0x90 | len);
        self
    }

    fn map(&mut self, len: u8) -> &mut Self {
        assert!(len < 16, "a fixmap");
        self.0.push(0x80 | len);
        self
    }

    fn str(&mut self, value: &str) -> &mut Self {
        let len = u8::try_from(value.len()).expect("a short str");
        assert!(len < 32, "a fixstr");
        self.0.push(0xa0 | len);
        self.0.extend(value.as_bytes());
        self
    }

    fn uint(&mut self, value: u8) -> &mut Self {
        assert!(value < 128, "a positive fixint");
        self.0.push(value);
        self
    }

    fn f64(&mut self, value: f64) -> &mut Self {
        self.0.push(0xcb);
        self.0.extend(value.to_be_bytes());
        self
    }

    fn bool(&mut self, value: bool) -> &mut Self {
        self.0.push(if value { 0xc3 } else { 0xc2 });
        self
    }

    fn nil(&mut self) -> &mut Self {
        self.0.push(0xc0);
        self
    }
}

fn manifests() -> Seeds {
    const SMA: StaticManifest = StaticManifest {
        id: "achart.sma",
        version: "0.1.0",
        roles: &[Role::Compute],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    const NAMED: StaticManifest = SMA.with_name("Simple Moving Average");
    const ICON: StaticManifest = SMA.with_icon("trend-line");
    const CLAIMS: StaticManifest = SMA
        .with_author("Kite Labs")
        .with_summary("Footprint and delta per bar");
    const EVERY_PERMISSION: StaticManifest = StaticManifest {
        permissions: &[
            StaticPermission::Net(&["api.example.com", "ws.example.com"]),
            StaticPermission::Storage,
            StaticPermission::Secrets(&["api-key"]),
            StaticPermission::Orders(Orders::Live),
            StaticPermission::ReadGraph,
            StaticPermission::Notify,
            StaticPermission::Clipboard,
            StaticPermission::FilesPick,
            StaticPermission::Bus {
                publish: &["alert"],
                subscribe: &["selection"],
            },
            StaticPermission::UserHosts,
        ],
        roles: &[Role::Compute, Role::Sink],
        ..SMA
    };
    const SMA_BYTES: [u8; SMA.encoded_len()] = match SMA.encode() {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    const NAMED_BYTES: [u8; NAMED.encoded_len()] = match NAMED.encode() {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    const ICON_BYTES: [u8; ICON.encoded_len()] = match ICON.encode() {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    const CLAIMS_BYTES: [u8; CLAIMS.encoded_len()] = match CLAIMS.encode() {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    const EVERY_PERMISSION_BYTES: [u8; EVERY_PERMISSION.encoded_len()] =
        match EVERY_PERMISSION.encode() {
            Ok(bytes) => bytes,
            Err(message) => panic!("{}", message),
        };
    vec![
        ("sma", SMA_BYTES.to_vec()),
        ("named", NAMED_BYTES.to_vec()),
        ("icon", ICON_BYTES.to_vec()),
        ("claims", CLAIMS_BYTES.to_vec()),
        ("every_permission", EVERY_PERMISSION_BYTES.to_vec()),
    ]
}

/// Minimal modules: the header, a type section, and the manifest in a custom section.
fn modules(manifests: &Seeds) -> Seeds {
    manifests
        .iter()
        .map(|(name, manifest)| {
            let mut custom = leb128(SECTION.len());
            custom.extend_from_slice(SECTION.as_bytes());
            custom.extend_from_slice(manifest);
            let mut module = b"\0asm\x01\0\0\0".to_vec();
            module.extend(section(1, &[0]));
            module.extend(section(0, &custom));
            (*name, module)
        })
        .collect()
}

/// A packed region, little-endian, then the memory it points into.
fn plugin_memory() -> Seeds {
    let region = |ptr: u32, len: u32| (u64::from(ptr) << 32) + u64::from(len);
    let with_memory = |packed: u64| {
        let mut bytes = packed.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"hello, plugin");
        bytes
    };
    vec![
        ("inside", with_memory(region(7, 6))),
        ("empty", with_memory(region(0, 0))),
        ("past_the_end", with_memory(region(10, 4))),
        ("claims_4_gib", with_memory(region(0, u32::MAX))),
    ]
}

fn sma_settings() -> Settings {
    Settings::new()
        .with("period", 20_i64)
        .with("column", "close")
}

fn closes(values: &[f64]) -> Result<Dataset, Box<dyn std::error::Error>> {
    let times = (0..values.len())
        .map(|row| i64::try_from(row).map(Timestamp))
        .collect::<Result<_, _>>()?;
    Ok(Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )?)
}

/// Three rows with a column of each type, two of them with a missing value and two with
/// metadata.
fn every_type() -> Result<Dataset, Box<dyn std::error::Error>> {
    let symbols = StrValues::from_strs(["BTC", "ETH", "BTC"]).ok_or("too many strs")?;
    Ok(Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2), Timestamp(3)]),
            ),
            Column::new("close", ColumnValues::F64(vec![1.5, -0.0, f64::INFINITY])).with_meta(
                ColumnMeta {
                    precision: Precision::Step(0.5),
                    unit: Unit::Label(String::from("USD")),
                    licence: Licence {
                        export: LicenceRule::Allowed,
                        redistribute: LicenceRule::Forbidden,
                    },
                },
            ),
            Column::with_validity(
                "volume",
                ColumnValues::I64(vec![10, 0, -1]),
                Validity::from_bools([true, false, true]),
            )
            .with_meta(ColumnMeta {
                precision: Precision::Decimals(1),
                unit: Unit::Percent,
                licence: Licence::default(),
            }),
            Column::with_validity(
                "symbol",
                ColumnValues::Str(symbols),
                Validity::from_bools([false, true, true]),
            ),
            Column::new("up", ColumnValues::Bool(vec![true, false, true])),
        ],
        Some("time"),
    )?)
}

fn section(id: u8, contents: &[u8]) -> Vec<u8> {
    let mut bytes = vec![id];
    bytes.extend(leb128(contents.len()));
    bytes.extend_from_slice(contents);
    bytes
}

fn leb128(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}
