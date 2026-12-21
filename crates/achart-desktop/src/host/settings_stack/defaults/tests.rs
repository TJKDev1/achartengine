use std::fs;
use std::path::{Path, PathBuf};

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{ChartState, HostEdit, NodeId, Owner, Series, UndoError, Walked, WindowId};
use achart_host::LayerValues;

use super::{DefaultsError, PreferencesUndoError, decode, encode, is_preferences, record};
use crate::YourDefaults;
use crate::host::tests::{host, wasm};
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::settings::FieldChange;
use crate::tests::empty_folder;
use crate::{Host, Preferences, PreferencesError};
use achart_workspace::share::DefaultsVariant;

const SMA: &str = "achart.sma";

/// A host with the SMA plugin loaded and a chart in window 1, the preferences file in `folder`,
/// and, with `node`, an SMA node on the chart.
fn setup(name: &str, node: bool) -> (Host, PathBuf, Option<NodeId>) {
    let folder = empty_folder(name);
    let mut host = host(&folder);
    host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    let node = node.then(|| {
        host.add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
            .unwrap()
    });
    // Start with an empty history, so a test can tell whether an edit left a step.
    host.graph_mut().set_undo_limit(0);
    host.graph_mut().set_undo_limit(100);
    (host, folder.join("preferences.toml"), node)
}

fn copy() -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant: Variant::All,
    }
}

/// The period the workspace's copy of your defaults holds, if it holds one.
fn copy_period(host: &Host) -> Option<Setting> {
    match host.settings_layer(&copy()).unwrap() {
        None => None,
        Some(LayerValues::Applied(values)) => values.get("period").cloned(),
        Some(other) => panic!("the copy doesn't read: {other:?}"),
    }
}

/// The period new nodes start with, read from the file at `path`.
fn file_period(host: &Host, path: &Path) -> Setting {
    let schema = host.schema_of(SMA).unwrap();
    let preferences = Preferences::open(path).unwrap();
    preferences
        .plugin(SMA, schema)
        .get("period")
        .cloned()
        .unwrap()
}

fn default_period(host: &Host) -> Setting {
    let schema = host.schema_of(SMA).unwrap();
    schema.field("period").unwrap().default_value()
}

fn node_period(host: &Host, node: NodeId) -> Setting {
    let description = host.graph().description(node).unwrap();
    Settings::decode(&description.settings)
        .unwrap()
        .get("period")
        .cloned()
        .unwrap()
}

fn nine() -> [(&'static str, Option<Setting>); 1] {
    [("period", Some(Setting::Int(9)))]
}

#[test]
fn undo_and_redo_restore_the_file_and_the_copy_together() {
    let (mut host, path, node) = setup("defaults-undo-redo", true);
    let node = node.unwrap();
    let default = default_period(&host);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());

    host.set_your_defaults(SMA, &Variant::All, &nine()).unwrap();
    let nine = Some(Setting::Int(9));
    assert_eq!(
        file_period(&host, &path),
        Setting::Int(9),
        "the edit writes the file"
    );
    assert_eq!(copy_period(&host), nine, "the edit sets the copy");
    assert_eq!(
        node_period(&host, node),
        Setting::Int(9),
        "the edit replaces the node"
    );

    let undone = host.undo_with_preferences().unwrap();
    let Walked::Step { app_edits, .. } = undone else {
        panic!("the undo walked nothing");
    };
    assert!(
        app_edits.is_empty(),
        "the file's app edit stays with the host: {app_edits:?}"
    );
    assert_eq!(
        file_period(&host, &path),
        default,
        "the undo takes back the file"
    );
    assert_eq!(copy_period(&host), None, "the undo takes back the copy");
    assert_eq!(
        node_period(&host, node),
        default,
        "the undo puts the node back"
    );

    let redone = host.redo_with_preferences().unwrap();
    assert!(redone.is_step(), "the redo walked nothing");
    assert_eq!(
        file_period(&host, &path),
        Setting::Int(9),
        "the redo writes the file"
    );
    assert_eq!(copy_period(&host), nine, "the redo sets the copy");
    assert_eq!(
        node_period(&host, node),
        Setting::Int(9),
        "the redo replaces the node"
    );
}

#[test]
fn a_workspace_without_a_copy_keeps_the_file_edit_as_a_step() {
    let (mut host, path, _) = setup("defaults-no-copy", false);
    let default = default_period(&host);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());

    host.set_your_defaults(SMA, &Variant::All, &nine()).unwrap();
    assert_eq!(
        copy_period(&host),
        None,
        "a workspace with no node of the plugin takes no copy"
    );
    assert!(host.graph().can_undo(), "the file's edit is a step");

    let undone = host.undo_with_preferences().unwrap();
    assert!(undone.is_step(), "the undo walked nothing");
    assert_eq!(file_period(&host, &path), default);
}

#[test]
fn a_file_that_cant_be_written_leaves_the_workspace_as_it_was() {
    let (mut host, path, node) = setup("defaults-unwritable", true);
    let node = node.unwrap();
    let default = default_period(&host);
    // A file where the preferences file's folder should be, so the folder can't be made.
    let blocker = path.with_file_name("blocker");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&blocker, "").unwrap();
    let _held = host.set_preferences(Preferences::empty(blocker.join("preferences.toml")));

    let error = host
        .set_your_defaults(SMA, &Variant::All, &nine())
        .unwrap_err();
    assert!(matches!(error, DefaultsError::Preferences(_)), "{error:?}");
    assert_eq!(copy_period(&host), None, "the copy's edit is taken back");
    assert_eq!(
        node_period(&host, node),
        default,
        "the node's replace is taken back"
    );
    assert!(!host.graph().can_undo(), "nothing is left to undo");
}

#[test]
fn an_undo_whose_file_cant_be_written_puts_the_workspace_back() {
    let (mut host, path, node) = setup("defaults-undo-unwritable", true);
    let node = node.unwrap();
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    host.set_your_defaults(SMA, &Variant::All, &nine()).unwrap();
    // A folder where the file was, which reads as an error.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();

    let error = host.undo_with_preferences().unwrap_err();
    assert!(
        matches!(
            error,
            PreferencesUndoError::Preferences { put_back: None, .. }
        ),
        "{error:?}"
    );
    assert_eq!(
        copy_period(&host),
        Some(Setting::Int(9)),
        "the copy is made again"
    );
    assert_eq!(
        node_period(&host, node),
        Setting::Int(9),
        "the node is made again"
    );
    assert!(host.graph().can_undo(), "the step is still there to undo");
}

#[test]
fn an_undo_leaves_a_value_set_again_since() {
    let (mut host, path, _) = setup("defaults-undo-since", true);
    let schema = host.schema_of(SMA).unwrap().clone();
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    host.set_your_defaults(SMA, &Variant::All, &nine()).unwrap();
    let mut elsewhere = Preferences::open(&path).unwrap();
    elsewhere
        .set_plugin_fields(SMA, None, &schema, &[("period", Some(Setting::Int(12)))])
        .unwrap();

    let undone = host.undo_with_preferences().unwrap();
    assert!(undone.is_step(), "the undo walked nothing");
    assert_eq!(
        file_period(&host, &path),
        Setting::Int(12),
        "the value set in another window stays"
    );
    assert_eq!(
        copy_period(&host),
        None,
        "the workspace's copy is still taken back"
    );
}

#[test]
fn a_value_that_doesnt_fit_makes_no_edit() {
    let (mut host, path, _) = setup("defaults-invalid", true);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    let error = host
        .set_your_defaults(
            SMA,
            &Variant::All,
            &[("period", Some(Setting::Str("x".into())))],
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            DefaultsError::Preferences(PreferencesError::Invalid(_))
        ),
        "{error:?}"
    );
    assert!(!host.graph().can_undo(), "nothing is left to undo");
    assert!(!path.exists(), "the file isn't written");
}

#[test]
fn an_app_edit_reads_back_and_others_are_skipped() {
    let changes = vec![
        FieldChange {
            plugin: SMA.into(),
            variant: None,
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(9)),
        },
        FieldChange {
            plugin: SMA.into(),
            variant: Some(DefaultsVariant::Timeframe("1h".into())),
            field: "column".into(),
            before: Some(Setting::Str("close".into())),
            after: None,
        },
        FieldChange {
            plugin: SMA.into(),
            variant: Some(DefaultsVariant::Symbol("BTC/USD".into())),
            field: "period".into(),
            before: Some(Setting::Int(3)),
            after: Some(Setting::Int(4)),
        },
        FieldChange {
            plugin: SMA.into(),
            variant: Some(DefaultsVariant::Both {
                symbol: "BTC/USD".into(),
                timeframe: "1h".into(),
            }),
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(5)),
        },
    ];
    let bytes = encode(&changes);
    assert!(is_preferences(&bytes));
    assert_eq!(decode(&bytes), Some(changes), "the bytes read back");

    let later = b"28:achart-desktop.preferences.3,".to_vec();
    assert!(is_preferences(&later), "a later version is the file's too");
    assert_eq!(decode(&later), None, "a later version is skipped");
    let layouts = b"24:achart-desktop.layouts.1,".to_vec();
    assert!(
        !is_preferences(&layouts),
        "the windows' edits aren't the file's"
    );
    let mut cut = bytes.clone();
    cut.truncate(bytes.len() - 3);
    assert_eq!(decode(&cut), None, "cut bytes don't read");
}

#[test]
fn a_workspace_with_a_series_of_the_plugin_takes_the_copy() {
    let (mut host, path, _) = setup("defaults-series", false);
    let series = host
        .add_resolved_series(Series {
            kind: SMA.into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: None,
            placements: Vec::new(),
        })
        .unwrap();
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    host.set_your_defaults(SMA, &Variant::All, &nine()).unwrap();
    assert_eq!(copy_period(&host), Some(Setting::Int(9)));
    let settings = &host.graph().series(series).unwrap().settings;
    let period = Settings::decode(settings).unwrap().get("period").cloned();
    assert_eq!(
        period,
        Some(Setting::Int(9)),
        "the series is set in the group"
    );
}

#[test]
fn an_error_says_what_went_wrong() {
    let io = || PreferencesError::Io {
        path: "p.toml".into(),
        error: std::io::Error::other("full"),
    };
    let cases = [
        (DefaultsError::Preferences(io()).to_string(), "p.toml: full"),
        (
            PreferencesUndoError::Preferences {
                error: Box::new(io()),
                put_back: None,
            }
            .to_string(),
            "p.toml: full, so the workspace was put back",
        ),
        (
            PreferencesUndoError::Preferences {
                error: Box::new(io()),
                put_back: Some(Box::new(UndoError::OtherPorts {
                    edit: HostEdit::EndGroup,
                })),
            }
            .to_string(),
            "p.toml: full, and the workspace and the file differ: ",
        ),
    ];
    for (shown, start) in cases {
        assert!(
            shown.starts_with(start),
            "{shown:?} should start with {start:?}"
        );
    }
}

#[test]
fn a_step_that_didnt_edit_your_defaults_walks_whatever_the_file_holds() {
    let (mut host, path, node) = setup("defaults-other-step", true);
    let node = node.unwrap();
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    let workspace = LayerTarget {
        scope: TargetScope::Workspace,
        ..copy()
    };
    host.set_layer_value(&workspace, "period", Some(Setting::Int(7)))
        .unwrap();
    // A folder where the file would be, which reads as an error.
    fs::create_dir_all(&path).unwrap();

    let undone = host.undo_with_preferences().unwrap();
    assert!(undone.is_step(), "the undo walked nothing");
    assert_eq!(node_period(&host, node), default_period(&host));
    let redone = host.redo_with_preferences().unwrap();
    assert!(redone.is_step(), "the redo walked nothing");
    assert_eq!(node_period(&host, node), Setting::Int(7));
}

#[test]
fn an_undo_of_a_field_set_twice_puts_back_its_first_value() {
    let (mut host, path, _) = setup("defaults-twice", true);
    let default = default_period(&host);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    let twice = [
        ("period", Some(Setting::Int(9))),
        ("period", Some(Setting::Int(12))),
    ];
    host.set_your_defaults(SMA, &Variant::All, &twice).unwrap();
    assert_eq!(file_period(&host, &path), Setting::Int(12));

    let undone = host.undo_with_preferences().unwrap();
    assert!(undone.is_step(), "the undo walked nothing");
    assert_eq!(
        file_period(&host, &path),
        default,
        "the undo ends at the first value"
    );
}

#[test]
fn an_app_edit_from_before_variants_reads_as_one_of_every_symbol_and_timeframe() {
    let nine = Settings::new().with("period", 9_i64).encode().unwrap();
    let mut expected_1 = b"28:achart-desktop.preferences.1,10:achart.sma,6:period,0:,".to_vec();
    expected_1.extend(format!("{}:", nine.len()).bytes());
    expected_1.extend(&nine);
    expected_1.push(b',');
    assert_eq!(
        decode(&expected_1),
        Some(vec![FieldChange {
            plugin: SMA.into(),
            variant: None,
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(9)),
        }]),
        "a version 1 edit reads as one of every symbol and timeframe"
    );
    let unknown_variant =
        b"28:achart-desktop.preferences.2,10:achart.sma,5:range,1:x,6:period,0:,0:,";
    assert_eq!(
        decode(unknown_variant),
        None,
        "an unknown variant doesn't read"
    );
}

#[test]
fn a_walk_skips_changes_that_set_your_defaults_couldnt_make() {
    let (mut host, path, _) = setup("defaults-forged", true);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    let forged = [
        FieldChange {
            plugin: "evil.plugin".into(),
            variant: None,
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(1)),
        },
        FieldChange {
            plugin: SMA.into(),
            variant: None,
            field: "period".into(),
            before: None,
            after: Some(Setting::Str("x".into())),
        },
        FieldChange {
            plugin: SMA.into(),
            variant: None,
            field: "nothing".into(),
            before: None,
            after: Some(Setting::Int(1)),
        },
        FieldChange {
            plugin: SMA.into(),
            variant: Some(DefaultsVariant::Symbol(String::new())),
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(9)),
        },
        FieldChange {
            plugin: SMA.into(),
            variant: Some(DefaultsVariant::Both {
                symbol: "BTC".into(),
                timeframe: String::new(),
            }),
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(9)),
        },
    ];
    let graph = host.graph_mut();
    graph.begin_group();
    record(graph, &forged);
    graph.end_group();
    let undone = host.undo_with_preferences().unwrap();
    assert!(undone.is_step(), "the undo walked nothing");
    let redone = host.redo_with_preferences().unwrap();
    assert!(redone.is_step(), "the redo walked nothing");
    assert!(!path.exists(), "nothing was written to the file");
}

/// The period the workspace's copy of your defaults holds for `variant`, if it holds one.
fn copy_variant_period(host: &Host, variant: Variant) -> Option<Setting> {
    let target = LayerTarget { variant, ..copy() };
    match host.settings_layer(&target).unwrap() {
        None => None,
        Some(LayerValues::Applied(values)) => values.get("period").cloned(),
        Some(other) => panic!("the copy doesn't read: {other:?}"),
    }
}

/// Your defaults' variants in the file at `path`, each with its period.
fn file_variants(host: &Host, path: &Path) -> Vec<(Variant, Option<Setting>)> {
    let schema = host.schema_of(SMA).unwrap();
    let preferences = Preferences::open(path).unwrap();
    preferences
        .your_defaults(SMA, schema)
        .variants
        .into_iter()
        .map(|(variant, values)| (variant, values.get("period").cloned()))
        .collect()
}

#[test]
fn an_edit_of_a_rule_undoes_and_redoes_with_the_file() {
    let (mut host, path, node) = setup("defaults-variant-undo", true);
    let node = node.unwrap();
    let default = default_period(&host);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    let hour = Variant::Timeframe("1h".into());
    let period = Some(Setting::Int(9));

    host.set_your_defaults(SMA, &hour, &nine()).unwrap();
    assert_eq!(
        file_variants(&host, &path),
        [(hour.clone(), period.clone())],
        "the edit writes the rule to the file"
    );
    assert_eq!(
        file_period(&host, &path),
        default,
        "the values for every timeframe stay"
    );
    assert_eq!(copy_variant_period(&host, hour.clone()), period);
    assert_eq!(copy_period(&host), None);
    assert_eq!(
        node_period(&host, node),
        Setting::Int(9),
        "the node on a 1h chart takes the rule"
    );

    assert!(host.undo_with_preferences().unwrap().is_step());
    assert_eq!(
        file_variants(&host, &path),
        [],
        "the undo takes the rule out of the file"
    );
    assert_eq!(copy_variant_period(&host, hour.clone()), None);
    assert_eq!(node_period(&host, node), default);

    assert!(host.redo_with_preferences().unwrap().is_step());
    assert_eq!(
        file_variants(&host, &path),
        [(hour.clone(), period.clone())]
    );
    assert_eq!(copy_variant_period(&host, hour), period);
    assert_eq!(node_period(&host, node), Setting::Int(9));
}

#[test]
fn a_rule_for_another_timeframe_is_kept_and_reaches_no_other_chart() {
    let (mut host, path, node) = setup("defaults-variant-other", true);
    let node = node.unwrap();
    let default = default_period(&host);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    let four_hours = Variant::Timeframe("4h".into());
    host.set_your_defaults(SMA, &four_hours, &nine()).unwrap();
    assert_eq!(
        node_period(&host, node),
        default,
        "a rule for another timeframe doesn't reach the 1h chart"
    );
    assert_eq!(
        file_variants(&host, &path),
        [(four_hours, Some(Setting::Int(9)))]
    );
}

#[test]
fn a_rule_with_an_empty_symbol_or_timeframe_makes_no_edit() {
    let (mut host, path, _) = setup("defaults-empty-rule", true);
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    for variant in [
        Variant::Symbol(String::new()),
        Variant::Timeframe(String::new()),
        Variant::Both {
            symbol: "BTCUSDT".into(),
            timeframe: String::new(),
        },
    ] {
        let error = host.set_your_defaults(SMA, &variant, &nine()).unwrap_err();
        assert!(
            matches!(
                error,
                DefaultsError::Preferences(PreferencesError::EmptyRule)
            ),
            "{variant:?}: {error:?}"
        );
    }
    assert_eq!(
        DefaultsError::Preferences(PreferencesError::EmptyRule).to_string(),
        "a rule of your defaults needs a symbol or timeframe"
    );
    assert!(!host.graph().can_undo(), "no step");
    assert!(!path.exists(), "nothing was written to the file");
}

#[test]
fn a_host_without_preferences_edits_none_of_your_defaults() {
    let (mut host, _, _) = setup("defaults-not-held", true);
    let error = host
        .set_your_defaults(SMA, &Variant::All, &nine())
        .unwrap_err();
    assert!(
        matches!(error, DefaultsError::Preferences(PreferencesError::NotHeld)),
        "{error:?}"
    );
    assert!(!host.graph().can_undo(), "the refused edit left no step");
    assert!(host.outdated_defaults_copies().is_empty());

    host.set_layer_value(&copy(), "period", Some(Setting::Int(9)))
        .unwrap();
    for walk in [Host::undo_with_preferences, Host::redo_with_preferences] {
        let error = walk(&mut host).unwrap_err();
        assert!(
            matches!(
                &error,
                PreferencesUndoError::Preferences { error, put_back: None }
                    if matches!(**error, PreferencesError::NotHeld)
            ),
            "{error:?}"
        );
    }
    assert!(host.graph().can_undo(), "the refused undo walked nothing");
    assert_eq!(
        PreferencesError::NotHeld.to_string(),
        "the host holds no preferences"
    );
}
