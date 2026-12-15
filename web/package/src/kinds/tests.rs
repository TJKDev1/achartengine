use achart_abi::SettingsCodec as _;
use achart_core::{NodeDescription, NodeFactory, NodeId, Settings};
use achart_indicators::{Ema, Sma};
use achart_market_series::Candles;
use achart_series::{Area, Baseline, Histogram, Line};
use achart_web::{SeriesKinds, SettingsSchemas as _, ToSchema};

use super::{EMA, Kinds, SMA, settings_of};

/// What `Kinds` builds for a node of `kind` with `settings`: the name of its output's value
/// column, or the error's message.
fn build(kind: &str, settings: &Settings) -> Result<String, String> {
    let description = NodeDescription {
        kind: kind.to_owned(),
        settings: settings.encode().unwrap(),
        settings_version: 1,
    };
    let node = Kinds
        .build(NodeId::from_index(0), &description)
        .map_err(|error| error.message)?;
    let outputs = node.outputs();
    let value = outputs
        .first()
        .and_then(|schema| schema.columns.get(1))
        .unwrap();
    Ok(value.name.clone())
}

#[test]
fn the_averages_are_built_from_their_plugins_settings() {
    let settings = |period: i64| {
        Settings::new()
            .with("column", "close")
            .with("period", period)
    };
    let cases: [(&str, &str, Settings, Result<String, String>); 5] = [
        ("an SMA", SMA, settings(5), Ok("sma".into())),
        ("an EMA", EMA, settings(5), Ok("ema".into())),
        (
            "a period of 0",
            SMA,
            settings(0),
            Err("the period must be from 1 to u32::MAX".into()),
        ),
        (
            "a period past u32",
            EMA,
            settings(1 << 32),
            Err("the period must be from 1 to u32::MAX".into()),
        ),
        (
            "another kind",
            "achart.rsi",
            settings(5),
            Err("the package builds no node of kind `achart.rsi`".into()),
        ),
    ];
    for (case, kind, settings, expected) in cases {
        assert_eq!(build(kind, &settings), expected, "{case}");
    }
}

#[test]
fn missing_settings_and_settings_of_another_type_are_refused() {
    let cases = [
        ("no column", Settings::new().with("period", 5_i64), "column"),
        (
            "a period as a string",
            Settings::new().with("column", "close").with("period", "5"),
            "period",
        ),
    ];
    for (case, settings, named) in cases {
        let error = build(SMA, &settings).unwrap_err();
        assert!(error.contains(named), "{case}: {error}");
    }
}

#[test]
fn settings_that_arent_a_map_are_refused() {
    let description = NodeDescription {
        kind: SMA.into(),
        settings: vec![0xc1],
        settings_version: 1,
    };
    assert!(
        Kinds.build(NodeId::from_index(0), &description).is_err(),
        "a byte MessagePack never writes"
    );
}

#[test]
fn only_the_averages_have_a_settings_version() {
    assert_eq!(Kinds.settings_version(SMA), Some(1), "SMA");
    assert_eq!(Kinds.settings_version(EMA), Some(1), "EMA");
    assert_eq!(Kinds.settings_version("chart.line"), None, "a series");
    assert_eq!(
        Kinds.settings_version("achart.rsi"),
        None,
        "a plugin's kind"
    );
}

#[test]
fn each_series_kind_starts_and_gives_its_settings() {
    let kinds = [
        ("chart.candles", Candles::SETTINGS),
        ("chart.line", Line::SETTINGS),
        ("chart.area", Area::SETTINGS),
        ("chart.baseline", Baseline::SETTINGS),
        ("chart.histogram", Histogram::SETTINGS),
    ];
    for (kind, settings) in kinds {
        assert!(matches!(Kinds.start(kind), Some(Ok(_))), "{kind} starts");
        assert_eq!(settings_of(kind), Some(settings), "{kind}'s settings");
    }
    assert!(
        Kinds.start("chart.ohlc").is_none(),
        "a kind the package lacks"
    );
}

#[test]
fn the_averages_settings_are_achart_indicators() {
    assert_eq!(settings_of(SMA), Some(Sma::SETTINGS), "SMA");
    assert_eq!(settings_of(EMA), Some(Ema::SETTINGS), "EMA");
    assert_eq!(settings_of("achart.rsi"), None, "a plugin's kind");
}

#[test]
fn each_kinds_schema_is_its_declared_settings() {
    let kinds = [SMA, EMA, "chart.candles", "chart.histogram"];
    for kind in kinds {
        let declared = settings_of(kind).map(ToSchema::to_schema);
        assert_eq!(Kinds.settings_schema(kind), declared, "{kind}");
        assert!(declared.is_some(), "{kind} has one");
    }
    assert_eq!(Kinds.settings_schema("achart.rsi"), None, "a plugin's kind");
}
