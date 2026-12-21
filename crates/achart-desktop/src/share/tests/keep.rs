//! Importing only the preview lines the user keeps (#600).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use achart_abi::Setting;
use achart_core::Owner;
use achart_draw::theme::Mode;
use achart_workspace::share::{DefaultsVariant, LayoutDirection, ShareBody, ShareFile, StudyInput};

use super::super::keep::{kept_file, left_empty, line_needs_of};
use super::super::preview::to_host_variant;
use super::{add_btc_chart, cleanup, parse_share, write_file};
use crate::YourDefaults;
use crate::host::tests::{host, wasm};
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::share::{
    ImportLine, ImportTarget, Keep, LineNeed, PlannedChart, PlannedNode, PlannedToken,
    SETUP_MANIFEST, SetupImportTarget, SetupKeep, ShareImportError, UserShareFolders,
    read_setup_folder,
};
use crate::tests::empty_folder;

const SMA: &str = "achart.sma";
/// The SMA plugin's own default period, which an undone import falls back to.
const SMA_DEFAULT_PERIOD: i64 = 20;
/// The period `defaults_file` sets for every symbol and timeframe.
const DEFAULTS_PERIOD: i64 = 33;

fn settings_line(variant: Option<DefaultsVariant>) -> ImportLine {
    ImportLine::Settings {
        plugin: SMA.into(),
        variant,
    }
}

fn btc_1h() -> DefaultsVariant {
    DefaultsVariant::Both {
        symbol: "BTCUSDT".into(),
        timeframe: "1h".into(),
    }
}

fn node_line(name: &str) -> ImportLine {
    ImportLine::StudyNode { name: name.into() }
}

fn keep(lines: impl IntoIterator<Item = ImportLine>) -> Keep {
    Keep::Lines(lines.into_iter().collect())
}

fn defaults_file() -> ShareFile {
    parse_share(concat!(
        "about.kind = \"defaults\"\n",
        "about.name = \"Mine\"\n",
        "[settings.\"achart.sma\"]\nperiod = 33\n",
        "[settings.\"achart.sma\".symbol.\"BTCUSDT\".timeframe.\"1h\"]\nperiod = 44\n",
    ))
}

fn defaults_layer(variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant,
    }
}

#[test]
fn defaults_import_applies_kept_layers_leaves_unticked_alone_and_undoes() {
    let dir = empty_folder("share-keep-defaults");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let sma = host
        .add_resolved(&sma_id, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let file = defaults_file();
    let target = ImportTarget::WorkspaceDefaults;

    let preview = host.preview_share(&file, &target);
    assert_eq!(
        preview.lines,
        vec![settings_line(None), settings_line(Some(btc_1h()))],
        "one line per plugin layer"
    );
    let change_lines: Vec<_> = preview.changes.iter().map(|c| c.line.clone()).collect();
    assert_eq!(change_lines, preview.lines, "each change names its line");

    let outcome = host
        .import_share("mine", &file, &keep([settings_line(None)]), &target, None)
        .unwrap();
    assert_eq!(outcome.preview.lines, vec![settings_line(None)]);
    assert_eq!(host.graph().undo_label(), Some("Import defaults \"Mine\""));
    let resolved = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(
        resolved.settings.get("period"),
        Some(&Setting::Int(DEFAULTS_PERIOD)),
        "kept base defaults apply"
    );
    let variant = defaults_layer(to_host_variant(&btc_1h()));
    assert_eq!(
        host.settings_layer(&variant).unwrap(),
        None,
        "unticked variant layer untouched"
    );

    let _walked = host.undo().unwrap();
    let after_undo = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(
        after_undo.settings.get("period"),
        Some(&Setting::Int(SMA_DEFAULT_PERIOD)),
        "undo restores the plugin default"
    );
    assert_eq!(
        host.settings_layer(&defaults_layer(Variant::All)).unwrap(),
        None,
        "undo removes the kept layer"
    );
    cleanup(&dir);
}

fn chained_study() -> ShareFile {
    parse_share(concat!(
        "about.kind = \"study-set\"\n",
        "about.name = \"Chain\"\n",
        "[node.\"fast\"]\nplugin = \"achart.sma\"\nvalues.period = 5\ninputs.0 = \"chart\"\n",
        "[node.\"slow\"]\nplugin = \"achart.sma\"\nvalues.period = 15\n",
        "inputs.0 = \"node:fast\"\ninputs.1 = \"node:fast\"\n",
        "[node.\"solo\"]\nplugin = \"achart.sma\"\nvalues.period = 30\ninputs.0 = \"chart\"\n",
    ))
}

#[test]
fn study_node_kept_without_the_node_it_reads_is_refused_before_any_change() {
    let dir = empty_folder("share-keep-study");
    let mut host = host(&dir);
    let walk_id = host
        .load_plugin(&wasm("achart-test-plugin-random-walk"), &[])
        .unwrap();
    host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let walk = host
        .add_resolved(&walk_id, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let nodes_before = host.graph().descriptions().count();
    let label_before = host.graph().undo_label().map(str::to_owned);
    let study = chained_study();
    let target = ImportTarget::Chart {
        chart,
        source: Some(walk),
    };

    let need = LineNeed {
        line: node_line("slow"),
        needs: node_line("fast"),
    };
    let preview = host.preview_share(&study, &target);
    assert_eq!(preview.line_needs, vec![need.clone()]);
    let node_lines: Vec<_> = preview.added_nodes.iter().map(PlannedNode::line).collect();
    assert_eq!(node_lines, preview.lines, "every node is a line");

    let slow_only = keep([node_line("slow")]);
    let selected = host.preview_kept_share(&study, &slow_only, &target);
    assert_eq!(*selected.unwrap_err(), need);
    let err = host
        .import_share("chain", &study, &slow_only, &target, None)
        .unwrap_err();
    assert!(
        matches!(&err, ShareImportError::MissingLine(unmet) if **unmet == need),
        "{err}"
    );
    assert_eq!(
        err.to_string(),
        "can't import study node `slow` without study node `fast`, which was left out"
    );
    assert_eq!(host.graph().descriptions().count(), nodes_before);
    assert_eq!(
        host.graph().undo_label().map(str::to_owned),
        label_before,
        "no undo group recorded"
    );

    let kept = keep([node_line("fast"), node_line("solo")]);
    let outcome = host
        .import_share("chain", &study, &kept, &target, None)
        .unwrap();
    let added: BTreeSet<_> = outcome.added_nodes.keys().cloned().collect();
    assert_eq!(
        added,
        BTreeSet::from(["fast".into(), "solo".into()]),
        "a node may be left out when nothing kept reads it"
    );
    assert_eq!(host.graph().descriptions().count(), nodes_before + 2);
    let _walked = host.undo().unwrap();
    assert_eq!(host.graph().descriptions().count(), nodes_before);
    cleanup(&dir);
}

fn two_token_theme() -> ShareFile {
    parse_share(
        "color.up = \"#00ff00\"\ncolor.down = \"#ff0000\"\n[dark]\ncolor.up = \"#008800\"\n",
    )
}

fn up_line(mode: Option<Mode>) -> ImportLine {
    ImportLine::Token {
        mode,
        token: "color.up".into(),
    }
}

#[test]
fn theme_copy_keeps_only_kept_tokens_and_skips_a_file_with_none_left() {
    let dir = empty_folder("share-keep-theme");
    let mut host = host(&dir);
    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let theme = two_token_theme();

    let preview = host.preview_share(&theme, &ImportTarget::FolderOnly);
    let token_lines: Vec<_> = preview
        .theme_tokens
        .iter()
        .map(PlannedToken::line)
        .collect();
    assert_eq!(token_lines, preview.lines);
    assert!(preview.lines.contains(&up_line(Some(Mode::Dark))));

    let outcome = host
        .import_share(
            "mine",
            &theme,
            &keep([up_line(None)]),
            &ImportTarget::FolderOnly,
            Some(&folders),
        )
        .unwrap();
    let copied = fs::read_to_string(outcome.copied_to.unwrap()).unwrap();
    assert!(copied.contains("color.up = \"#00ff00\""), "{copied}");
    assert!(!copied.contains("color.down"), "unticked token left out");
    assert!(!copied.contains("#008800"), "unticked dark token left out");

    let outcome = host
        .import_share(
            "empty",
            &theme,
            &keep([]),
            &ImportTarget::FolderOnly,
            Some(&folders),
        )
        .unwrap();
    assert_eq!(outcome.copied_to, None);
    assert!(!folders.themes.join("empty.toml").exists());
    cleanup(&dir);
}

#[test]
fn preset_with_its_line_unticked_is_neither_applied_nor_copied() {
    let dir = empty_folder("share-keep-preset");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let layer = LayerTarget {
        plugin: sma_id,
        scope: TargetScope::Workspace,
        variant: Variant::All,
    };
    let preset = parse_share("about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 7\n");
    let target = ImportTarget::Layer(layer.clone());
    assert_eq!(
        host.preview_share(&preset, &target).lines,
        vec![settings_line(None)]
    );

    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let outcome = host
        .import_share("p", &preset, &keep([]), &target, Some(&folders))
        .unwrap();
    assert_eq!(host.settings_layer(&layer).unwrap(), None);
    assert_eq!(host.graph().undo_label(), None);
    assert_eq!(
        outcome.copied_to, None,
        "no empty preset replaces the user's"
    );
    assert!(!folders.presets.exists());
    cleanup(&dir);
}

#[test]
fn layout_import_adds_only_kept_charts() {
    let dir = empty_folder("share-keep-layout");
    let mut host = host(&dir);
    let layout = parse_share(concat!(
        "about.kind = \"layout\"\n",
        "[window.\"main\".chart.\"btc\"]\nsymbol = \"BTCUSDT\"\ntimeframe = \"1h\"\n",
        "[window.\"side\".chart.\"eth\"]\nsymbol = \"ETHUSDT\"\ntimeframe = \"15m\"\n",
    ));
    let btc = ImportLine::LayoutChart {
        window: "main".into(),
        chart: "btc".into(),
    };
    let preview = host.preview_share(&layout, &ImportTarget::WorkspaceLayout);
    let chart_lines: Vec<_> = preview
        .layout_charts
        .iter()
        .map(PlannedChart::line)
        .collect();
    assert_eq!(chart_lines, preview.lines);

    let outcome = host
        .import_share(
            "l",
            &layout,
            &keep([btc]),
            &ImportTarget::WorkspaceLayout,
            None,
        )
        .unwrap();
    let added: Vec<_> = outcome.added_charts.keys().cloned().collect();
    assert_eq!(added, vec![("main".into(), "btc".into())]);
    assert_eq!(
        host.graph().windows().count(),
        1,
        "emptied window not added"
    );
    let _walked = host.undo().unwrap();
    assert_eq!(host.graph().charts().count(), 0);
    cleanup(&dir);
}

#[test]
fn layout_previews_keep_display_order_separate_from_chart_rows() {
    let dir = empty_folder("share-layout-preview");
    let host = host(&dir);
    let text = concat!(
        "about.kind = \"layout\"\n",
        "[window.\"main\"]\ndirection = \"top-to-bottom\"\n",
        "charts = [\"b\", \"a\"]\nshares = [3.0, 1.0]\n",
        "[window.\"main\".chart.\"a\"]\nsymbol = \"A\"\ntimeframe = \"1h\"\n",
        "[window.\"main\".chart.\"b\"]\nsymbol = \"B\"\ntimeframe = \"1h\"\nlink = \"g1\"\n",
    );
    let file = parse_share(text);
    let workspace = ImportTarget::WorkspaceLayout;
    let preview = host.preview_share(&file, &workspace);
    let main = &preview.source_layout.as_ref().unwrap().windows["main"];
    assert_eq!(main.direction, Some(LayoutDirection::TopToBottom));
    assert_eq!(main.order, ["b", "a"]);
    assert_eq!(main.shares, [3.0, 1.0]);
    assert_eq!(main.charts["b"].link.as_deref(), Some("g1"));
    assert_eq!(main.charts["a"].link, None);
    assert_eq!(preview.layout_charts[0].chart, "a");
    assert_eq!(preview.layout_charts[1].chart, "b");

    let setup_dir = dir.join("setup");
    write_starter_setup(&setup_dir);
    write_file(&setup_dir.join("layout.toml"), text);
    let setup = read_setup_folder(&setup_dir).unwrap();
    let folder = host.preview_setup(&setup, &SetupImportTarget::default());
    let layout = folder
        .files
        .iter()
        .find(|(path, _)| path == "layout.toml")
        .unwrap();
    assert_eq!(layout.1.source_layout, preview.source_layout);
    assert!(
        folder
            .files
            .iter()
            .all(|(path, file)| path == "layout.toml" || file.source_layout.is_none()),
        "only the layout file carries window metadata"
    );

    let lines = BTreeSet::from([preview.layout_charts[1].line()]);
    let single = Keep::Lines(lines.clone());
    let selected = host.preview_kept_share(&file, &single, &workspace).unwrap();
    let selection = SetupKeep::Files(BTreeMap::from([("layout.toml".into(), lines)]));
    let target = SetupImportTarget {
        apply_layout: true,
        ..SetupImportTarget::default()
    };
    let filtered = host
        .preview_kept_setup(&setup, &selection, &target)
        .unwrap();
    assert_eq!(filtered.files.len(), 1);
    let chart_preview = &filtered.files[0].1;
    assert_eq!(chart_preview, &selected);
    assert_eq!(chart_preview.layout_charts, preview.layout_charts[1..]);
    let main = &chart_preview.source_layout.as_ref().unwrap().windows["main"];
    assert_eq!(main.order, ["b"]);
    assert_eq!(main.shares, [3.0]);
    assert_eq!(main.charts.len(), 1);
    assert_eq!(main.charts["b"].link.as_deref(), Some("g1"));
    cleanup(&dir);
}

#[test]
fn empty_selection_leaves_no_chart_rows_and_skips_setup_files() {
    let dir = empty_folder("share-empty-preview");
    let host = host(&dir);
    let setup_dir = dir.join("setup");
    write_starter_setup(&setup_dir);
    let setup = read_setup_folder(&setup_dir).unwrap();
    let layout = &setup.layout.as_ref().unwrap().file;
    let preview = host
        .preview_kept_share(layout, &keep([]), &ImportTarget::WorkspaceLayout)
        .unwrap();
    assert!(preview.lines.is_empty());
    assert!(preview.layout_charts.is_empty());
    assert!(preview.source_layout.unwrap().windows.is_empty());

    let empty = SetupKeep::Files(BTreeMap::new());
    let folder = host
        .preview_kept_setup(&setup, &empty, &SetupImportTarget::default())
        .unwrap();
    assert!(folder.files.is_empty());
    cleanup(&dir);
}

#[test]
fn kept_layout_drops_left_out_charts_from_order_and_matching_shares() {
    let text = concat!(
        "about.kind = \"layout\"\n",
        "[window.\"main\"]\ncharts = [\"a\", \"b\"]\nshares = [1.0, 2.0]\n",
        "[window.\"main\".chart.\"a\"]\nsymbol = \"A\"\ntimeframe = \"1h\"\n",
        "[window.\"main\".chart.\"b\"]\nsymbol = \"B\"\ntimeframe = \"1h\"\n",
        "[window.\"loose\"]\ncharts = [\"a\", \"b\"]\nshares = [1.0]\n",
        "[window.\"loose\".chart.\"a\"]\nsymbol = \"A\"\ntimeframe = \"1h\"\n",
        "[window.\"loose\".chart.\"b\"]\nsymbol = \"B\"\ntimeframe = \"1h\"\n",
        "[window.\"blank\"]\n",
    );
    let layout = parse_share(text);
    let chart = |window: &str, chart: &str| ImportLine::LayoutChart {
        window: window.into(),
        chart: chart.into(),
    };
    let selection = keep([chart("main", "b"), chart("loose", "b")]);
    let dir = empty_folder("share-kept-layout-preview");
    let preview = host(&dir)
        .preview_kept_share(&layout, &selection, &ImportTarget::FolderOnly)
        .unwrap();
    cleanup(&dir);
    let rows: Vec<_> = preview
        .layout_charts
        .iter()
        .map(PlannedChart::line)
        .collect();
    assert_eq!(rows, [chart("loose", "b"), chart("main", "b")]);
    let kept = preview.source_layout.unwrap();
    let main = &kept.windows["main"];
    assert_eq!(main.order, vec!["b".to_owned()]);
    assert_eq!(main.shares, vec![2.0], "shares follow the order");
    let loose = &kept.windows["loose"];
    assert_eq!(loose.order, vec!["b".to_owned()]);
    assert_eq!(
        loose.shares,
        vec![1.0],
        "shares not matching the order stay"
    );
    assert!(
        kept.windows.contains_key("blank"),
        "a window empty in the file stays"
    );
}

#[test]
fn keeping_every_line_leaves_each_kind_of_file_unchanged() {
    let files = [
        two_token_theme(),
        defaults_file(),
        chained_study(),
        parse_share("about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 7\n"),
        parse_share(concat!(
            "about.kind = \"layout\"\n",
            "[window.\"main\"]\ncharts = [\"a\"]\nshares = [1.0]\n",
            "[window.\"main\".chart.\"a\"]\nsymbol = \"A\"\ntimeframe = \"1h\"\n",
        )),
    ];
    for file in files {
        let kind = file.kind();
        let all_lines = keep(super::super::keep::lines_of(&file));
        for keep in [Keep::All, all_lines] {
            let kept = kept_file(&file, &keep).unwrap();
            assert_eq!(kept, file, "{kind} with {keep:?}");
            assert!(!left_empty(&file, &kept), "{kind}");
        }
    }
    let blank = parse_share("about.kind = \"theme\"\n");
    let kept = kept_file(&blank, &keep([])).unwrap();
    assert!(
        !left_empty(&blank, &kept),
        "a file with no lines isn't left empty"
    );
}

#[test]
fn defaults_drop_a_plugin_whose_layers_are_all_unticked() {
    let file = parse_share(concat!(
        "about.kind = \"defaults\"\n",
        "[settings.\"achart.sma\"]\nperiod = 33\n",
        "[settings.\"achart.ema\"]\nperiod = 12\n",
        "[settings.\"achart.ema\".timeframe.\"1h\"]\nperiod = 9\n",
    ));
    let kept = kept_file(&file, &keep([settings_line(None)])).unwrap();
    let ShareBody::Defaults(defaults) = kept.body else {
        panic!("still defaults");
    };
    let plugins: Vec<_> = defaults.plugins.keys().cloned().collect();
    assert_eq!(plugins, vec![SMA.to_owned()]);

    let variant_only = ImportLine::Settings {
        plugin: "achart.ema".into(),
        variant: Some(DefaultsVariant::Timeframe("1h".into())),
    };
    let kept = kept_file(&file, &keep([variant_only])).unwrap();
    let ShareBody::Defaults(defaults) = kept.body else {
        panic!("still defaults");
    };
    let ema = &defaults.plugins["achart.ema"];
    assert!(ema.values.is_empty(), "base values unticked");
    assert_eq!(ema.variants.len(), 1);
}

#[test]
fn an_input_from_a_node_the_file_lacks_is_no_line_need() {
    // The parser refuses such an input, so build the file by hand.
    let mut study = chained_study();
    let ShareBody::StudySet(set) = &mut study.body else {
        panic!("a study set");
    };
    let slow = set.nodes.get_mut("slow").unwrap();
    slow.inputs = BTreeMap::from([(
        0,
        StudyInput::Node {
            name: "ghost".into(),
            port: 0,
        },
    )]);
    assert_eq!(line_needs_of(&study), Vec::new());
}

#[test]
fn import_lines_describe_themselves() {
    let cases = [
        (settings_line(None), "the values for `achart.sma`"),
        (
            settings_line(Some(btc_1h())),
            "the values for `achart.sma` for BTCUSDT at 1h",
        ),
        (
            settings_line(Some(DefaultsVariant::Symbol("ETH".into()))),
            "the values for `achart.sma` for ETH",
        ),
        (
            settings_line(Some(DefaultsVariant::Timeframe("5m".into()))),
            "the values for `achart.sma` at 5m",
        ),
        (up_line(None), "token `color.up`"),
        (up_line(Some(Mode::Light)), "token `color.up` in light mode"),
        (node_line("ma"), "study node `ma`"),
        (
            ImportLine::LayoutChart {
                window: "w".into(),
                chart: "c".into(),
            },
            "chart `c` in window `w`",
        ),
    ];
    for (line, words) in cases {
        assert_eq!(line.to_string(), words, "{line:?}");
    }
}

fn write_starter_setup(setup_dir: &Path) {
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        concat!(
            "about.format = 1\nabout.kind = \"setup\"\nabout.name = \"Starter\"\n",
            "theme = \"stone.toml\"\ndefaults = \"defaults.toml\"\nlayout = \"layout.toml\"\n",
        ),
    );
    write_file(&setup_dir.join("stone.toml"), "color.up = \"#22aa88\"\n");
    write_file(
        &setup_dir.join("defaults.toml"),
        concat!(
            "about.kind = \"defaults\"\n",
            "[settings.\"achart.sma\"]\nperiod = 33\n",
            "[settings.\"achart.sma\".symbol.\"BTCUSDT\".timeframe.\"1h\"]\nperiod = 44\n",
        ),
    );
    write_file(
        &setup_dir.join("layout.toml"),
        "about.kind = \"layout\"\n[window.\"extra\".chart.\"eth\"]\nsymbol = \"ETHUSDT\"\ntimeframe = \"15m\"\n",
    );
}

#[test]
fn setup_import_applies_kept_lines_per_file_and_skips_files_left_empty() {
    let dir = empty_folder("share-keep-setup");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let sma = host
        .add_resolved(&sma_id, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let setup_dir = dir.join("setup");
    write_starter_setup(&setup_dir);
    let read = read_setup_folder(&setup_dir).unwrap();
    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let target = SetupImportTarget {
        apply_defaults: true,
        apply_layout: true,
        study_chart: None,
    };
    let keep = SetupKeep::Files(BTreeMap::from([
        (
            "defaults.toml".to_owned(),
            BTreeSet::from([settings_line(None)]),
        ),
        ("layout.toml".to_owned(), BTreeSet::new()),
    ]));

    let outcome = host
        .import_setup("starter", &read, &keep, &target, Some(&folders))
        .unwrap();
    assert_eq!(
        outcome.copied_files,
        vec![folders.defaults.join("defaults.toml")],
        "theme missing from the map keeps nothing, so it isn't copied"
    );
    let copied = fs::read_to_string(&outcome.copied_files[0]).unwrap();
    assert!(
        !copied.contains("44"),
        "unticked variant left out of the copy"
    );
    assert_eq!(host.graph().charts().count(), 1, "unticked layout chart");
    let resolved = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(
        resolved.settings.get("period"),
        Some(&Setting::Int(DEFAULTS_PERIOD)),
        "kept base defaults apply, unticked variant doesn't"
    );
    assert_eq!(host.graph().undo_label(), Some("Import setup \"Starter\""));

    let _walked = host.undo().unwrap();
    let after_undo = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(
        after_undo.settings.get("period"),
        Some(&Setting::Int(SMA_DEFAULT_PERIOD)),
        "undo restores the plugin default"
    );
    cleanup(&dir);
}

#[test]
fn setup_refuses_a_study_node_kept_without_its_upstream() {
    let dir = empty_folder("share-keep-setup-needs");
    let mut host = host(&dir);
    host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let setup_dir = dir.join("setup");
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        concat!(
            "about.format = 1\nabout.kind = \"setup\"\n",
            "layout = \"layout.toml\"\nstudy-sets = [\"chain.toml\"]\n",
        ),
    );
    write_file(
        &setup_dir.join("layout.toml"),
        "about.kind = \"layout\"\n[window.\"w\".chart.\"c\"]\nsymbol = \"X\"\ntimeframe = \"1h\"\n",
    );
    write_file(&setup_dir.join("chain.toml"), &chained_study().to_toml());
    let read = read_setup_folder(&setup_dir).unwrap();
    let keep = SetupKeep::Files(BTreeMap::from([
        (
            "layout.toml".to_owned(),
            BTreeSet::from([ImportLine::LayoutChart {
                window: "w".into(),
                chart: "c".into(),
            }]),
        ),
        ("chain.toml".to_owned(), BTreeSet::from([node_line("slow")])),
    ]));
    let target = SetupImportTarget {
        apply_defaults: false,
        apply_layout: true,
        study_chart: Some((chart, None)),
    };
    let need = host.preview_kept_setup(&read, &keep, &target).unwrap_err();
    assert_eq!(need.line, node_line("slow"));
    assert_eq!(need.needs, node_line("fast"));
    let err = host
        .import_setup("s", &read, &keep, &target, None)
        .unwrap_err();
    assert!(
        matches!(&err, ShareImportError::MissingLine(unmet) if unmet == &need),
        "{err}"
    );
    assert_eq!(host.graph().charts().count(), 1, "layout not half-applied");
    cleanup(&dir);
}
