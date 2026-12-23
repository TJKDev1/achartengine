use std::error::Error as _;
use std::sync::mpsc;
use std::time::Duration;

use achart_abi::Settings;
use achart_abi::SettingsCodec as _;
use achart_abi::manifest::{Permission, Role, StaticManifest, StaticPermission};
use achart_abi::services::{Needed, VersionRange};
use achart_chart::testing::{AXIS, PANE, rows};
use achart_chart::{Problem, SeriesProblem};
use achart_core::{
    ChartId, ChartState, Connection, LayerScope, NodeId, Owner, Placement, Series, SettingsLayer,
    Timestamp, WindowId,
};
use achart_draw::theme::{Mode, Theme};
use achart_host::catalog::{CatalogAnswer, CatalogRequest, SERVICE as CATALOG_SERVICE};
use achart_host::{
    Dependent, Invocation, InvokeError, InvokedBy, LogLevel, Provider, Reply, read_manifest,
    read_services, with_section,
};
use achart_series::Histogram;
use achart_view::{Chart, ChartLayout, ChartRange, PaneLayout};
use achart_workspace::SavedWindow;

use super::{UnloadError, Unloaded};
use crate::host::tests::{add, cached_host, f64s, host, i64s, no_settings, wake_and_step, wasm};
use crate::host::{Host, YourDefaults};
use crate::net::tests::{silent_server, wait_for_hang_up};
use crate::storage::FileStorage;
use crate::tests::empty_folder;

const CATALOG: &str = "test.catalog";
pub(super) const COUNTER: &str = "test.counter";
const GREETER: &str = "test.greeter";
pub(super) const HISTOGRAM: &str = "test.histogram";
const MARKER: &str = "test.marker";
const PANEL: &str = "test.panel";
const SHELL: &str = "test.shell";
pub(super) const SMA: &str = "achart.sma";
const VISITOR: &str = "test.visitor";

fn with_manifest_bytes(package: &str, manifest_bytes: &[u8]) -> Vec<u8> {
    with_section(
        &wasm(package),
        achart_abi::manifest::SECTION,
        manifest_bytes,
    )
    .unwrap()
}

pub(super) fn load_pkg(host: &mut Host, package: &str) -> String {
    let bytes = wasm(package);
    let manifest = read_manifest(&bytes).unwrap();
    host.load_plugin(&bytes, &manifest.permissions).unwrap()
}

fn sma_settings(period: i64) -> Vec<u8> {
    Settings::new()
        .with("column", "close")
        .with("period", period)
        .encode()
        .unwrap()
}

/// Builds a host with window 1, a chart, `walk -> sma1` and `walk -> sma2` owned by the chart,
/// and a node-scoped layer on `sma1`.
pub(super) struct SmaChain {
    pub(super) host: Host,
    pub(super) chart: ChartId,
    pub(super) walk: NodeId,
    pub(super) sma1: NodeId,
    pub(super) sma2: NodeId,
    pub(super) layer: SettingsLayer,
}

pub(super) fn build_sma_chain(name: &str) -> SmaChain {
    let mut host = host(&empty_folder(name));
    assert!(host.graph_mut().add_window(WindowId(1)));
    let chart = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: "BTC".into(),
            timeframe: "1m".into(),
            window: WindowId(1),
        })
        .unwrap();
    let walk = add(&mut host, "achart-test-plugin-random-walk");
    load_pkg(&mut host, "achart-plugin-sma");
    let sma1 = host
        .add_node(SMA, sma_settings(3), YourDefaults::none())
        .unwrap();
    let sma2 = host
        .add_node(SMA, sma_settings(5), YourDefaults::none())
        .unwrap();
    host.graph_mut()
        .set_owner(sma1, Some(Owner::Chart(chart)))
        .unwrap();
    host.graph_mut()
        .set_owner(sma2, Some(Owner::Chart(chart)))
        .unwrap();
    host.graph_mut()
        .connect(walk.output(0), sma1.input(0))
        .unwrap();
    host.graph_mut()
        .connect(walk.output(0), sma2.input(0))
        .unwrap();
    let layer = SettingsLayer {
        scope: LayerScope::Node(sma1),
        version: 1,
        values: sma_settings(4),
    };
    host.graph_mut()
        .set_layer(b"sma1-own".to_vec(), layer.clone())
        .unwrap();
    SmaChain {
        host,
        chart,
        walk,
        sma1,
        sma2,
        layer,
    }
}

pub(super) fn saved_window(chart: ChartId) -> SavedWindow {
    let layout = ChartLayout::single(
        chart,
        Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        },
    );
    SavedWindow::new(1, Some(layout), Vec::new())
}

pub(super) fn histogram_series(
    kind: &str,
    port: achart_core::OutputPort,
    chart: ChartId,
) -> Series {
    let settings = Histogram::SETTINGS
        .defaults()
        .with("column", "close")
        .encode()
        .unwrap();
    Series {
        settings_version: None,
        kind: kind.into(),
        settings,
        inputs: vec![port],
        owner: None,
        placements: vec![Placement {
            chart,
            pane: PANE,
            axis: AXIS,
        }],
    }
}

pub(super) fn host_with_walk(name: &str) -> Host {
    let mut h = host(&empty_folder(name));
    load_pkg(&mut h, "achart-test-plugin-random-walk");
    h
}

#[test]
fn unload_removes_multiple_nodes_in_one_step_clears_bus_and_keeps_store() {
    let folder = empty_folder("unload-basic");
    let mut host = host(&folder);
    let c1 = add(&mut host, "achart-test-plugin-counter");
    let c2 = host
        .add_node(COUNTER, no_settings(), YourDefaults::none())
        .unwrap();
    host.step(Timestamp(1)).unwrap();
    wake_and_step(&mut host, c1, 2);
    wake_and_step(&mut host, c1, 3);
    assert_eq!(i64s(&host, c1, "count"), [3]);
    let store_path = folder.join(COUNTER).join("store");
    assert!(store_path.is_file(), "store written before unload");

    let unloaded = host.unload_plugin(COUNTER).unwrap();
    assert_eq!(
        unloaded,
        Unloaded {
            nodes: vec![c1, c2],
            series: Vec::new(),
            rerouted: Vec::new(),
        }
    );
    assert!(host.graph().description(c1).is_none());
    assert!(host.graph().description(c2).is_none());
    assert!(host.node_link(c1).is_none(), "c1 link dropped immediately");
    assert!(host.node_link(c2).is_none(), "c2 link dropped immediately");
    assert!(host.manifest(COUNTER).is_none());
    assert!(host.grants(COUNTER).is_none());
    assert_eq!(host.graph().undo_label(), Some("Unload test.counter"));
    assert!(store_path.is_file(), "plugin store stays on disk");

    let reloaded = add(&mut host, "achart-test-plugin-counter");
    host.step(Timestamp(4)).unwrap();
    assert_eq!(i64s(&host, reloaded, "count"), [4], "store survived unload");
}

#[test]
fn unload_takes_commands_and_services_off_the_bus() {
    let mut host = host(&empty_folder("unload-bus"));
    let marker = add(&mut host, "achart-test-plugin-marker");
    let greeter = add(&mut host, "achart-test-plugin-greeter");
    let greeter_service = read_services(&wasm("achart-test-plugin-greeter"))
        .unwrap()
        .provides[0]
        .name
        .clone();
    assert!(
        host.bus()
            .commands()
            .iter()
            .any(|entry| entry.plugin == MARKER)
    );
    assert_eq!(host.bus().providers(&greeter_service).len(), 1);

    let unloaded_marker = host.unload_plugin(MARKER).unwrap();
    assert_eq!(unloaded_marker.nodes, vec![marker]);
    assert!(
        !host
            .bus()
            .commands()
            .iter()
            .any(|entry| entry.plugin == MARKER),
        "commands taken off bus"
    );
    let refresh = Invocation {
        command: "refresh".into(),
        point: None,
        arguments: None,
    };
    assert_eq!(
        host.bus().invoke(MARKER, &refresh, InvokedBy::App),
        Err(InvokeError::UnknownCommand)
    );

    let unloaded_greeter = host.unload_plugin(GREETER).unwrap();
    assert_eq!(unloaded_greeter.nodes, vec![greeter]);
    assert!(
        host.bus().providers(&greeter_service).is_empty(),
        "service removed"
    );
}

fn greeter_backup_wasm() -> Vec<u8> {
    const BACKUP: StaticManifest = StaticManifest {
        id: "test.greeter.backup",
        name: None,
        icon: None,
        version: "0.1.0",
        roles: &[Role::Compute],
        permissions: &[],
    };
    let bytes = BACKUP.encode::<{ BACKUP.encoded_len() }>().unwrap();
    with_manifest_bytes("achart-test-plugin-greeter", &bytes)
}

#[test]
fn unload_refuses_sole_provider_and_switches_when_fallback_exists() {
    let mut host = host(&empty_folder("unload-deps"));
    let greeter = add(&mut host, "achart-test-plugin-greeter");
    let _visitor = add(&mut host, "achart-test-plugin-visitor");
    for now in 1..=3 {
        host.step(Timestamp(now)).unwrap();
    }
    let need = read_services(&wasm("achart-test-plugin-visitor"))
        .unwrap()
        .needs[0]
        .clone();
    let version = read_services(&wasm("achart-test-plugin-greeter"))
        .unwrap()
        .provides[0]
        .version;
    let rev_before = host.graph().revision();

    let error = host.unload_plugin(GREETER).unwrap_err();
    assert_eq!(
        error,
        UnloadError::Needed(vec![Dependent {
            plugin: VISITOR.into(),
            need: need.clone(),
            fallback: None,
        }])
    );
    assert!(host.manifest(GREETER).is_some() && host.graph().description(greeter).is_some());
    assert!(host.node_link(greeter).is_some() && host.graph().revision() == rev_before);

    let backup_id = host.load_plugin(&greeter_backup_wasm(), &[]).unwrap();
    host.add_node(&backup_id, no_settings(), YourDefaults::none())
        .unwrap();
    let unloaded = host.unload_plugin(GREETER).unwrap();
    assert_eq!(unloaded.nodes, vec![greeter]);
    assert_eq!(
        unloaded.rerouted,
        vec![Dependent {
            plugin: VISITOR.into(),
            need,
            fallback: Some(Provider {
                plugin: backup_id,
                version,
            }),
        }]
    );
    let _prior = host.logs().take();
    host.add_node(VISITOR, no_settings(), YourDefaults::none())
        .unwrap();
    for now in 4..=6 {
        host.step(Timestamp(now)).unwrap();
    }
    let infos: Vec<String> = host
        .logs()
        .take()
        .into_iter()
        .filter(|line| line.level == LogLevel::Info)
        .map(|line| line.message)
        .collect();
    assert_eq!(infos, ["hello, visitor"]);
}

#[test]
fn undo_after_unload_keeps_nodes_as_on_open_and_survives_save_and_open() {
    let SmaChain {
        mut host,
        chart,
        walk,
        sma1,
        sma2,
        layer,
    } = build_sma_chain("unload-undo-save");

    assert_eq!(host.unload_plugin(SMA).unwrap().nodes, vec![sma1, sma2]);
    assert!(!host.settings_schemas().any(|(id, _)| id == SMA));
    assert!(host.undo().unwrap().is_step());
    assert!(host.graph().description(sma1).is_none() && host.graph().description(sma2).is_none());
    assert!(host.graph().owned_by(Owner::Chart(chart)).is_empty());
    assert!(host.graph().layer(b"sma1-own").is_none());
    let unbuilt_ids: Vec<NodeId> = host.unbuilt_nodes().iter().map(|e| e.node.id).collect();
    assert_eq!(unbuilt_ids, vec![sma1, sma2]);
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
    wake_and_step(&mut host, walk, 1);

    let ws = empty_folder("unload-undo-ws");
    host.save_workspace(&ws, &[saved_window(chart)]).unwrap();

    let mut without_sma = host_with_walk("unload-open-without");
    let opened = without_sma.open_workspace(&ws).unwrap();
    let opened_ids: Vec<NodeId> = opened.unbuilt.iter().map(|u| u.node.id).collect();
    assert_eq!(opened_ids, vec![sma1, sma2]);
    assert_eq!(opened.unbuilt[0].owner, Some(Owner::Chart(chart)));
    assert_eq!(
        opened.unbuilt[0].layers.get(b"sma1-own".as_slice()),
        Some(&layer)
    );
    assert_eq!(opened.unconnected.len(), 2);

    let mut with_sma = host_with_walk("unload-open-with");
    load_pkg(&mut with_sma, "achart-plugin-sma");
    let opened = with_sma.open_workspace(&ws).unwrap();
    assert!(opened.unbuilt.is_empty() && opened.unconnected.is_empty());
    assert_eq!(with_sma.graph().owner(sma1), Some(Owner::Chart(chart)));
    assert_eq!(with_sma.graph().layer(b"sma1-own"), Some(&layer));
    for now in 1..=5 {
        wake_and_step(&mut with_sma, walk, now);
    }
    assert_eq!(f64s(&with_sma, sma1, "sma").len(), 3);
}

#[test]
fn redo_removes_unbuilt_nodes_and_reload_before_undo_rebuilds_live() {
    let SmaChain {
        mut host,
        chart,
        walk,
        sma1,
        sma2,
        layer,
    } = build_sma_chain("unload-redo-reload");

    host.unload_plugin(SMA).unwrap();
    assert!(host.undo().unwrap().is_step());
    assert_eq!(host.unbuilt_nodes().len(), 2);
    assert_eq!(host.unconnected().len(), 2);

    assert!(host.redo().unwrap().is_step());
    assert!(host.unbuilt_nodes().is_empty(), "redo clears unbuilt");
    assert!(host.unconnected().is_empty(), "redo clears unconnected");

    let ws = empty_folder("unload-redo-ws");
    host.save_workspace(&ws, &[saved_window(chart)]).unwrap();
    let mut reopened = host_with_walk("unload-redo-reopen");
    load_pkg(&mut reopened, "achart-plugin-sma");
    let opened = reopened.open_workspace(&ws).unwrap();
    assert!(opened.unbuilt.is_empty());
    assert!(reopened.graph().description(sma1).is_none());

    load_pkg(&mut host, "achart-plugin-sma");
    assert!(host.undo().unwrap().is_step());
    assert!(host.unbuilt_nodes().is_empty() && host.unconnected().is_empty());
    assert!(host.node_link(sma1).is_some(), "rebuilt with live link");
    assert_eq!(host.graph().owner(sma1), Some(Owner::Chart(chart)));
    assert_eq!(host.graph().layer(b"sma1-own"), Some(&layer));
    for now in 1..=5 {
        wake_and_step(&mut host, walk, now);
    }
    assert_eq!(f64s(&host, sma1, "sma").len(), 3);
    assert_eq!(f64s(&host, sma2, "sma").len(), 1);
}

#[test]
fn unload_with_zero_nodes_pushes_no_undo_step_and_uses_display_name() {
    const NAMED: StaticManifest = StaticManifest {
        id: COUNTER,
        name: Some("My Counter"),
        icon: None,
        version: "0.1.0",
        roles: &[Role::Compute],
        permissions: &[StaticPermission::Storage],
    };
    let mut host = host(&empty_folder("unload-empty"));
    let named_bytes = NAMED.encode::<{ NAMED.encoded_len() }>().unwrap();
    let named = with_manifest_bytes("achart-test-plugin-counter", &named_bytes);
    host.load_plugin(&named, &[Permission::Storage]).unwrap();
    let _initial = host.take_journal();
    let rev = host.graph().revision();

    let unloaded = host.unload_plugin(COUNTER).unwrap();
    assert_eq!(unloaded, Unloaded::default());
    assert!(!host.graph().can_undo(), "no empty undo step");
    assert_eq!(host.graph().revision(), rev, "revision unchanged");
    assert!(host.take_journal().steps.is_empty(), "no group journaled");
    assert!(
        host.graph_mut().begin_repair().is_ok(),
        "repair window stayed open because no group started"
    );
    let _repaired = host.graph_mut().end_repair();

    host.load_plugin(&named, &[Permission::Storage]).unwrap();
    host.add_node(COUNTER, no_settings(), YourDefaults::none())
        .unwrap();
    host.unload_plugin(COUNTER).unwrap();
    assert_eq!(host.graph().undo_label(), Some("Unload My Counter"));
}

#[test]
fn unload_closes_open_catalog_and_event_stream_while_keeping_catalog_store() {
    let (port, accepted) = silent_server();
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("unload-catalog");
    let catalog_dir = folder.with_extension("catalogs");
    let mut host = cached_host(
        1,
        FileStorage::new(&folder, 10_000),
        FileStorage::new(&catalog_dir, 10_000),
    );
    let approved = [
        Permission::Storage,
        Permission::Net(vec![server.clone()]),
        Permission::UserHosts,
    ];
    host.load_plugin(&wasm("achart-test-plugin-catalog"), &approved)
        .unwrap();

    let settings = Settings::new()
        .with("mode", "online")
        .with("url", format!("http://{server}/events"));
    host.open_catalog(
        CATALOG,
        YourDefaults {
            version: 1,
            values: &settings,
            variants: &[],
        },
    )
    .unwrap();
    let open: Vec<&str> = host.open_catalogs().collect();
    assert_eq!(open, vec![CATALOG]);

    let reply = ask_catalog(&host, "stream");
    assert!(matches!(
        step_catalog_reply(&mut host, &reply),
        CatalogAnswer::Page(_)
    ));
    let stream = accepted.recv_timeout(Duration::from_secs(5)).unwrap();
    let catalog_store = catalog_dir.join(CATALOG).join("store");
    std::fs::create_dir_all(catalog_store.parent().unwrap()).unwrap();
    std::fs::write(&catalog_store, b"kept").unwrap();

    let unloaded = host.unload_plugin(CATALOG).unwrap();
    assert_eq!(unloaded, Unloaded::default());
    assert_eq!(host.open_catalogs().count(), 0, "catalog closed");
    wait_for_hang_up(stream);
    assert_eq!(
        std::fs::read(&catalog_store).unwrap(),
        b"kept",
        "catalog store stayed untouched"
    );
}

fn ask_catalog(host: &Host, query: &str) -> Reply {
    let request = CatalogRequest {
        query: query.into(),
        after: None,
        limit: 50,
    };
    host.bus()
        .call_catalog(CATALOG, CATALOG_SERVICE, request.encode().unwrap())
        .unwrap()
}

fn step_catalog_reply(host: &mut Host, reply: &Reply) -> CatalogAnswer {
    let (rang, rings) = mpsc::channel();
    host.network_wake().set(move || {
        let _gone = rang.send(());
    });
    for now in 1..=100 {
        assert_eq!(host.step_catalogs(Timestamp(now)), []);
        if let Some(answer) = reply.take() {
            return CatalogAnswer::decode(&answer.unwrap().message).unwrap();
        }
        let _quiet = rings.recv_timeout(Duration::from_millis(50));
    }
    panic!("catalog didn't answer in time");
}

#[test]
fn unload_panel_drops_link_and_undo_keeps_panel_out_of_live_window_owners() {
    let mut host = host(&empty_folder("unload-panel"));
    let window = WindowId(1);
    assert!(host.graph_mut().add_window(window));
    load_pkg(&mut host, "achart-test-plugin-panel");
    let panel = host.add_panel(PANEL, no_settings(), window).unwrap();
    assert!(host.is_panel(panel));
    assert_eq!(host.graph().owned_by(Owner::Window(window)), vec![panel]);

    let unloaded = host.unload_plugin(PANEL).unwrap();
    assert_eq!(unloaded.nodes, vec![panel]);
    assert!(!host.is_panel(panel), "panel link dropped immediately");
    assert!(host.graph().owned_by(Owner::Window(window)).is_empty());

    assert!(host.undo().unwrap().is_step());
    assert!(!host.is_panel(panel), "unbuilt panel is not live");
    assert!(host.graph().owned_by(Owner::Window(window)).is_empty());
    assert_eq!(host.unbuilt_nodes().len(), 1);
    assert_eq!(host.unbuilt_nodes()[0].owner, Some(Owner::Window(window)));

    let ws = empty_folder("unload-panel-ws");
    let win = SavedWindow::new(window.0, None, Vec::new());
    host.save_workspace(&ws, &[win]).unwrap();
    let mut reopened = crate::host::tests::host(&empty_folder("unload-panel-reopen"));
    load_pkg(&mut reopened, "achart-test-plugin-panel");
    let opened = reopened.open_workspace(&ws).unwrap();
    assert!(opened.unbuilt.is_empty());
    assert!(reopened.is_panel(panel), "panel restored live on open");
    assert_eq!(reopened.graph().owner(panel), Some(Owner::Window(window)));
}

pub(super) fn named_histogram_wasm() -> Vec<u8> {
    const NAMED_HIST: StaticManifest = StaticManifest {
        id: HISTOGRAM,
        name: Some("Histogram Series"),
        icon: None,
        version: "0.1.0",
        roles: &[Role::Series],
        permissions: &[],
    };
    let bytes = NAMED_HIST.encode::<{ NAMED_HIST.encoded_len() }>().unwrap();
    with_manifest_bytes("achart-test-plugin-histogram", &bytes)
}

#[test]
fn unload_series_plugin_removes_series_and_keeps_native_series() {
    let mut host = host(&empty_folder("unload-series"));
    host.add_native_series("native.histogram", || Box::new(Histogram))
        .unwrap();
    let named_hist = named_histogram_wasm();
    assert_eq!(host.load_series_plugin(&named_hist).unwrap(), HISTOGRAM);

    let source = rows(host.graph_mut(), (0..5).map(|r| r * 10).collect()).unwrap();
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
    let native = host
        .graph_mut()
        .add_series(histogram_series(
            "native.histogram",
            source.output(0),
            chart,
        ))
        .unwrap();
    let plugin = host
        .graph_mut()
        .add_series(histogram_series(HISTOGRAM, source.output(0), chart))
        .unwrap();
    host.before_frame(&[chart]);
    assert!(host.series().bound(native).is_some() && host.series().bound(plugin).is_some());

    assert_eq!(
        host.unload_plugin("native.histogram"),
        Err(UnloadError::NotLoaded("native.histogram".into()))
    );
    let unloaded = host.unload_plugin(HISTOGRAM).unwrap();
    assert_eq!(unloaded.nodes, Vec::new());
    assert_eq!(unloaded.series, vec![plugin]);
    assert_eq!(host.graph().undo_label(), Some("Unload Histogram Series"));
    assert!(host.graph().series(plugin).is_none() && host.series().bound(plugin).is_none());
    assert!(host.series().bound(native).is_some(), "native untouched");

    assert!(host.undo().unwrap().is_step());
    host.before_frame(&[chart]);
    assert_eq!(
        host.series_mut().take_problems(),
        vec![SeriesProblem {
            series: plugin,
            kind: Problem::UnknownKind(HISTOGRAM.into()),
        }]
    );

    host.load_series_plugin(&named_hist).unwrap();
    host.before_frame(&[chart]);
    assert!(host.series().bound(plugin).is_some(), "restarted on reload");
    assert!(host.series_mut().take_problems().is_empty());
}

#[test]
fn unload_refuses_unknown_running_shell_and_open_repair() {
    const SHELL2: StaticManifest = StaticManifest {
        id: "test.shell.two",
        name: None,
        icon: None,
        version: "0.1.0",
        roles: &[Role::Shell],
        permissions: &[],
    };
    let mut host = host(&empty_folder("unload-guards"));
    assert_eq!(
        host.unload_plugin("no.such.plugin"),
        Err(UnloadError::NotLoaded("no.such.plugin".into()))
    );

    let shell2_bytes = SHELL2.encode::<{ SHELL2.encoded_len() }>().unwrap();
    let shell2_wasm = with_manifest_bytes("achart-test-plugin-shell", &shell2_bytes);
    load_pkg(&mut host, "achart-test-plugin-shell");
    host.load_plugin(&shell2_wasm, &[]).unwrap();
    assert_eq!(
        host.unload_plugin("test.shell.two").unwrap(),
        Unloaded::default()
    );
    host.load_plugin(&shell2_wasm, &[]).unwrap();

    let theme = Theme::new(Mode::Dark);
    host.start_shell(SHELL, None, &theme, None).unwrap();
    assert_eq!(
        host.unload_plugin(SHELL),
        Err(UnloadError::RunningShell(SHELL.into()))
    );
    assert_eq!(host.shell(), Some(SHELL));
    assert!(host.manifest(SHELL).is_some());

    host.start_shell("test.shell.two", None, &theme, None)
        .unwrap();
    assert_eq!(host.unload_plugin(SHELL).unwrap(), Unloaded::default());
    assert!(host.manifest(SHELL).is_none());

    host.stop_shell();
    assert_eq!(
        host.unload_plugin("test.shell.two").unwrap(),
        Unloaded::default()
    );

    let mut repairing = crate::host::tests::host(&empty_folder("unload-repair"));
    load_pkg(&mut repairing, "achart-test-plugin-counter");
    repairing.graph_mut().begin_repair().unwrap();
    assert_eq!(repairing.unload_plugin(COUNTER), Err(UnloadError::InRepair));
    assert!(repairing.manifest(COUNTER).is_some());
    let _repaired = repairing.graph_mut().end_repair();
    assert_eq!(
        repairing.unload_plugin(COUNTER).unwrap(),
        Unloaded::default()
    );
}

#[test]
fn unload_cleans_up_plugin_loaded_as_both_node_and_series() {
    const DUAL: StaticManifest = StaticManifest {
        id: HISTOGRAM,
        name: None,
        icon: None,
        version: "0.1.0",
        roles: &[Role::Compute, Role::Series],
        permissions: &[],
    };
    let mut host = host(&empty_folder("unload-dual"));
    let dual_bytes = DUAL.encode::<{ DUAL.encoded_len() }>().unwrap();
    let dual = with_manifest_bytes("achart-test-plugin-histogram", &dual_bytes);
    host.load_plugin(&dual, &[]).unwrap();
    host.load_series_plugin(&dual).unwrap();
    let source = rows(host.graph_mut(), (0..5).map(|r| r * 10).collect()).unwrap();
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
    let series_id = host
        .graph_mut()
        .add_series(histogram_series(HISTOGRAM, source.output(0), chart))
        .unwrap();

    let unloaded = host.unload_plugin(HISTOGRAM).unwrap();
    assert_eq!(unloaded.series, vec![series_id]);
    assert!(host.manifest(HISTOGRAM).is_none(), "plugin entry dropped");
    host.load_plugin(&dual, &[]).unwrap();
    host.load_series_plugin(&dual).unwrap();
}

#[test]
fn unload_error_display_and_source() {
    let not_loaded = UnloadError::NotLoaded("a.b".into());
    assert_eq!(not_loaded.to_string(), "no plugin `a.b` is loaded");
    assert!(not_loaded.source().is_none());

    let need = Needed {
        name: "svc".into(),
        range: VersionRange::parse("^1.0").unwrap(),
    };
    let needed = UnloadError::Needed(vec![
        Dependent {
            plugin: "p.one".into(),
            need: need.clone(),
            fallback: None,
        },
        Dependent {
            plugin: "p.two".into(),
            need,
            fallback: None,
        },
    ]);
    assert_eq!(needed.to_string(), "p.one, p.two need it");
    assert!(needed.source().is_none());

    let shell = UnloadError::RunningShell("my.shell".into());
    assert_eq!(shell.to_string(), "`my.shell` is the running shell");
    assert!(shell.source().is_none());

    let in_repair = UnloadError::InRepair;
    assert_eq!(
        in_repair.to_string(),
        "can't unload a plugin while a repair is open"
    );
    assert!(in_repair.source().is_none());
}
