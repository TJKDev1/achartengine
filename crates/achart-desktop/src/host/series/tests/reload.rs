//! Reloading a series plugin from a new build (#644).

use std::fs;

use achart_abi::manifest::{self, Role, StaticManifest};
use achart_abi::settings_schema::{
    self, StaticField, StaticGroup, StaticSettingsSchema, encode_static, static_len,
};
use achart_abi::{SettingsCodec as _, settings_schema::ToSchema as _};
use achart_chart::ChartView;
use achart_core::{ChartId, OutputPort, Series, SeriesId};
use achart_host::with_section;
use achart_series::Histogram;

use super::{NATIVE, PLUGIN, clipped, draw, histogram, histograms};
use crate::host::loading::tests::{broken_code, finish_after_wakes, rings};
use crate::host::tests::wasm;
use crate::install::fixtures::encoded;
use crate::{Approval, DesktopError, Host, PluginLoaded, ReloadRefused, Reloaded};

/// The histogram's next build, which draws its bars half as wide.
fn next_build() -> Vec<u8> {
    wasm("achart-test-plugin-histogram-next")
}

/// A histogram of `kind` on `chart` whose bars fill `fraction` of the space between them.
fn bars(kind: &str, port: OutputPort, chart: ChartId, fraction: f64) -> Series {
    let mut series = histogram(kind, port, chart);
    series.settings = Histogram::SETTINGS
        .defaults()
        .with("column", "close")
        .with("bar_fraction", fraction)
        .encode()
        .unwrap();
    series
}

/// Begins a reload of the histogram plugin from `wasm` and finishes it as the event loop does.
fn reload(host: &mut Host, wasm: Vec<u8>) -> PluginLoaded {
    let rings = rings(host);
    host.begin_reload(PLUGIN, wasm, &Approval::default())
        .unwrap();
    let mut finished = finish_after_wakes(host, &rings, 1);
    assert_eq!(finished.len(), 1, "{finished:?}");
    finished.remove(0)
}

/// Whether the two series on `chart`, a native histogram and then a plugin one, draw the same
/// in a frame.
fn draws_as(host: &mut Host, view: &mut ChartView, chart: ChartId) -> bool {
    let commands = draw(host, view, chart);
    assert!(host.series_mut().take_problems().is_empty());
    let [native, plugin] = clipped(&commands)[..] else {
        panic!("two series: {commands:?}");
    };
    assert!(!native.is_empty(), "the native histogram drew");
    native == plugin
}

#[test]
fn a_reload_draws_the_series_on_the_new_module_with_their_settings() {
    let (mut host, chart, port) = histograms("series-reload-swap");
    // The new build draws bars half as wide as the setting asks, as the native histogram does
    // with half the setting.
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.25)).unwrap();
    let plugin = graph.add_series(bars(PLUGIN, port, chart, 0.5)).unwrap();
    let settings = host.graph().series(plugin).unwrap().settings.clone();
    let mut view = ChartView::new();
    assert!(
        !draws_as(&mut host, &mut view, chart),
        "the old module draws the bars as wide as the setting asks"
    );
    let label = host.graph().undo_label().map(str::to_owned);

    let loaded = reload(&mut host, next_build());

    let reloaded = Reloaded {
        series: vec![plugin],
        ..Reloaded::default()
    };
    assert_eq!(loaded.plugin, PLUGIN);
    assert_eq!(loaded.result.unwrap(), Some(reloaded));
    assert!(host.series().bound(plugin).is_none());
    assert!(
        draws_as(&mut host, &mut view, chart),
        "the new module draws the bars half as wide"
    );
    assert_eq!(
        host.graph().series(plugin).unwrap().settings,
        settings,
        "the series keeps its settings"
    );
    assert_eq!(
        host.graph().undo_label().map(str::to_owned),
        label,
        "starting the series again adds no undo step"
    );
}

#[test]
fn an_undo_across_a_reload_keeps_the_series_on_the_new_module() {
    let (mut host, chart, port) = histograms("series-reload-undo");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.25)).unwrap();
    let plugin = graph.add_series(bars(PLUGIN, port, chart, 0.5)).unwrap();
    graph
        .set_series(plugin, bars(PLUGIN, port, chart, 0.9))
        .unwrap();
    let mut view = ChartView::new();
    let _drawn = draw(&mut host, &mut view, chart);

    let loaded = reload(&mut host, next_build());
    assert!(loaded.result.is_ok(), "{:?}", loaded.result);
    let _walked = host.undo().unwrap();

    assert_eq!(
        host.graph().series(plugin).unwrap().settings,
        bars(PLUGIN, port, chart, 0.5).settings,
        "the undo took back the edit before the reload"
    );
    assert!(
        draws_as(&mut host, &mut view, chart),
        "and the series draws on the module loaded now"
    );
}

#[test]
fn a_module_that_does_not_compile_leaves_the_series_on_the_old_one() {
    let (mut host, chart, port) = histograms("series-reload-broken");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.5)).unwrap();
    let _plugin = graph.add_series(bars(PLUGIN, port, chart, 0.5)).unwrap();
    let mut view = ChartView::new();
    assert!(draws_as(&mut host, &mut view, chart), "the old module");

    let loaded = reload(&mut host, broken_code(&next_build()));

    assert!(
        matches!(loaded.result, Err(DesktopError::Plugin(_))),
        "{:?}",
        loaded.result
    );
    assert!(!host.is_compiling(PLUGIN));
    assert!(
        draws_as(&mut host, &mut view, chart),
        "the old module draws on"
    );
}

/// The histogram's manifest with the compute role in place of the series role.
const COMPUTE: StaticManifest = StaticManifest {
    id: PLUGIN,
    version: "0.0.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};

const MIXED: StaticManifest = StaticManifest {
    roles: &[Role::Series, Role::Compute],
    ..COMPUTE
};

mod late;
mod upgrade;

#[test]
fn a_loaded_tool_with_the_same_id_blocks_a_series_only_upgrade() {
    const TOOL: StaticManifest = StaticManifest {
        roles: &[Role::Tool],
        ..COMPUTE
    };
    let (mut host, _, _) = histograms("series-upgrade-tool");
    let tool = with_section(
        &wasm("achart-plugin-trendline"),
        manifest::SECTION,
        &encoded!(TOOL),
    )
    .unwrap();
    assert_eq!(host.load_tool_plugin(&tool).unwrap(), PLUGIN);
    host.set_active_tool(Some(PLUGIN)).unwrap();

    let result = host.begin_reload(PLUGIN, upgrade::build(), &Approval::default());
    assert!(matches!(
        result,
        Err(DesktopError::Reload(ReloadRefused::SettingsVersion {
            loaded: 1,
            new: 2
        }))
    ));
    assert!(!host.is_compiling(PLUGIN));
    assert_eq!(host.active_tool(), Some(PLUGIN));
}

#[test]
fn a_module_that_cannot_replace_the_series_kinds_is_refused() {
    let (mut host, chart, port) = histograms("series-reload-refused");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.5)).unwrap();
    let _plugin = graph.add_series(bars(PLUGIN, port, chart, 0.5)).unwrap();
    let cases = [
        (
            "another plugin",
            wasm("achart-test-plugin-counter-next"),
            ReloadRefused::OtherPlugin("test.counter".into()),
        ),
        (
            "no series role",
            with_section(&next_build(), manifest::SECTION, &encoded!(COMPUTE)).unwrap(),
            ReloadRefused::OtherRole {
                loaded: Role::Series,
                new: Role::Compute,
            },
        ),
        (
            "an upgrade that adds another role",
            with_section(&upgrade::build(), manifest::SECTION, &encoded!(MIXED)).unwrap(),
            ReloadRefused::SettingsVersion { loaded: 1, new: 2 },
        ),
    ];
    for (case, wasm, expected) in cases {
        let refused = host.begin_reload(PLUGIN, wasm, &Approval::default());
        assert!(
            matches!(&refused, Err(DesktopError::Reload(why)) if *why == expected),
            "{case}: {refused:?}"
        );
        assert!(!host.is_compiling(PLUGIN), "{case}: nothing compiles");
    }
    let native = host.begin_reload(NATIVE, next_build(), &Approval::default());
    assert!(
        matches!(&native, Err(DesktopError::UnknownPlugin(id)) if id == NATIVE),
        "a native series isn't a plugin: {native:?}"
    );
    let mut view = ChartView::new();
    assert!(
        draws_as(&mut host, &mut view, chart),
        "the old module draws on"
    );
}

#[test]
fn a_reload_takes_the_new_modules_settings_schema() {
    // The same settings version, with another field.
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[StaticField::f64(
            "bar_fraction",
            "Bar width",
            0.5,
            0.0..=1.0,
            0.05,
        )],
    )]);
    let (mut host, _, _) = histograms("series-reload-schema");
    let bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
    let build = with_section(&next_build(), settings_schema::SECTION, &bytes).unwrap();
    let schema_of = |host: &Host| {
        host.settings_schemas()
            .find(|(id, _)| *id == PLUGIN)
            .map(|(_, schema)| schema.clone())
    };
    assert_eq!(schema_of(&host), Some(Histogram::SETTINGS.to_schema()));

    let loaded = reload(&mut host, build);

    assert!(loaded.result.is_ok(), "{:?}", loaded.result);
    assert_eq!(schema_of(&host), Some(SCHEMA.to_schema()));
}

#[test]
fn unloading_a_series_plugin_whose_reload_compiles_unloads_it() {
    let (mut host, chart, port) = histograms("series-reload-unload");
    let plugin = host
        .graph_mut()
        .add_series(bars(PLUGIN, port, chart, 0.5))
        .unwrap();
    host.begin_reload(PLUGIN, next_build(), &Approval::default())
        .unwrap();

    let unloaded = host.unload_plugin(PLUGIN).unwrap();

    assert_eq!(unloaded.series, [plugin]);
    assert!(host.manifest(PLUGIN).is_none(), "it is unloaded");
    assert!(!host.is_compiling(PLUGIN), "the reload is cancelled");
}

#[test]
fn a_watched_series_plugin_reloads_when_a_build_writes_its_file() {
    let (mut host, chart, port) = histograms("series-reload-watch");
    let folder = crate::tests::empty_folder("series-reload-watch-file");
    let graph = host.graph_mut();
    let _native = graph.add_series(bars(NATIVE, port, chart, 0.25)).unwrap();
    let plugin = graph.add_series(bars(PLUGIN, port, chart, 0.5)).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("plugin.wasm");
    fs::write(&path, wasm("achart-test-plugin-histogram")).unwrap();
    let rings = rings(&host);
    let unknown = host.watch_plugin_file(NATIVE, path.clone(), Approval::default());
    assert!(
        matches!(&unknown, Err(DesktopError::UnknownPlugin(id)) if id == NATIVE),
        "{unknown:?}"
    );
    host.watch_plugin_file(PLUGIN, path.clone(), Approval::default())
        .unwrap();
    assert!(host.is_watched(PLUGIN));

    fs::write(&path, next_build()).unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert_eq!(finished.len(), 1, "{finished:?}");
    let series: Option<Vec<SeriesId>> = finished[0]
        .result
        .as_ref()
        .ok()
        .and_then(|reloaded| reloaded.as_ref().map(|reloaded| reloaded.series.clone()));
    assert_eq!(series, Some(vec![plugin]), "{finished:?}");
    let mut view = ChartView::new();
    assert!(draws_as(&mut host, &mut view, chart), "the new build draws");
    let _cleanup = fs::remove_dir_all(&folder);
}
