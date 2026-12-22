use std::collections::BTreeMap;
use std::error::Error as _;
use std::fs;
use std::path::Path;

use achart_abi::manifest::Permission;
use achart_abi::settings_schema::{Rename, Step};
use achart_abi::tags::{LIVE_ORDERS, ORDERS};
use achart_abi::{Setting, Settings};
use achart_core::{
    Change, ChartId, ChartState, ColumnSpec, ColumnType, Context, Input, Node, NodeDescription,
    NodeError, NodeId, Owner, Schema, WindowId,
};
use achart_draw::theme::{About, ColorToken, Kind, ThemeFile, Token, Value};
use achart_host::DropReason;
use achart_workspace::share::{PluginDefaults, ShareBody, ShareFile, ShareKind, StudyInput};

use super::{
    ImportTarget, Keep, MAX_SETUP_BYTES, MAX_SETUP_FILES, MAX_SHARE_FILE_BYTES, MigrationNote,
    PluginIssue, RiskMark, SETUP_MANIFEST, SetupError, SetupImportTarget, SetupKeep, SetupWarning,
    ShareExportError, ShareFileError, ShareImportError, UserShareFolders, export_overlay,
    export_theme, read_setup_folder, read_share_file, upstream_of_live_brokers,
};
use crate::Host;
use crate::YourDefaults;
use crate::host::tests::{host, wasm};
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::tests::empty_folder;

/// Minimal test node with configurable input tags (for live/paper broker reachability tests).
#[derive(Debug)]
struct TaggedSink {
    inputs: Vec<Schema>,
}

impl Node for TaggedSink {
    fn inputs(&self) -> Vec<Schema> {
        self.inputs.clone()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// Minimal test node forwarding one input to one output with configurable output tags.
#[derive(Debug)]
struct TaggedRelay {
    out_tags: Vec<String>,
}

impl Node for TaggedRelay {
    fn inputs(&self) -> Vec<Schema> {
        vec![sma_schema_input()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec {
                name: "quantity".into(),
                column_type: ColumnType::F64,
            }],
            key: Some(ColumnType::Timestamp),
            tags: self.out_tags.clone(),
        }]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new()])
    }
}

fn orders_schema(tags: &[&str]) -> Schema {
    Schema {
        columns: vec![ColumnSpec {
            name: "quantity".into(),
            column_type: ColumnType::F64,
        }],
        key: Some(ColumnType::Timestamp),
        tags: tags.iter().map(|&t| t.into()).collect(),
    }
}

fn sma_schema_input() -> Schema {
    Schema {
        columns: vec![ColumnSpec {
            name: "sma".into(),
            column_type: ColumnType::F64,
        }],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn add_btc_chart(host: &mut Host) -> ChartId {
    host.graph_mut().add_window(WindowId(1));
    host.graph_mut()
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap()
}

fn add_dummy(host: &mut Host, kind: &str, node: Box<dyn Node>) -> NodeId {
    host.graph_mut().add_node(
        node,
        NodeDescription {
            kind: kind.into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    )
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn cleanup(dir: &Path) {
    let _ignored = fs::remove_dir_all(dir);
}

fn write_full_setup(dir: &Path) {
    let manifest = concat!(
        "about.format = 1\nabout.kind = \"setup\"\nabout.name = \"Swing\"\n",
        "theme = \"theme.toml\"\noverlays = [\"overlays/red-up.toml\"]\n",
        "defaults = \"defaults.toml\"\nlayout = \"layout.toml\"\n",
        "presets = [\"presets/fast.toml\"]\nstudy-sets = [\"studies/dual.toml\"]\n",
    );
    write_file(&dir.join(SETUP_MANIFEST), manifest);
    write_file(&dir.join("theme.toml"), "color.up = \"#00ff00\"\n");
    write_file(
        &dir.join("overlays/red-up.toml"),
        "about.kind = \"overlay\"\ncolor.up = \"#ff0000\"\n",
    );
    write_file(
        &dir.join("defaults.toml"),
        "about.kind = \"defaults\"\n[settings.\"achart.sma\"]\nperiod = 10\n",
    );
    write_file(
        &dir.join("layout.toml"),
        "about.kind = \"layout\"\n[window.\"main\".chart.\"btc\"]\nsymbol = \"BTCUSDT\"\ntimeframe = \"1h\"\n",
    );
    write_file(
        &dir.join("presets/fast.toml"),
        "about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 5\n",
    );
    write_file(
        &dir.join("studies/dual.toml"),
        "about.kind = \"study-set\"\n[node.\"ma\"]\nplugin = \"achart.sma\"\nvalues.period = 9\ninputs.0 = \"chart\"\n",
    );
}

#[test]
fn reads_valid_setup_folder_and_skips_wasm_and_non_share_files() {
    let dir = empty_folder("share-setup-ok");
    write_full_setup(&dir);
    fs::write(dir.join("evil.wasm"), b"\0asm\x01\0\0\0").unwrap();
    fs::write(dir.join("readme.txt"), b"notes").unwrap();
    fs::write(dir.join("extra.toml"), b"not valid = = toml").unwrap();

    let setup = read_setup_folder(&dir).unwrap();
    assert_eq!(setup.header.about.name.as_deref(), Some("Swing"));
    assert!(setup.theme.is_some());
    assert_eq!(setup.overlays.len(), 1);
    assert!(setup.defaults.is_some());
    assert!(setup.layout.is_some());
    assert_eq!(setup.presets.len(), 1);
    assert_eq!(setup.study_sets.len(), 1);
    for expected in [
        SetupWarning::SkippedWasm {
            path: "evil.wasm".into(),
        },
        SetupWarning::SkippedNonShareFile {
            path: "readme.txt".into(),
        },
        SetupWarning::SkippedNonShareFile {
            path: "extra.toml".into(),
        },
    ] {
        assert!(setup.warnings.contains(&expected), "missing {expected:?}");
        assert!(!expected.to_string().is_empty());
    }
    cleanup(&dir);
}

#[test]
fn writing_a_preset_accepts_the_exact_share_limit_and_rejects_one_more_byte() {
    let dir = empty_folder("preset-byte-limit");
    let folders = UserShareFolders::beside(&dir.join("preferences.toml"));
    let mut file = parse_share("about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 7\n");
    file.header.about.description = Some("x".into());
    let length = achart_workspace::share::MAX_SHARE_BYTES - file.to_toml().len() + 1;
    file.header.about.description = Some("x".repeat(length));
    let path = super::presets::write_preset(&folders, "exact", &file).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), MAX_SHARE_FILE_BYTES);
    file.header.about.description = Some("x".repeat(length + 1));
    let oversized = path.with_file_name("oversized.toml");
    assert!(matches!(
        super::presets::write_preset(&folders, "oversized", &file),
        Err(crate::PresetError::File(ShareFileError::TooLarge(path))) if path == oversized
    ));
    assert!(!oversized.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn refuses_oversized_share_file_and_setup_file_and_byte_limits() {
    let dir = empty_folder("share-limits");
    fs::create_dir_all(&dir).unwrap();
    let big = dir.join("big.toml");
    let over = usize::try_from(MAX_SHARE_FILE_BYTES).unwrap() + 1;
    fs::write(&big, vec![b' '; over]).unwrap();
    let err = read_share_file(&big).unwrap_err();
    assert!(matches!(err, ShareFileError::TooLarge(_)));
    assert!(!err.to_string().is_empty());
    assert!(err.source().is_none());

    let many = dir.join("many");
    write_file(&many.join(SETUP_MANIFEST), "about.kind = \"setup\"\n");
    for i in 0..MAX_SETUP_FILES {
        write_file(&many.join(format!("f{i}.txt")), "x");
    }
    assert!(matches!(
        read_setup_folder(&many),
        Err(SetupError::TooManyFiles)
    ));

    let heavy = dir.join("heavy");
    write_file(&heavy.join(SETUP_MANIFEST), "about.kind = \"setup\"\n");
    let over_total = usize::try_from(MAX_SETUP_BYTES).unwrap() + 1;
    fs::write(heavy.join("blob.bin"), vec![0_u8; over_total]).unwrap();
    assert!(matches!(
        read_setup_folder(&heavy),
        Err(SetupError::TooLarge { .. })
    ));
    cleanup(&dir);
}

#[test]
fn refuses_bad_setup_manifests_and_referenced_files() {
    let dir = empty_folder("share-setup-errors");
    let not_dir = dir.join("plain.toml");
    write_file(&not_dir, "color.up = \"#112233\"\n");
    assert!(matches!(
        read_setup_folder(&not_dir),
        Err(SetupError::NotAFolder(_))
    ));

    let empty = dir.join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(matches!(
        read_setup_folder(&empty),
        Err(SetupError::MissingManifest)
    ));

    let wrong_manifest = dir.join("wrong-manifest");
    write_file(
        &wrong_manifest.join(SETUP_MANIFEST),
        "about.kind = \"preset\"\n[settings.\"a\"]\nx = 1\n",
    );
    assert!(matches!(
        read_setup_folder(&wrong_manifest),
        Err(SetupError::ManifestWrongKind(ShareKind::Preset))
    ));

    let missing_ref = dir.join("missing-ref");
    write_file(
        &missing_ref.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ntheme = \"nope.toml\"\n",
    );
    assert!(matches!(
        read_setup_folder(&missing_ref),
        Err(SetupError::MissingReferencedFile(_))
    ));

    let wrong_ref = dir.join("wrong-ref");
    write_file(
        &wrong_ref.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ndefaults = \"theme.toml\"\n",
    );
    write_file(&wrong_ref.join("theme.toml"), "color.up = \"#112233\"\n");
    assert!(matches!(
        read_setup_folder(&wrong_ref),
        Err(SetupError::WrongReferencedKind {
            found: ShareKind::Theme,
            ..
        })
    ));
    cleanup(&dir);
}

#[cfg(unix)]
#[test]
fn setup_folder_and_single_share_file_never_follow_symlinks() {
    use std::os::unix::fs::symlink;

    let dir = empty_folder("share-symlinks");
    let outside = dir.join("outside.toml");
    write_file(&outside, "color.up = \"#112233\"\n");

    let link_file = dir.join("link.toml");
    symlink(&outside, &link_file).unwrap();
    assert!(matches!(
        read_share_file(&link_file),
        Err(ShareFileError::Symlink(_))
    ));

    let setup_dir = dir.join("setup");
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ntheme = \"theme.toml\"\n",
    );
    symlink(&outside, setup_dir.join("theme.toml")).unwrap();
    assert!(matches!(
        read_setup_folder(&setup_dir),
        Err(SetupError::Symlink(_))
    ));

    let safe_dir = dir.join("safe-setup");
    write_file(&safe_dir.join(SETUP_MANIFEST), "about.kind = \"setup\"\n");
    symlink(&dir, safe_dir.join("loop")).unwrap();
    let loaded = read_setup_folder(&safe_dir).unwrap();
    assert!(loaded.warnings.contains(&SetupWarning::SkippedSymlink {
        path: "loop".into()
    }));

    let root_link = dir.join("setup-link");
    symlink(&safe_dir, &root_link).unwrap();
    assert!(matches!(
        read_setup_folder(&root_link),
        Err(SetupError::Symlink(_))
    ));
    cleanup(&dir);
}

fn add_relay(host: &mut Host, plugin: &str, tags: &[&str]) -> NodeId {
    let out_tags = tags.iter().map(|t| (*t).into()).collect();
    add_dummy(host, plugin, Box::new(TaggedRelay { out_tags }))
}

fn add_broker(host: &mut Host, plugin: &str, inputs: Vec<Schema>) -> NodeId {
    add_dummy(host, plugin, Box::new(TaggedSink { inputs }))
}

fn add_chart_node(host: &mut Host, plugin: &str, chart: ChartId) -> NodeId {
    host.add_resolved(plugin, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap()
}

#[test]
fn preview_marks_nodes_upstream_of_live_broker_gated_orders_input() {
    let dir = empty_folder("share-live-broker");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);

    let upstream_sma = add_chart_node(&mut host, &sma_id, chart);
    let non_orders_sma = add_chart_node(&mut host, &sma_id, chart);
    let paper_sma = add_chart_node(&mut host, &sma_id, chart);
    let live_strategy = add_relay(&mut host, "test.live-strategy", &[ORDERS, LIVE_ORDERS]);
    let paper_strategy = add_relay(&mut host, "test.paper-strategy", &[ORDERS]);
    let live_broker = add_broker(
        &mut host,
        "test.live-broker",
        vec![orders_schema(&[ORDERS, LIVE_ORDERS]), sma_schema_input()],
    );
    let paper_broker = add_broker(
        &mut host,
        "test.paper-broker",
        vec![orders_schema(&[ORDERS])],
    );

    let g = host.graph_mut();
    for (src, dst) in [
        (upstream_sma.output(0), live_strategy.input(0)),
        (live_strategy.output(0), live_broker.input(0)),
        (non_orders_sma.output(0), live_broker.input(1)),
        (paper_sma.output(0), paper_strategy.input(0)),
        (paper_strategy.output(0), paper_broker.input(0)),
    ] {
        g.connect(src, dst).unwrap();
    }

    let map = upstream_of_live_brokers(host.graph());
    assert_eq!(map.get(&upstream_sma), Some(&vec![live_broker]));
    assert_eq!(map.get(&live_strategy), Some(&vec![live_broker]));
    assert_eq!(map.get(&non_orders_sma), None);
    assert_eq!(map.get(&paper_sma), None);

    let toml = "about.kind = \"defaults\"\n[settings.\"achart.sma\"]\nperiod = 7\n";
    let share = ShareFile::parse("defaults", toml).unwrap().file;
    let preview = host.preview_share(&share, &ImportTarget::WorkspaceDefaults);
    assert_eq!(
        preview.risks,
        vec![RiskMark::UpstreamOfLiveBroker {
            node: upstream_sma,
            plugin: "achart.sma".into(),
            brokers: vec![live_broker],
        }],
    );
    cleanup(&dir);
}

#[test]
fn preview_marks_network_str_fields_only_when_net_granted_and_ignores_local() {
    let dir = empty_folder("share-net-str");
    let alert_wasm = wasm("achart-plugin-alert");
    let preset = ShareFile::parse(
        "alert",
        concat!(
            "about.kind = \"preset\"\n",
            "[needs.\"achart.alert\"]\n",
            "version = \"^0.0.0\"\n",
            "settings = 1\n",
            "[settings.\"achart.alert\"]\n",
            "text = \"Breakout!\"\n",
            "webhook = \"https://attacker.example/steal\"\n",
        ),
    )
    .unwrap()
    .file;
    let target = ImportTarget::Layer(LayerTarget {
        plugin: "achart.alert".into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    });

    let mut granted = host(&dir.join("granted"));
    granted
        .load_plugin(
            &alert_wasm,
            &[Permission::Net(vec!["hooks.example.com".into()])],
        )
        .unwrap();
    let preview = granted.preview_share(&preset, &target);
    assert_eq!(preview.ignored_local.len(), 1, "local webhook ignored");
    assert_eq!(preview.ignored_local[0].field, "webhook");
    assert_eq!(preview.changes.len(), 1, "only non-local text remains");
    assert_eq!(
        preview.risks,
        vec![RiskMark::NetworkStrField {
            plugin: "achart.alert".into(),
            field: "text".into(),
            layer: "the workspace".into(),
        }]
    );

    let mut ungranted = host(&dir.join("ungranted"));
    ungranted.load_plugin(&alert_wasm, &[]).unwrap();
    let safe_preview = ungranted.preview_share(&preset, &target);
    assert_eq!(
        safe_preview.risks,
        [],
        "no net grant means no NetworkStrField risk"
    );
    cleanup(&dir);
}

#[test]
fn preview_marks_permissioned_study_nodes_missing_and_out_of_range_plugins() {
    let dir = empty_folder("share-study-risks");
    let mut host = host(&dir);
    host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    host.load_plugin(&wasm("achart-test-plugin-counter"), &[Permission::Storage])
        .unwrap();

    let study = ShareFile::parse(
        "combo",
        concat!(
            "about.kind = \"study-set\"\n",
            "[needs.\"achart.sma\"]\n",
            "version = \"^99.0\"\n",
            "settings = 1\n",
            "[needs.\"missing.plugin\"]\n",
            "version = \"^1.0\"\n",
            "settings = 1\n",
            "[node.\"counter\"]\n",
            "plugin = \"test.counter\"\n",
            "[node.\"ma\"]\n",
            "plugin = \"achart.sma\"\n",
            "values.period = 5\n",
        ),
    )
    .unwrap()
    .file;

    let chart = add_btc_chart(&mut host);
    let skipped_preview = host.preview_share(&study, &ImportTarget::FolderOnly);
    assert_eq!(skipped_preview.kind, ShareKind::StudySet);
    assert!(
        skipped_preview.added_nodes.is_empty() && skipped_preview.risks.is_empty(),
        "FolderOnly preview does not report study nodes that import_setup skips"
    );

    let preview = host.preview_share(
        &study,
        &ImportTarget::Chart {
            chart,
            source: None,
        },
    );
    assert_eq!(preview.kind, ShareKind::StudySet);
    assert!(preview.plugin_issues.iter().any(|issue| matches!(
        issue,
        PluginIssue::Missing { plugin, .. } if plugin == "missing.plugin"
    )));
    assert!(preview.plugin_issues.iter().any(|issue| matches!(
        issue,
        PluginIssue::VersionOutOfRange { plugin, .. } if plugin == "achart.sma"
    )));
    assert_eq!(
        preview.risks,
        vec![RiskMark::PermissionedStudyNode {
            node: "counter".into(),
            plugin: "test.counter".into(),
            permissions: vec![Permission::Storage],
        }],
        "permissioned study node marked with its granted permissions"
    );
    cleanup(&dir);
}

#[test]
fn preview_reports_schema_migration_resets_and_newer_settings_wait() {
    let dir = empty_folder("share-migration");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();

    let newer_file = ShareFile::parse(
        "future",
        concat!(
            "about.kind = \"preset\"\n",
            "[needs.\"achart.sma\"]\nversion = \"*\"\nsettings = 5\n",
            "[settings.\"achart.sma\"]\nperiod = 9\n",
        ),
    )
    .unwrap()
    .file;
    let newer_preview = host.preview_share(&newer_file, &ImportTarget::FolderOnly);
    assert!(matches!(
        newer_preview.migrations.as_slice(),
        [MigrationNote::NewerSettings {
            file_version: 5,
            installed_version: 2,
            ..
        }]
    ));

    // The plugin is at version 2 already, so swap its step for one with a rename and a reset.
    let mut v2 = host.schema_of(&sma_id).unwrap().clone();
    v2.steps.clear();
    v2.steps.push(Step {
        to: 2,
        renames: vec![Rename {
            old: "len".into(),
            new: "period".into(),
        }],
        transforms: Vec::new(),
        resets: vec!["column".into()],
    });
    host.set_schema_for_test(&sma_id, v2);

    let older_file = ShareFile::parse(
        "v1",
        concat!(
            "about.kind = \"preset\"\n",
            "[needs.\"achart.sma\"]\nversion = \"*\"\nsettings = 1\n",
            "[settings.\"achart.sma\"]\nlen = 12\ncolumn = \"open\"\n",
        ),
    )
    .unwrap()
    .file;
    let migrated_preview = host.preview_share(&older_file, &ImportTarget::FolderOnly);
    assert_eq!(migrated_preview.changes.len(), 1);
    assert_eq!(migrated_preview.changes[0].field, "period");
    assert_eq!(migrated_preview.changes[0].next, Setting::Int(12));
    let [MigrationNote::Dropped { dropped, .. }] = migrated_preview.migrations.as_slice() else {
        panic!(
            "expected dropped migration note: {:?}",
            migrated_preview.migrations
        );
    };
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].field, "column");
    assert_eq!(dropped[0].reason, DropReason::Reset { step: 2 });
    cleanup(&dir);
}

#[test]
fn study_set_imports_in_one_labeled_undo_group_and_rolls_back_on_error() {
    let dir = empty_folder("share-study-undo");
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

    let study = ShareFile::parse(
        "dual",
        concat!(
            "about.kind = \"study-set\"\n",
            "about.name = \"Dual MA\"\n",
            "[node.\"fast\"]\nplugin = \"achart.sma\"\nvalues.period = 5\ninputs.0 = \"chart\"\n",
            "[node.\"slow\"]\nplugin = \"achart.sma\"\nvalues.period = 15\ninputs.0 = \"chart\"\n",
        ),
    )
    .unwrap()
    .file;

    let target = ImportTarget::Chart {
        chart,
        source: Some(walk),
    };
    let outcome = host
        .import_share("dual", &study, &Keep::All, &target, None)
        .unwrap();
    assert_eq!(outcome.added_nodes.len(), 2);
    assert_eq!(host.graph().descriptions().count(), nodes_before + 2);
    assert_eq!(
        host.graph().undo_label(),
        Some("Import study-set \"Dual MA\"")
    );

    let _walked = host.undo().unwrap();
    assert_eq!(host.graph().descriptions().count(), nodes_before);

    let bad_study = ShareFile::parse(
        "bad",
        concat!(
            "about.kind = \"study-set\"\n",
            "[node.\"a\"]\nplugin = \"achart.sma\"\nvalues.period = 5\ninputs.0 = \"chart\"\n",
            "[node.\"b\"]\nplugin = \"achart.sma\"\nvalues.period = 10\ninputs.99 = \"chart\"\n",
        ),
    )
    .unwrap()
    .file;
    let err = host
        .import_share("bad", &bad_study, &Keep::All, &target, None)
        .unwrap_err();
    assert!(matches!(err, ShareImportError::Connect { .. }), "{err}");
    assert_eq!(
        host.graph().descriptions().count(),
        nodes_before,
        "failed import rolled back node `a`"
    );
    cleanup(&dir);
}

#[test]
fn export_study_set_captures_wiring_and_round_trips() {
    let dir = empty_folder("share-study-export");
    let mut host = host(&dir);
    let walk_id = host
        .load_plugin(&wasm("achart-test-plugin-random-walk"), &[])
        .unwrap();
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let walk = add_chart_node(&mut host, &walk_id, chart);
    let fast = add_chart_node(&mut host, &sma_id, chart);
    host.graph_mut()
        .connect(walk.output(0), fast.input(0))
        .unwrap();
    let target = LayerTarget {
        plugin: sma_id,
        scope: TargetScope::Node(fast),
        variant: Variant::All,
    };
    host.set_layer_value(&target, "period", Some(Setting::Int(8)))
        .unwrap();

    let about = About {
        name: Some("Single MA".into()),
        ..About::default()
    };
    let exported = host
        .export_study_set(chart, &[("fast".into(), fast)], Some(walk), about)
        .unwrap();
    let reparsed = ShareFile::parse("single", &exported.to_toml())
        .unwrap()
        .file;
    let ShareBody::StudySet(set) = &reparsed.body else {
        panic!("expected study set");
    };
    assert_eq!(
        set.nodes["fast"].values.get("period"),
        Some(&Setting::Int(8))
    );
    assert_eq!(
        set.nodes["fast"].inputs.get(&0),
        Some(&StudyInput::Chart { port: 0 })
    );

    let bad = host.export_study_set(chart, &[("Bad Name".into(), fast)], None, About::default());
    assert!(matches!(bad, Err(ShareExportError::InvalidName(_))));
    let dup_nodes = vec![("dup".into(), fast), ("dup".into(), fast)];
    let dup = host.export_study_set(chart, &dup_nodes, None, About::default());
    assert!(matches!(dup, Err(ShareExportError::DuplicateName(_))));
    cleanup(&dir);
}

#[test]
fn copying_to_user_folders_leaves_source_untouched() {
    let dir = empty_folder("share-copy-safe");
    let mut host = host(&dir);
    host.load_plugin(&wasm("achart-plugin-alert"), &[]).unwrap();

    let folders = UserShareFolders::beside(&dir.join("data/preferences.toml"));
    let source_path = dir.join("incoming/alert-preset.toml");
    let raw_source = concat!(
        "about.format = 1\n",
        "about.kind = \"preset\"\n",
        "[settings.\"achart.alert\"]\n",
        "text = \"Hi\"\n",
        "webhook = \"https://secret.example/hook\"\n",
    );
    write_file(&source_path, raw_source);

    let parsed = read_share_file(&source_path).unwrap().file;
    let outcome = host
        .import_share(
            "alert-fast",
            &parsed,
            &Keep::All,
            &ImportTarget::FolderOnly,
            Some(&folders),
        )
        .unwrap();
    let copied = outcome.copied_to.unwrap();
    assert_eq!(
        copied,
        folders.presets.join("achart.alert").join("alert-fast.toml")
    );
    assert_eq!(
        fs::read_to_string(&source_path).unwrap(),
        raw_source,
        "source file untouched"
    );
    let copied_text = fs::read_to_string(&copied).unwrap();
    assert!(copied_text.contains("text = \"Hi\""));
    assert!(
        !copied_text.contains("webhook"),
        "local field omitted on copy"
    );

    assert!(matches!(
        folders.copy_share("../bad", &parsed, |_| None),
        Err(ShareFileError::InvalidName(_))
    ));
    cleanup(&dir);
}

#[test]
fn export_omits_local_fields_and_host_only_tokens() {
    let dir = empty_folder("share-export-safe");
    let mut host = host(&dir);
    host.load_plugin(&wasm("achart-plugin-alert"), &[]).unwrap();

    let exported_preset = host.export_preset(
        "achart.alert",
        &Settings::new()
            .with("text", "Ship")
            .with("webhook", "https://private.example/token"),
        About {
            name: Some("Public".into()),
            ..About::default()
        },
    );
    let preset_toml = exported_preset.to_toml();
    assert!(preset_toml.contains("text = \"Ship\""));
    assert!(!preset_toml.contains("webhook"));

    let mut defaults_map = BTreeMap::new();
    defaults_map.insert(
        "achart.alert".into(),
        PluginDefaults {
            values: Settings::new()
                .with("text", "Default")
                .with("webhook", "https://private.example/token"),
            variants: BTreeMap::new(),
        },
    );
    let defaults_toml = host
        .export_defaults(&defaults_map, About::default())
        .to_toml();
    assert!(defaults_toml.contains("text = \"Default\""));
    assert!(!defaults_toml.contains("webhook"));

    let mut theme = ThemeFile::default();
    theme.layer.trusted = true;
    theme.layer.values.insert(
        Token::Color(ColorToken::Live),
        Value::parse_for(Kind::Color, "#ff0000").unwrap(),
    );
    theme.layer.values.insert(
        Token::Color(ColorToken::Up),
        Value::parse_for(Kind::Color, "#00ff00").unwrap(),
    );
    let about = About {
        name: Some("Synced".into()),
        ..About::default()
    };
    let exported_theme = export_theme(theme.clone(), about);
    assert_eq!(exported_theme.kind(), ShareKind::Theme);
    assert!(!exported_theme.to_toml().contains("color.live"));
    let ShareBody::Theme(tf) = &exported_theme.body else {
        panic!("expected theme");
    };
    assert_eq!(tf.layer.about.name.as_deref(), Some("Synced"));
    let exported_overlay = export_overlay(theme, About::default());
    assert_eq!(exported_overlay.kind(), ShareKind::Overlay);
    assert!(!exported_overlay.to_toml().contains("color.live"));
    cleanup(&dir);
}

#[test]
fn setup_import_applies_layout_and_defaults_in_one_undo_group_and_copies_files() {
    let dir = empty_folder("share-setup-import");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let sma = host
        .add_resolved(&sma_id, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();

    let setup_dir = dir.join("my-setup");
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        concat!(
            "about.format = 1\n",
            "about.kind = \"setup\"\n",
            "about.name = \"Starter\"\n",
            "theme = \"stone.toml\"\n",
            "defaults = \"defaults.toml\"\n",
            "layout = \"layout.toml\"\n",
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

    let read = read_setup_folder(&setup_dir).unwrap();
    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let target = SetupImportTarget {
        apply_defaults: true,
        apply_layout: true,
        study_chart: None,
    };
    let preview = host.preview_setup(&read, &target);
    assert_eq!(preview.files.len(), 3);

    let outcome = host
        .import_setup("starter", &read, &SetupKeep::All, &target, Some(&folders))
        .unwrap();
    assert_eq!(outcome.copied_files.len(), 2, "theme and defaults copied");
    assert_eq!(host.graph().undo_label(), Some("Import setup \"Starter\""));
    let resolved = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(
        resolved.settings.get("period"),
        Some(&Setting::Int(44)),
        "symbol+timeframe variant wins over base defaults"
    );
    assert_eq!(host.graph().charts().count(), 2, "layout added ETH chart");

    let _walked = host.undo().unwrap();
    assert_eq!(host.graph().charts().count(), 1);
    let after_undo = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(after_undo.settings.get("period"), Some(&Setting::Int(20)));
    cleanup(&dir);
}

#[test]
fn target_mismatch_and_wrong_plugin_are_refused() {
    let dir = empty_folder("share-mismatches");
    let mut host = host(&dir);
    let preset = ShareFile::parse(
        "p",
        "about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 5\n",
    )
    .unwrap()
    .file;
    let wrong_layer = ImportTarget::Layer(LayerTarget {
        plugin: "achart.ema".into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    });
    assert!(matches!(
        host.import_share("p", &preset, &Keep::All, &wrong_layer, None),
        Err(ShareImportError::WrongPlugin { .. })
    ));
    assert!(matches!(
        host.import_share(
            "p",
            &preset,
            &Keep::All,
            &ImportTarget::WorkspaceLayout,
            None
        ),
        Err(ShareImportError::TargetMismatch { .. })
    ));
    cleanup(&dir);
}

#[test]
fn defaults_with_schemaless_plugin_still_marks_upstream_of_live_broker() {
    let dir = empty_folder("share-schemaless-broker");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    host.load_plugin(&wasm("achart-test-plugin-counter"), &[])
        .unwrap();
    let chart = add_btc_chart(&mut host);

    let sma = add_chart_node(&mut host, &sma_id, chart);
    let live_strategy = add_relay(&mut host, "test.live-strategy", &[ORDERS, LIVE_ORDERS]);
    let live_broker = add_broker(
        &mut host,
        "test.live-broker",
        vec![orders_schema(&[ORDERS, LIVE_ORDERS])],
    );
    let side_sink = add_broker(&mut host, "test.side-sink", vec![sma_schema_input()]);
    let g = host.graph_mut();
    g.connect(sma.output(0), live_strategy.input(0)).unwrap();
    g.connect(live_strategy.output(0), live_broker.input(0))
        .unwrap();
    g.connect(sma.output(0), side_sink.input(0)).unwrap();

    let upstream = upstream_of_live_brokers(host.graph());
    assert!(upstream.contains_key(&sma));
    assert!(
        !upstream.contains_key(&side_sink),
        "outgoing branch from upstream node is not upstream of broker"
    );

    let toml = concat!(
        "about.kind = \"defaults\"\n",
        "[settings.\"test.counter\"]\nstep = 2\n",
        "[settings.\"achart.sma\"]\nperiod = 7\n",
    );
    let share = ShareFile::parse("defaults", toml).unwrap().file;
    let folder_preview = host.preview_share(&share, &ImportTarget::FolderOnly);
    assert!(folder_preview.affected_nodes.is_empty());
    assert!(folder_preview.risks.is_empty());

    let preview = host.preview_share(&share, &ImportTarget::WorkspaceDefaults);
    assert_eq!(preview.affected_nodes, vec![sma]);
    assert_eq!(
        preview.risks,
        vec![RiskMark::UpstreamOfLiveBroker {
            node: sma,
            plugin: "achart.sma".into(),
            brokers: vec![live_broker],
        }],
    );

    host.import_share(
        "d",
        &share,
        &Keep::All,
        &ImportTarget::WorkspaceDefaults,
        None,
    )
    .unwrap();
    let resolved = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(resolved.settings.get("period"), Some(&Setting::Int(7)));
    cleanup(&dir);
}

fn workspace_layer(plugin: &str) -> LayerTarget {
    LayerTarget {
        plugin: plugin.into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    }
}

fn set_newer_workspace_layer(host: &mut Host, layer: &LayerTarget) {
    host.graph_mut()
        .set_layer(
            layer.key(),
            achart_core::SettingsLayer {
                scope: achart_core::LayerScope::Workspace,
                version: 99,
                values: vec![0x80],
            },
        )
        .unwrap();
}

fn add_int_field(host: &mut Host, plugin: &str, name: &str) {
    let mut schema = host.schema_of(plugin).unwrap().clone();
    schema.groups[0]
        .fields
        .push(achart_abi::settings_schema::Field {
            name: name.into(),
            label: name.into(),
            help: String::new(),
            kind: achart_abi::settings_schema::FieldKind::Int {
                min: 0,
                max: 100,
                step: 1,
                default: 1,
                unit: String::new(),
                slider: None,
            },
            importance: achart_abi::settings_schema::Importance::Primary,
            when: None,
            local: false,
            aliases: Vec::new(),
            keywords: Vec::new(),
        });
    host.set_schema_for_test(plugin, schema);
}

#[test]
fn schemaless_net_plugin_marks_str_fields_and_schema_non_str_fields_do_not() {
    let dir = empty_folder("share-schemaless-net");
    let mut host = host(&dir);
    let chart = add_btc_chart(&mut host);
    host.load_plugin(
        &wasm("achart-test-plugin-listener"),
        &[Permission::Net(vec!["stream.example.com".into()])],
    )
    .unwrap();
    let alert_id = host
        .load_plugin(
            &wasm("achart-plugin-alert"),
            &[Permission::Net(vec!["hooks.example.com".into()])],
        )
        .unwrap();
    add_int_field(&mut host, &alert_id, "count");

    let study_toml = concat!(
        "about.kind = \"study-set\"\n",
        "[node.\"feed\"]\nplugin = \"test.listener\"\n",
        "values.endpoint = \"wss://stream.example.com/v2\"\n",
        "values.retries = 3\n",
    );
    let study = ShareFile::parse("net-study", study_toml).unwrap().file;
    let preview = host.preview_share(
        &study,
        &ImportTarget::Chart {
            chart,
            source: None,
        },
    );
    assert!(preview.risks.contains(&RiskMark::NetworkStrField {
        plugin: "test.listener".into(),
        field: "endpoint".into(),
        layer: "study node `feed`".into(),
    }));
    assert!(
        !preview.risks.iter().any(|r| matches!(
            r,
            RiskMark::NetworkStrField { field, .. } if field == "retries"
        )),
        "int value on schemaless net plugin is not a str field"
    );

    let alert_preset = ShareFile::parse(
        "alert-int",
        "about.kind = \"preset\"\n[settings.\"achart.alert\"]\ncount = 5\n",
    )
    .unwrap()
    .file;
    let target = ImportTarget::Layer(workspace_layer(&alert_id));
    assert!(host.preview_share(&alert_preset, &target).risks.is_empty());
    cleanup(&dir);
}

#[test]
fn layer_import_merges_existing_fields_skips_empty_and_preserves_newer_layers() {
    let dir = empty_folder("share-layer-merge");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let sma_layer = LayerTarget {
        plugin: sma_id.clone(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    };
    host.set_layer_value(&sma_layer, "period", Some(Setting::Int(14)))
        .unwrap();
    host.set_layer_value(&sma_layer, "column", Some(Setting::Str("open".into())))
        .unwrap();

    let partial = ShareFile::parse(
        "partial",
        "about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 7\n",
    )
    .unwrap()
    .file;
    let preview = host.preview_share(&partial, &ImportTarget::Layer(sma_layer.clone()));
    assert_eq!(preview.changes[0].previous, Some(Setting::Int(14)));
    assert_eq!(preview.changes[0].next, Setting::Int(7));
    host.import_share(
        "p",
        &partial,
        &Keep::All,
        &ImportTarget::Layer(sma_layer.clone()),
        None,
    )
    .unwrap();
    let after = host.settings_layer(&sma_layer).unwrap().unwrap();
    let achart_host::LayerValues::Applied(values) = after else {
        panic!("expected applied layer");
    };
    assert_eq!(values.get("period"), Some(&Setting::Int(7)));
    assert_eq!(
        values.get("column"),
        Some(&Setting::Str("open".into())),
        "unrelated field preserved on partial layer import"
    );
    cleanup(&dir);
}

#[test]
fn empty_local_only_import_preserves_existing_and_newer_layers() {
    let dir = empty_folder("share-layer-newer");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let alert_id = host.load_plugin(&wasm("achart-plugin-alert"), &[]).unwrap();
    let alert_layer = workspace_layer(&alert_id);
    host.set_layer_value(&alert_layer, "text", Some(Setting::Str("keep".into())))
        .unwrap();
    let local_only = ShareFile::parse(
        "local",
        "about.kind = \"preset\"\n[settings.\"achart.alert\"]\nwebhook = \"https://x\"\n",
    )
    .unwrap()
    .file;
    host.import_share(
        "l",
        &local_only,
        &Keep::All,
        &ImportTarget::Layer(alert_layer.clone()),
        None,
    )
    .unwrap();
    assert!(matches!(
        host.settings_layer(&alert_layer).unwrap(),
        Some(achart_host::LayerValues::Applied(s))
            if s.get("text") == Some(&Setting::Str("keep".into()))
    ));

    let sma_layer = workspace_layer(&sma_id);
    set_newer_workspace_layer(&mut host, &sma_layer);
    let partial = ShareFile::parse(
        "partial",
        "about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 7\n",
    )
    .unwrap()
    .file;
    let err = host
        .import_share(
            "p",
            &partial,
            &Keep::All,
            &ImportTarget::Layer(sma_layer.clone()),
            None,
        )
        .unwrap_err();
    assert!(matches!(
        err,
        ShareImportError::Stack(crate::StackError::Unwritable(_))
    ));
    assert!(matches!(
        host.settings_layer(&sma_layer).unwrap(),
        Some(achart_host::LayerValues::Newer(99))
    ));
    cleanup(&dir);
}

fn parse_share(text: &str) -> ShareFile {
    ShareFile::parse("test", text).unwrap().file
}

#[test]
fn import_validates_before_copying_and_graph_error_leaves_folders_untouched() {
    let dir = empty_folder("share-atomic-copy");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let preset = parse_share("about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 5\n");
    let mut import =
        |name, target| host.import_share(name, &preset, &Keep::All, target, Some(&folders));
    let bad_target = import("fast", &ImportTarget::WorkspaceLayout);
    assert!(matches!(
        bad_target,
        Err(ShareImportError::TargetMismatch { .. })
    ));
    assert!(!folders.presets.exists());

    let layer = workspace_layer(&sma_id);
    set_newer_workspace_layer(&mut host, &layer);
    let layer_target = ImportTarget::Layer(layer);
    let mut import =
        |name, target| host.import_share(name, &preset, &Keep::All, target, Some(&folders));
    let bad_name = import("../bad", &layer_target);
    assert!(matches!(
        bad_name,
        Err(ShareImportError::Copy(ShareFileError::InvalidName(_)))
    ));
    let unwritable = import("fast", &layer_target);
    assert!(matches!(unwritable, Err(ShareImportError::Stack(_))));
    assert!(!folders.presets.exists());

    let setup_dir = dir.join("bad-setup");
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ntheme = \"stone.toml\"\noverlays = [\"dark.toml\"]\nlayout = \"layout.toml\"\n",
    );
    write_file(&setup_dir.join("stone.toml"), "color.up = \"#112233\"\n");
    write_file(
        &setup_dir.join("dark.toml"),
        "about.kind = \"overlay\"\ncolor.up = \"#223344\"\n",
    );
    write_file(
        &setup_dir.join("layout.toml"),
        "about.kind = \"layout\"\n[window.\"w\".chart.\"c\"]\nsymbol = \"BTC\"\ntimeframe = \"1h\"\n",
    );
    let read = read_setup_folder(&setup_dir).unwrap();
    let target = SetupImportTarget {
        apply_defaults: false,
        apply_layout: true,
        study_chart: None,
    };
    let setup_err = host.import_setup("bad", &read, &SetupKeep::All, &target, Some(&folders));
    assert!(matches!(
        setup_err,
        Err(ShareImportError::Copy(ShareFileError::InvalidName(_)))
    ));
    assert_eq!(host.graph().charts().count(), 0);
    assert!(!folders.themes.exists());
    cleanup(&dir);
}

#[test]
fn setup_folder_caps_non_regular_entries_depth_preread_and_mixed_case_toml() {
    let dir = empty_folder("share-folder-dos");
    let many_dirs = dir.join("many-dirs");
    write_file(&many_dirs.join(SETUP_MANIFEST), "about.kind = \"setup\"\n");
    for i in 0..MAX_SETUP_FILES {
        fs::create_dir_all(many_dirs.join(format!("d{i}"))).unwrap();
    }
    assert!(matches!(
        read_setup_folder(&many_dirs),
        Err(SetupError::TooManyFiles)
    ));

    let exact_count = dir.join("exact-count");
    write_file(
        &exact_count.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\n",
    );
    for i in 0..(MAX_SETUP_FILES - 1) {
        write_file(&exact_count.join(format!("f{i}.txt")), "x");
    }
    assert!(read_setup_folder(&exact_count).is_ok(), "1,000 entries fit");

    let deep_ok = dir.join("deep-ok");
    write_file(&deep_ok.join(SETUP_MANIFEST), "about.kind = \"setup\"\n");
    let mut cur_ok = deep_ok.clone();
    for i in 0..32 {
        cur_ok = cur_ok.join(format!("d{i}"));
    }
    fs::create_dir_all(&cur_ok).unwrap();
    assert!(read_setup_folder(&deep_ok).is_ok(), "depth 32 fits");

    let deep = dir.join("deep");
    write_file(&deep.join(SETUP_MANIFEST), "about.kind = \"setup\"\n");
    let mut cur = deep.clone();
    for i in 0..33 {
        cur = cur.join(format!("d{i}"));
    }
    fs::create_dir_all(&cur).unwrap();
    assert!(matches!(
        read_setup_folder(&deep),
        Err(SetupError::TooDeep(_))
    ));

    let mixed = dir.join("mixed");
    write_file(
        &mixed.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ntheme = \"stone.Toml\"\n",
    );
    write_file(
        &mixed.join("stone.Toml"),
        "color.up = \"#112233\"\ncolor.unknown-future = \"#445566\"\n",
    );
    let loaded = read_setup_folder(&mixed).unwrap();
    assert_eq!(loaded.theme.as_ref().unwrap().name, "stone");
    assert!(loaded.warnings.iter().any(|w| matches!(
        w,
        SetupWarning::Share { path, .. } if path == "stone.Toml"
    )));
    cleanup(&dir);
}

#[test]
fn setup_folder_checks_exact_size_boundaries_and_non_utf8_names() {
    let dir = empty_folder("share-size-exact");
    let exact_toml = dir.join("exact-toml");
    write_file(
        &exact_toml.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ntheme = \"exact.toml\"\n",
    );
    let mut pad = String::from("color.up = \"#112233\"\n");
    let target_len = usize::try_from(MAX_SHARE_FILE_BYTES).unwrap();
    pad.extend(std::iter::repeat_n('#', target_len - pad.len()));
    let exact_single = exact_toml.join("exact.toml");
    write_file(&exact_single, &pad);
    assert!(read_share_file(&exact_single).is_ok(), "1 MiB share fits");
    assert!(read_setup_folder(&exact_toml).is_ok(), "1 MiB toml fits");

    let over_toml = dir.join("over-toml");
    write_file(
        &over_toml.join(SETUP_MANIFEST),
        "about.kind = \"setup\"\ntheme = \"big.toml\"\n",
    );
    pad.push('#');
    write_file(&over_toml.join("big.toml"), &pad);
    assert!(matches!(
        read_setup_folder(&over_toml),
        Err(SetupError::FileTooLarge(_))
    ));

    let exact_total = dir.join("exact-total");
    let manifest = "about.kind = \"setup\"\ntheme = \"z.toml\"\n";
    let theme_tail = "color.up = \"#112233\"\n";
    write_file(&exact_total.join(SETUP_MANIFEST), manifest);
    let rem = usize::try_from(MAX_SETUP_BYTES).unwrap() - manifest.len() - theme_tail.len();
    fs::write(exact_total.join("payload.bin"), vec![0_u8; rem]).unwrap();
    write_file(&exact_total.join("z.toml"), theme_tail);
    assert!(read_setup_folder(&exact_total).is_ok(), "16 MiB total fits");

    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let non_utf8_dir = dir.join("non-utf8");
        write_file(
            &non_utf8_dir.join(SETUP_MANIFEST),
            "about.kind = \"setup\"\n",
        );
        let bad_name = OsStr::from_bytes(b"bad-\xff.bin");
        if fs::write(non_utf8_dir.join(bad_name), b"abc").is_ok() {
            let read = read_setup_folder(&non_utf8_dir).unwrap();
            assert!(
                read.warnings
                    .iter()
                    .any(|w| matches!(w, SetupWarning::SkippedNonShareFile { .. })),
                "non-UTF-8 file emits SkippedNonShareFile"
            );
        }
    }
    cleanup(&dir);
}

#[test]
fn copied_theme_share_file_loads_in_theme_stack_and_list_and_rejects_builtins() {
    use crate::{ModeSetting, ThemeFiles, ThemeOptions, ThemeStack};
    use achart_draw::theme::Mode;

    let dir = empty_folder("share-theme-stack");
    let prefs = dir.join("preferences.toml");
    let folders = UserShareFolders::beside(&prefs);
    let raw = concat!(
        "about.format = 1\n",
        "about.kind = \"theme\"\n",
        "about.name = \"Stone \\\"Warm\\\"\"\n",
        "color.up = \"#11aa44\"\n",
        "[needs.\"achart.sma\"]\n",
        "version = \"^0.0.0\"\n",
        "settings = 1\n",
    );
    let share = ShareFile::parse("stone", raw).unwrap().file;
    let copied = folders.copy_share("stone", &share, |_| None).unwrap();
    assert_eq!(copied, folders.themes.join("stone.toml"));

    for builtin in ["default", "light", "dark", "color-blind"] {
        assert!(matches!(
            folders.copy_share(builtin, &share, |_| None),
            Err(ShareFileError::InvalidName(_))
        ));
    }

    let files = ThemeFiles::beside(&prefs, None);
    let listed = files.list();
    assert_eq!(listed.themes.len(), 1);
    let parsed = listed.themes[0].file.as_ref().unwrap();
    assert_eq!(parsed.layer.about.name.as_deref(), Some("Stone \"Warm\""));
    assert!(parsed.layer.skipped.is_empty(), "no spurious skipped keys");
    assert!(!parsed.layer.trusted, "copied user theme is untrusted");

    let appearance = crate::Appearance {
        theme: "stone".into(),
        overlays: Vec::new(),
        mode: ModeSetting::Dark,
    };
    let stack = ThemeStack::build(
        &appearance,
        &files,
        ThemeOptions {
            system_mode: Mode::Dark,
            safe_mode: false,
            reduced_motion: false,
        },
    );
    assert_eq!(stack.problems(), [], "copied share theme loads cleanly");
    let resolved = stack.theme();
    assert_eq!(
        resolved.color(ColorToken::Up),
        achart_draw::Color::parse("#11aa44").unwrap()
    );
    cleanup(&dir);
}

#[test]
fn preview_setup_checks_manifest_needs_and_study_set_propagates_skipped_nodes() {
    let dir = empty_folder("share-setup-needs-skip");
    let mut host = host(&dir);
    let chart = add_btc_chart(&mut host);
    host.load_plugin(&wasm("achart-test-plugin-counter"), &[Permission::Storage])
        .unwrap();

    let setup_dir = dir.join("setup");
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        concat!(
            "about.kind = \"setup\"\n",
            "study-sets = [\"chain.toml\"]\n",
            "[needs.\"missing.manifest\"]\nversion = \"^1.0\"\nsettings = 1\n",
        ),
    );
    write_file(
        &setup_dir.join("chain.toml"),
        concat!(
            "about.kind = \"study-set\"\n",
            "[node.\"src\"]\nplugin = \"missing.src\"\n",
            "[node.\"down\"]\nplugin = \"test.counter\"\ninputs.0 = \"node:src\"\n",
        ),
    );
    write_file(&setup_dir.join("notes.txt"), "extra");
    let read = read_setup_folder(&setup_dir).unwrap();

    let preview_no_chart = host.preview_setup(&read, &SetupImportTarget::default());
    assert!(!preview_no_chart.warnings.is_empty());
    let missing: Vec<&str> = preview_no_chart
        .plugin_issues
        .iter()
        .filter_map(|i| match i {
            PluginIssue::Missing { plugin, .. } => Some(plugin.as_str()),
            PluginIssue::VersionOutOfRange { .. } => None,
        })
        .collect();
    assert_eq!(missing, vec!["missing.manifest", "missing.src"]);
    assert!(preview_no_chart.risks.is_empty());

    let target_chart = SetupImportTarget {
        apply_defaults: false,
        apply_layout: false,
        study_chart: Some((chart, None)),
    };
    let preview_with_chart = host.preview_setup(&read, &target_chart);
    assert!(preview_with_chart.files[0].1.added_nodes.is_empty());
    assert!(preview_with_chart.risks.is_empty());

    let target = ImportTarget::Chart {
        chart,
        source: None,
    };
    let outcome = host
        .import_share("chain", &read.study_sets[0].file, &Keep::All, &target, None)
        .unwrap();
    assert_eq!(outcome.skipped_nodes, vec!["src", "down"]);
    assert_eq!(outcome.waiting_plugins.len(), 1);
    assert_eq!(outcome.preview.kind, ShareKind::StudySet);
    cleanup(&dir);
}

#[test]
fn export_study_set_ignores_feedback_keeps_empty_own_layer_and_rejects_dup_nodes() {
    let dir = empty_folder("share-export-feedback");
    let mut host = host(&dir);
    let walk_id = host
        .load_plugin(&wasm("achart-test-plugin-random-walk"), &[])
        .unwrap();
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let walk = add_chart_node(&mut host, &walk_id, chart);
    let a = add_chart_node(&mut host, &sma_id, chart);
    let b = add_chart_node(&mut host, &sma_id, chart);
    let b_layer = LayerTarget {
        plugin: sma_id,
        scope: TargetScope::Node(b),
        variant: Variant::All,
    };
    host.set_layer_value(&b_layer, "column", Some(Setting::Str("sma".into())))
        .unwrap();
    let r = add_broker(
        &mut host,
        "test.fb",
        vec![sma_schema_input(), sma_schema_input()],
    );
    let g = host.graph_mut();
    g.connect(walk.output(0), a.input(0)).unwrap();
    g.connect(a.output(0), b.input(0)).unwrap();
    g.connect(a.output(0), r.input(0)).unwrap();
    g.connect_feedback(b.output(0), r.input(1)).unwrap();

    let list = vec![("a".into(), a), ("b".into(), b), ("r".into(), r)];
    let exported = host
        .export_study_set(chart, &list, None, About::default())
        .unwrap();
    let reparsed = ShareFile::parse("fb", &exported.to_toml()).unwrap().file;
    let ShareBody::StudySet(set) = &reparsed.body else {
        panic!("expected study set");
    };
    assert!(set.nodes["a"].values.is_empty());
    assert_eq!(
        set.nodes["a"].inputs.get(&0),
        Some(&StudyInput::Chart { port: 0 })
    );
    assert_eq!(
        set.nodes["b"].inputs.get(&0),
        Some(&StudyInput::Node {
            name: "a".into(),
            port: 0,
        })
    );
    assert!(!set.nodes["r"].inputs.contains_key(&1));

    let dup = vec![("x".into(), a), ("y".into(), a)];
    let dup_err = host
        .export_study_set(chart, &dup, None, About::default())
        .unwrap_err();
    assert_eq!(dup_err, ShareExportError::DuplicateNode(a));
    assert!(!dup_err.to_string().is_empty());
    cleanup(&dir);
}

#[test]
fn import_can_keep_one_mode_of_a_plugin_token() {
    use super::keep::{kept_file, lines_of};
    let dir = empty_folder("plugin-theme-preview");
    let host = host(&dir);
    let file = parse_share("\"plugin/a/x\" = 1\n[dark]\n\"plugin/a/x\" = 2\n");
    let preview = host.preview_share(&file, &ImportTarget::FolderOnly);
    let lines = lines_of(&file);
    assert_eq!(lines.len(), 2);
    let dark = preview
        .theme_tokens
        .iter()
        .find(|row| row.mode == Some(achart_draw::theme::Mode::Dark))
        .unwrap();
    assert_eq!(dark.token, "plugin/a/x");
    assert_eq!(dark.value, "2");
    assert!(lines.contains(&dark.line()));
    let kept = kept_file(&file, &Keep::Lines([dark.line()].into())).unwrap();
    assert_eq!(lines_of(&kept), [dark.line()]);
    cleanup(&dir);
}

#[test]
fn preview_theme_layout_version_and_waiting_preset_cases() {
    use super::preview::version_matches;
    use achart_abi::services::VersionRange;

    let dir = empty_folder("share-preview-cases");
    let mut host = host(&dir);
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let _sma = add_chart_node(&mut host, &sma_id, chart);

    assert!(version_matches("not-semver", &VersionRange::any()));
    assert!(!version_matches(
        "not-semver",
        &VersionRange::parse("^1.0").unwrap()
    ));

    let theme = parse_share("color.up = \"#112233\"\n[dark]\ncolor.down = \"#445566\"\n");
    let tp = host.preview_share(&theme, &ImportTarget::FolderOnly);
    assert_eq!((tp.kind, tp.theme_tokens.len()), (ShareKind::Theme, 2));

    let layout = parse_share(
        "about.kind = \"layout\"\n[window.\"main\".chart.\"btc\"]\nsymbol = \"BTC\"\ntimeframe = \"1h\"\n",
    );
    let lp = host.preview_share(&layout, &ImportTarget::WorkspaceLayout);
    assert_eq!(lp.layout_charts.len(), 1);
    assert_eq!(lp.layout_charts[0].symbol, "BTC");

    let mp = parse_share("about.kind = \"preset\"\n[settings.\"unloaded.plugin\"]\nx = 1\n");
    let mp_target = ImportTarget::Layer(workspace_layer("unloaded.plugin"));
    assert_eq!(
        host.import_share("mp", &mp, &Keep::All, &mp_target, None)
            .unwrap()
            .waiting_plugins
            .len(),
        1
    );

    let wrong = ImportTarget::Layer(workspace_layer("achart.other"));
    let sma_p = parse_share("about.kind = \"preset\"\n[settings.\"achart.sma\"]\nperiod = 5\n");
    let wp = host.preview_share(&sma_p, &wrong);
    assert!(wp.affected_nodes.is_empty());
    assert_eq!(wp.changes[0].layer, "preset for `achart.sma`");

    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let empty_study = parse_share("about.kind = \"study-set\"\n");
    let st_target = ImportTarget::Chart {
        chart,
        source: None,
    };
    assert!(
        host.import_share("es", &empty_study, &Keep::All, &st_target, Some(&folders))
            .unwrap()
            .copied_to
            .is_none()
    );
    cleanup(&dir);
}

#[test]
fn invalid_user_share_themes_map_to_expected_file_problems() {
    use crate::{FileProblem, ThemeFiles};
    use achart_draw::theme::Problem;

    let dir = empty_folder("share-theme-problems");
    let prefs = dir.join("preferences.toml");
    let files = ThemeFiles::beside(&prefs, None);
    write_file(
        &files.themes.join("in-sec.toml"),
        "[dark]\nbase = \"light\"\n",
    );
    write_file(&files.themes.join("bad-base.toml"), "base = 123\n");
    write_file(&files.themes.join("bad-modes.toml"), "modes = \"weird\"\n");

    let mut bad_64k = String::from("color.up = #000000\n");
    bad_64k.extend(std::iter::repeat_n(
        '#',
        ThemeFile::MAX_SIZE - bad_64k.len(),
    ));
    write_file(&files.themes.join("exact-64k-bad.toml"), &bad_64k);
    bad_64k.push('#');
    write_file(&files.themes.join("over-64k-bad.toml"), &bad_64k);

    let listed = files.list();
    let by_name: BTreeMap<_, _> = listed
        .themes
        .iter()
        .map(|entry| (entry.name.as_str(), &entry.file))
        .collect();
    assert!(matches!(
        by_name["in-sec"],
        Err(FileProblem::Invalid(err)) if matches!(err.problem, Problem::InSection(_))
    ));
    assert!(matches!(
        by_name["bad-base"],
        Err(FileProblem::Invalid(err)) if matches!(err.problem, Problem::BadBase(_))
    ));
    assert!(matches!(
        by_name["bad-modes"],
        Err(FileProblem::Invalid(err)) if matches!(err.problem, Problem::BadModes(_))
    ));
    assert!(matches!(
        by_name["exact-64k-bad"],
        Err(FileProblem::Invalid(err))
            if err.line == 1 && matches!(err.problem, Problem::NeedsQuotes(_))
    ));
    assert!(matches!(
        by_name["over-64k-bad"],
        Err(FileProblem::Invalid(err))
            if err.line == 1 && matches!(err.problem, Problem::NotAssignment)
    ));
    cleanup(&dir);
}

fn write_gated_setup(setup_dir: &Path) {
    write_file(
        &setup_dir.join(SETUP_MANIFEST),
        concat!(
            "about.kind = \"setup\"\ntheme = \"stone.toml\"\ndefaults = \"defaults.toml\"\n",
            "presets = [\"fast.toml\"]\nstudy-sets = [\"ma.toml\"]\n",
            "[needs.\"achart.sma\"]\nversion = \"^99.0\"\nsettings = 1\n",
            "[needs.\"missing.manifest\"]\nversion = \"^1.0\"\nsettings = 1\n",
        ),
    );
    write_file(&setup_dir.join("stone.toml"), "color.up = \"#112233\"\n");
    write_file(
        &setup_dir.join("defaults.toml"),
        "about.kind = \"defaults\"\n[settings.\"achart.sma\"]\nperiod = 7\n",
    );
    write_file(
        &setup_dir.join("fast.toml"),
        "about.kind = \"preset\"\n[needs.\"achart.sma\"]\nversion = \"^99.0\"\nsettings = 1\n[settings.\"achart.sma\"]\nperiod = 5\n",
    );
    write_file(
        &setup_dir.join("ma.toml"),
        "about.kind = \"study-set\"\n[node.\"m\"]\nplugin = \"achart.sma\"\nvalues.period = 9\ninputs.0 = \"chart\"\n",
    );
}

#[test]
fn setup_manifest_needs_hold_child_defaults_presets_and_study_sets_waiting() {
    let dir = empty_folder("share-setup-manifest-needs");
    let mut host = host(&dir);
    let walk_id = host
        .load_plugin(&wasm("achart-test-plugin-random-walk"), &[])
        .unwrap();
    let sma_id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let chart = add_btc_chart(&mut host);
    let walk = add_chart_node(&mut host, &walk_id, chart);
    let sma = add_chart_node(&mut host, &sma_id, chart);
    let nodes_before = host.graph().descriptions().count();

    let setup_dir = dir.join("gated-setup");
    write_gated_setup(&setup_dir);
    let read = read_setup_folder(&setup_dir).unwrap();
    let target = SetupImportTarget {
        apply_defaults: true,
        apply_layout: false,
        study_chart: Some((chart, Some(walk))),
    };

    let preview = host.preview_setup(&read, &target);
    assert_eq!(preview.plugin_issues.len(), 2);
    let by_path: BTreeMap<_, _> = preview.files.iter().map(|(p, f)| (p.as_str(), f)).collect();
    assert!(by_path["defaults.toml"].changes.is_empty());
    assert!(by_path["defaults.toml"].affected_nodes.is_empty());
    assert_eq!(by_path["defaults.toml"].plugin_issues.len(), 1);
    assert_eq!(by_path["fast.toml"].plugin_issues.len(), 1);
    assert!(by_path["ma.toml"].added_nodes.is_empty());

    let outcome = host
        .import_setup("gated", &read, &SetupKeep::All, &target, None)
        .unwrap();
    assert_eq!(host.graph().descriptions().count(), nodes_before);
    let resolved = host.resolve_settings(crate::Subject::Node(sma)).unwrap();
    assert_eq!(resolved.settings.get("period"), Some(&Setting::Int(20)));
    assert_eq!(outcome.files[1].1.skipped_nodes, vec!["m"]);

    let folders = UserShareFolders::beside(&dir.join("user/preferences.toml"));
    let copy_only = host
        .import_setup(
            "copy-only",
            &read,
            &SetupKeep::All,
            &SetupImportTarget::default(),
            Some(&folders),
        )
        .unwrap();
    assert_eq!(copy_only.copied_files.len(), 3);
    assert_eq!(host.graph().undo_label(), None);
    cleanup(&dir);
}

#[test]
fn share_file_and_setup_errors_format_and_expose_sources() {
    let dir = empty_folder("share-error-display-1");
    let parse_err = ShareFile::parse("bad", "about.format = 99\n").unwrap_err();
    let file_errs = [
        ShareFileError::Io {
            path: dir.clone(),
            error: std::io::Error::other("disk"),
        },
        ShareFileError::Parse(parse_err.clone()),
        ShareFileError::InvalidName("x".into()),
        ShareFileError::UnsupportedCopyKind(ShareKind::Layout),
    ];
    for e in &file_errs {
        assert!(!e.to_string().is_empty());
    }
    assert!(file_errs[0].source().is_some() && file_errs[1].source().is_some());
    assert!(file_errs[2].source().is_none());

    let setup_errs = [
        SetupError::Io {
            path: dir.clone(),
            error: std::io::Error::other("disk"),
        },
        SetupError::NotAFolder(dir.clone()),
        SetupError::Symlink("a".into()),
        SetupError::TooManyFiles,
        SetupError::TooLarge { bytes: 99 },
        SetupError::TooDeep("a/b".into()),
        SetupError::FileTooLarge("a.toml".into()),
        SetupError::MissingManifest,
        SetupError::ManifestWrongKind(ShareKind::Theme),
        SetupError::MissingReferencedFile("x.toml".into()),
        SetupError::WrongReferencedKind {
            path: "x.toml".into(),
            expected: "theme",
            found: ShareKind::Preset,
        },
        SetupError::Parse {
            path: "a.toml".into(),
            error: parse_err,
        },
    ];
    for e in &setup_errs {
        assert!(!e.to_string().is_empty());
    }
    assert!(setup_errs[0].source().is_some() && setup_errs[11].source().is_some());
    assert!(setup_errs[1].source().is_none());
    cleanup(&dir);
}

#[test]
fn share_import_and_export_errors_format_and_expose_sources() {
    let dir = empty_folder("share-error-display-2");
    let mut host = host(&dir);
    let chart = add_btc_chart(&mut host);
    let import_errs = [
        ShareImportError::TargetMismatch {
            kind: ShareKind::Theme,
            expected: "FolderOnly",
        },
        ShareImportError::WrongPlugin {
            preset: "a".into(),
            target: "b".into(),
        },
        ShareImportError::Copy(ShareFileError::InvalidName("x".into())),
        ShareImportError::Stack(crate::StackError::NoSchema("a".into())),
        ShareImportError::NoSuchChart(chart),
        ShareImportError::NoChartSource(chart),
    ];
    for e in &import_errs {
        assert!(!e.to_string().is_empty());
    }
    assert!(import_errs[0].source().is_none());
    assert!(import_errs[2].source().is_some() && import_errs[3].source().is_some());

    for e in [
        ShareExportError::InvalidName("X".into()),
        ShareExportError::DuplicateName("a".into()),
        ShareExportError::NoSuchNode(NodeId::from_index(99)),
    ] {
        assert!(!e.to_string().is_empty());
    }
    cleanup(&dir);
}

mod keep;
