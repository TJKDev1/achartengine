use achart_abi::SettingsCodec;
use std::fs;
use std::path::Path;

use achart_abi::Settings;
use achart_core::{ColumnValues, Dataset, NodeDescription, NodeId, Timestamp};
use achart_draw::Color;
use achart_host::settings_schema::SettingsSchema;
use achart_host::{Invocation, InvokedBy, LogLevel, OrderRefusal, Unreached};
use achart_host::{read_manifest, read_settings_schema};
use achart_host_wasmtime::testing::cached_runtime;
use achart_host_wasmtime::{WasmtimeRuntime, build_plugin};

use super::Host;
use crate::DesktopError;
use crate::YourDefaults;
use crate::install::fixtures::COMMANDS;
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::trust::TrustMark;

mod stops;
pub(in crate::host) mod test_broker;

/// The test plugin or plugin `package`, built for wasm32.
pub(crate) fn wasm(package: &str) -> Vec<u8> {
    build_plugin!(package).unwrap()
}

/// A host using the shared test module cache so repeated tests don't recompile plugins.
pub(crate) fn cached_host(seed: u64, storage: FileStorage, catalog_storage: FileStorage) -> Host {
    Host::with_runtime(seed, storage, catalog_storage, cached_runtime().unwrap())
}

/// Each Rust file of this crate's sources, by its path with `/` between folders, for a test that
/// says who may call something.
pub(super) fn sources() -> Vec<(String, String)> {
    fn add(folder: &Path, found: &mut Vec<(String, String)>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                add(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                found.push((path.to_string_lossy().replace('\\', "/"), text));
            }
        }
    }
    let mut found = Vec::new();
    add(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.len() > 100, "it reads the crate's sources");
    found
}

pub(crate) use super::hand_orders::tests::{Market, Strategy, change_market, rebuild_bars};
pub(crate) use test_broker::{add_broker, native};

/// Connects the panel `node` for orders, as if to a broker, under `connection`.
pub(crate) fn connect_orders(host: &Host, node: NodeId, connection: u64) -> bool {
    let panel = host.links.get(&node).unwrap().panel.as_ref().unwrap();
    panel.plugin_panel().connect_orders(connection)
}

/// How many orders the panel `node` requested since the last call, and why the host refused the
/// latest it didn't take.
pub(crate) fn taken_orders(host: &Host, node: NodeId) -> (usize, Option<OrderRefusal>) {
    let panel = host.links.get(&node).unwrap().panel.as_ref().unwrap();
    let panel = panel.plugin_panel();
    let refused = panel.take_refused_orders().map(|refused| refused.latest);
    (panel.take_orders().len(), refused)
}

/// A cached host keeping stores under `folder`.
pub(crate) fn host(folder: &Path) -> Host {
    cached_host(
        1,
        FileStorage::new(folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
}

/// Loads `package` into `host` with every permission it asks for, and starts a node of it with
/// its default settings.
pub(crate) fn add(host: &mut Host, package: &str) -> NodeId {
    let wasm = wasm(package);
    let manifest = read_manifest(&wasm).unwrap();
    let id = host.load_plugin(&wasm, &manifest.permissions).unwrap();
    assert_eq!(id, manifest.id, "the id {package} loaded as");
    let settings = read_settings_schema(&wasm)
        .unwrap()
        .as_ref()
        .map_or_else(no_settings, defaults);
    host.add_node(&id, settings, YourDefaults::none()).unwrap()
}

/// The settings of a plugin that takes none: an empty map.
pub(crate) fn no_settings() -> Vec<u8> {
    Settings::new().encode().unwrap()
}

/// The settings of the form test panel (`achart-test-plugin-form`) with its swatch in the
/// accent, as its schema's default.
pub(crate) fn form_settings() -> Vec<u8> {
    form_swatch("{color.accent}")
}

/// The settings of the form test panel with its swatch in `swatch`.
pub(crate) fn form_swatch(swatch: &str) -> Vec<u8> {
    Settings::new().with("swatch", swatch).encode().unwrap()
}

fn defaults(schema: &SettingsSchema) -> Vec<u8> {
    schema.defaults().encode().unwrap()
}

/// Wakes `node` and steps at `now`, as an app does when a source has new data.
pub(crate) fn wake_and_step(host: &mut Host, node: NodeId, now: i64) {
    assert!(host.graph_mut().wake(node), "the node exists");
    host.step(Timestamp(now)).unwrap();
}

/// The `i64` column `name` of the dataset on `node`'s first output.
pub(crate) fn i64s(host: &Host, node: NodeId, name: &str) -> Vec<i64> {
    let ColumnValues::I64(values) = &output(host, node).column(name).unwrap().values else {
        panic!("{name} isn't an i64 column");
    };
    values.clone()
}

/// The `f64` column `name` of the dataset on `node`'s first output.
pub(crate) fn f64s(host: &Host, node: NodeId, name: &str) -> Vec<f64> {
    let ColumnValues::F64(values) = &output(host, node).column(name).unwrap().values else {
        panic!("{name} isn't an f64 column");
    };
    values.clone()
}

pub(crate) fn output(host: &Host, node: NodeId) -> &Dataset {
    host.graph().output(node.output(0)).unwrap()
}

#[test]
fn a_plugins_store_outlives_the_host() {
    let folder = empty_folder("host-restart");
    let mut first = host(&folder);
    let counter = add(&mut first, "achart-test-plugin-counter");
    // The count it read when it was built arrives as a result, which wakes the node.
    first.step(Timestamp(1)).unwrap();
    assert_eq!(i64s(&first, counter, "count"), [1], "the first count");
    wake_and_step(&mut first, counter, 2);
    wake_and_step(&mut first, counter, 3);
    assert_eq!(i64s(&first, counter, "count"), [3], "three updates");
    drop(first);

    let mut second = host(&folder);
    let counter = add(&mut second, "achart-test-plugin-counter");
    second.step(Timestamp(4)).unwrap();
    assert_eq!(
        i64s(&second, counter, "count"),
        [4],
        "the count went on from the stored 3"
    );
    assert!(
        folder.join("test.counter").join("store").is_file(),
        "the store is under the plugin's id"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_plugin_without_its_storage_grant_cant_reach_its_store() {
    let folder = empty_folder("host-no-grant");
    let mut host = host(&folder);
    let wasm = wasm("achart-test-plugin-counter");
    let id = host.load_plugin(&wasm, &[]).unwrap();
    let error = host
        .add_node(&id, no_settings(), YourDefaults::none())
        .unwrap_err();
    assert!(
        matches!(&error, DesktopError::Node(error) if error.message.contains("denied")
            || error.message.contains("permission")),
        "the counter's read was refused: {error}"
    );
    assert!(!folder.exists(), "nothing was stored");
}

#[test]
fn a_step_wakes_nodes_with_results_and_delivers_the_bus() {
    let folder = empty_folder("host-bus");
    let mut host = host(&folder);
    let visitor = wasm("achart-test-plugin-visitor");
    let visitor = host.load_plugin(&visitor, &[]).unwrap();
    assert_eq!(
        host.bus().unmet_needs().len(),
        1,
        "loading the visitor put its need on the host's bus"
    );
    add(&mut host, "achart-test-plugin-greeter");
    assert_eq!(host.bus().unmet_needs(), [], "the greeter meets the need");
    host.add_node(&visitor, no_settings(), YourDefaults::none())
        .unwrap();
    // The visitor's request reaches the greeter at the first delivery, the greeter answers in
    // the second step, and the visitor logs the answer in the third.
    for now in 0..3 {
        host.step(Timestamp(now)).unwrap();
    }
    let infos: Vec<String> = host
        .logs()
        .take()
        .into_iter()
        .filter(|line| line.level == LogLevel::Info)
        .map(|line| line.message)
        .collect();
    assert_eq!(infos, ["hello, visitor"], "the visitor's greeting");
}

#[test]
fn a_walk_feeds_the_sma_plugin() {
    let mut host = host(&empty_folder("host-walk"));
    let walk = add(&mut host, "achart-test-plugin-random-walk");
    let wasm = wasm("achart-plugin-sma");
    let sma_id = host.load_plugin(&wasm, &[]).unwrap();
    let schema = read_settings_schema(&wasm).unwrap().unwrap();
    let settings = schema.defaults().with("period", 3_i64).encode().unwrap();
    let sma = host
        .add_node(&sma_id, settings, YourDefaults::none())
        .unwrap();
    host.graph_mut()
        .connect(walk.output(0), sma.input(0))
        .unwrap();
    for now in 1..=5 {
        wake_and_step(&mut host, walk, now);
    }
    let closes = f64s(&host, walk, "close");
    let averages = f64s(&host, sma, "sma");
    assert_eq!(closes.len(), 5, "one bar a step");
    assert_eq!(averages.len(), 3, "an average from the third bar on");
    let last_three: f64 = closes[2..].iter().sum::<f64>() / 3.0;
    assert!(
        (averages[2] - last_three).abs() < 1e-9,
        "the last average {} is the mean of the last three closes {last_three}",
        averages[2]
    );
    assert_eq!(
        host.manifest(&sma_id).unwrap().id,
        "achart.sma",
        "its manifest"
    );
    assert!(
        host.manifest("test.none").is_none(),
        "no manifest for a plugin not loaded"
    );
    assert_eq!(host.take_journal().steps.len(), 5, "the steps journaled");
    assert!(host.take_journal().steps.is_empty(), "taken once");
}

#[test]
fn plugins_are_loaded_once_and_nodes_need_a_loaded_plugin() {
    let mut host = host(&empty_folder("host-refusals"));
    let wasm = wasm("achart-test-plugin-random-walk");
    host.load_plugin(&wasm, &[]).unwrap();
    let error = host.load_plugin(&wasm, &[]).unwrap_err();
    assert!(
        matches!(&error, DesktopError::AlreadyLoaded(id) if id == "test.random-walk"),
        "{error}"
    );
    let error = host
        .add_node("test.none", Vec::new(), YourDefaults::none())
        .unwrap_err();
    assert!(
        matches!(&error, DesktopError::UnknownPlugin(id) if id == "test.none"),
        "{error}"
    );

    let tool = wasm_tool();
    let error = host.load_plugin(&tool, &[]).unwrap_err();
    assert!(
        matches!(&error, DesktopError::NotANode(id) if id == "achart.trendline"),
        "{error}"
    );
    let error = host.load_plugin(b"not wasm", &[]).unwrap_err();
    assert!(matches!(error, DesktopError::Plugin(_)), "{error}");
}

#[test]
fn settings_that_dont_fit_the_schema_are_refused() {
    let mut host = host(&empty_folder("host-settings"));
    let wasm = wasm("achart-plugin-sma");
    let id = host.load_plugin(&wasm, &[]).unwrap();
    let schema = read_settings_schema(&wasm).unwrap().unwrap();
    let settings = schema.defaults().with("period", 0_i64).encode().unwrap();
    let error = host
        .add_node(&id, settings, YourDefaults::none())
        .unwrap_err();
    assert!(
        matches!(&error, DesktopError::Node(error) if error.message.contains("period")),
        "{error}"
    );
    assert!(host.graph().order().is_empty(), "no node was added");
}

#[test]
fn a_step_reports_the_nodes_that_failed() {
    let folder = empty_folder("host-failure");
    // A count of 3 bytes, where the counter stores 8, fails its first update.
    let mut storage = FileStorage::new(&folder, 1000);
    storage
        .set("test.counter", "count".into(), vec![1, 2, 3])
        .unwrap();
    let mut host = cached_host(
        1,
        storage,
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    );
    let counter = add(&mut host, "achart-test-plugin-counter");
    let error = host.step(Timestamp(1)).unwrap_err();
    assert!(
        matches!(&error, DesktopError::Step(errors) if errors.len() == 1
            && errors[0].to_string().contains("isn't 8 bytes")),
        "{error}"
    );
    assert!(host.graph().output(counter.output(0)).is_none(), "no count");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_removed_nodes_link_is_dropped_when_its_results_arrive() {
    let folder = empty_folder("host-removed");
    let mut host = host(&folder);
    let counter = add(&mut host, "achart-test-plugin-counter");
    assert!(host.graph_mut().remove(counter), "the counter is removed");
    host.step(Timestamp(1)).unwrap();
    assert!(
        format!("{host:?}").contains("nodes_with_links: []"),
        "the link went: {host:?}"
    );
    assert!(!folder.exists(), "the counter only read its store");
}

/// The trendline tool plugin, which has the tool role alone.
fn wasm_tool() -> Vec<u8> {
    wasm("achart-plugin-trendline")
}

#[test]
fn a_key_runs_a_plugins_command_on_its_nodes() {
    use achart_abi::bus::{Crosshair, CrosshairAt, TopicMessage};
    use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers};
    use achart_host::Commands;

    use crate::{KeyOverrides, Keymap};

    let folder = empty_folder("host-keys");
    let mut host = host(&folder);
    let marker = add(&mut host, "achart-test-plugin-marker");
    host.step(Timestamp(1)).unwrap();
    let crosshair = Crosshair {
        source: "window".into(),
        group: None,
        at: Some(CrosshairAt {
            time: Timestamp(5),
            price: Some(2.5),
        }),
    };
    host.bus()
        .publish(Crosshair::TOPIC, crosshair.encode().unwrap())
        .unwrap();
    let keymap = Keymap::new(
        &Commands::default(),
        &host.bus().commands(),
        &KeyOverrides::new(),
    );
    let control_m = KeyEvent {
        key: Key::Character("m".into()),
        unmodified: Key::Character("m".into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::CONTROL,
    };
    let command = keymap.press(&control_m, host.bus()).unwrap();
    assert_eq!(
        command.map(|command| command.command.as_str()),
        Some("mark")
    );
    for now in 2..6 {
        host.step(Timestamp(now)).unwrap();
    }
    assert_eq!(f64s(&host, marker, "price"), [2.5]);
}

#[test]
fn settings_schemas_list_the_plugins_that_declare_one() {
    let folder = empty_folder("host-schemas");
    let mut host = host(&folder);
    let _marker = add(&mut host, "achart-test-plugin-marker");
    let sma = wasm("achart-plugin-sma");
    let id = host.load_plugin(&sma, &[]).unwrap();
    let schemas: Vec<_> = host
        .settings_schemas()
        .map(|(plugin, schema)| (plugin.to_owned(), schema.clone()))
        .collect();
    assert_eq!(
        schemas,
        [(id, read_settings_schema(&sma).unwrap().unwrap())]
    );
}

#[test]
fn the_app_takes_the_commands_the_deliveries_took_to_no_node() {
    let mut host = host(&empty_folder("host-unreached"));
    host.bus()
        .install_commands("test.marker", COMMANDS.to_commands().unwrap());
    let refresh = Invocation {
        command: "refresh".into(),
        point: None,
        arguments: None,
    };
    let unreached = Unreached {
        plugin: "test.marker".into(),
        invocation: refresh.clone(),
        by: InvokedBy::App,
    };
    host.bus()
        .invoke("test.marker", &refresh, InvokedBy::App)
        .unwrap();
    host.step(Timestamp(0)).unwrap();
    host.bus()
        .invoke("test.marker", &refresh, InvokedBy::App)
        .unwrap();
    host.deliver();
    assert_eq!(
        host.take_unreached(),
        [unreached.clone(), unreached],
        "both deliveries', the marker having no node"
    );
    assert_eq!(host.take_unreached(), [], "each is taken once");
}

#[test]
fn nodes_take_their_plugins_settings_version() {
    let mut host = host(&empty_folder("host-settings-version"));
    let walk = add(&mut host, "achart-test-plugin-random-walk");
    let (_, description) = host
        .graph()
        .descriptions()
        .find(|(node, _)| *node == walk)
        .unwrap();
    assert_eq!(description.settings_version, 1, "the walk's schema is at 1");
    let kind = description.kind.clone();
    let versions = host.with_factory(|_, factory| {
        (
            factory.settings_version(&kind),
            factory.settings_version("not.loaded"),
        )
    });
    assert_eq!(
        versions,
        (Some(1), None),
        "the factory knows the loaded plugins'"
    );
    let at_3 = SettingsSchema {
        version: 3,
        ..SettingsSchema::default()
    };
    assert_eq!(
        super::settings_version(Some(&at_3)),
        3,
        "a schema's version"
    );
    assert_eq!(super::settings_version(None), 1, "without a schema");
}

#[test]
fn a_plugin_at_settings_version_3_builds_only_descriptions_at_3() {
    let mut host = host(&empty_folder("host-settings-version-3"));
    let wasm = wasm("achart-test-plugin-random-walk");
    let id = host.load_plugin(&wasm, &[]).unwrap();
    let schema = host.plugins.get_mut(&id).unwrap().schema.as_mut().unwrap();
    schema.version = 3;
    let settings = defaults(schema);
    let walk = host
        .add_node(&id, settings.clone(), YourDefaults::none())
        .unwrap();
    let (_, description) = host
        .graph()
        .descriptions()
        .find(|(node, _)| *node == walk)
        .unwrap();
    assert_eq!(description.settings_version, 3, "add_node's description");
    let at_1 = NodeDescription {
        kind: id.clone(),
        settings,
        settings_version: 1,
    };
    let (version, added) = host.with_factory(|graph, factory| {
        (
            factory.settings_version(&id),
            graph.add_described(at_1, factory),
        )
    });
    assert_eq!(version, Some(3), "the factory's");
    assert_eq!(
        added.unwrap_err().message,
        "the settings are at settings version 1, and test.random-walk is at version 3",
        "a description at another version is refused"
    );
}

#[test]
fn a_plugin_compiled_ahead_loads_from_the_module_cache() {
    let folder = empty_folder("module-cache");
    let cache = folder.join("modules");
    let key = [3; 32];
    let cached = || WasmtimeRuntime::with_cache(&cache, &key).unwrap();
    let installing = Host::with_runtime(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
        cached(),
    );
    let compiler = installing.module_compiler();
    let wasm = wasm("achart-test-plugin-random-walk");
    std::thread::spawn(move || compiler.compile_ahead(&wasm))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(
        installing.compile_count(),
        1,
        "the install compiled the plugin"
    );

    let mut launched = Host::with_runtime(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
        cached(),
    );
    let node = add(&mut launched, "achart-test-plugin-random-walk");
    assert_eq!(launched.compile_count(), 0, "the launch compiled nothing");
    wake_and_step(&mut launched, node, 1);
    assert_eq!(
        output(&launched, node).row_count(),
        1,
        "the cached plugin ran a step"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_host_without_a_module_cache_compiles_each_plugin() {
    let folder = empty_folder("no-module-cache");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let _node = add(&mut host, "achart-test-plugin-random-walk");
    assert_eq!(host.compile_count(), 1, "loading compiled");
    host.module_compiler()
        .compile_ahead(&wasm("achart-test-plugin-random-walk"))
        .unwrap();
    assert_eq!(host.compile_count(), 2, "compiling ahead compiled again");
    let _missing = fs::remove_dir_all(&folder);
}

#[test]
fn the_event_loop_hears_the_networks_wake() {
    let folder = empty_folder("network-wake");
    let host = host(&folder);
    let (rang, rings) = std::sync::mpsc::channel();
    host.network_wake().set(move || {
        let _gone = rang.send(());
    });
    host.network.borrow().wake().ring();
    assert!(
        rings.try_recv().is_ok(),
        "the wake the host hands out is the network's"
    );
}

#[test]
fn host_keeps_trust_mark_out_of_workspaces_and_plugin_surfaces() {
    let folder = empty_folder("host-trust-mark");
    let workspace = folder.join("workspace");
    let mut host = host(&folder);
    assert_eq!(host.trust_mark(), None, "unset by default");

    let mark = TrustMark::new("◆", Color::rgb(0x0d, 0x94, 0x88)).unwrap();
    host.set_trust_mark(Some(mark.clone()));
    assert_eq!(host.trust_mark(), Some(&mark), "stored on host");

    // Trust mark must never leak into workspace.json, logs, bus, or settings schemas.
    host.save_workspace(&workspace, &[]).unwrap();
    let saved = fs::read_to_string(workspace.join(crate::WORKSPACE_FILE)).unwrap();
    assert!(
        !saved.contains(mark.symbol()),
        "workspace.json never stores the trust mark symbol"
    );
    assert!(
        !saved.contains("0d9488"),
        "workspace.json never stores the trust mark colour"
    );
    assert!(
        host.logs().take().is_empty(),
        "setting the trust mark logs nothing"
    );
    assert!(
        host.settings_schemas().next().is_none(),
        "no settings schema exposes the trust mark"
    );
    assert!(
        !format!("{host:?}").contains(mark.symbol()),
        "Host Debug output doesn't leak the trust mark symbol"
    );

    // Reopening a workspace doesn't overwrite or clear the host's trust mark.
    let _opened = host.open_workspace(&workspace).unwrap();
    assert_eq!(
        host.trust_mark(),
        Some(&mark),
        "opening a workspace leaves the host's trust mark intact"
    );

    host.set_trust_mark(None);
    assert_eq!(host.trust_mark(), None, "cleared with None");
    fs::remove_dir_all(&folder).unwrap();
}
