use std::fs;

use achart_abi::settings_schema::{OutOfRange, StaticStep, StaticTransform};
use achart_abi::{Settings, SettingsCodec as _};
use achart_chart::ChartView;
use achart_core::{HistoryDropped, MigrationError, Owner, SettingsLayer};

use super::{
    Approval, DesktopError, Histogram, NATIVE, PLUGIN, ReloadRefused, StaticSettingsSchema, bars,
    draws_as, encode_static, finish_after_wakes, histograms, next_build, reload, rings,
    settings_schema, static_len, with_section,
};
use crate::{LayerTarget, TargetScope, Variant, WORKSPACE_FILE, tests::empty_folder};

pub(super) fn build() -> Vec<u8> {
    upgrade(&next_build())
}

fn upgrade(module: &[u8]) -> Vec<u8> {
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
        version: 2,
        steps: &[StaticStep {
            to: 2,
            renames: &[],
            transforms: &[StaticTransform::LinearMap {
                field: "bar_fraction",
                multiply: 0.5,
                offset: 0.0,
                out_of_range: OutOfRange::Clamp,
            }],
            resets: &["color"],
        }],
        ..Histogram::SETTINGS
    };
    let bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
    with_section(module, settings_schema::SECTION, &bytes).unwrap()
}

#[test]
fn live_upgrade_binds_current_settings_before_the_next_frame() {
    let (mut host, chart, port) = histograms("series-upgrade-live");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.2)).unwrap();
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.owner = Some(Owner::Chart(chart));
    series.settings_version = Some(1);
    let id = graph.add_series(series.clone()).unwrap();
    let mut view = ChartView::new();
    assert!(!draws_as(&mut host, &mut view, chart));
    let rings = rings(&host);
    host.begin_reload(PLUGIN, build(), &Approval::default())
        .unwrap();
    series.settings = bars(PLUGIN, port, chart, 0.8).settings;
    host.graph_mut().set_series(id, series.clone()).unwrap();
    let folder = empty_folder("series-upgrade-backup");
    host.save_workspace(&folder, &[]).unwrap();
    let original = fs::read(folder.join(WORKSPACE_FILE)).unwrap();

    let mut loaded = finish_after_wakes(&mut host, &rings, 1);
    let report = loaded.remove(0).result.unwrap().unwrap();
    assert_eq!(report.series, [id]);
    assert_eq!(report.migrated_layers.len(), 1);
    let change = &report.migrated_layers[0];
    assert_eq!(change.target.scope, TargetScope::Series(id));
    assert_eq!((change.from, change.to), (1, 2));
    assert_eq!(change.dropped[0].field, "color");
    assert_eq!(
        report.history_dropped,
        Some(HistoryDropped::SettingsVersion {
            kind: PLUGIN.into(),
            saved: 1,
            installed: 2,
        })
    );
    assert!(!host.graph().can_undo());
    series.settings_version = Some(2);
    series.settings = bars(PLUGIN, port, chart, 0.4).settings;
    assert_eq!(host.graph().series(id), Some(&series));
    assert!(host.series().bound(id).is_some());
    assert!(draws_as(&mut host, &mut view, chart));
    assert!(matches!(
        host.begin_reload(PLUGIN, next_build(), &Approval::default()),
        Err(DesktopError::Reload(ReloadRefused::SettingsVersion {
            loaded: 2,
            new: 1
        }))
    ));
    host.save_workspace(&folder, &[]).unwrap();
    let backup = folder.join("workspace.test.histogram-v1.json");
    assert_eq!(
        host.workspace_migration_backups(),
        std::slice::from_ref(&backup)
    );
    assert_eq!(fs::read(backup).unwrap(), original);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn explicit_settings_win_and_unversioned_caches_survive() {
    let (mut host, chart, port) = histograms("series-upgrade-explicit");
    let graph = host.graph_mut();
    let legacy = bars(PLUGIN, port, chart, 0.5);
    let old = graph.add_series(legacy.clone()).unwrap();
    let mut series = legacy.clone();
    series.settings_version = Some(1);
    let id = graph.add_series(series).unwrap();
    let own = LayerTarget {
        plugin: PLUGIN.into(),
        scope: TargetScope::Series(id),
        variant: Variant::All,
    };
    let layer = |version, fraction: f64| SettingsLayer {
        scope: own.graph_scope(),
        version,
        values: Settings::new()
            .with("column", "half")
            .with("bar_fraction", fraction)
            .encode()
            .unwrap(),
    };
    graph.set_layer(own.key(), layer(1, 0.6)).unwrap();
    let report = reload(&mut host, build()).result.unwrap().unwrap();
    assert_eq!(report.series, [old, id]);
    assert_eq!(report.migrated_layers.len(), 1);
    assert_eq!(report.migrated_layers[0].target, own);
    assert_eq!(host.graph().layer(&own.key()), Some(&layer(2, 0.3)));
    assert_eq!(host.graph().series(old), Some(&legacy));
    assert_eq!(host.series().bound(old).unwrap().legend[0].column, "close");
    assert_eq!(host.series().bound(id).unwrap().legend[0].column, "half");
    let updated = host.graph().series(id).unwrap();
    assert_eq!(updated.settings_version, Some(2));
    assert_eq!(
        updated.settings,
        Histogram::SETTINGS
            .defaults()
            .with("column", "half")
            .with("bar_fraction", 0.3)
            .encode()
            .unwrap()
    );
}

#[test]
fn price_defaults_make_the_upgraded_plugin_a_chart_type_without_live_series() {
    use super::{StaticField, StaticGroup};
    use achart_core::ColumnType;

    // The old histogram reads volume. The replacement reads only closing prices.
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
        version: 2,
        ..StaticSettingsSchema::new(&[StaticGroup::inputs(
            "Inputs",
            &[
                StaticField::column("column", "Source", "close", &[ColumnType::F64]),
                StaticField::text("colors", "Colours", "one"),
                StaticField::colour("color", "Colour", "{color.neutral}"),
                StaticField::f64("bar_fraction", "Bar width", 0.7, 0.0..=1.0, 0.05),
                StaticField::f64("base", "Base", 0.0, -1.0..=1.0, 0.1),
            ],
        )])
    };
    let bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
    let module = with_section(&next_build(), settings_schema::SECTION, &bytes).unwrap();
    let (mut host, _, _) = histograms("series-upgrade-price-defaults");
    assert!(!host.chart_types().contains(&PLUGIN));
    let report = reload(&mut host, module).result.unwrap().unwrap();
    assert!(report.series.is_empty());
    assert!(host.chart_types().contains(&PLUGIN));
}

#[test]
fn refusing_defaults_does_not_veto_a_live_bind() {
    // The advertised defaults omit fields required by Histogram.bind. The unversioned
    // series supplies them all and binds as saved.
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
        version: 2,
        ..StaticSettingsSchema::new(&[])
    };
    let bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
    let module = with_section(&next_build(), settings_schema::SECTION, &bytes).unwrap();
    let (mut host, chart, port) = histograms("series-upgrade-defaults");
    let id = host
        .graph_mut()
        .add_series(bars(PLUGIN, port, chart, 0.5))
        .unwrap();

    let report = reload(&mut host, module).result.unwrap().unwrap();
    assert_eq!(report.series, [id]);
    assert!(!host.chart_types().contains(&PLUGIN));
    assert_eq!(host.series().bound(id).unwrap().legend[0].column, "close");
}

#[test]
fn a_newer_cache_is_opaque_and_does_not_block_other_series() {
    let (mut host, chart, port) = histograms("series-upgrade-future");
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let id = host.graph_mut().add_series(series.clone()).unwrap();
    series.settings_version = Some(2);
    let current = host.graph_mut().add_series(series.clone()).unwrap();
    series.settings_version = Some(3);
    let saved = series.clone();
    let future = host.graph_mut().add_series(saved.clone()).unwrap();
    host.before_frame(&[chart]);
    assert!(host.series().bound(future).is_some());
    series.settings = vec![0xc1];
    let invalid = host.graph_mut().add_series(series.clone()).unwrap();

    let report = reload(&mut host, build()).result.unwrap().unwrap();
    assert_eq!(report.migrated_layers.len(), 1);
    assert_eq!(
        report.migrated_layers[0].target.scope,
        TargetScope::Series(id)
    );
    assert_eq!(host.graph().series(invalid), Some(&series));
    assert_eq!(host.graph().series(future), Some(&saved));
    assert!(
        host.series().bound(future).is_none(),
        "old instance dropped"
    );
    assert!(host.series_mut().take_problems().is_empty());
    assert_eq!(host.graph().series(id).unwrap().settings_version, Some(2));
    assert!(host.series().bound(id).is_some());
    assert!(
        host.series().bound(current).is_some(),
        "already at the target version"
    );

    host.before_frame(&[chart]);
    assert!(
        host.series().bound(future).is_some(),
        "compatible bytes bind normally"
    );
    let problems = host.series_mut().take_problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].series, invalid);
    assert!(matches!(problems[0].kind, achart_chart::Problem::Bind(_)));
    assert_eq!(host.graph().series(invalid), Some(&series));
}

#[test]
fn a_start_trap_or_failed_replacement_keeps_the_old_series_and_history() {
    use super::{COMPUTE, Role, StaticManifest, encoded};
    const MANIFEST: StaticManifest = StaticManifest {
        roles: &[Role::Series],
        ..COMPUTE
    };
    let mut trap = crate::install::fixtures::wasm(&encoded!(MANIFEST));
    // (module (func $start unreachable) (start $start))
    trap.extend_from_slice(&[
        1, 4, 1, 0x60, 0, 0, 3, 2, 1, 0, 8, 1, 0, 10, 5, 1, 3, 0, 0, 11,
    ]);
    let (mut host, chart, port) = histograms("series-upgrade-trap");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.5)).unwrap();
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let id = graph.add_series(series.clone()).unwrap();
    let mut view = ChartView::new();
    assert!(draws_as(&mut host, &mut view, chart));
    let _extra = host.graph_mut().add_series(series.clone()).unwrap();
    let _walked = host.undo().unwrap();
    assert!(host.graph().can_redo());
    let before = host.graph().save();
    let error = reload(&mut host, upgrade(&trap)).result.unwrap_err();
    assert!(matches!(error, DesktopError::Node(_)), "{error:?}");
    assert_eq!(host.graph().save(), before);
    assert!(host.series().bound(id).is_some());

    // The defaults and first replacement bind. The second fails Bind or asks
    // for a column the current output lacks. Neither may publish the first.
    for (case, settings, reason) in [
        ("empty settings fail Bind", Settings::new(), "couldn't bind"),
        (
            "Bind succeeds but the output lacks volume",
            Histogram::SETTINGS.defaults(),
            "volume",
        ),
    ] {
        series.settings_version = None;
        series.settings = settings.encode().unwrap();
        let other = host.graph_mut().add_series(series.clone()).unwrap();
        let before = host.graph().save();
        let error = reload(&mut host, build()).result.unwrap_err();
        assert!(error.to_string().contains(reason), "{case}: {error:?}");
        assert_eq!(host.graph().save(), before);
        assert!(host.series().bound(id).is_some());
        host.graph_mut().remove_series(other).unwrap();
        assert!(draws_as(&mut host, &mut view, chart));
    }
    host.series_mut().drop_kind(PLUGIN);
    assert!(
        draws_as(&mut host, &mut view, chart),
        "full-width bars after restart prove the old module is still installed"
    );
}

#[test]
fn a_busy_graph_keeps_the_old_instance_and_module() {
    let (mut host, chart, port) = histograms("series-upgrade-busy");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.5)).unwrap();
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let id = graph.add_series(series).unwrap();
    let mut view = ChartView::new();
    assert!(draws_as(&mut host, &mut view, chart));
    host.graph_mut().begin_group();
    let before = host.graph().save();
    assert!(matches!(
        reload(&mut host, build()).result,
        Err(DesktopError::Migration(MigrationError::Busy))
    ));
    assert_eq!(host.graph().save(), before);
    assert!(host.series().bound(id).is_some());
    host.graph_mut().end_group();
    host.series_mut().drop_kind(PLUGIN);
    assert!(
        draws_as(&mut host, &mut view, chart),
        "full-width bars after restart prove the old module is still installed"
    );
}

#[test]
fn an_upgrade_checks_the_plugins_workspace_layer_in_redo() {
    let (mut host, _, _) = histograms("series-upgrade-layer-redo");
    let target = LayerTarget {
        plugin: PLUGIN.into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    };
    let layer = SettingsLayer {
        scope: target.graph_scope(),
        version: 1,
        values: Settings::new().with("bar_fraction", 0.6).encode().unwrap(),
    };
    host.graph_mut().set_layer(target.key(), layer).unwrap();
    let _walked = host.undo().unwrap();
    assert!(host.graph().layer(&target.key()).is_none());
    assert!(host.graph().can_redo());
    let report = reload(&mut host, build()).result.unwrap().unwrap();
    assert_eq!(
        report.history_dropped,
        Some(HistoryDropped::SettingsVersion {
            kind: PLUGIN.into(),
            saved: 1,
            installed: 2,
        })
    );
    assert!(!host.graph().can_redo());
}

#[test]
fn an_upgrade_checks_redo_even_without_live_series() {
    let (mut host, chart, port) = histograms("series-upgrade-redo");
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let id = host.graph_mut().add_series(series).unwrap();
    let _walked = host.undo().unwrap();
    assert!(host.graph().series(id).is_none());
    assert!(host.graph().can_redo());
    let report = reload(&mut host, build()).result.unwrap().unwrap();
    assert!(report.series.is_empty());
    assert_eq!(
        report.history_dropped,
        Some(HistoryDropped::SettingsVersion {
            kind: PLUGIN.into(),
            saved: 1,
            installed: 2,
        })
    );
    assert!(!host.graph().can_redo());
}

#[test]
fn a_bad_second_cache_aborts_the_whole_upgrade() {
    let (mut host, chart, port) = histograms("series-upgrade-invalid");
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let first = host.graph_mut().add_series(series.clone()).unwrap();
    series.settings = vec![0xc1];
    let bad = host.graph_mut().add_series(series).unwrap();
    let before = host.graph().save();
    assert!(matches!(
        reload(&mut host, build()).result,
        Err(DesktopError::Node(_))
    ));
    assert_eq!(host.graph().save(), before);
    host.graph_mut().remove_series(bad).unwrap();
    let report = reload(&mut host, build()).result.unwrap().unwrap();
    assert_eq!(report.series, [first]);
    assert_eq!(report.migrated_layers.len(), 1);
}

#[test]
fn a_live_node_of_the_same_kind_blocks_a_series_only_upgrade() {
    use achart_core::{Change, Context, Input, Node, NodeDescription, NodeError, Schema};

    #[derive(Debug)]
    struct LiveNode;
    impl Node for LiveNode {
        fn inputs(&self) -> Vec<Schema> {
            Vec::new()
        }

        fn outputs(&self) -> Vec<Schema> {
            Vec::new()
        }

        fn update(
            &mut self,
            _: &mut Context<'_>,
            _: &[Input<'_>],
        ) -> Result<Vec<Vec<Change>>, NodeError> {
            Ok(Vec::new())
        }
    }

    let (mut host, _, _) = histograms("series-upgrade-live-node");
    let node = host.graph_mut().add_node(
        Box::new(LiveNode),
        NodeDescription {
            kind: PLUGIN.into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );
    assert!(matches!(
        host.begin_reload(PLUGIN, build(), &Approval::default()),
        Err(DesktopError::Reload(ReloadRefused::SettingsVersion {
            loaded: 1,
            new: 2
        }))
    ));
    assert_eq!(host.graph().description(node).unwrap().settings_version, 1);
}

#[test]
fn an_upgrade_rechecks_pending_nodes_after_compilation() {
    use achart_core::{NodeDescription, NodeError, NodeId, SavedNode, Unbuilt};
    let (mut host, _, _) = histograms("series-upgrade-race");
    let rings = rings(&host);
    host.begin_reload(PLUGIN, build(), &Approval::default())
        .unwrap();
    host.left_out.parts_mut().0.push(Unbuilt {
        node: SavedNode {
            id: NodeId::from_index(1),
            description: NodeDescription {
                kind: PLUGIN.into(),
                settings: Vec::new(),
                settings_version: 1,
            },
        },
        owner: None,
        layers: std::collections::BTreeMap::new(),
        error: NodeError {
            message: "missing node".into(),
        },
    });
    let mut loaded = finish_after_wakes(&mut host, &rings, 1);
    assert!(matches!(
        loaded.remove(0).result,
        Err(DesktopError::Reload(ReloadRefused::SettingsVersion {
            loaded: 1,
            new: 2
        }))
    ));
    assert_eq!(host.unbuilt_nodes().len(), 1);
}
