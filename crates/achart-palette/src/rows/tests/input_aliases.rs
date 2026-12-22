//! Aliases that set an input, such as `sma` for a moving average of type SMA (#849).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::{PanePlace, Scope};
use achart_abi::settings_schema::{Choice, FieldKind};
use achart_core::{Setting, Settings};

use super::{qctx, sample_entry};
use crate::history::History;
use crate::rows::{AddPlugin, InputAlias, PaletteAction, PaletteRow, Sources, build_rows};
use crate::test_support::{add_plugin, field};

/// A moving average whose first input is its type, EMA unless set, and whose second is `period`.
fn moving_average() -> AddPlugin {
    let mut plugin = add_plugin("ind.ma", "Moving average", vec![], PanePlace::Price);
    let option = |value: &str, label: &str| Choice {
        value: String::from(value),
        label: String::from(label),
    };
    let kind = FieldKind::Choice {
        default: String::from("ema"),
        options: vec![option("ema", "EMA"), option("sma", "SMA")],
    };
    plugin.schema.groups[0]
        .fields
        .insert(0, field("type", "Type", kind));
    plugin.aliases = vec![String::from("ema")];
    plugin.input_aliases = vec![InputAlias {
        alias: String::from("sma"),
        inputs: Settings::new().with("type", "sma"),
    }];
    plugin
}

fn rows_of(plugin: AddPlugin, query: &str) -> Vec<PaletteRow> {
    let adds = vec![plugin];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    build_rows(Some(Scope::Add), query, &qctx(&sources, &history, 100)).rows
}

/// Whether the first row of `query` opens the form, and the `type` and `period` it sets.
fn adds(query: &str) -> Option<(bool, String, i64)> {
    let row = rows_of(moving_average(), query).into_iter().next()?;
    let form = matches!(row.action, PaletteAction::OpenAddForm { .. });
    let (PaletteAction::AddPlugin { inputs, .. } | PaletteAction::OpenAddForm { inputs, .. }) =
        row.action
    else {
        panic!("an add for {query}: {:?}", row.action);
    };
    let Some(Setting::Str(kind)) = inputs.get("type").cloned() else {
        panic!("a type for {query}: {inputs:?}");
    };
    let Some(&Setting::Int(period)) = inputs.get("period") else {
        panic!("a period for {query}: {inputs:?}");
    };
    Some((form, kind, period))
}

#[test]
fn an_alias_sets_its_input_and_values_fill_the_others() {
    for (query, expected) in [
        ("sma 50", Some((false, "sma", 50))),
        ("SMA 50 new pane", Some((false, "sma", 50))),
        ("sma period=50", Some((false, "sma", 50))),
        ("sma 50 type=ema", Some((false, "ema", 50))),
        // `period` already has its value, so no field is left for the 20.
        ("sma period=50 20", None),
        ("sma", Some((true, "sma", 14))),
        ("sm", Some((true, "sma", 14))),
        ("ema 50", Some((false, "ema", 50))),
        ("moving average 50", Some((false, "ema", 50))),
        ("sma fifty", None),
        ("wma 50", None),
    ] {
        let expected = expected.map(|(form, kind, period)| (form, String::from(kind), period));
        assert_eq!(adds(query), expected, "{query}");
    }
}

#[test]
fn a_later_word_of_an_alias_sets_nothing() {
    let mut plugin = moving_average();
    plugin.name = String::from("MA");
    plugin.input_aliases[0].alias = String::from("simple average");
    for (query, found) in [
        ("simple average 50", true),
        ("simple 50", true),
        ("average 50", false),
        ("average", false),
    ] {
        let rows = rows_of(plugin.clone(), query);
        let sets = rows
            .iter()
            .any(|row| row.why.as_deref() == Some("simple average"));
        assert_eq!(sets, found, "{query}: {rows:?}");
    }
}

#[test]
fn a_row_an_input_alias_found_says_so() {
    let row = |query| rows_of(moving_average(), query).remove(0);
    let alone = row("sma");
    assert_eq!(alone.why.as_deref(), Some("sma"));
    assert_eq!(alone.hint, "type=sma", "what Enter opens the form with");
    assert_eq!(row("sma 50").why.as_deref(), Some("sma"));
    assert_ne!(row("ema 50").why.as_deref(), Some("sma"));
}

#[test]
fn an_alias_the_schema_refuses_finds_nothing() {
    for inputs in [
        Settings::new().with("type", "wma"),
        Settings::new().with("kind", "sma"),
        Settings::new().with("colour", "#ffffff"),
    ] {
        let mut plugin = moving_average();
        plugin.input_aliases[0].inputs = inputs.clone();
        for query in ["sma", "sma 50"] {
            assert!(
                rows_of(plugin.clone(), query).is_empty(),
                "{query} with {inputs:?}"
            );
        }
    }
}

#[test]
fn an_input_alias_that_names_a_symbol_ranks_below_it() {
    let adds = vec![moving_average()];
    let entries = vec![sample_entry("SMA/USD", "SMA/USD")];
    let sources = Sources {
        add_plugins: &adds,
        catalog_entries: &entries,
        ..Sources::default()
    };
    let history = History::new();
    let rows = build_rows(None, "sma", &qctx(&sources, &history, 100)).rows;
    let titles: Vec<&str> = rows.iter().map(|row| row.title.as_str()).collect();
    assert_eq!(titles, ["SMA/USD", "Moving average"]);
}

#[test]
fn the_better_match_of_a_name_and_an_input_alias_sets_the_inputs() {
    // The alias sets type `sma`; the plugin's own name leaves the default, `ema`.
    // In the last case both are exact matches of an alias, and the plugin's own wins the tie.
    for (own, alias, kind) in [
        ("smart", "sma", "sma"),
        ("sma", "smart", "ema"),
        ("sma", "sma", "ema"),
    ] {
        let mut plugin = moving_average();
        plugin.aliases = vec![String::from(own)];
        plugin.input_aliases[0].alias = String::from(alias);
        let row = rows_of(plugin, "sma").remove(0);
        let PaletteAction::OpenAddForm { inputs, .. } = row.action else {
            panic!("a form for {own} and {alias}");
        };
        assert_eq!(inputs.str("type"), Ok(kind), "own {own}, input {alias}");
    }
}
