//! Commands derived from series' settings, from the list to the edit and its undo (#467).

use achart_abi::commands::{Availability, Commands};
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

use super::{SERIES_COMMAND, SeriesCommandError};
use crate::host::tests::{host as new_host, wasm};
use crate::tests::empty_folder;
use crate::{
    CommandRef, CommandRun, Host, KeyOverrides, Keymap, LayerTarget, Owner as CommandOwner,
    PaletteSources, Platform, StackError, Subject, TargetScope, Variant, chord_from_text,
};

const BANDS: &str = "test.bands";
const CANDLES: &str = "chart.candles";
const LINE: &str = "chart.line";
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

const ONLY_ONE: &[StaticChoice] = &[StaticChoice {
    value: "one",
    label: "One",
}];

const LONG_LABEL: &str = "A label so long that a title with it and the kind is over the limit";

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
            StaticField::choice("single", "Single", "one", ONLY_ONE),
            StaticField::colour("color", "Colour", "{color.line}"),
            StaticField::bool("long", LONG_LABEL, false),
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
            ("series.test.bands.on", "test.bands: Bands", true),
            ("series.test.bands.mode", "test.bands: Mode (next)", false),
        ],
        "no command for a number, a colour, a column, a lone option or a title over 64 bytes"
    );
    assert!(
        commands.iter().all(|command| command.flags.undoable),
        "each is undoable"
    );
    let bands = commands
        .iter()
        .find(|command| command.id == "series.test.bands.on")
        .unwrap();
    assert_eq!(
        (&bands.aliases[..], &bands.keywords[..]),
        (&["envelope".to_owned()][..], &["range".to_owned()][..]),
        "the setting's search terms"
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
            .map(|row| (row.shortcut.is_some(), row.toggled_on))
    };
    assert_eq!(
        row(&host),
        Some((true, Some(false))),
        "a palette row with the user's chord, off"
    );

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
    assert_eq!(row(&host), Some((true, Some(true))), "marked on");

    undo(&mut host);
    assert_eq!(setting(&host, candles, "hollow"), Setting::Bool(false));
    assert_eq!(row(&host), Some((true, Some(false))), "the mark follows");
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
        host.graph().layer(&key).map(|layer| {
            Settings::decode(&layer.values)
                .unwrap()
                .get("hollow")
                .cloned()
        })
    };

    assert_eq!(host.run_series_command(chart, HOLLOW), Some(Ok(())));
    assert_eq!(
        setting(&host, candles, "hollow"),
        Setting::Bool(false),
        "the opposite of what the workspace gave"
    );
    assert_eq!(
        held(&host, Variant::All),
        Some(Some(Setting::Bool(false))),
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
        Some(Some(Setting::Bool(false))),
        "in its layer for the symbol, which hides the other"
    );
    assert_eq!(
        host.set_series_value(SeriesId(99), "hollow", Setting::Bool(true)),
        Err(StackError::NoSuchSubject(Subject::Series(SeriesId(99))))
    );
}

#[test]
fn a_command_with_nothing_to_act_on_is_disabled() {
    let (mut host, [chart, other_chart], port) = charted("series-command-availability");
    let bands = add(&mut host, BANDS, port, chart);
    let on = format!("{SERIES_COMMAND}{BANDS}.on");
    let mode = format!("{SERIES_COMMAND}{BANDS}.mode");
    let availability = |host: &Host, id: &str| host.command_availability(None, id);
    assert_eq!(availability(&host, &on), Availability::Disabled, "no chart");
    assert_eq!(host.command_state(None, &on), None, "no chart, no mark");

    host.set_command_chart(Some(chart));
    assert_eq!(availability(&host, &on), Availability::Enabled);
    assert_eq!(host.command_state(None, &on), Some(false));
    assert_eq!(
        availability(&host, HOLLOW),
        Availability::Disabled,
        "no candles on the chart"
    );
    assert_eq!(
        availability(&host, &mode),
        Availability::Disabled,
        "the mode applies only with the bands on"
    );
    assert_eq!(
        host.run_series_command(chart, &mode),
        Some(Err(SeriesCommandError::DoesNotApply {
            series: bands,
            field: "mode".into()
        }))
    );
    assert_eq!(host.run_series_command(chart, &on), Some(Ok(())));
    assert_eq!(availability(&host, &mode), Availability::Enabled);
    assert_eq!(host.run_series_command(chart, &mode), Some(Ok(())));
    assert_eq!(setting(&host, bands, "mode"), Setting::from("edge"));

    let revision = host.graph().revision();
    assert_eq!(
        host.run_series_command(other_chart, &on),
        Some(Err(SeriesCommandError::NoSeries {
            chart: other_chart,
            kind: BANDS.into()
        }))
    );
    assert_eq!(host.graph().revision(), revision, "nothing was recorded");
    assert_eq!(
        availability(&host, &on),
        Availability::Disabled,
        "the marks follow the chart it ran on"
    );

    let missing = "series.chart.gone.on";
    assert_eq!(availability(&host, missing), Availability::Hidden);
    assert_eq!(host.run_series_command(chart, missing), None);
    assert_eq!(host.run_series_command(chart, "app.quit"), None);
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
