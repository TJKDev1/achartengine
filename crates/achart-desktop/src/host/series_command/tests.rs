//! Commands derived from series' settings, from the list to the edit and its undo (#467).

use achart_abi::commands::{Availability, Commands, MAX_TITLE_BYTES};
use achart_abi::settings_schema::{
    StaticChoice, StaticField, StaticGroup, StaticSettingsSchema, StaticValue,
};
use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_chart::testing::rows;
use achart_core::{
    AxisId, ChartId, ChartState, Dataset, OutputPort, Owner, PaneId, Placement, Series, SeriesId,
    Timestamp, Walked, WindowId,
};
use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers};
use achart_series::{Bound, Drawn, Series as NativeSeries, SeriesError};
use achart_view::Frame;

use super::SeriesCommandError;
use crate::host::tests::{host as new_host, wasm};
use crate::tests::empty_folder;
use crate::{
    CommandRef, CommandRun, Host, KeyOverrides, Keymap, LayerTarget, Owner as CommandOwner,
    PaletteSources, Platform, StackError, Subject, TargetScope, Variant, chord_from_text,
};

const BANDS: &str = "test.bands";
const CANDLES: &str = "chart.candles";
const LINE: &str = "chart.line";
const BANDS_ON: &str = "series.test.bands.on";
const BANDS_MODE: &str = "series.test.bands.mode";
const BANDS_SIDE: &str = "series.test.bands.side";
const HOLLOW: &str = "series.chart.candles.hollow";
const LINE_STYLE: &str = "series.chart.line.line_style";

const MODES: &[StaticChoice] = &[
    StaticChoice {
        value: "fill",
        label: "Fill",
    },
    StaticChoice {
        value: "edge",
        label: "Edge",
    },
    StaticChoice {
        value: "both",
        label: "Both",
    },
];

const SIDES: &[StaticChoice] = &[
    StaticChoice {
        value: "left",
        label: "Left",
    },
    StaticChoice {
        value: "right",
        label: "Right",
    },
];

const ONLY_ONE: &[StaticChoice] = &[StaticChoice {
    value: "one",
    label: "One",
}];

/// A native series that reads and draws nothing, with the settings it is given.
struct Quiet(StaticSettingsSchema);

impl NativeSeries for Quiet {
    fn settings(&self) -> StaticSettingsSchema {
        self.0
    }

    fn bind(&self, _settings: &Settings) -> Result<Bound, SeriesError> {
        Ok(Bound::default())
    }

    fn draw(
        &self,
        _settings: &Settings,
        _inputs: &[&Dataset],
        _frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        Ok(Drawn::default())
    }
}

/// A field of each kind, with a choice that applies only while `on` is.
const BANDS_SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Inputs",
        &[StaticField::int("period", "Period", 20, 1..=50, 1)],
    ),
    StaticGroup::style(
        "Style",
        &[
            StaticField::bool("on", "Bands", false)
                .with_aliases(&["envelope"])
                .with_keywords(&["range"]),
            StaticField::choice("mode", "Mode", "fill", MODES)
                .with_when("on", &[StaticValue::Bool(true)]),
            StaticField::choice("side", "Side", "right", SIDES),
            StaticField::choice("single", "Single", "one", ONLY_ONE),
            StaticField::colour("color", "Colour", "{color.line}"),
        ],
    ),
]);

/// The schemas of two kinds, `test.clash` and `test.clash.x`, whose commands would share an id.
const DOTTED: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
    "Style",
    &[StaticField::bool("x.on", "Dotted", false)],
)]);
const PLAIN: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
    "Style",
    &[StaticField::bool("on", "Plain", false)],
)]);

/// A host with the candle and line plugins and `test.bands` loaded, and two charts in window 1.
fn charted(name: &str) -> (Host, [ChartId; 2], OutputPort) {
    let mut host = new_host(&empty_folder(name));
    for plugin in ["achart-plugin-candles", "achart-plugin-line"] {
        host.load_series_plugin(&wasm(plugin)).unwrap();
    }
    host.add_native_series(BANDS, || Box::new(Quiet(BANDS_SETTINGS)))
        .unwrap();
    let graph = host.graph_mut();
    let source = rows(graph, (0..10).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert!(graph.add_window(WindowId(1)), "window 1 added");
    let charts = ["BTCUSDT", "ETHUSDT"].map(|symbol| {
        graph
            .add_chart(ChartState {
                symbol: symbol.into(),
                timeframe: "1h".into(),
                window: WindowId(1),
            })
            .unwrap()
    });
    (host, charts, source.output(0))
}

fn add(host: &mut Host, kind: &str, port: OutputPort, chart: ChartId) -> SeriesId {
    host.add_resolved_series(Series {
        settings_version: None,
        kind: kind.into(),
        settings: Vec::new(),
        inputs: vec![port],
        owner: Some(Owner::Chart(chart)),
        placements: vec![Placement {
            chart,
            pane: PaneId(1),
            axis: AxisId(1),
        }],
    })
    .unwrap()
}

fn setting(host: &Host, id: SeriesId, field: &str) -> Setting {
    Settings::decode(&host.graph().series(id).unwrap().settings)
        .unwrap()
        .get(field)
        .unwrap()
        .clone()
}

fn own(kind: &str, id: SeriesId, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: kind.into(),
        scope: TargetScope::Series(id),
        variant,
    }
}

fn undo(host: &mut Host) {
    assert!(
        matches!(host.undo(), Ok(Walked::Step { .. })),
        "undo walked a step"
    );
}

#[test]
fn each_setting_with_a_next_value_is_a_command() {
    let (host, ..) = charted("series-command-list");
    let commands = host.series_commands();
    let listed: Vec<(&str, &str, bool)> = commands
        .iter()
        .map(|command| {
            let toggle = command.flags.toggle;
            (command.id.as_str(), command.title.as_str(), toggle)
        })
        .collect();
    assert_eq!(
        listed,
        [
            (HOLLOW, "Candles: Hollow up candles", true),
            (LINE_STYLE, "Line: Line style (next)", false),
            (BANDS_ON, "test.bands: Bands", true),
            (BANDS_MODE, "test.bands: Mode (next)", false),
            (BANDS_SIDE, "test.bands: Side (next)", false),
        ],
        "no command for a number, a colour, a column or a lone option"
    );
    assert!(
        commands.iter().all(|command| command.flags.undoable),
        "each is undoable"
    );
    let bands = commands
        .iter()
        .find(|command| command.id == BANDS_ON)
        .unwrap();
    assert_eq!(
        (&bands.aliases[..], &bands.keywords[..]),
        (&["envelope".to_owned()][..], &["range".to_owned()][..]),
        "the setting's search terms"
    );
}

#[test]
fn a_title_may_be_as_long_as_a_commands_and_no_longer() {
    const LONGEST: &str = "0123456789012345678901234567890123456789012345678901234567890";
    const TOO_LONG: &str = "01234567890123456789012345678901234567890123456789012345678901";
    const LONG: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::bool("fits", LONGEST, false),
            StaticField::bool("over", TOO_LONG, false),
        ],
    )]);
    let mut host = new_host(&empty_folder("series-command-title"));
    host.add_native_series("k", || Box::new(Quiet(LONG)))
        .unwrap();
    let titles: Vec<String> = host
        .series_commands()
        .into_iter()
        .map(|command| command.title)
        .collect();
    assert_eq!(
        titles,
        [format!("k: {LONGEST}")],
        "the 65-byte one is left out"
    );
    assert!(
        titles.iter().all(|title| title.len() == MAX_TITLE_BYTES),
        "the other is at the limit"
    );
}

#[test]
fn an_id_two_settings_spell_is_listed_once() {
    let mut host = new_host(&empty_folder("series-command-clash"));
    host.add_native_series("test.clash", || Box::new(Quiet(DOTTED)))
        .unwrap();
    host.add_native_series("test.clash.x", || Box::new(Quiet(PLAIN)))
        .unwrap();
    let titles: Vec<String> = host
        .series_commands()
        .into_iter()
        .map(|command| command.title)
        .collect();
    assert_eq!(titles, ["test.clash: Dotted"], "the first kind's");
}

#[test]
fn a_users_chord_makes_the_candles_hollow_and_one_undo_fills_them() {
    let (mut host, [chart, _], port) = charted("series-command-chord");
    let candles = add(&mut host, CANDLES, port, chart);
    host.set_command_chart(Some(chart));
    let app = Commands {
        commands: host.series_commands(),
        ..Commands::default()
    };
    let mut overrides = KeyOverrides::new();
    let hollow = CommandRef {
        owner: CommandOwner::App,
        command: HOLLOW.into(),
    };
    overrides.set(chord_from_text("control+h").unwrap(), Some(hollow));
    let keymap = Keymap::new(&app, &[], &overrides);
    let row = |host: &Host| {
        PaletteSources::commands(host, &app, &keymap, Platform::Other)
            .app_commands
            .into_iter()
            .find(|row| row.command.id == HOLLOW)
            .unwrap()
    };
    assert!(row(&host).shortcut.is_some(), "the row shows the chord");
    assert_eq!(row(&host).toggled_on, Some(false), "marked off");

    let key = KeyEvent {
        key: Key::Character("h".into()),
        unmodified: Key::Character("h".into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::CONTROL,
    };
    let pressed = keymap.command_for(&key).unwrap().clone();
    assert_eq!(
        host.run_command(WindowId(1), &pressed),
        Ok(CommandRun::App),
        "the app's to run"
    );
    let ran = host.run_series_command(chart, &pressed.command);
    assert_eq!(ran, Some(Ok(())));
    assert_eq!(setting(&host, candles, "hollow"), Setting::Bool(true));
    assert_eq!(row(&host).toggled_on, Some(true), "marked on");

    undo(&mut host);
    assert_eq!(setting(&host, candles, "hollow"), Setting::Bool(false));
    assert_eq!(row(&host).toggled_on, Some(false), "the mark follows");
}

#[test]
fn stepping_goes_through_the_options_and_starts_after_solid() {
    let (mut host, [chart, _], port) = charted("series-command-step");
    let line = add(&mut host, LINE, port, chart);
    assert_eq!(
        setting(&host, line, "line_style"),
        Setting::from("{dash.series-1}"),
        "starts from the theme's token"
    );
    for style in ["dashed", "dotted", "solid", "dashed"] {
        assert_eq!(host.run_series_command(chart, LINE_STYLE), Some(Ok(())));
        assert_eq!(setting(&host, line, "line_style"), Setting::from(style));
    }
    assert_eq!(
        host.command_state(None, LINE_STYLE),
        None,
        "a step has no state"
    );
}

#[test]
fn stepping_a_choice_of_two_goes_back_and_forth() {
    let (mut host, [chart, _], port) = charted("series-command-two");
    let bands = add(&mut host, BANDS, port, chart);
    assert_eq!(setting(&host, bands, "side"), Setting::from("right"));
    for side in ["left", "right"] {
        assert_eq!(host.run_series_command(chart, BANDS_SIDE), Some(Ok(())));
        assert_eq!(setting(&host, bands, "side"), Setting::from(side));
    }
}

#[test]
fn a_command_acts_on_the_named_series_or_the_first_of_its_kind() {
    let (mut host, [chart, other_chart], port) = charted("series-command-which");
    let elsewhere = add(&mut host, LINE, port, other_chart);
    let candles = add(&mut host, CANDLES, port, chart);
    let first = add(&mut host, LINE, port, chart);
    let second = add(&mut host, LINE, port, chart);
    let dashed = |host: &Host| {
        [elsewhere, first, second]
            .map(|id| setting(host, id, "line_style") == Setting::from("dashed"))
    };
    let cases = [
        (None, [false, true, false], "none named: the first line"),
        (Some(second), [false, false, true], "the named line"),
        (Some(candles), [false, true, false], "another kind is named"),
        (
            Some(elsewhere),
            [false, true, false],
            "one on another chart",
        ),
        (Some(SeriesId(99)), [false, true, false], "one that is gone"),
    ];
    for (named, expected, case) in cases {
        host.set_command_series(named);
        assert_eq!(host.run_series_command(chart, LINE_STYLE), Some(Ok(())));
        assert_eq!(dashed(&host), expected, "{case}");
        undo(&mut host);
    }

    host.set_command_series(None);
    host.graph_mut().move_series(second, 0).unwrap();
    assert_eq!(host.run_series_command(chart, LINE_STYLE), Some(Ok(())));
    assert_eq!(
        dashed(&host),
        [false, false, true],
        "the first in the graph's order, not by id"
    );
}

#[test]
fn an_edit_goes_to_the_own_layer_that_wins() {
    let (mut host, [chart, _], port) = charted("series-command-layers");
    let candles = add(&mut host, CANDLES, port, chart);
    let for_symbol = Variant::Symbol("BTCUSDT".into());
    let workspace = LayerTarget {
        plugin: CANDLES.into(),
        scope: TargetScope::Workspace,
        variant: for_symbol.clone(),
    };
    host.set_layer_value(&workspace, "hollow", Some(Setting::Bool(true)))
        .unwrap();
    let held = |host: &Host, variant| {
        let key = own(CANDLES, candles, variant).key();
        let layer = host.graph().layer(&key)?;
        let values = Settings::decode(&layer.values).unwrap();
        values.get("hollow").cloned()
    };

    assert_eq!(host.run_series_command(chart, HOLLOW), Some(Ok(())));
    assert_eq!(
        setting(&host, candles, "hollow"),
        Setting::Bool(false),
        "the opposite of what the workspace gave"
    );
    assert_eq!(
        held(&host, Variant::All),
        Some(Setting::Bool(false)),
        "in the series' own layer"
    );

    host.set_layer_value(
        &own(CANDLES, candles, for_symbol.clone()),
        "hollow",
        Some(Setting::Bool(true)),
    )
    .unwrap();
    assert_eq!(host.run_series_command(chart, HOLLOW), Some(Ok(())));
    assert_eq!(setting(&host, candles, "hollow"), Setting::Bool(false));
    assert_eq!(
        held(&host, for_symbol),
        Some(Setting::Bool(false)),
        "in its layer for the symbol, which hides the other"
    );
    assert_eq!(
        host.set_series_value(SeriesId(99), "hollow", Setting::Bool(true)),
        Err(StackError::NoSuchSubject(Subject::Series(SeriesId(99))))
    );
}

#[test]
fn a_command_without_a_series_is_disabled() {
    let (mut host, [chart, _], port) = charted("series-command-disabled");
    add(&mut host, BANDS, port, chart);
    let available = |host: &Host, id: &str| host.command_availability(None, id);
    assert_eq!(available(&host, BANDS_ON), Availability::Disabled);
    assert_eq!(
        host.command_state(None, BANDS_ON),
        None,
        "no chart, no mark"
    );

    host.set_command_chart(Some(chart));
    assert_eq!(available(&host, BANDS_ON), Availability::Enabled);
    assert_eq!(host.command_state(None, BANDS_ON), Some(false));
    assert_eq!(
        available(&host, HOLLOW),
        Availability::Disabled,
        "no candles on the chart"
    );
}

#[test]
fn a_setting_that_doesnt_apply_is_refused_until_it_does() {
    let (mut host, [chart, _], port) = charted("series-command-when");
    let bands = add(&mut host, BANDS, port, chart);
    host.set_command_chart(Some(chart));
    assert_eq!(
        host.command_availability(None, BANDS_MODE),
        Availability::Disabled,
        "the mode applies only with the bands on"
    );
    assert_eq!(
        host.run_series_command(chart, BANDS_MODE),
        Some(Err(SeriesCommandError::DoesNotApply {
            series: bands,
            field: "mode".into()
        }))
    );

    assert_eq!(host.run_series_command(chart, BANDS_ON), Some(Ok(())));
    assert_eq!(
        host.command_availability(None, BANDS_MODE),
        Availability::Enabled
    );
    assert_eq!(host.run_series_command(chart, BANDS_MODE), Some(Ok(())));
    assert_eq!(setting(&host, bands, "mode"), Setting::from("edge"));
}

#[test]
fn a_refused_command_records_nothing_and_moves_the_command_chart() {
    let (mut host, [chart, empty_chart], port) = charted("series-command-refused");
    add(&mut host, BANDS, port, chart);
    host.set_command_chart(Some(chart));
    let revision = host.graph().revision();
    assert_eq!(
        host.run_series_command(empty_chart, BANDS_ON),
        Some(Err(SeriesCommandError::NoSeries {
            chart: empty_chart,
            kind: BANDS.into()
        }))
    );
    assert_eq!(host.graph().revision(), revision, "nothing was recorded");
    assert_eq!(
        host.command_availability(None, BANDS_ON),
        Availability::Disabled,
        "the marks follow the chart it ran on"
    );
}

#[test]
fn the_shells_marks_change_at_once() {
    let (mut host, [chart, _], port) = charted("series-command-installed");
    let hollow = add(&mut host, CANDLES, port, chart);
    let filled = add(&mut host, CANDLES, port, chart);
    host.set_series_value(hollow, "hollow", Setting::Bool(true))
        .unwrap();
    let app = Commands {
        commands: host.series_commands(),
        ..Commands::default()
    };
    let keymap = Keymap::new(&app, &[], &KeyOverrides::new());
    host.shell_installed(&app, &keymap, &[]);
    // The Installed the host keeps for the shell, with no step in between to refresh it.
    let sent = |host: &Host| {
        let installed = host.last_shell_installed.as_ref().unwrap();
        let command = installed
            .commands
            .iter()
            .find(|command| command.id == HOLLOW)
            .unwrap();
        (command.availability, command.on)
    };
    assert_eq!(sent(&host), (Availability::Disabled, None), "no chart");

    host.set_command_chart(Some(chart));
    assert_eq!(sent(&host), (Availability::Enabled, Some(true)));
    host.set_command_series(Some(filled));
    assert_eq!(
        sent(&host),
        (Availability::Enabled, Some(false)),
        "the named series' state"
    );
    assert_eq!(host.run_series_command(chart, HOLLOW), Some(Ok(())));
    assert_eq!(
        sent(&host),
        (Availability::Enabled, Some(true)),
        "the state after the command"
    );
}

#[test]
fn commands_go_and_come_back_with_their_plugin() {
    let (mut host, [chart, _], port) = charted("series-command-unload");
    add(&mut host, CANDLES, port, chart);
    host.set_command_chart(Some(chart));
    let is_listed = |host: &Host| {
        host.series_commands()
            .iter()
            .any(|command| command.id == HOLLOW)
    };
    let available = |host: &Host| host.command_availability(None, HOLLOW);
    assert!(is_listed(&host), "listed while loaded");
    assert_eq!(available(&host), Availability::Enabled);

    host.unload_plugin_keeping(CANDLES).unwrap();
    assert!(!is_listed(&host), "gone with the plugin");
    assert_eq!(available(&host), Availability::Hidden);
    assert_eq!(host.run_series_command(chart, HOLLOW), None);

    host.load_series_plugin(&wasm("achart-plugin-candles"))
        .unwrap();
    assert!(is_listed(&host), "back with the plugin");
    assert_eq!(available(&host), Availability::Enabled);
    assert_eq!(
        host.run_series_command(chart, "app.quit"),
        None,
        "another command is the app's"
    );
}

#[test]
fn errors_say_what_was_refused() {
    let messages = [
        (
            SeriesCommandError::NoSeries {
                chart: ChartId(9),
                kind: "k".into(),
            },
            "chart 9 shows no `k`",
        ),
        (
            SeriesCommandError::DoesNotApply {
                series: SeriesId(3),
                field: "mode".into(),
            },
            "`mode` doesn't apply to series 3 as it is set",
        ),
        (
            SeriesCommandError::Stack(StackError::NoSchema("k".into())),
            "`k` has no settings schema loaded",
        ),
    ];
    for (error, message) in messages {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}
