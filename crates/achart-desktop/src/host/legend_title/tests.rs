use achart_abi::settings_schema::{FieldKind, Group, When};
use achart_chart::testing::line;
use achart_core::{ChartState, NodeDescription, WindowId};
use achart_host::read_manifest;

use super::*;
use crate::host::YourDefaults;
use crate::host::tests::{host, wasm};
use crate::tests::empty_folder;

const WALK: &str = "test.random-walk";

#[test]
fn an_indicators_title_follows_its_settings_and_a_source_has_none() {
    let mut host = host(&empty_folder("legend-title"));
    for package in ["achart-test-plugin-random-walk", "achart-plugin-sma"] {
        let wasm = wasm(package);
        let manifest = read_manifest(&wasm).unwrap();
        host.load_plugin(&wasm, &manifest.permissions).unwrap();
    }
    let defaults = |plugin| {
        let mut schemas = host.settings_schemas();
        let (_, schema) = schemas.find(|(id, _)| *id == plugin).unwrap();
        schema.defaults()
    };
    let walk = defaults(WALK).encode().unwrap();
    let average_of = defaults("achart.sma");
    let period = |bars: i64| average_of.clone().with("period", bars).encode().unwrap();
    let source = host.add_node(WALK, walk, YourDefaults::none()).unwrap();
    let average = host
        .add_node("achart.sma", period(20), YourDefaults::none())
        .unwrap();
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(1),
        })
        .unwrap();
    graph.add_series(line(source, "close", chart)).unwrap();
    let drawn = graph.add_series(line(average, "sma", chart)).unwrap();
    assert_eq!(host.legend_titles(), [], "neither reads a node yet");

    host.graph_mut()
        .connect(source.output(0), average.input(0))
        .unwrap();
    let title = |detail: &str| LegendTitle {
        name: "SMA".into(),
        detail: detail.into(),
    };
    assert_eq!(
        host.legend_titles(),
        [(drawn, title("20"))],
        "the source is a plugin's node too, but only feeds one"
    );

    let longer = NodeDescription {
        settings: period(50),
        ..host.graph().description(average).unwrap().clone()
    };
    host.replace(average, longer).unwrap();
    host.before_frame(&[chart]);
    let (_, series) = host.draw_parts();
    assert_eq!(series.legend_title(drawn), Some(&title("50")));
}

#[test]
fn the_detail_is_the_primary_numbers_that_apply() {
    // The detail goes by the setting's value, so the kind doesn't matter.
    let primary = |name: &str| Field {
        name: name.into(),
        label: name.into(),
        kind: FieldKind::Bool { default: false },
        importance: Importance::Primary,
        help: String::new(),
        when: None,
        local: false,
        aliases: Vec::new(),
        keywords: Vec::new(),
    };
    let advanced = Field {
        importance: Importance::Advanced,
        ..primary("offset")
    };
    let hidden = Field {
        when: Some(When {
            field: "smooth".into(),
            values: vec![Setting::Bool(true)],
        }),
        ..primary("smoothing")
    };
    let group = |role, fields| Group {
        label: "Group".into(),
        role,
        fields,
    };
    let schema = SettingsSchema {
        version: 1,
        groups: vec![
            group(
                GroupRole::Inputs,
                vec![
                    primary("fast"),
                    primary("slow"),
                    primary("source"),
                    advanced,
                    hidden,
                ],
            ),
            group(GroupRole::Style, vec![primary("width")]),
        ],
        presets: Vec::new(),
        steps: Vec::new(),
    };
    let settings = Settings::new()
        .with("fast", 12_i64)
        .with("slow", 0.1 + 0.2)
        .with("source", "close")
        .with("offset", 3_i64)
        .with("smoothing", 9_i64)
        .with("width", 4_i64);
    let off = settings.clone().with("smooth", false);
    assert_eq!(primary_numbers(&schema, &off), "12 0.3");
    let on = settings.with("smooth", true);
    assert_eq!(
        primary_numbers(&schema, &on),
        "12 0.3 9",
        "a field whose when holds"
    );
}
