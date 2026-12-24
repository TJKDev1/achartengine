//! What the shell's Installed and View carry for its chrome: chord labels for this platform, the
//! tool plugins and the active tool, the time zone, the readout's parts, and each chart's
//! source with its connection state (ADR 0064's amendment for #684 to #689).

use achart_abi::commands::{Availability, Command as AppCommand};
use achart_abi::manifest::{Role, SECTION, StaticManifest};
use achart_abi::shell::{ChartSource, Installed, ToolPlugin, ZoneLabel};
use achart_abi::{ConnectionState, SettingsCodec as _};
use achart_chart::ChartView;
use achart_core::{ChartId, NodeId, PaneId, Timestamp, Walked, WindowId};
use achart_draw::Command;
use achart_draw::input::{Key, Modifiers, NamedKey};
use achart_draw::theme::ColorToken;
use achart_host::{Chord, ChordKey, Commands, Keybinding, read_manifest, with_section};
use achart_ui::Icon;
use achart_view::{Chart, OffsetChange, PaneLayout, ZoneOffsets};

use super::calls::{attach_price_series, redo, show_close, undo};
use super::{App, SHELL, key_press, moved, press, release};
use crate::host::tests::{no_settings, wake_and_step, wasm};
use crate::keymap::{Platform, chord_label};
use crate::{CommandRef, CommandRun, Owner, PaletteSources, WindowKey, YourDefaults};
use crate::{DesktopError, KeyOverrides, Keymap, TimeZone};

/// The trendline tool plugin's id, and its name: it declares no display name.
pub(super) const TRENDLINE: &str = "achart.trendline";

/// An app with the test shell, the trendline tool loaded and Installed sent with no commands.
pub(super) fn app_with_trendline(test: &str) -> App {
    let mut app = App::new(test, true);
    let id = app
        .host
        .load_tool_plugin(&wasm("achart-plugin-trendline"))
        .unwrap();
    assert_eq!(id, TRENDLINE);
    app.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    app
}

/// What the test shell logs for its `report` command, run in window 0.
fn reported(app: &mut App) -> String {
    let _cleared = app.host.logs().take();
    assert!(app.host.shell_command(WindowId(0), "report"));
    let lines: Vec<String> = app
        .host
        .logs()
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(lines.len(), 1, "one report: {lines:?}");
    lines.into_iter().next().unwrap()
}

#[test]
fn installed_labels_each_chord_for_this_platform() {
    let mut app = App::new("shell-chord-labels", true);
    let chord = |shift: bool, key: &str| Chord {
        modifiers: if shift {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        },
        primary: true,
        key: ChordKey::Character(key.into()),
    };
    let chords = [chord(false, "k"), chord(true, "p")];
    let commands = Commands {
        commands: vec![AppCommand::new("palette", "Command palette")],
        keybindings: chords
            .iter()
            .map(|chord| Keybinding {
                chord: chord.clone(),
                command: "palette".into(),
            })
            .collect(),
        menu: Vec::new(),
    };
    let keymap = Keymap::new(&commands, &[], &KeyOverrides::default());
    let installed = app.host.installed(&commands, &keymap, &[]);
    let listed = &installed.commands[0];
    assert_eq!(listed.chords, chords, "the keymap's order");
    let labels: Vec<String> = chords
        .iter()
        .map(|chord| chord_label(chord, Platform::current()))
        .collect();
    assert_eq!(listed.chord_labels, labels, "one label a chord, in order");

    app.host.shell_installed(&commands, &keymap, &[]);
    assert!(
        reported(&mut app).contains(&format!("palette={}", labels[0])),
        "the shell got the first label as the shortcut"
    );
}

#[test]
fn installed_lists_the_tool_plugins_and_the_active_tool() {
    let mut app = app_with_trendline("shell-tools");
    let sent = app.host.shell_installed_sent().unwrap();
    assert_eq!(
        sent.tools,
        [ToolPlugin {
            plugin: TRENDLINE.into(),
            name: TRENDLINE.into(),
            icon: Some("trend-line".into()),
        }]
    );
    let icon = sent.tools[0].icon.as_deref().and_then(Icon::from_name);
    assert_eq!(icon, Some(Icon::TREND_LINE), "the set has the icon");
    assert_eq!(sent.active_tool, None, "no tool is active yet");
    assert_eq!(
        reported(&mut app),
        format!("tools: {TRENDLINE}={TRENDLINE} trend-line; active: -; shortcuts: ")
    );

    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert_eq!(app.host.active_tool(), Some(TRENDLINE));
    assert!(reported(&mut app).contains(&format!("active: {TRENDLINE};")));
}

#[test]
fn a_tool_with_an_icon_this_host_lacks_loads_and_keeps_its_name() {
    const NEWER: StaticManifest = StaticManifest {
        id: "test.newer-tool",
        version: "1.0.0",
        roles: &[Role::Tool],
        permissions: &[],
        name: Some("Newer"),
        icon: Some("from-a-newer-set"),
        ..StaticManifest::BLANK
    };
    const BYTES: Result<[u8; NEWER.encoded_len()], &str> = NEWER.encode();
    let trendline = wasm("achart-plugin-trendline");
    let newer = with_section(&trendline, SECTION, &BYTES.unwrap()).unwrap();

    let mut app = app_with_trendline("shell-newer-icon");
    app.host.load_tool_plugin(&newer).unwrap();
    app.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    let sent = app.host.shell_installed_sent().unwrap();
    assert_eq!(
        sent.tools[1],
        ToolPlugin {
            plugin: "test.newer-tool".into(),
            name: "Newer".into(),
            icon: Some("from-a-newer-set".into()),
        }
    );
    assert_eq!(Icon::from_name("from-a-newer-set"), None);
}

#[test]
fn the_shell_gets_the_tool_it_selected_or_cleared_before_the_next_view() {
    let mut app = app_with_trendline("shell-draw-line");
    let (key, _) = app.chart_window();
    for (command, expected) in [("draw-line", Some(TRENDLINE)), ("clear-tool", None)] {
        assert!(app.windows.shell_command(&mut app.host, key, command));
        assert_eq!(app.host.active_tool(), expected);
        let active = expected.unwrap_or("-");
        assert!(reported(&mut app).contains(&format!("active: {active};")));
    }
}

#[test]
fn the_app_can_offer_a_tool_command_only_for_a_loaded_tool() {
    let app = app_with_trendline("shell-tool-availability");
    for (id, availability) in [
        ("tool.use.achart.trendline", Availability::Enabled),
        ("tool.use.achart.ray", Availability::Hidden),
        ("achart.ray", Availability::Enabled),
    ] {
        assert_eq!(
            app.host.command_availability(None, id),
            availability,
            "{id}"
        );
    }
    assert_eq!(
        app.host
            .command_availability(Some(SHELL), "tool.use.achart.ray"),
        Availability::Enabled
    );
}

#[test]
fn missing_tools_stay_out_of_the_palette_and_cannot_run_from_a_chord() {
    let mut app = app_with_trendline("shell-missing-tool");
    let (key, _) = app.chart_window();
    let commands = Commands {
        commands: vec![
            AppCommand::new("tool.use.achart.trendline", "Line"),
            AppCommand::new("tool.use.achart.ray", "Ray"),
        ],
        ..Commands::default()
    };
    let sources =
        PaletteSources::commands(&app.host, &commands, &Keymap::default(), Platform::Windows);
    assert_eq!(sources.app_commands.len(), 1);
    assert_eq!(
        sources.app_commands[0].command.id,
        "tool.use.achart.trendline"
    );
    for (command, expected) in [
        ("tool.use.achart.trendline", Ok(CommandRun::App)),
        (
            "tool.use.achart.ray",
            Err(achart_host::InvokeError::Unavailable(Availability::Hidden)),
        ),
    ] {
        let name = CommandRef {
            owner: Owner::App,
            command: command.into(),
        };
        assert_eq!(app.host.run_command(WindowId(key.0), &name), expected);
        assert_eq!(app.windows.run_command(&mut app.host, key, &name), expected);
    }
}

#[test]
fn changing_the_active_tool_sends_installed_again() {
    let mut app = app_with_trendline("shell-active-tool");
    let (key, _) = app.chart_window();
    app.draw(key);
    let views = app.host.shell_views();
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(
        app.host
            .shell_installed_sent()
            .unwrap()
            .is_active_tool(TRENDLINE)
    );
    app.draw(key);
    assert_eq!(app.host.shell_views(), views + 1, "the shell draws again");

    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views + 1,
        "the same tool again sends nothing"
    );

    app.host.set_active_tool(None).unwrap();
    assert_eq!(app.host.shell_installed_sent().unwrap().active_tool, None);
    app.draw(key);
    assert_eq!(app.host.shell_views(), views + 2, "no tool sends it again");
}

#[test]
fn only_a_loaded_tool_plugin_becomes_active() {
    let mut app = app_with_trendline("shell-unknown-tool");
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    for (tool, case) in [("achart.ray", "not loaded"), (SHELL, "loaded, not a tool")] {
        assert!(
            matches!(
                app.host.set_active_tool(Some(tool)),
                Err(DesktopError::NotATool(id)) if id == tool
            ),
            "{case}"
        );
    }
    assert_eq!(
        app.host.active_tool(),
        Some(TRENDLINE),
        "it stays as it was"
    );
}

#[test]
fn only_a_tool_plugin_loads_as_one() {
    let mut app = app_with_trendline("shell-load-tool");
    let shell = wasm("achart-test-plugin-shell");
    let id = read_manifest(&shell).unwrap().id;
    assert!(matches!(
        app.host.load_tool_plugin(&shell),
        Err(DesktopError::NotATool(refused)) if refused == id
    ));
    assert!(matches!(
        app.host.load_tool_plugin(&wasm("achart-plugin-trendline")),
        Err(DesktopError::AlreadyLoaded(refused)) if refused == TRENDLINE
    ));
    let installed = app
        .host
        .installed(&Commands::default(), &Keymap::default(), &[]);
    assert_eq!(installed.tools.len(), 1, "{installed:?}");
}

#[test]
fn a_restarted_shell_gets_the_active_tool() {
    let mut app = app_with_trendline("shell-restart-tool");
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(app.host.restart_shell_in_place());
    assert!(
        reported(&mut app).contains(&format!("active: {TRENDLINE};")),
        "the new instance got the Installed with it"
    );
}

#[test]
fn a_tool_the_shell_hasnt_heard_of_stays_unmarked_until_installed() {
    let mut app = App::new("shell-tool-later", true);
    app.host
        .load_tool_plugin(&wasm("achart-plugin-trendline"))
        .unwrap();
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert_eq!(app.host.shell_failure(), None, "nothing it can't decode");
    let sent: &Installed = app.host.shell_installed_sent().unwrap();
    assert_eq!(
        (sent.tools.len(), sent.active_tool.as_deref()),
        (0, None),
        "its Installed doesn't list the tool"
    );

    app.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    assert!(
        app.host
            .shell_installed_sent()
            .unwrap()
            .is_active_tool(TRENDLINE)
    );
}

/// When Berlin's clocks go back in 2026, from UTC+2 to UTC+1: 2026-10-25 01:00 UTC.
const BERLIN_WINTER: Timestamp = Timestamp(1_792_890_000_000_000_000);

fn berlin() -> TimeZone {
    let change = OffsetChange {
        at: BERLIN_WINTER,
        offset_seconds: 3600,
    };
    TimeZone {
        name: "Europe/Berlin".into(),
        offsets: ZoneOffsets::new(2 * 3600, vec![change]).unwrap(),
    }
}

#[test]
fn a_view_names_the_zone_with_its_offset_at_the_last_step() {
    let mut app = App::new("shell-zone", true);
    let (key, _) = app.chart_window();
    assert_eq!(
        app.view(key).zone,
        ZoneLabel::utc(),
        "UTC until the app sets one"
    );

    app.windows.set_time_zone(berlin());
    assert_eq!(app.windows.time_zone(), &berlin());
    let offset = |app: &mut App| app.view(key).zone.offset;
    assert_eq!(
        offset(&mut app),
        "UTC+02:00",
        "its first offset before a step"
    );
    app.host.step(Timestamp(BERLIN_WINTER.0 - 1)).unwrap();
    assert_eq!(offset(&mut app), "UTC+02:00", "summer time");
    app.host.step(BERLIN_WINTER).unwrap();
    assert_eq!(
        offset(&mut app),
        "UTC+01:00",
        "the step the clocks went back in"
    );
    assert_eq!(app.view(key).zone.name, "Europe/Berlin");
}

#[test]
fn a_new_zone_reaches_the_shell_and_the_charts() {
    let mut app = App::new("shell-zone-sent", true);
    let (key, chart) = app.chart_window();
    let _walk = attach_price_series(&mut app, chart);
    let before = app.draw(key);
    let views = app.host.shell_views();
    let twelve_hours_east = TimeZone {
        name: "Pacific/Auckland".into(),
        offsets: ZoneOffsets::fixed(12 * 3600).unwrap(),
    };
    app.windows.set_time_zone(twelve_hours_east);
    let after = app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views + 1,
        "the shell arranges it again"
    );
    assert_ne!(before, after, "the time axis moved by twelve hours");
    assert!(
        reported(&mut app).contains("zone: Pacific/Auckland UTC+12:00;"),
        "the shell got the zone"
    );
}

#[test]
fn the_readouts_parts_reach_the_shell() {
    let mut app = App::new("shell-readout-parts", true);
    let (key, chart) = app.chart_window();
    let _walk = attach_price_series(&mut app, chart);
    app.draw(key);
    let view = app.view(key);
    let readout = view.charts[0].readout.clone().unwrap();
    let change = readout.change.clone().unwrap();
    assert_eq!(
        reported(&mut app),
        format!(
            "tools: ; active: -; shortcuts: ; zone: UTC UTC; readouts: BTC={} {} {} {:?} since \
             {:?} from test.random-walk",
            readout.value,
            change.amount,
            change.percent.as_deref().unwrap_or("-"),
            change.direction,
            change.since
        )
    );
}

/// The test exchange, which reports `Connecting` when built, as a node.
fn add_exchange(app: &mut App) -> NodeId {
    let bytes = wasm("achart-test-plugin-exchange");
    let manifest = read_manifest(&bytes).unwrap();
    let id = app.host.load_plugin(&bytes, &manifest.permissions).unwrap();
    app.host
        .add_node(&id, no_settings(), YourDefaults::none())
        .unwrap()
}

/// The source of the View of the window `key`'s only chart.
fn viewed_source(app: &mut App, key: WindowKey) -> Option<ChartSource> {
    app.view(key).charts[0].source.clone()
}

#[test]
fn a_chart_names_its_source_and_how_it_is_connected() {
    let mut app = App::new("shell-source", true);
    let (key, chart) = app.chart_window();
    assert_eq!(viewed_source(&mut app, key), None, "no series, no source");

    let exchange = add_exchange(&mut app);
    show_close(&mut app, chart, exchange);
    let source = |connection| {
        Some(ChartSource {
            name: "Test exchange".into(),
            connection: Some(connection),
            timeframes: Vec::new(),
        })
    };
    assert_eq!(
        viewed_source(&mut app, key),
        source(ConnectionState::Connecting),
        "the report it made when it was built"
    );
    app.draw(key);
    let views = app.host.shell_views();
    wake_and_step(&mut app.host, exchange, 1);
    assert_eq!(
        viewed_source(&mut app, key),
        source(ConnectionState::Connected)
    );
    app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views + 1,
        "the shell arranges it again"
    );
    assert!(
        reported(&mut app).contains("BTC=100 - from Test exchange Connected"),
        "the shell got the source: {}",
        reported(&mut app)
    );
}

#[test]
fn a_charts_source_is_the_node_above_its_transforms() {
    let mut app = App::new("shell-source-upstream", true);
    let (_, chart) = app.chart_window();
    let exchange = add_exchange(&mut app);
    let bytes = wasm("achart-plugin-sma");
    let sma_id = app.host.load_plugin(&bytes, &[]).unwrap();
    let schema = achart_host::read_settings_schema(&bytes).unwrap().unwrap();
    let settings = schema.defaults().with("period", 3_i64).encode().unwrap();
    let sma = app
        .host
        .add_node(&sma_id, settings, YourDefaults::none())
        .unwrap();
    app.host
        .graph_mut()
        .connect(exchange.output(0), sma.input(0))
        .unwrap();
    show_close(&mut app, chart, sma);
    assert_eq!(
        app.host.chart_source(chart, PaneId(0)),
        Some(ChartSource {
            name: "Test exchange".into(),
            connection: Some(ConnectionState::Connecting),
            timeframes: Vec::new(),
        }),
        "the SMA reads the exchange"
    );
    assert_eq!(
        app.host.chart_source(chart, PaneId(1)),
        None,
        "no such pane"
    );
}

#[test]
fn each_chart_of_a_window_names_its_own_source() {
    let mut app = App::new("shell-source-two", true);
    let (key, _left, right) = app.two_charts();
    let exchange = add_exchange(&mut app);
    show_close(&mut app, right, exchange);
    let sources: Vec<Option<String>> = app
        .view(key)
        .charts
        .into_iter()
        .map(|chart| chart.source.map(|source| source.name))
        .collect();
    assert_eq!(sources, [None, Some("Test exchange".into())]);
}

#[test]
fn the_source_is_that_of_the_series_the_readout_reads() {
    use achart_core::{AxisId, Owner as GraphOwner, Placement, Series};
    use achart_series::Line;

    let mut app = App::new("shell-source-readout", true);
    let (key, chart) = app.chart_window();
    // Drawn first, but it reads a column the exchange doesn't have, so it never has a legend.
    let exchange = add_exchange(&mut app);
    let _added = app.host.add_native_series("test.line", || Box::new(Line));
    let settings = Line::SETTINGS
        .defaults()
        .with("column", "missing")
        .encode()
        .unwrap();
    app.host
        .graph_mut()
        .add_series(Series {
            kind: "test.line".into(),
            settings_version: None,
            settings,
            inputs: vec![exchange.output(0)],
            owner: Some(GraphOwner::Chart(chart)),
            placements: vec![Placement {
                chart,
                pane: PaneId(0),
                axis: AxisId(1),
            }],
        })
        .unwrap();
    let walk = attach_price_series(&mut app, chart);
    assert_eq!(
        viewed_source(&mut app, key).map(|source| source.name),
        Some("Test exchange".into()),
        "the first series until one has a legend"
    );
    app.draw(key);
    assert!(app.host.graph().description(walk).is_some());
    assert_eq!(
        viewed_source(&mut app, key).map(|source| source.name),
        Some("test.random-walk".into()),
        "the series whose legend the readout reads"
    );
}

/// A native node with an input of each of `inputs`, and one output of times and closes. It
/// changes nothing; the source tests only walk its wires.
#[derive(Debug)]
struct Merge {
    inputs: Vec<achart_core::Schema>,
}

impl achart_core::Node for Merge {
    fn inputs(&self) -> Vec<achart_core::Schema> {
        self.inputs.clone()
    }

    fn outputs(&self) -> Vec<achart_core::Schema> {
        vec![closes(true)]
    }

    fn update(
        &mut self,
        _context: &mut achart_core::Context<'_>,
        _inputs: &[achart_core::Input<'_>],
    ) -> Result<Vec<Vec<achart_core::Change>>, achart_core::NodeError> {
        Ok(vec![Vec::new()])
    }
}

/// Closes keyed by time, with a `time` column if `with_time`: the test exchange's output has
/// none, and a feedback input needs one (ADR 0042).
fn closes(with_time: bool) -> achart_core::Schema {
    use achart_core::{ColumnSpec, ColumnType};
    let mut columns = vec![ColumnSpec::new("close", ColumnType::F64)];
    if with_time {
        columns.insert(0, ColumnSpec::new("time", ColumnType::Timestamp));
    }
    achart_core::Schema {
        columns,
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// A [`Merge`] of `inputs` in the host's graph.
fn add_merge(app: &mut App, kind: &str, inputs: Vec<achart_core::Schema>) -> NodeId {
    let description = achart_core::NodeDescription {
        kind: kind.into(),
        settings: no_settings(),
        settings_version: 1,
    };
    app.host
        .graph_mut()
        .add_node(Box::new(Merge { inputs }), description)
}

/// The name of the source of the only chart's first pane.
fn source_name(app: &App, chart: ChartId) -> Option<String> {
    app.host
        .chart_source(chart, PaneId(0))
        .map(|source| source.name)
}

#[test]
fn a_node_with_two_inputs_leads_to_the_source_of_its_lowest_connected_one() {
    let mut app = App::new("shell-source-two-inputs", true);
    let (_, chart) = app.chart_window();
    let exchange = add_exchange(&mut app);
    let walk = super::calls::load_random_walk_on_chart(&mut app, chart);
    let merge = add_merge(&mut app, "test.merge", vec![closes(false), closes(false)]);
    show_close(&mut app, chart, merge);
    let graph = app.host.graph_mut();
    graph.connect(walk.output(0), merge.input(1)).unwrap();
    assert_eq!(
        source_name(&app, chart).as_deref(),
        Some("test.random-walk"),
        "port 1 is the only one connected"
    );
    let graph = app.host.graph_mut();
    graph.connect(exchange.output(0), merge.input(0)).unwrap();
    assert_eq!(
        source_name(&app, chart).as_deref(),
        Some("Test exchange"),
        "port 0 comes before port 1, whichever was connected first"
    );
}

#[test]
fn the_walk_to_the_source_skips_a_feedback_edge() {
    let mut app = App::new("shell-source-feedback", true);
    let (_, chart) = app.chart_window();
    let exchange = add_exchange(&mut app);
    // `merge` takes its port 0 back from `after`, which reads `merge`: a loop the walk must
    // not follow, since port 0 comes first.
    let merge = add_merge(&mut app, "test.merge", vec![closes(true), closes(false)]);
    let after = add_merge(&mut app, "test.after", vec![closes(true)]);
    show_close(&mut app, chart, merge);
    let graph = app.host.graph_mut();
    graph.connect(exchange.output(0), merge.input(1)).unwrap();
    graph.connect(merge.output(0), after.input(0)).unwrap();
    graph
        .connect_feedback(after.output(0), merge.input(0))
        .unwrap();
    assert_eq!(
        source_name(&app, chart).as_deref(),
        Some("Test exchange"),
        "the forward input on port 1"
    );

    // With only the feedback edge left, `merge` reads nothing forward, so it is the source.
    let _taken = app.host.graph_mut().disconnect(merge.input(1));
    assert_eq!(source_name(&app, chart).as_deref(), Some("test.merge"));
}

fn has_line(commands: &[Command], color: ColorToken) -> bool {
    commands.iter().any(|command| {
        if let Command::Clip { commands, .. } = command {
            return has_line(commands, color);
        }
        matches!(command, Command::Segments { stroke, .. } if stroke.color == color.into())
    })
}

#[test]
fn drawing_tool_creates_selects_moves_and_deletes_on_its_chart() {
    let mut app = app_with_trendline("shell-draw");
    let (key, left, right) = app.two_charts();
    let walk = attach_price_series(&mut app, left);
    show_close(&mut app, right, walk);
    app.draw(key);
    assert!(app.windows.shell_command(&mut app.host, key, "draw-line"));
    assert!(app.input(key, &press(100.0, 130.0)).used);
    assert!(app.input(key, &moved(220.0, 210.0)).used);
    assert!(has_line(&app.draw(key), ColorToken::DrawingSelected));
    assert_eq!(app.host.graph().drawings().count(), 0, "still a draft");
    assert!(app.input(key, &release(220.0, 210.0)).used);
    assert_eq!(app.host.active_tool(), None);
    assert!(reported(&mut app).contains("active: -;"));
    let (id, drawing) = app.host.graph().drawings().next().unwrap();
    assert_eq!(drawing.placement.chart, left);
    assert_eq!(drawing.placement.pane, PaneId(0));
    assert_eq!(drawing.tool, TRENDLINE);
    let original = drawing.state.clone();

    let delete = key_press(Key::Named(NamedKey::Delete));
    app.input(key, &press(500.0, 130.0));
    app.input(key, &release(500.0, 130.0));
    assert_eq!(app.focus(key), Some(right));
    app.input(key, &delete);
    assert!(app.host.graph().drawing(id).is_some());
    app.input(key, &press(130.0, 280.0));
    app.input(key, &release(130.0, 280.0));
    assert!(has_line(&app.draw(key), ColorToken::Drawing));
    assert!(app.input(key, &press(160.0, 170.0)).used);
    assert!(app.input(key, &release(180.0, 180.0)).used);
    assert_ne!(app.host.graph().drawing(id).unwrap().state, original);
    assert!(app.input(key, &delete).used);
    assert_eq!(app.host.graph().drawings().count(), 0);
}

/// A chart that starts with one pane and gets a second one below it, with a series in each.
struct SecondPane {
    app: App,
    key: WindowKey,
    chart: ChartId,
}

impl SecondPane {
    fn new(name: &str) -> Self {
        let mut app = app_with_trendline(name);
        let (key, chart) = app.chart_window();
        let walk = attach_price_series(&mut app, chart);
        let mut shown = Self { app, key, chart };
        show_close(&mut shown.app, chart, walk);
        shown.add_second();
        shown.app.draw(key);
        shown
    }

    /// Adds the second pane at the bottom, with a series.
    fn add_second(&mut self) {
        let mut two = PaneLayout::default();
        let (pane, axis) = two.add_pane(1, 1.0).unwrap();
        self.set_panes(two);
        let graph = self.app.host.graph_mut();
        let first = graph.series_in_pane(self.chart, PaneId(0)).last();
        let mut lower = first.unwrap().2.clone();
        (lower.placements[0].pane, lower.placements[0].axis) = (pane, axis);
        graph.add_series(lower).unwrap();
    }

    fn set_panes(&mut self, panes: PaneLayout) {
        let host = &mut self.app.host;
        let changed = self
            .app
            .windows
            .set_panes(host, self.key, self.chart, panes);
        assert!(changed.unwrap());
    }

    fn panes(&self) -> PaneLayout {
        let layout = self.app.windows.window(self.key).unwrap().layout();
        layout.unwrap().chart(self.chart).unwrap().panes.clone()
    }

    fn remove_second(&mut self) {
        self.set_panes(PaneLayout::default());
    }

    /// Takes back the graph's open group.
    fn abandon_group(&mut self) {
        let host = &mut self.app.host;
        let walked = host.with_factory(|graph, factory| graph.abandon_group(factory));
        let Walked::Step { app_edits, .. } = walked.unwrap() else {
            panic!("expected a group");
        };
        let view = |_, _, _: &Chart| ChartView::new();
        let _others = self.app.windows.walked(host.graph(), &app_edits, view);
    }

    /// Presses in the lower half with the trendline tool.
    fn start_drawing(&mut self) {
        self.app.host.set_active_tool(Some(TRENDLINE)).unwrap();
        self.app.input(self.key, &press(100.0, 300.0));
    }

    fn finish_drawing(&mut self) {
        self.app.input(self.key, &moved(220.0, 310.0));
        self.app.input(self.key, &release(220.0, 310.0));
    }

    fn is_drawing(&self) -> bool {
        self.app.host.drawing_captured(self.chart)
    }

    fn drawings(&self) -> usize {
        self.app.host.graph().drawings().count()
    }
}

#[test]
fn no_drawing_lands_on_a_removed_pane() {
    let mut shown = SecondPane::new("shell-draw-on-removed-pane");
    shown.start_drawing();
    shown.finish_drawing();
    assert_eq!(shown.drawings(), 1, "the lower pane takes a line");
    // No frame is drawn between a removal and the next line.
    shown.remove_second();
    shown.start_drawing();
    shown.finish_drawing();
    assert_eq!(shown.drawings(), 0, "the pane went with its line");

    undo(&mut shown.app);
    shown.app.draw(shown.key);
    assert_eq!(shown.drawings(), 1, "an undo brings back both");
    redo(&mut shown.app);
    shown.start_drawing();
    shown.finish_drawing();
    assert_eq!(shown.drawings(), 0, "a redo removes both again");

    undo(&mut shown.app);
    redo(&mut shown.app);
    undo(&mut shown.app);
    shown.app.draw(shown.key);
    shown.start_drawing();
    shown.finish_drawing();
    assert_eq!(shown.drawings(), 2, "the pane that came back takes a line");
}

#[test]
fn a_new_pane_with_a_removed_pane_s_id_takes_no_drawing_before_it_is_drawn() {
    let mut shown = SecondPane::new("shell-draw-on-reused-pane");
    let removed = shown.panes().panes()[1].id;
    shown.remove_second();
    let mut on_top = PaneLayout::default();
    assert_eq!(on_top.add_pane(0, 1.0).unwrap().0, removed);
    shown.set_panes(on_top);
    shown.start_drawing();
    shown.finish_drawing();
    assert_eq!(
        shown.drawings(),
        0,
        "the lower half still shows the old pane"
    );
}

#[test]
fn a_drawing_in_progress_ends_when_its_pane_goes() {
    let mut shown = SecondPane::new("shell-draft-on-removed-pane");
    let check = |shown: &mut SecondPane, removal: &str| {
        shown.finish_drawing();
        assert_eq!(shown.drawings(), 0, "{removal} ends the line");
        shown.app.draw(shown.key);
    };
    shown.start_drawing();
    shown.remove_second();
    undo(&mut shown.app);
    check(&mut shown, "set_panes");

    shown.start_drawing();
    redo(&mut shown.app);
    undo(&mut shown.app);
    check(&mut shown, "a redo");

    // The palette's preview takes back a pane and adds the next one's under the same id.
    shown.remove_second();
    for draws_between in [false, true] {
        shown.app.host.graph_mut().begin_group();
        shown.add_second();
        shown.app.draw(shown.key);
        shown.start_drawing();
        assert!(shown.is_drawing(), "a line is being drawn");
        shown.abandon_group();
        if draws_between {
            shown.app.draw(shown.key);
        }
        shown.add_second();
        shown.app.draw(shown.key);
        check(&mut shown, "an abandoned group");
        shown.remove_second();
    }
}

#[test]
fn an_undo_elsewhere_keeps_a_drawing_in_progress() {
    let mut shown = SecondPane::new("shell-draft-kept");
    let mut upper = shown.panes();
    let (third, _) = upper.add_pane(0, 1.0).unwrap();
    shown.set_panes(upper);
    shown.app.draw(shown.key);
    shown.start_drawing();
    undo(&mut shown.app);
    assert!(shown.is_drawing(), "only the pane {third:?} went");
    shown.finish_drawing();
    assert_eq!(shown.drawings(), 1);
}

#[test]
fn drawing_tool_keeps_the_starting_chart_across_a_divider() {
    let mut app = app_with_trendline("shell-drawing-capture");
    let (key, left, right) = app.two_charts();
    let walk = attach_price_series(&mut app, left);
    show_close(&mut app, right, walk);
    app.draw(key);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(app.input(key, &press(500.0, 130.0)).used);
    assert!(app.host.drawing_captured(right));
    assert!(app.input(key, &moved(350.0, 180.0)).used);
    assert!(app.input(key, &release(120.0, 200.0)).used);
    let (_, drawing) = app.host.graph().drawings().next().unwrap();
    assert_eq!(drawing.placement.chart, right);
    assert_eq!(app.focus(key), Some(right));
    assert!(!app.host.drawing_captured(right));
    assert_eq!(app.host.active_tool(), None);
    app.input(key, &press(400.0, 200.0));
    assert!(app.windows.window(key).unwrap().divider_drag.is_some());
}

#[test]
fn drawing_tool_losing_focus_discards_the_unfinished_drag() {
    let mut app = app_with_trendline("shell-drawing-focus");
    let (key, chart) = app.chart_window();
    attach_price_series(&mut app, chart);
    app.draw(key);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(app.input(key, &press(100.0, 130.0)).used);
    assert!(app.host.drawing_captured(chart));
    assert!(app.windows.set_focused(&mut app.host, key, false));
    assert!(!app.host.drawing_captured(chart));
    app.windows.set_focused(&mut app.host, key, true);
    app.input(key, &release(220.0, 210.0));
    assert_eq!(app.host.graph().drawings().count(), 0);
    assert_eq!(app.host.active_tool(), Some(TRENDLINE));
}

#[test]
fn drawing_tool_escape_cancels_the_draft_and_the_rail_mark() {
    let mut app = app_with_trendline("shell-cancel-drawing");
    let (key, chart) = app.chart_window();
    attach_price_series(&mut app, chart);
    app.draw(key);
    for started in [false, true] {
        app.host.set_active_tool(Some(TRENDLINE)).unwrap();
        if started {
            app.input(key, &press(100.0, 130.0));
            app.input(key, &release(100.0, 130.0));
            app.input(key, &moved(220.0, 210.0));
            assert!(has_line(&app.draw(key), ColorToken::DrawingSelected));
        }
        assert!(
            app.input(key, &key_press(Key::Named(NamedKey::Escape)))
                .used
        );
        assert_eq!(app.host.active_tool(), None);
        assert!(reported(&mut app).contains("active: -;"));
        assert!(!has_line(&app.draw(key), ColorToken::DrawingSelected));
        assert_eq!(app.host.graph().drawings().count(), 0);
    }
}

#[test]
fn drawing_tool_hover_then_cancel_keeps_the_selected_line() {
    let mut app = app_with_trendline("shell-tool-hover");
    let (key, chart) = app.chart_window();
    attach_price_series(&mut app, chart);
    app.draw(key);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(app.input(key, &press(100.0, 130.0)).used);
    assert!(app.input(key, &release(220.0, 210.0)).used);
    assert_eq!(app.host.graph().drawings().count(), 1);

    // Only a press starts another drawing. Hovering must not arm the chart's
    // editor and make it discard the selection when the tool is cleared.
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.input(key, &moved(300.0, 160.0));
    app.host.set_active_tool(None).unwrap();
    assert!(
        app.input(key, &key_press(Key::Named(NamedKey::Delete)))
            .used
    );
    assert_eq!(app.host.graph().drawings().count(), 0);
}

#[test]
fn drawing_tool_unload_cancels_the_first_draft_without_a_selection() {
    let mut app = app_with_trendline("shell-unload-first-draft");
    let (key, chart) = app.chart_window();
    attach_price_series(&mut app, chart);
    app.draw(key);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.input(key, &press(100.0, 130.0));
    assert!(app.host.drawing_captured(chart));
    app.host.unload_plugin(TRENDLINE).unwrap();
    assert!(!app.host.drawing_captured(chart));
    app.input(key, &release(220.0, 210.0));
    assert_eq!(app.host.graph().drawings().count(), 0);
}

#[test]
fn drawing_tool_change_or_unload_cancels_a_drag_of_an_existing_line() {
    for unload in [false, true] {
        let mut app = app_with_trendline("shell-interrupt-edit");
        let (key, chart) = app.chart_window();
        attach_price_series(&mut app, chart);
        app.draw(key);
        app.host.set_active_tool(Some(TRENDLINE)).unwrap();
        app.input(key, &press(100.0, 130.0));
        app.input(key, &release(220.0, 210.0));
        let (id, line) = app.host.graph().drawings().next().unwrap();
        let original = line.state.clone();
        assert_eq!(app.host.active_tool(), None);
        app.input(key, &press(160.0, 170.0));
        app.input(key, &moved(180.0, 180.0));
        assert!(app.host.drawing_captured(chart));
        if unload {
            app.host.unload_plugin(TRENDLINE).unwrap();
        } else {
            app.host.set_active_tool(Some(TRENDLINE)).unwrap();
        }
        assert!(!app.host.drawing_captured(chart));
        app.input(key, &release(180.0, 180.0));
        assert_eq!(app.host.graph().drawing(id).unwrap().state, original);
    }
}

#[test]
fn drawing_tool_unload_hides_drawings_and_cancels_capture() {
    let mut app = app_with_trendline("shell-unload-drawing");
    let (key, chart) = app.chart_window();
    attach_price_series(&mut app, chart);
    app.draw(key);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.input(key, &press(100.0, 130.0));
    app.input(key, &release(100.0, 130.0));
    assert_eq!(app.host.active_tool(), Some(TRENDLINE));
    app.input(key, &press(220.0, 210.0));
    assert_eq!(app.host.active_tool(), None);
    assert_eq!(app.host.graph().drawings().count(), 1);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.input(key, &press(150.0, 150.0));
    assert!(app.host.drawing_captured(chart));
    app.host.unload_plugin(TRENDLINE).unwrap();
    assert!(!app.host.drawing_captured(chart));
    assert_eq!(app.host.active_tool(), None);
    assert!(app.host.shell_installed_sent().unwrap().tools.is_empty());
    assert!(!reported(&mut app).contains(TRENDLINE));
    let hidden = app.draw(key);
    assert!(!has_line(&hidden, ColorToken::Drawing));
    assert!(!has_line(&hidden, ColorToken::DrawingSelected));
    assert_eq!(app.host.graph().drawings().count(), 1);
    app.host
        .load_tool_plugin(&wasm("achart-plugin-trendline"))
        .unwrap();
    assert!(has_line(&app.draw(key), ColorToken::Drawing));
}
