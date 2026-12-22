//! A newer series plugin loading after the old one was removed, with its series kept (#331).

use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{HistoryDropped, SettingsLayer};

use super::upgrade::build;
use super::{ChartView, NATIVE, PLUGIN, bars, draws_as, histograms, wasm};
use crate::{LayerTarget, TargetScope, Variant};

fn eth_rule() -> LayerTarget {
    LayerTarget {
        plugin: PLUGIN.into(),
        scope: TargetScope::Defaults,
        variant: Variant::Symbol("ETH".into()),
    }
}

#[test]
fn a_newer_version_migrates_the_series_before_they_start() {
    let (mut host, chart, port) = histograms("series-late-upgrade");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.2)).unwrap();
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let id = graph.add_series(series.clone()).unwrap();
    // An undo of this edit would bring back settings at version 1.
    series.settings = bars(PLUGIN, port, chart, 0.8).settings;
    graph.set_series(id, series).unwrap();
    host.unload_plugin_keeping(PLUGIN).unwrap();

    host.load_series_plugin(&build()).unwrap();

    let mut upgrades = host.take_load_upgrades();
    assert_eq!(upgrades.len(), 1, "{upgrades:?}");
    let upgrade = upgrades.remove(0);
    assert_eq!(upgrade.plugin, PLUGIN);
    let report = upgrade.result.unwrap();
    assert_eq!(report.series, [id]);
    assert_eq!(report.migrated_layers.len(), 1);
    assert_eq!(report.migrated_layers[0].dropped[0].field, "color");
    assert!(matches!(
        report.history_dropped,
        Some(HistoryDropped::SettingsVersion {
            saved: 1,
            installed: 2,
            ..
        })
    ));
    let migrated = host.graph().series(id).unwrap();
    assert_eq!(migrated.settings_version, Some(2));
    assert_eq!(migrated.settings, bars(PLUGIN, port, chart, 0.4).settings);
    assert!(host.series().bound(id).is_none(), "the next frame binds it");
    assert!(draws_as(&mut host, &mut ChartView::new(), chart));
}

#[test]
fn an_old_rule_alone_needs_an_upgrade() {
    let (mut host, ..) = histograms("series-late-rule");
    host.unload_plugin_keeping(PLUGIN).unwrap();
    let rule = SettingsLayer {
        scope: eth_rule().graph_scope(),
        version: 1,
        values: Settings::new().with("bar_fraction", 0.5).encode().unwrap(),
    };
    host.graph_mut().set_undo_limit(0);
    host.graph_mut().set_layer(eth_rule().key(), rule).unwrap();
    host.load_series_plugin(&build()).unwrap();
    let report = host.take_load_upgrades().remove(0).result.unwrap();
    assert_eq!(report.migrated_layers[0].target, eth_rule());
    assert_eq!(host.graph().layer(&eth_rule().key()).unwrap().version, 2);
}

#[test]
fn an_undo_step_with_an_old_series_alone_needs_an_upgrade() {
    let (mut host, chart, port) = histograms("series-late-undo");
    let mut series = bars(PLUGIN, port, chart, 0.8);
    series.settings_version = Some(1);
    let id = host.graph_mut().add_series(series).unwrap();
    host.graph_mut().remove_series(id);
    host.unload_plugin(PLUGIN).unwrap();
    host.load_series_plugin(&build()).unwrap();
    let report = host.take_load_upgrades().remove(0).result.unwrap();
    assert!(report.history_dropped.is_some());
}

#[test]
fn the_same_version_starts_without_an_upgrade() {
    let (mut host, chart, port) = histograms("series-late-same");
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    let id = host.graph_mut().add_series(series.clone()).unwrap();
    host.unload_plugin_keeping(PLUGIN).unwrap();
    host.load_series_plugin(&wasm("achart-test-plugin-histogram"))
        .unwrap();
    assert!(host.take_load_upgrades().is_empty());
    assert_eq!(host.graph().series(id), Some(&series));
}

#[test]
fn another_kinds_old_series_is_no_reason_to_upgrade() {
    let (mut host, chart, port) = histograms("series-late-other");
    let mut other = bars(NATIVE, port, chart, 0.5);
    other.settings_version = Some(1);
    host.graph_mut().add_series(other).unwrap();
    host.unload_plugin(PLUGIN).unwrap();
    host.graph_mut().set_undo_limit(0);
    host.load_series_plugin(&build()).unwrap();
    assert!(
        host.take_load_upgrades().is_empty(),
        "the native histogram is at version 1, and nothing of the plugin's is left"
    );
}

#[test]
fn a_failed_upgrade_loads_the_plugin_and_keeps_the_saved_series() {
    let (mut host, chart, port) = histograms("series-late-fails");
    let mut series = bars(PLUGIN, port, chart, 0.5);
    series.settings_version = Some(1);
    series.settings = vec![0xC1];
    let id = host.graph_mut().add_series(series.clone()).unwrap();
    host.unload_plugin_keeping(PLUGIN).unwrap();
    host.load_series_plugin(&build()).unwrap();
    assert!(host.take_load_upgrades().remove(0).result.is_err());
    assert_eq!(host.graph().series(id), Some(&series));
    assert!(host.graph().can_undo());
}
