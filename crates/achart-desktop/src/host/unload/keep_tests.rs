//! Tests of [`Host::unload_plugin_keeping`] and of loading a removed plugin again (#693).

use achart_abi::Settings;
use achart_abi::manifest::Permission;
use achart_chart::{Problem, SeriesProblem};
use achart_core::{ChartState, Connection, NodeId, Owner, Timestamp, WindowId};
use achart_series::Histogram;

use super::Kept;
use super::tests::{
    COUNTER, HISTOGRAM, SMA, SmaChain, build_sma_chain, histogram_series, host_with_walk, load_pkg,
    named_histogram_wasm, saved_window,
};
use crate::host::tests::{add, f64s, host, wake_and_step, wasm};
use crate::host::{MissingPlugin, UnloadError, YourDefaults};
use crate::tests::empty_folder;

#[test]
fn keeping_unload_leaves_nodes_unbuilt_outside_history_and_save_keeps_them() {
    let SmaChain {
        mut host,
        chart,
        walk,
        sma1,
        sma2,
        layer,
    } = build_sma_chain("keep-save");
    let undo_label = host.graph().undo_label().map(str::to_owned);

    let kept = host.unload_plugin_keeping(SMA).unwrap();
    assert_eq!(
        kept,
        Kept {
            nodes: vec![sma1, sma2],
            series: Vec::new(),
            rerouted: Vec::new(),
        }
    );
    assert_eq!(
        host.graph().undo_label().map(str::to_owned),
        undo_label,
        "no undo step"
    );
    assert!(host.manifest(SMA).is_none(), "plugin unloaded");
    assert!(host.node_link(sma1).is_none(), "link dropped");
    assert_eq!(
        host.removed_plugins().get(SMA).map(String::as_str),
        Some(SMA),
        "removed, named by its id since it has no display name"
    );
    let unbuilt: Vec<NodeId> = host.unbuilt_nodes().iter().map(|e| e.node.id).collect();
    assert_eq!(unbuilt, vec![sma1, sma2], "both nodes kept unbuilt");
    assert_eq!(host.unbuilt_nodes()[0].owner, Some(Owner::Chart(chart)));
    assert_eq!(
        host.unbuilt_nodes()[0].layers.get(b"sma1-own".as_slice()),
        Some(&layer)
    );
    let wires: Vec<Connection> = host.unconnected().iter().map(|w| w.connection).collect();
    assert_eq!(
        wires,
        vec![
            Connection::forward(walk.output(0), sma1.input(0)),
            Connection::forward(walk.output(0), sma2.input(0)),
        ]
    );

    let ws = empty_folder("keep-save-ws");
    host.save_workspace(&ws, &[saved_window(chart)]).unwrap();
    let mut reopened = host_with_walk("keep-save-reopen");
    let opened = reopened.open_workspace(&ws).unwrap();
    let opened_ids: Vec<NodeId> = opened.unbuilt.iter().map(|u| u.node.id).collect();
    assert_eq!(opened_ids, vec![sma1, sma2], "reopening keeps both nodes");
    assert_eq!(
        opened.unbuilt[0].layers.get(b"sma1-own".as_slice()),
        Some(&layer),
        "and the layer"
    );
}

#[test]
fn loading_a_removed_plugin_rebuilds_its_nodes_with_their_settings() {
    let SmaChain {
        mut host,
        chart,
        walk,
        sma1,
        sma2,
        layer,
    } = build_sma_chain("keep-rebuild");
    host.unload_plugin_keeping(SMA).unwrap();

    load_pkg(&mut host, "achart-plugin-sma");
    assert!(host.unbuilt_nodes().is_empty(), "nothing left unbuilt");
    assert!(host.unconnected().is_empty(), "every wire back");
    assert!(host.removed_plugins().is_empty(), "no longer removed");
    assert!(host.node_link(sma1).is_some(), "rebuilt with a link");
    assert_eq!(host.graph().owner(sma2), Some(Owner::Chart(chart)));
    assert_eq!(host.graph().layer(b"sma1-own"), Some(&layer));
    for now in 1..=5 {
        wake_and_step(&mut host, walk, now);
    }
    assert_eq!(f64s(&host, sma1, "sma").len(), 3, "sma1 runs with period 3");
    assert_eq!(
        f64s(&host, sma2, "sma").len(),
        1,
        "sma2 runs with its settings"
    );
}

#[test]
fn keeping_unload_keeps_series_with_their_kind_until_the_plugin_loads() {
    let mut host = host(&empty_folder("keep-series"));
    let named_hist = named_histogram_wasm();
    host.load_series_plugin(&named_hist).unwrap();
    let source =
        achart_chart::testing::rows(host.graph_mut(), (0..5).map(|r| r * 10).collect()).unwrap();
    host.graph_mut().step(Timestamp(0)).unwrap();
    assert!(host.graph_mut().add_window(WindowId(1)));
    let chart = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(1),
        })
        .unwrap();
    let series = host
        .graph_mut()
        .add_series(histogram_series(HISTOGRAM, source.output(0), chart))
        .unwrap();
    host.before_frame(&[chart]);
    assert!(host.series().bound(series).is_some());
    let undo_label = host.graph().undo_label().map(str::to_owned);

    let kept = host.unload_plugin_keeping(HISTOGRAM).unwrap();
    assert_eq!(kept.series, vec![series]);
    assert_eq!(
        host.graph().series(series).map(|s| s.kind.as_str()),
        Some(HISTOGRAM),
        "the series stays with its kind"
    );
    assert_eq!(host.graph().undo_label().map(str::to_owned), undo_label);
    assert_eq!(
        host.removed_plugins().get(HISTOGRAM).map(String::as_str),
        Some("Histogram Series")
    );
    host.before_frame(&[chart]);
    assert!(host.series().bound(series).is_none(), "undrawn");
    assert_eq!(
        host.series_mut().take_problems(),
        vec![SeriesProblem {
            series,
            kind: Problem::UnknownKind(HISTOGRAM.into()),
        }]
    );

    host.load_series_plugin(&named_hist).unwrap();
    assert!(host.removed_plugins().is_empty());
    host.before_frame(&[chart]);
    assert!(host.series().bound(series).is_some(), "drawn again");
}

#[test]
fn keeping_unload_takes_the_catalog_out_of_search() {
    let mut host = host(&empty_folder("keep-catalog"));
    let approved = [
        Permission::Storage,
        Permission::Net(vec!["127.0.0.1:9".into()]),
        Permission::UserHosts,
    ];
    host.load_plugin(&wasm("achart-test-plugin-catalog"), &approved)
        .unwrap();
    let settings = Settings::new()
        .with("mode", "online")
        .with("url", "http://127.0.0.1:9/events");
    host.open_catalog(
        "test.catalog",
        YourDefaults {
            version: 1,
            values: &settings,
            variants: &[],
        },
    )
    .unwrap();
    assert_eq!(host.open_catalogs().count(), 1);
    host.unload_plugin_keeping("test.catalog").unwrap();
    assert_eq!(host.open_catalogs().count(), 0, "catalog closed");
}

#[test]
fn keeping_unload_refuses_a_plugin_that_isnt_loaded() {
    let mut host = host(&empty_folder("keep-refuse"));
    assert_eq!(
        host.unload_plugin_keeping(COUNTER),
        Err(UnloadError::NotLoaded(COUNTER.into()))
    );
    assert!(host.removed_plugins().is_empty());
    let _counter = add(&mut host, "achart-test-plugin-counter");
}

#[test]
fn a_chart_lacks_the_removed_source_its_series_read_from() {
    let SmaChain {
        mut host,
        chart,
        walk,
        sma1,
        ..
    } = build_sma_chain("keep-missing");
    host.add_native_series("native.histogram", || Box::new(Histogram))
        .unwrap();
    host.graph_mut()
        .add_series(histogram_series("native.histogram", sma1.output(0), chart))
        .unwrap();
    assert_eq!(host.missing_plugin(chart), None, "everything loaded");

    host.unload_plugin_keeping(SMA).unwrap();
    assert_eq!(
        host.missing_plugin(chart),
        Some(MissingPlugin {
            plugin: SMA.into(),
            name: SMA.into(),
            removed: true,
        }),
        "the series reads from a removed node"
    );

    host.graph_mut()
        .add_series(histogram_series("native.histogram", walk.output(0), chart))
        .unwrap();
    assert_eq!(
        host.missing_plugin(chart),
        None,
        "a chart with a series that draws has no empty state"
    );
}

#[test]
fn loading_a_plugin_after_an_open_builds_the_nodes_it_left_out() {
    let SmaChain {
        mut host,
        chart,
        sma1,
        ..
    } = build_sma_chain("keep-open-load");
    let ws = empty_folder("keep-open-load-ws");
    host.save_workspace(&ws, &[saved_window(chart)]).unwrap();
    let mut reopened = host_with_walk("keep-open-load-reopen");
    let _opened = reopened.open_workspace(&ws).unwrap();
    assert_eq!(reopened.unbuilt_nodes().len(), 2, "the open leaves SMA out");

    load_pkg(&mut reopened, "achart-plugin-sma");
    assert!(
        reopened.unbuilt_nodes().is_empty(),
        "loading SMA builds both"
    );
    assert!(reopened.node_link(sma1).is_some());
}

#[test]
fn keeping_unload_of_a_plugin_still_compiling_cancels_its_load() {
    let mut host = host(&empty_folder("keep-compiling"));
    let bytes = wasm("achart-test-plugin-counter");
    let id = host.begin_load(bytes, vec![Permission::Storage]).unwrap();
    assert!(host.is_compiling(&id));
    assert_eq!(host.unload_plugin_keeping(&id), Ok(Kept::default()));
    assert!(!host.is_compiling(&id), "the load is cancelled");
    assert!(
        host.removed_plugins().is_empty(),
        "nothing was loaded to remove"
    );
}

#[test]
fn only_wires_into_a_node_lead_upstream() {
    let SmaChain {
        mut host,
        chart,
        walk,
        ..
    } = build_sma_chain("keep-upstream");
    host.add_native_series("native.histogram", || Box::new(Histogram))
        .unwrap();
    let rows = achart_chart::testing::rows(host.graph_mut(), vec![0, 10, 20]).unwrap();
    host.graph_mut()
        .add_series(histogram_series("native.histogram", rows.output(0), chart))
        .unwrap();
    let walk_plugin = host.graph().description(walk).unwrap().kind.clone();
    host.unload_plugin_keeping(&walk_plugin).unwrap();
    assert!(
        !host.unconnected().is_empty(),
        "the walk's wires wait, leading out of it"
    );
    assert_eq!(
        host.missing_plugin(chart),
        None,
        "a series on another source doesn't miss the walk"
    );
}

#[test]
fn a_plugin_stays_removed_until_all_of_it_is_back() {
    let SmaChain {
        mut host,
        chart,
        walk,
        ..
    } = build_sma_chain("keep-back");
    host.add_native_series("native.histogram", || Box::new(Histogram))
        .unwrap();
    host.graph_mut()
        .add_series(histogram_series("native.histogram", walk.output(0), chart))
        .unwrap();
    let walk_plugin = host.graph().description(walk).unwrap().kind.clone();
    host.unload_plugin_keeping(SMA).unwrap();
    host.unload_plugin_keeping(&walk_plugin).unwrap();

    host.forget_removal_if_back(SMA);
    assert!(
        host.removed_plugins().contains_key(SMA),
        "SMA's nodes are still unbuilt"
    );

    load_pkg(&mut host, "achart-plugin-sma");
    assert!(
        !host.removed_plugins().contains_key(SMA),
        "SMA is back, whatever else is unbuilt or in the graph"
    );
    assert!(
        host.removed_plugins().contains_key(&walk_plugin),
        "the walk is still removed"
    );
}

#[test]
fn a_removed_plugin_keeps_its_display_name_for_the_chart() {
    let mut host = host(&empty_folder("keep-name"));
    host.load_series_plugin(&named_histogram_wasm()).unwrap();
    let source = achart_chart::testing::rows(host.graph_mut(), vec![0, 10]).unwrap();
    assert!(host.graph_mut().add_window(WindowId(1)));
    let chart = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(1),
        })
        .unwrap();
    host.graph_mut()
        .add_series(histogram_series(HISTOGRAM, source.output(0), chart))
        .unwrap();
    host.unload_plugin_keeping(HISTOGRAM).unwrap();
    assert_eq!(
        host.missing_plugin(chart),
        Some(MissingPlugin {
            plugin: HISTOGRAM.into(),
            name: "Histogram Series".into(),
            removed: true,
        }),
        "the name from the manifest, which unloading dropped"
    );
}
