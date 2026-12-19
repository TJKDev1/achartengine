use achart_abi::{Setting, Settings};
use achart_core::{ChartId, ChartState, NodeId, Owner, OwnerError, WindowId};
use achart_host::{FormEntry, Source, View};

use super::{FormWithoutNode, Narrower, PluginForm};
use crate::Host;
use crate::host::tests::{host, wasm};
use crate::host::{LayerTarget, StackError, TargetScope, Variant, YourDefaults};
use crate::tests::empty_folder;

const SMA: &str = "achart.sma";

/// A host with the SMA plugin loaded and a chart of `BTCUSDT` at `1h` in window 1, with no
/// node of the plugin.
fn charted(name: &str) -> (Host, ChartId) {
    let mut host = host(&empty_folder(name));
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
    (host, chart)
}

fn target(scope: TargetScope, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope,
        variant,
    }
}

fn defaults() -> LayerTarget {
    target(TargetScope::Defaults, Variant::All)
}

fn btc() -> Variant {
    Variant::Symbol("BTCUSDT".into())
}

fn period(value: i64) -> Settings {
    Settings::new().with("period", value)
}

/// Your defaults from the file: a period of 30.
fn thirty(values: &Settings) -> YourDefaults<'_> {
    YourDefaults {
        version: 1,
        values,
        variants: &[],
    }
}

fn form<'a>(host: &'a Host, owner: Option<Owner>, values: &Settings) -> PluginForm<'a> {
    let defaults = defaults();
    let request = FormWithoutNode {
        plugin: SMA,
        owner,
        your_defaults: thirty(values),
        target: &defaults,
    };
    host.form_without_node(&request, View::Full, None).unwrap()
}

fn entry<'a>(form: &'a PluginForm<'_>, name: &str) -> &'a FormEntry<'a> {
    form.form
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .find(|entry| entry.field.name == name)
        .unwrap()
}

#[test]
fn a_form_without_a_node_says_which_narrower_layers_win_on_the_chart() {
    let (mut host, chart) = charted("without-node-narrower");
    let workspace = target(TargetScope::Workspace, Variant::All);
    let chart_btc = target(TargetScope::Chart(chart), btc());
    host.set_settings_layer(&workspace, &period(12)).unwrap();
    host.set_settings_layer(&chart_btc, &period(9)).unwrap();
    let file = period(30);

    let form = form(&host, Some(Owner::Chart(chart)), &file);
    assert_eq!(
        form.target(),
        Some(&defaults()),
        "the form edits your defaults"
    );
    let field = entry(&form, "period");
    assert!(field.own, "your defaults from the file hold a period");
    assert_eq!(
        field.value,
        Setting::Int(9),
        "the chart's BTC value applies here"
    );
    let winner = field.overridden_by.and_then(|index| form.stack.get(index));
    assert_eq!(
        winner,
        Some(&chart_btc),
        "the entry names the layer that wins"
    );
    let nine = Setting::Int(9);
    let twelve = Setting::Int(12);
    assert_eq!(
        form.narrower("period"),
        vec![
            Narrower {
                target: &chart_btc,
                value: &nine,
            },
            Narrower {
                target: &workspace,
                value: &twelve,
            },
        ],
        "every narrower layer that sets it, topmost first"
    );
    assert!(
        form.narrower("column").is_empty(),
        "no layer above sets the column"
    );
}

#[test]
fn a_form_without_an_owner_leaves_out_the_charts_layers() {
    let (mut host, chart) = charted("without-node-no-owner");
    host.set_settings_layer(&target(TargetScope::Chart(chart), btc()), &period(9))
        .unwrap();
    let file = period(30);

    let form = form(&host, None, &file);
    let field = entry(&form, "period");
    assert_eq!(field.value, Setting::Int(30), "your defaults apply");
    assert_eq!(field.overridden_by, None);
    assert!(
        matches!(field.source, Source::Layer(index) if form.stack.get(index) == Some(&defaults()))
    );
    assert!(form.narrower("period").is_empty());
}

#[test]
fn a_workspace_with_a_copy_shows_the_copy_in_place_of_the_file() {
    let (mut host, chart) = charted("without-node-copy");
    host.set_settings_layer(&defaults(), &period(20)).unwrap();
    let file = period(30);

    let form = form(&host, Some(Owner::Chart(chart)), &file);
    assert_eq!(entry(&form, "period").value, Setting::Int(20));
}

#[test]
fn a_form_without_a_node_checks_its_request() {
    let (host, _chart) = charted("without-node-errors");
    let file = Settings::new();
    let defaults = defaults();
    let node = target(TargetScope::Node(NodeId::from_index(0)), Variant::All);
    let other = LayerTarget {
        plugin: "achart.missing".into(),
        ..defaults.clone()
    };
    let missing = Owner::Chart(ChartId(9_999));
    let cases: [(&str, Option<Owner>, &LayerTarget, StackError); 3] = [
        (
            "achart.missing",
            None,
            &other,
            StackError::NoSchema("achart.missing".into()),
        ),
        (
            SMA,
            Some(missing),
            &defaults,
            StackError::Owner(OwnerError::NoSuchOwner(missing)),
        ),
        (SMA, None, &node, StackError::NotInStack(node.clone())),
    ];
    for (plugin, owner, target, expected) in cases {
        let request = FormWithoutNode {
            plugin,
            owner,
            your_defaults: thirty(&file),
            target,
        };
        let error = host
            .form_without_node(&request, View::Full, None)
            .unwrap_err();
        assert_eq!(error, expected, "{plugin} {owner:?} {target}");
    }
}

#[test]
fn a_form_in_a_windows_context_takes_the_windows_layers_and_no_variants() {
    let (mut host, chart) = charted("without-node-window");
    let window = target(TargetScope::Window(WindowId(1)), Variant::All);
    host.set_settings_layer(&window, &period(7)).unwrap();
    host.set_settings_layer(&target(TargetScope::Chart(chart), Variant::All), &period(9))
        .unwrap();
    let file = period(30);

    let form = form(&host, Some(Owner::Window(WindowId(1))), &file);
    let seven = Setting::Int(7);
    assert_eq!(
        form.narrower("period"),
        vec![Narrower {
            target: &window,
            value: &seven,
        }],
        "the window's layer wins, and the chart's isn't in the stack"
    );
    assert!(
        form.stack.iter().all(|layer| layer.variant == Variant::All),
        "a window has no symbol or timeframe"
    );
}

#[test]
fn a_copy_holding_only_a_variant_still_replaces_the_file() {
    let (mut host, chart) = charted("without-node-copy-variant");
    let defaults_btc = target(TargetScope::Defaults, btc());
    host.set_settings_layer(&defaults_btc, &period(9)).unwrap();
    let file = period(30);
    let variants = [(btc(), period(40))];
    let defaults = defaults();
    let request = FormWithoutNode {
        plugin: SMA,
        owner: Some(Owner::Chart(chart)),
        your_defaults: YourDefaults {
            version: 1,
            values: &file,
            variants: &variants,
        },
        target: &defaults,
    };
    let form = host.form_without_node(&request, View::Full, None).unwrap();
    let field = entry(&form, "period");
    assert_eq!(
        field.value,
        Setting::Int(9),
        "the workspace's BTC copy applies"
    );
    assert!(!field.own, "the copy holds no value for every symbol");
}

#[test]
fn the_files_variants_apply_while_the_workspace_has_no_copy() {
    let (mut host, chart) = charted("without-node-file-variants");
    // A node of the plugin without a copy, as one added before the workspace took copies.
    host.add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let file = period(30);
    let variants = [(btc(), period(40))];
    let defaults = defaults();
    let request = FormWithoutNode {
        plugin: SMA,
        owner: Some(Owner::Chart(chart)),
        your_defaults: YourDefaults {
            version: 1,
            values: &file,
            variants: &variants,
        },
        target: &defaults,
    };
    let form = host.form_without_node(&request, View::Full, None).unwrap();
    let field = entry(&form, "period");
    assert!(
        field.own,
        "the file's value for every symbol is the target's"
    );
    assert_eq!(
        field.value,
        Setting::Int(40),
        "the file's BTC rule applies on a BTC chart"
    );
    let forty = Setting::Int(40);
    let defaults_btc = target(TargetScope::Defaults, btc());
    assert_eq!(
        form.narrower("period"),
        vec![Narrower {
            target: &defaults_btc,
            value: &forty,
        }]
    );
}

#[test]
fn rules_saved_in_the_preferences_file_are_the_forms_narrower_layers() {
    let folder = empty_folder("without-node-preferences-rules");
    let (host, chart) = charted("without-node-preferences-rules-host");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("preferences.toml");
    std::fs::write(
        &path,
        "version = 2\n[settings-versions]\n\"achart.sma\" = 1\n\
         [plugin.\"achart.sma\"]\nperiod = 30\n\
         [plugin.\"achart.sma\".timeframe.\"1h\"]\nperiod = 50\n\
         [plugin.\"achart.sma\".symbol.\"BTCUSDT\".timeframe.\"1h\"]\nperiod = 9\n\
         [plugin.\"achart.sma\".timeframe.\"4h\"]\nperiod = 70\n",
    )
    .unwrap();
    let preferences = crate::Preferences::open(&path).unwrap();
    let saved = preferences.your_defaults(SMA, host.schema_of(SMA).unwrap());
    let defaults = defaults();
    let request = FormWithoutNode {
        plugin: SMA,
        owner: Some(Owner::Chart(chart)),
        your_defaults: saved.as_your_defaults(),
        target: &defaults,
    };
    let form = host.form_without_node(&request, View::Full, None).unwrap();
    assert_eq!(entry(&form, "period").value, Setting::Int(9));
    let both = target(
        TargetScope::Defaults,
        Variant::Both {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
        },
    );
    let hour = target(TargetScope::Defaults, Variant::Timeframe("1h".into()));
    let (nine, fifty) = (Setting::Int(9), Setting::Int(50));
    assert_eq!(
        form.narrower("period"),
        vec![
            Narrower {
                target: &both,
                value: &nine,
            },
            Narrower {
                target: &hour,
                value: &fifty,
            },
        ],
        "the rules for BTC 1h charts and for 1h charts win, the 4h one doesn't apply"
    );
}
