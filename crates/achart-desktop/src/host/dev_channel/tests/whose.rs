//! Whose an id is (ADR 0074). Once the app has begun to load one, it is the app's for the rest of
//! the run. A tool may use any other, until the app takes it over.

use std::path::{Path, PathBuf};

use achart_abi::manifest::{self, StaticManifest};
use achart_abi::settings_schema::{
    self, StaticField, StaticGroup, StaticSettingsSchema, encode_static, static_len,
};
use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{Connection, NodeId, Owner, Timestamp, WindowId};
use achart_dev_channel::{ErrorKind, Json};
use achart_host::manifest::Permission;
use achart_host::{read_settings_schema, with_section};

use super::plugins::{LOGGER, built, close, finish, load, logging_node, state_of, trader};
use super::{add_logger, args, ask, get, items, number, opened, text};
use crate::host::Host;
use crate::host::feeds::FeedUnfit;
use crate::host::tests::test_broker::add_viewer;
use crate::host::tests::{add, host, i64s, no_settings, wasm};
use crate::host::whose::LoadedBy;
use crate::install::fixtures::{PLAIN, encoded};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{Approval, Decision, DesktopError, DevChannel, YourDefaults};

const ACCOUNT: &str = "test.account";
const COUNTER: &str = "test.counter";
const SHELL: &str = "test.shell";
const TRADER: &str = "test.trader";

/// The argument `{"plugin": id}`.
fn plugin(id: &str) -> Json {
    args(&format!(r#"{{"plugin":{id:?}}}"#))
}

/// Links the module at `path` as the user approves it, and waits until it runs as `id`.
fn link(host: &mut Host, path: &Path, id: &str) {
    load(host, path).unwrap();
    if let Some(prompt) = host.take_dev_prompt() {
        host.answer_dev_prompt(&prompt, &Decision::Approved(prompt.approval()));
    }
    finish(host, id);
    assert_eq!(state_of(host, id), Json::Str("loaded".into()));
}

/// Opens the channel again on the host of an earlier one.
fn reopen(host: &mut Host, folder: &Path) -> DevChannel {
    super::open_in(host, folder)
}

/// The kind of refusal of `plugins.load` for the module at `path`.
fn refused(host: &mut Host, path: &Path) -> ErrorKind {
    let error = load(host, path).unwrap_err();
    assert!(error.message.contains("another id"), "{error}");
    error.kind
}

#[test]
fn an_id_of_the_apps_stays_the_apps_when_it_isnt_loaded() {
    let (mut host, _channel) = opened("dw-unloaded");
    let path = built("dw-unloaded", "achart-test-plugin-logger");
    let module = trader("achart-test-plugin-logger");
    std::fs::write(&path, &module).unwrap();
    host.load_plugin(&module, &[]).unwrap();
    let node = logging_node(&mut host, TRADER);
    host.unload_plugin(TRADER).unwrap();
    assert!(host.graph().description(node).is_none());

    assert_eq!(refused(&mut host, &path), ErrorKind::Refused);
    let page = ask(&mut host, "logs.read", None).unwrap();
    assert!(number(get(&page, "next")) > 0, "it logged");
    assert!(items(get(&page, "lines")).is_empty(), "{page:?}");
    for op in ["plugins.reload", "plugins.unload", "logs.read"] {
        let error = ask(&mut host, op, Some(plugin(TRADER))).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotFound, "{op}: {error}");
    }
}

/// Unloads the plugin `id`, which the app loaded.
fn unload_the_apps(host: &mut Host, id: &str) {
    assert_eq!(host.loaded_by(id), Some(LoadedBy::App), "{id}");
    host.unload_plugin(id).unwrap();
}

#[test]
fn every_way_the_app_loads_a_plugin_makes_the_id_the_apps() {
    type Load = fn(&mut Host);
    let ways: [(&str, &str, Load); 4] = [
        ("achart-test-plugin-logger", "loaded", |host| {
            let id = host.load_plugin(&wasm("achart-test-plugin-logger"), &[]);
            host.unload_plugin(&id.unwrap()).unwrap();
        }),
        ("achart-test-plugin-logger", "begun", |host| {
            let id = host.begin_load(wasm("achart-test-plugin-logger"), Vec::new());
            assert!(host.cancel_load(&id.unwrap()));
        }),
        ("achart-test-plugin-histogram", "a series", |host| {
            let id = host.load_series_plugin(&wasm("achart-test-plugin-histogram"));
            unload_the_apps(host, &id.unwrap());
        }),
        ("achart-plugin-trendline", "a drawing tool", |host| {
            let id = host.load_tool_plugin(&wasm("achart-plugin-trendline"));
            unload_the_apps(host, &id.unwrap());
        }),
    ];
    for (package, way, load_and_unload) in ways {
        let (mut host, _channel) = opened("dw-ways");
        let path = built("dw-ways", package);
        load_and_unload(&mut host);
        assert_eq!(refused(&mut host, &path), ErrorKind::Refused, "{way}");
    }
}

#[test]
fn the_app_can_take_an_id_over_from_a_tool() {
    let (mut host, _channel) = opened("dw-taken");
    let path = built("dw-taken", "achart-test-plugin-logger");
    link(&mut host, &path, LOGGER);
    let module = wasm("achart-test-plugin-logger");
    let taken = host.load_plugin(&module, &[]);
    assert!(matches!(taken, Err(DesktopError::AlreadyLoaded(_))));
    host.unload_plugin(LOGGER).unwrap();
    host.load_plugin(&module, &[]).unwrap();
    assert_eq!(refused(&mut host, &path), ErrorKind::Refused);
    let list = ask(&mut host, "plugins.list", None).unwrap();
    let [entry] = items(get(&list, "plugins")) else {
        panic!("{list:?}");
    };
    assert_eq!(get(entry, "linked"), &Json::Bool(false));
    assert_eq!(get(entry, "path"), &Json::Null);
    host.unload_plugin(LOGGER).unwrap();
    let list = ask(&mut host, "plugins.list", None).unwrap();
    assert!(items(get(&list, "plugins")).is_empty(), "{list:?}");
}

#[test]
fn the_apps_calls_dont_reach_a_tools_plugin() {
    let (mut host, _channel) = opened("dw-calls");
    let path = built("dw-calls", "achart-test-plugin-logger");
    link(&mut host, &path, LOGGER);
    let module = wasm("achart-test-plugin-logger");
    let refused = |result: Result<(), DesktopError>| {
        let Err(DesktopError::DeveloperTools(id)) = &result else {
            panic!("{result:?}");
        };
        assert_eq!(id, LOGGER);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("developer tool"), "{error}");
    };
    let approval = Approval::default();
    refused(host.begin_reload(LOGGER, module, &approval));
    refused(host.watch_plugin_file(LOGGER, path, approval));
    refused(host.set_approval(LOGGER, &[Permission::Storage]).map(drop));
    assert!(!host.is_compiling(LOGGER) && !host.is_watched(LOGGER));
}

/// The free text of `node`'s settings as `graph.nodes` shows it.
fn url(host: &mut Host, node: NodeId) -> Json {
    let graph = ask(host, "graph.nodes", None).unwrap();
    let mut nodes = items(get(&graph, "nodes")).iter();
    let shown = nodes.find(|entry| number(get(entry, "id")) == super::index(node));
    get(get(shown.unwrap(), "settings"), "url").clone()
}

/// Whether a tool may record `node`.
fn may_record(host: &mut Host, node: NodeId) -> bool {
    let named = || Some(args(&format!(r#"{{"node":{}}}"#, node.index())));
    let started = ask(host, "record.start", named());
    if started.is_ok() {
        ask(host, "record.stop", named()).unwrap();
    }
    started.is_ok()
}

/// A saved workspace with one logger node whose URL is private, made by the app in another run.
fn workspace_with_a_logger(name: &str) -> (PathBuf, NodeId) {
    let folder = empty_folder(&format!("{name}-workspace"));
    let mut before = host(&empty_folder(&format!("{name}-before")));
    let id = before.load_plugin(&wasm("achart-test-plugin-logger"), &[]);
    let node = add_logger(&mut before, &id.unwrap());
    before.save_workspace(&folder, &[]).unwrap();
    (folder, node)
}

#[test]
fn a_node_from_before_the_tools_plugin_keeps_its_texts_private() {
    let (workspace, old) = workspace_with_a_logger("dw-old");
    let hidden = args(r#"{"length":7}"#);
    let shown = Json::Str("private".into());
    let (mut host, _channel) = opened("dw-old");
    let path = built("dw-old", "achart-test-plugin-logger");
    host.open_workspace(&workspace).unwrap();
    link(&mut host, &path, LOGGER);
    let new = add_logger(&mut host, LOGGER);
    host.step(Timestamp(1)).unwrap();
    assert_eq!(
        (url(&mut host, old), url(&mut host, new)),
        (hidden.clone(), shown.clone())
    );
    assert_eq!(
        (may_record(&mut host, old), may_record(&mut host, new)),
        (false, true)
    );

    // A new build and another load change nothing about whose a node is.
    ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap();
    finish(&mut host, LOGGER);
    ask(&mut host, "plugins.unload", Some(plugin(LOGGER))).unwrap();
    link(&mut host, &path, LOGGER);
    assert_eq!(
        (url(&mut host, old), url(&mut host, new)),
        (hidden.clone(), shown.clone())
    );

    // Neither does another workspace: what was in it is from before.
    host.open_workspace(&workspace).unwrap();
    let new = add_logger(&mut host, LOGGER);
    assert_eq!((url(&mut host, old), url(&mut host, new)), (hidden, shown));
}

/// A settings schema for the logger at the version `V`, which its module lacks.
fn schema_at<const V: u32>() -> Vec<u8> {
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::text("url", "URL", ""),
            StaticField::f64("start", "Start", 100.0, 0.0..=1000.0, 1.0),
            StaticField::f64("volatility", "Volatility", 0.1, 0.0..=1.0, 0.1),
        ],
    )]);
    match V {
        1 => encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA)
            .unwrap()
            .to_vec(),
        _ => encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA.with_version(2))
            .unwrap()
            .to_vec(),
    }
}

/// The logger with its settings schema at the version `V`.
fn logger_at<const V: u32>() -> Vec<u8> {
    let module = wasm("achart-test-plugin-logger");
    with_section(&module, settings_schema::SECTION, &schema_at::<V>()).unwrap()
}

#[test]
fn a_copy_of_a_private_node_is_private_and_one_of_a_fresh_node_isnt() {
    let (workspace, old) = workspace_at_version_1("dw-copy");
    let (mut host, _channel) = opened("dw-copy");
    host.open_workspace(&workspace).unwrap();
    let path = built("dw-copy", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<1>()).unwrap();
    link(&mut host, &path, LOGGER);
    assert!(host.graph_mut().add_window(WindowId(1)));
    let new = add_logger(&mut host, LOGGER);
    for (node, is_private) in [(old, true), (new, false)] {
        let copy = host.copy_node(node, Owner::Window(WindowId(1))).unwrap();
        let shown = url(&mut host, copy);
        assert_eq!(shown == args(r#"{"length":7}"#), is_private, "{shown:?}");
        host.step(Timestamp(i64::try_from(copy.index()).unwrap()))
            .unwrap();
        assert_eq!(may_record(&mut host, copy), !is_private);
    }
}

#[test]
fn a_node_that_comes_back_by_an_undo_is_what_it_was() {
    let (workspace, old) = workspace_with_a_logger("dw-undo");
    let (mut host, _channel) = opened("dw-undo");
    let path = built("dw-undo", "achart-test-plugin-logger");
    host.open_workspace(&workspace).unwrap();
    link(&mut host, &path, LOGGER);
    let new = add_logger(&mut host, LOGGER);
    let before = (url(&mut host, old), url(&mut host, new));
    for node in [old, new] {
        assert!(host.graph_mut().remove(node));
        assert!(host.undo().unwrap().is_step(), "the removal is undone");
    }
    assert_eq!((url(&mut host, old), url(&mut host, new)), before);
    assert_ne!(before.0, before.1);
}

#[test]
fn a_node_is_private_again_once_the_app_has_the_id() {
    let (mut host, _channel) = opened("dw-claimed");
    let path = built("dw-claimed", "achart-test-plugin-logger");
    link(&mut host, &path, LOGGER);
    let node = add_logger(&mut host, LOGGER);
    assert_eq!(url(&mut host, node), Json::Str("private".into()));
    host.unload_plugin_keeping(LOGGER).unwrap();
    host.load_plugin(&wasm("achart-test-plugin-logger"), &[])
        .unwrap();
    assert_eq!(url(&mut host, node), args(r#"{"length":7}"#));
}

/// One of the app's ways to load a plugin.
type Load = fn(&mut Host, &[u8]) -> Result<(), DesktopError>;

#[test]
fn a_load_that_fails_makes_the_id_the_apps_too() {
    use crate::host::loading::tests::broken_code;
    let (mut host, _channel) = opened("dw-broken");
    let loads: [(&str, Load); 3] = [
        ("achart-test-plugin-logger", |host, wasm| {
            host.load_plugin(wasm, &[]).map(drop)
        }),
        ("achart-test-plugin-histogram", |host, wasm| {
            host.load_series_plugin(wasm).map(drop)
        }),
        ("achart-plugin-trendline", |host, wasm| {
            host.load_tool_plugin(wasm).map(drop)
        }),
    ];
    for (package, load_broken) in loads {
        load_broken(&mut host, &broken_code(&wasm(package))).unwrap_err();
        let path = built("dw-broken", package);
        assert_eq!(refused(&mut host, &path), ErrorKind::Refused, "{package}");
    }
}

/// A workspace that the app saved in an earlier run with its version 1 of the logger, and the node.
fn workspace_at_version_1(name: &str) -> (PathBuf, NodeId) {
    let workspace = empty_folder(&format!("{name}-workspace"));
    let mut before = host(&empty_folder(&format!("{name}-before")));
    before.load_plugin(&logger_at::<1>(), &[]).unwrap();
    let node = add_logger(&mut before, LOGGER);
    before.save_workspace(&workspace, &[]).unwrap();
    (workspace, node)
}

/// Has the channel load the file at `path` with `upgrade_nodes`, and returns the answer.
fn upgrade(host: &mut Host, path: &Path) -> Json {
    let path = path.display().to_string();
    let request = format!(r#"{{"path":{path:?},"upgrade_nodes":true}}"#);
    ask(host, "plugins.load", Some(args(&request))).unwrap()
}

/// The nodes that nothing could build, with the settings versions they are at.
fn unbuilt_versions(host: &Host) -> Vec<(NodeId, u32)> {
    let kept = host.unbuilt_nodes().iter().map(|kept| &kept.node);
    kept.map(|node| (node.id, node.description.settings_version))
        .collect()
}

#[test]
fn a_tools_newer_version_leaves_the_users_nodes_as_they_are() {
    let (workspace, node) = workspace_at_version_1("dw-stay");
    let (mut host, channel) = opened("dw-stay");
    let path = built("dw-stay", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<2>()).unwrap();
    host.open_workspace(&workspace).unwrap();
    let answer = load(&mut host, &path).unwrap();
    assert_eq!(number(get(&answer, "unbuilt_nodes")), 1);
    finish(&mut host, LOGGER);
    let [kept] = host.unbuilt_nodes() else {
        panic!("{:?}", host.unbuilt_nodes());
    };
    assert_eq!(
        (kept.node.id, kept.node.description.settings_version),
        (node, 1)
    );
    assert!(kept.error.message.contains("version"), "{}", kept.error);
    assert!(host.take_load_upgrades().is_empty());
    let new = add_logger(&mut host, LOGGER);
    assert!(host.node_link(new).is_some(), "the plugin runs new nodes");
    assert!(host.graph_mut().remove(new));

    // The user's own plugin starts on the node later, as if nothing had been.
    close(&mut host, channel);
    host.save_workspace(&workspace, &[]).unwrap();
    let mut after = super::host(&empty_folder("dw-stay-after"));
    after.load_plugin(&logger_at::<1>(), &[]).unwrap();
    after.open_workspace(&workspace).unwrap();
    let description = after.graph().description(node).unwrap();
    assert_eq!(description.settings_version, 1);
    let settings = Settings::decode(&description.settings).unwrap();
    assert_eq!(settings.str("url"), Ok("private"));
    assert!(after.node_link(node).is_some());
}

#[test]
fn a_load_counts_only_the_plugins_own_nodes_from_before_the_build() {
    let workspace = empty_folder("dw-counts-workspace");
    let mut before = host(&empty_folder("dw-counts-before"));
    before.load_plugin(&logger_at::<1>(), &[]).unwrap();
    add_logger(&mut before, LOGGER);
    add(&mut before, "achart-test-plugin-random-walk");
    before.save_workspace(&workspace, &[]).unwrap();

    let builds = [
        ("dw-same", logger_at::<1>(), 0),
        ("dw-newer", logger_at::<2>(), 1),
    ];
    for (name, build, stay) in builds {
        let (mut host, _channel) = opened(name);
        let path = built(name, "achart-test-plugin-logger");
        std::fs::write(&path, build).unwrap();
        host.open_workspace(&workspace).unwrap();
        assert_eq!(host.unbuilt_nodes().len(), 2);
        let answer = load(&mut host, &path).unwrap();
        assert_eq!(number(get(&answer, "unbuilt_nodes")), stay, "{name}");
    }
}

#[test]
fn a_developer_can_ask_for_the_upgrade() {
    let (workspace, node) = workspace_at_version_1("dw-ask");
    let (mut host, _channel) = opened("dw-ask");
    let path = built("dw-ask", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<2>()).unwrap();
    host.open_workspace(&workspace).unwrap();
    let answer = upgrade(&mut host, &path);
    assert_eq!(number(get(&answer, "unbuilt_nodes")), 0);
    finish(&mut host, LOGGER);
    let description = host.graph().description(node).unwrap();
    assert_eq!(description.settings_version, 2);
    let request = args(r#"{"path":"/x.wasm","upgrade_nodes":1}"#);
    let error = ask(&mut host, "plugins.load", Some(request)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadRequest, "{error}");
}

#[test]
fn a_workspace_opened_while_a_tools_newer_version_runs_stays_as_it_is() {
    let (workspace, node) = workspace_at_version_1("dw-open-old");
    let (mut host, _channel) = opened("dw-open-old");
    let path = built("dw-open-old", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<2>()).unwrap();
    link(&mut host, &path, LOGGER);
    let opened = host.open_workspace(&workspace).unwrap();
    assert!(opened.migrated_layers.is_empty() && opened.rewritten_nodes.is_empty());
    assert_eq!(unbuilt_versions(&host), [(node, 1)]);
    // To upgrade it, the developer loads the build again and says so.
    ask(&mut host, "plugins.unload", Some(plugin(LOGGER))).unwrap();
    assert_eq!(unbuilt_versions(&host), [(node, 1)]);
    upgrade(&mut host, &path);
    finish(&mut host, LOGGER);
    assert_eq!(unbuilt_versions(&host), []);
    let description = host.graph().description(node).unwrap();
    assert_eq!(description.settings_version, 2);
}

#[test]
fn the_undo_history_outlives_a_tools_newer_version() {
    let workspace = empty_folder("dw-past-workspace");
    let mut before = host(&empty_folder("dw-past-before"));
    before.load_plugin(&logger_at::<1>(), &[]).unwrap();
    let node = add_logger(&mut before, LOGGER);
    assert!(before.graph_mut().remove(node));
    before.save_workspace(&workspace, &[]).unwrap();
    let (mut host, _channel) = opened("dw-past");
    let path = built("dw-past", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<2>()).unwrap();
    link(&mut host, &path, LOGGER);
    let opened = host.open_workspace(&workspace).unwrap();
    assert_eq!(opened.history_dropped, None);
    assert!(host.undo().unwrap().is_step());
    assert_eq!(unbuilt_versions(&host), [(node, 1)]);
}

/// The code of the plugin `package` as a build of the plugin that `manifest` describes, with the
/// logger's settings schema at the version `V`.
fn build_of<const V: u32>(package: &str, manifest: &[u8]) -> Vec<u8> {
    let schema = schema_at::<V>();
    let module = with_section(&wasm(package), manifest::SECTION, manifest).unwrap();
    with_section(&module, settings_schema::SECTION, &schema).unwrap()
}

const LOGGERS: StaticManifest = StaticManifest {
    id: LOGGER,
    ..PLAIN
};

/// Adds an SMA of the app's that reads `source`.
fn add_sma(host: &mut Host, source: NodeId) -> NodeId {
    let id = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let settings = Settings::new().with("column", "close").with("period", 2);
    let settings = settings.encode().unwrap();
    let sma = host.add_node(&id, settings, YourDefaults::none()).unwrap();
    let (from, to) = (source.output(0), sma.input(0));
    host.graph_mut().connect(from, to).unwrap();
    sma
}

#[test]
fn a_node_that_a_tools_build_cant_run_stays_in_the_workspace() {
    // One has other ports than the logger, and one refuses its settings.
    for package in ["achart-test-plugin-counter-next", "achart-plugin-sma"] {
        let workspace = empty_folder("dw-ports-workspace");
        let mut before = host(&empty_folder("dw-ports-before"));
        before.load_plugin(&logger_at::<1>(), &[]).unwrap();
        let node = add_logger(&mut before, LOGGER);
        let sma = add_sma(&mut before, node);
        before.save_workspace(&workspace, &[]).unwrap();

        let (mut host, channel) = opened("dw-ports");
        host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
        host.open_workspace(&workspace).unwrap();
        let path = built("dw-ports", "achart-test-plugin-logger");
        std::fs::write(&path, logger_at::<1>()).unwrap();
        link(&mut host, &path, LOGGER);
        assert_eq!(unbuilt_versions(&host), []);
        let unbuilt = |host: &mut Host| {
            let answer = ask(host, "plugins.list", None).unwrap();
            let mut plugins = items(get(&answer, "plugins")).iter();
            let entry = plugins.find(|entry| text(get(entry, "id")) == LOGGER);
            number(get(entry.unwrap(), "unbuilt_nodes"))
        };
        assert_eq!(unbuilt(&mut host), 0);

        std::fs::write(&path, build_of::<1>(package, &encoded!(LOGGERS))).unwrap();
        ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap();
        finish(&mut host, LOGGER);
        assert_eq!(unbuilt_versions(&host), [(node, 1)], "{package}");
        assert_eq!(unbuilt(&mut host), 1);
        assert_eq!(host.unconnected().len(), 1, "the wire to the average");
        // The history goes on without the node, and it is still there after both.
        while host.undo().unwrap().is_step() {}
        while host.redo().unwrap().is_step() {}
        assert_eq!(unbuilt_versions(&host), [(node, 1)], "{package}");

        close(&mut host, channel);
        host.save_workspace(&workspace, &[]).unwrap();
        let mut after = super::host(&empty_folder("dw-ports-after"));
        for module in [logger_at::<1>(), wasm("achart-plugin-sma")] {
            after.load_plugin(&module, &[]).unwrap();
        }
        after.open_workspace(&workspace).unwrap();
        assert_eq!(after.unbuilt_nodes(), []);
        let settings = &after.graph().description(node).unwrap().settings;
        let settings = Settings::decode(settings).unwrap();
        assert_eq!(settings.str("url"), Ok("private"));
        let [wire] = after.graph().connections(node)[..] else {
            panic!("{:?}", after.graph().connections(node));
        };
        assert_eq!(wire.to, sma.input(0));
    }
}

#[test]
fn an_upgrade_of_the_apps_keeps_the_history_of_a_tools_plugin() {
    const OTHER: StaticManifest = StaticManifest {
        id: "test.other",
        ..PLAIN
    };
    fn other<const V: u32>() -> Vec<u8> {
        build_of::<V>("achart-test-plugin-logger", &encoded!(OTHER))
    }
    let workspace = empty_folder("dw-both-workspace");
    let mut before = host(&empty_folder("dw-both-before"));
    before.load_plugin(&logger_at::<1>(), &[]).unwrap();
    before.load_plugin(&other::<1>(), &[]).unwrap();
    let apps = add_logger(&mut before, OTHER.id);
    let node = add_logger(&mut before, LOGGER);
    assert!(before.graph_mut().remove(node));
    before.save_workspace(&workspace, &[]).unwrap();

    // The history outlives only an opening that leaves no node unbuilt.
    let (mut host, _channel) = opened("dw-both");
    host.load_plugin(&other::<1>(), &[]).unwrap();
    host.open_workspace(&workspace).unwrap();
    let path = built("dw-both", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<2>()).unwrap();
    link(&mut host, &path, LOGGER);
    host.begin_reload(OTHER.id, other::<2>(), &Approval::default())
        .unwrap();
    finish(&mut host, OTHER.id);
    let description = host.graph().description(apps).unwrap();
    assert_eq!(description.settings_version, 2);
    assert!(host.undo().unwrap().is_step());
    assert_eq!(unbuilt_versions(&host), [(node, 1)]);
}

#[test]
fn a_reload_to_a_newer_version_is_refused_while_the_workspace_has_older_nodes() {
    let (workspace, node) = workspace_at_version_1("dw-reload");
    let (mut host, _channel) = opened("dw-reload");
    let path = built("dw-reload", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<1>()).unwrap();
    host.open_workspace(&workspace).unwrap();
    link(&mut host, &path, LOGGER);
    // The user's other nodes aren't counted. There are two, so their number is another one.
    for _ in 0..2 {
        add_viewer(host.graph_mut(), &[node.output(0)]);
    }
    std::fs::write(&path, logger_at::<2>()).unwrap();
    let error = ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused);
    for part in ["with 1 nodes", "for good", "upgrade_nodes: true"] {
        assert!(error.message.contains(part), "{part}: {error}");
    }
    assert!(!host.is_compiling(LOGGER));
    let version = |host: &Host| host.graph().description(node).unwrap().settings_version;
    assert_eq!(version(&host), 1);
    let request = args(&format!(r#"{{"plugin":{LOGGER:?},"upgrade_nodes":true}}"#));
    ask(&mut host, "plugins.reload", Some(request)).unwrap();
    finish(&mut host, LOGGER);
    assert_eq!(version(&host), 2);
}

#[test]
fn nodes_added_in_this_run_are_upgraded_without_asking() {
    let (workspace, _) = workspace_at_version_1("dw-fresh");
    let (mut host, _channel) = opened("dw-fresh");
    let path = built("dw-fresh", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<1>()).unwrap();
    link(&mut host, &path, LOGGER);
    let node = add_logger(&mut host, LOGGER);
    std::fs::write(&path, logger_at::<2>()).unwrap();
    // A workspace that opens while the build compiles has older nodes.
    ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap();
    host.open_workspace(&workspace).unwrap();
    finish(&mut host, LOGGER);
    let versions = |host: &Host| -> Vec<u32> {
        let nodes = host.graph().descriptions();
        nodes.map(|(_, node)| node.settings_version).collect()
    };
    assert_eq!(versions(&host), [1], "the old build runs on");

    let (mut host, _channel) = opened("dw-fresh-2");
    std::fs::write(&path, logger_at::<1>()).unwrap();
    link(&mut host, &path, LOGGER);
    assert_eq!(add_logger(&mut host, LOGGER), node);
    std::fs::write(&path, logger_at::<2>()).unwrap();
    ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap();
    finish(&mut host, LOGGER);
    assert_eq!(versions(&host), [2]);
}

#[test]
fn a_node_without_free_text_can_be_recorded_whenever_it_was_added() {
    let workspace = empty_folder("dw-plain-workspace");
    let mut before = host(&empty_folder("dw-plain-before"));
    let wasm = wasm("achart-test-plugin-logger");
    before.load_plugin(&wasm, &[]).unwrap();
    let old = logging_node(&mut before, LOGGER);
    before.save_workspace(&workspace, &[]).unwrap();
    let (mut host, _channel) = opened("dw-plain");
    let path = built("dw-plain", "achart-test-plugin-logger");
    host.open_workspace(&workspace).unwrap();
    link(&mut host, &path, LOGGER);
    host.step(Timestamp(11)).unwrap();
    assert!(may_record(&mut host, old));
}

#[test]
fn a_developers_nodes_survive_unloading_closing_and_a_new_session() {
    let (mut host, channel) = opened("dw-keeps");
    let folder = channel.folder().to_owned();
    let path = built("dw-keeps", "achart-test-plugin-logger");
    link(&mut host, &path, LOGGER);
    let node = logging_node(&mut host, LOGGER);
    let last_edit = host.graph().undo_label().map(str::to_owned);
    let kept = |host: &Host| {
        let unbuilt = host.unbuilt_nodes().iter();
        let nodes: Vec<NodeId> = unbuilt.map(|kept| kept.node.id).collect();
        assert_eq!(host.graph().undo_label().map(str::to_owned), last_edit);
        assert!(
            host.removed_plugins().is_empty(),
            "the user removed nothing"
        );
        nodes
    };
    ask(&mut host, "plugins.unload", Some(plugin(LOGGER))).unwrap();
    assert_eq!(kept(&host), [node]);
    link(&mut host, &path, LOGGER);
    assert!(kept(&host).is_empty(), "it runs again");
    close(&mut host, channel);
    assert_eq!(kept(&host), [node]);

    let workspace = empty_folder("dw-keeps-workspace");
    host.save_workspace(&workspace, &[]).unwrap();
    let _channel = reopen(&mut host, &folder);
    host.open_workspace(&workspace).unwrap();
    link(&mut host, &path, LOGGER);
    assert!(host.node_link(node).is_some(), "in the workspace again");
}

#[test]
fn closing_ends_a_load_that_compiles_and_a_reload() {
    let (mut host, channel) = opened("dw-compiles");
    let folder = channel.folder().to_owned();
    let path = built("dw-compiles", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    host.begin_load(wasm("achart-test-plugin-counter"), Vec::new())
        .unwrap();
    close(&mut host, channel);
    assert!(!host.is_compiling(LOGGER));
    assert!(host.is_compiling(COUNTER), "the app's own goes on");

    let channel = reopen(&mut host, &folder);
    link(&mut host, &path, LOGGER);
    ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap();
    assert!(host.is_compiling(LOGGER));
    close(&mut host, channel);
    assert!(!host.is_compiling(LOGGER) && host.manifest(LOGGER).is_none());
}

#[test]
fn closing_unloads_plugins_that_need_each_other() {
    let (mut host, channel) = opened("dw-chain");
    // By their ids the greeter comes before the visitor, which needs it.
    for (package, id) in [
        ("achart-test-plugin-greeter", "test.greeter"),
        ("achart-test-plugin-visitor", "test.visitor"),
    ] {
        let path = built("dw-chain", package);
        link(&mut host, &path, id);
    }
    close(&mut host, channel);
    for id in ["test.greeter", "test.visitor"] {
        assert!(host.manifest(id).is_none(), "{id}");
    }
}

#[test]
fn a_plugin_that_cant_go_as_the_channel_closes_goes_later() {
    let (mut host, channel) = opened("dw-later");
    let shell = built("dw-later", "achart-test-plugin-shell");
    let logger = built("dw-later-2", "achart-test-plugin-logger");
    link(&mut host, &shell, SHELL);
    link(&mut host, &logger, LOGGER);
    let theme = achart_draw::theme::Theme::default();
    host.start_shell(SHELL, None, &theme, None).unwrap();
    host.previewing = true;
    close(&mut host, channel);
    host.step(Timestamp(1)).unwrap();
    assert!(host.manifest(LOGGER).is_some(), "the palette previews");
    host.previewing = false;
    host.step(Timestamp(2)).unwrap();
    assert!(host.manifest(LOGGER).is_none());
    assert!(host.manifest(SHELL).is_some(), "it is the shell");
    host.stop_shell();
    host.step(Timestamp(3)).unwrap();
    assert!(host.manifest(SHELL).is_none());
}

#[test]
fn a_plugin_that_the_apps_needs_or_a_repair_holds_goes_later() {
    let (mut host, channel) = opened("dw-needed");
    let greeter = built("dw-needed", "achart-test-plugin-greeter");
    link(&mut host, &greeter, "test.greeter");
    let visitor = wasm("achart-test-plugin-visitor");
    let asked = achart_host::read_manifest(&visitor).unwrap().permissions;
    host.load_plugin(&visitor, &asked).unwrap();
    close(&mut host, channel);
    host.step(Timestamp(1)).unwrap();
    let runs = |host: &Host| host.manifest("test.greeter").is_some();
    assert!(runs(&host), "the visitor needs it");
    host.unload_plugin("test.visitor").unwrap();
    // A repair begins on a workspace that was just opened.
    let workspace = empty_folder("dw-needed-workspace");
    host.save_workspace(&workspace, &[]).unwrap();
    host.open_workspace(&workspace).unwrap();
    host.graph_mut().begin_repair().unwrap();
    host.step(Timestamp(2)).unwrap();
    assert!(runs(&host), "a repair is open");
    let _repaired = host.graph_mut().end_repair();
    host.step(Timestamp(3)).unwrap();
    assert!(!runs(&host));
}

#[test]
fn a_step_leaves_the_plugins_of_an_open_channel() {
    let (mut host, channel) = opened("dw-open");
    let folder = channel.folder().to_owned();
    let shell = built("dw-open", "achart-test-plugin-shell");
    link(&mut host, &shell, SHELL);
    host.step(Timestamp(1)).unwrap();
    assert!(host.manifest(SHELL).is_some());
    let theme = achart_draw::theme::Theme::default();
    host.start_shell(SHELL, None, &theme, None).unwrap();
    close(&mut host, channel);
    // The next channel has it still, and may replace it.
    let _channel = reopen(&mut host, &folder);
    host.stop_shell();
    host.step(Timestamp(2)).unwrap();
    let list = ask(&mut host, "plugins.list", None).unwrap();
    let entry = &items(get(&list, "plugins"))[0];
    assert_eq!(get(entry, "linked"), &Json::Bool(true));
    load(&mut host, &shell).unwrap();
    finish(&mut host, SHELL);
}

#[test]
fn a_prompt_is_answered_once_and_for_its_own_file() {
    let (mut host, channel) = opened("dw-ticket");
    let folder = channel.folder().to_owned();
    let path = built("dw-ticket", "achart-test-plugin-marker");
    load(&mut host, &path).unwrap();
    let old = host.take_dev_prompt().unwrap();
    let yes = Decision::Approved(old.approval());
    close(&mut host, channel);
    host.answer_dev_prompt(&old, &yes);
    let _channel = reopen(&mut host, &folder);
    load(&mut host, &path).unwrap();
    let new = host.take_dev_prompt().unwrap();
    host.answer_dev_prompt(&old, &yes);
    let waits = Json::Str("waiting-for-user".into());
    assert_eq!(state_of(&mut host, "test.marker"), waits);
    host.answer_dev_prompt(&new, &Decision::Refused);
    host.answer_dev_prompt(&new, &yes);
    let state = state_of(&mut host, "test.marker");
    assert!(text(get(&state, "failed")).contains("refused"), "{state:?}");

    // One that no tool opened answers nothing either.
    load(&mut host, &path).unwrap();
    let file = crate::PluginFile::read(&path).unwrap();
    let own = crate::PermissionPrompt::install(&file, crate::Replaces::Nothing, None);
    host.answer_dev_prompt(&own, &yes);
    assert_eq!(state_of(&mut host, "test.marker"), waits);
}

/// Steps `host` four times after its last step, waking `nodes` each time.
fn run(host: &mut Host, nodes: &[NodeId]) {
    let from = host.stepped_at().map_or(1, |now| now.0 + 1);
    for now in from..from + 4 {
        for &node in nodes {
            assert!(host.graph_mut().wake(node));
        }
        host.step(Timestamp(now)).unwrap();
    }
}

/// The account's balance as `node` last had it, 0 for one that doesn't hold the name.
fn balance(host: &Host, node: NodeId) -> i64 {
    i64s(host, node, "balance")[0]
}

fn add_account(host: &mut Host) -> NodeId {
    let node = host.add_node(ACCOUNT, no_settings(), YourDefaults::none());
    node.unwrap()
}

#[test]
fn a_tools_plugin_never_opens_a_store_of_the_apps() {
    // The app's plugin stored something in an earlier run.
    let folder = empty_folder("dw-store");
    let package = "achart-test-plugin-account";
    let mut before = host(&folder.join("stores"));
    let node = add(&mut before, package);
    run(&mut before, &[node]);
    assert_eq!(balance(&before, node), 3);
    drop(before);
    let store = |folder: &Path| folder.join(ACCOUNT).join("store");
    let apps = std::fs::read(store(&folder.join("stores"))).unwrap();

    let mut host = host(&folder.join("stores"));
    let channel = reopen(&mut host, &folder.join("dev"));
    let path = built("dw-store", package);
    link(&mut host, &path, ACCOUNT);
    let (first, second) = (add_account(&mut host), add_account(&mut host));
    run(&mut host, &[first, second]);
    assert_eq!(balance(&host, first), 3, "an empty store to start with");
    assert_eq!(balance(&host, second), 0, "the first one holds the name");
    let after = std::fs::read(store(&folder.join("stores"))).unwrap();
    assert_eq!(after, apps, "the app's is as it was");
    assert!(store(&channel.folder().join("stores")).is_file());

    // The name is another node's once this one is gone.
    assert!(host.graph_mut().remove(first));
    run(&mut host, &[second]);
    assert_eq!(balance(&host, second), 4);

    // Its store is there again after the channel closed.
    let dev = channel.folder().to_owned();
    close(&mut host, channel);
    let _channel = reopen(&mut host, &dev);
    link(&mut host, &path, ACCOUNT);
    run(&mut host, &[second]);
    assert!(balance(&host, second) > 4);
}

#[test]
fn a_channel_in_another_dev_folder_has_stores_of_its_own() {
    let (mut host, channel) = opened("dw-else");
    let path = built("dw-else", "achart-test-plugin-account");
    link(&mut host, &path, ACCOUNT);
    let node = add_account(&mut host);
    run(&mut host, &[node]);
    close(&mut host, channel);
    let other = empty_folder("dw-else-2");
    std::fs::create_dir_all(&other).unwrap();
    let channel = reopen(&mut host, &other.join("dev"));
    link(&mut host, &path, ACCOUNT);
    run(&mut host, &[node]);
    let store = channel.folder().join("stores").join(ACCOUNT).join("store");
    assert!(store.is_file(), "not in the folder from before");
}

#[test]
fn two_processes_with_one_dev_folder_share_a_name_as_with_a_workspace() {
    let (mut host, channel) = opened("dw-two");
    let path = built("dw-two", "achart-test-plugin-account");
    link(&mut host, &path, ACCOUNT);
    let node = add_account(&mut host);
    run(&mut host, &[node]);
    let mut other = FileStorage::new(channel.folder().join("stores"), 1000);
    let claimed = crate::storage::tests::lock_claim(&mut other, ACCOUNT, "main");
    assert!(claimed.is_none(), "the node here holds it");
    close(&mut host, channel);
    host.step(Timestamp(100)).unwrap();
    let claimed = crate::storage::tests::lock_claim(&mut other, ACCOUNT, "main");
    assert!(claimed.is_some(), "it is gone");
}

#[test]
fn each_dev_folder_answers_the_claims_of_its_own_nodes() {
    let (mut host, channel) = opened("dw-folders");
    let shell = built("dw-folders", "achart-test-plugin-shell");
    let account = built("dw-folders-2", "achart-test-plugin-account");
    link(&mut host, &shell, SHELL);
    link(&mut host, &account, ACCOUNT);
    let first = add_account(&mut host);
    run(&mut host, &[first]);
    // The palette's preview holds the plugins as the channel closes.
    host.previewing = true;
    let first_folder = channel.folder().to_owned();
    close(&mut host, channel);
    let other = empty_folder("dw-folders-other");
    std::fs::create_dir_all(&other).unwrap();
    let channel = reopen(&mut host, &other.join("dev"));
    run(&mut host, &[first]);
    assert!(balance(&host, first) > 3, "it holds its name still");
    let second = add_account(&mut host);
    run(&mut host, &[second]);
    assert_eq!(balance(&host, second), 0, "its plugin's store is the first");
    assert!(
        first_folder
            .join("stores")
            .join(ACCOUNT)
            .join("store")
            .is_file()
    );
    assert!(!channel.folder().join("stores").join(ACCOUNT).exists());
}

#[cfg(unix)]
#[test]
fn a_link_in_the_dev_folder_leads_to_no_store() {
    use std::os::unix::fs::symlink;
    let folder = empty_folder("dw-links");
    let apps = folder.join("apps");
    std::fs::create_dir_all(&apps).unwrap();
    for name in ["stores", "catalogs"] {
        let (mut host, channel) = opened("dw-links-each");
        let path = built("dw-links", "achart-test-plugin-logger");
        let dev = channel.folder().to_owned();
        symlink(&apps, dev.join(name).join(LOGGER)).unwrap();
        let error = load(&mut host, &path).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Refused, "{name}: {error}");
        std::fs::remove_file(dev.join(name).join(LOGGER)).unwrap();
        // A link in the plugin's own folder, at the file of its store.
        std::fs::create_dir(dev.join(name).join(LOGGER)).unwrap();
        let file = dev.join(name).join(LOGGER).join("store");
        symlink(apps.join("store"), &file).unwrap();
        let error = load(&mut host, &path).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Refused, "{name}: {error}");
        close(&mut host, channel);
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(dev.join(name).join(LOGGER)).unwrap();
        std::fs::remove_dir(dev.join(name)).unwrap();
        symlink(&apps, dev.join(name)).unwrap();
        let opened = host.open_dev_channel(&dev, None, "Test 1.0");
        assert!(opened.is_err(), "{name}");
    }
}

#[test]
fn a_tools_shell_has_a_saved_state_of_its_own() {
    let (mut host, channel) = opened("dw-shell");
    let folder = channel.folder().to_owned();
    host.set_shell_state(SHELL, Some(vec![1, 2, 3]));
    let shell = built("dw-shell", "achart-test-plugin-shell");
    link(&mut host, &shell, SHELL);
    assert_eq!(host.shell_state(SHELL), None, "the user's isn't the tool's");
    let theme = achart_draw::theme::Theme::default();
    host.start_shell(SHELL, None, &theme, None).unwrap();
    assert!(host.save_shell_state());
    let saved = host.shell_state(SHELL).unwrap().to_vec();
    assert_eq!(host.shell_states()[SHELL], [1, 2, 3], "what a save keeps");
    host.stop_shell();
    close(&mut host, channel);
    assert_eq!(host.shell_state(SHELL), Some(&[1, 2, 3][..]));
    let _channel = reopen(&mut host, &folder);
    link(&mut host, &shell, SHELL);
    assert_eq!(host.shell_state(SHELL), Some(&saved[..]));
}

#[test]
fn the_palettes_store_goes_with_a_tools_plugin() {
    const PALETTE: &str = "test.palette";
    let (mut host, _channel) = opened("dw-palette");
    let path = built("dw-palette", "achart-test-plugin-palette");
    link(&mut host, &path, PALETTE);
    let yours = YourDefaults {
        version: 1,
        values: &Settings::new().with("mode", "local"),
        variants: &[],
    };
    host.open_palette_provider(PALETTE, yours).unwrap();
    let keys = |host: &Host| host.palette_storage.borrow().backend().keys(PALETTE).len();
    assert!(keys(&host) > 0);
    ask(&mut host, "plugins.unload", Some(plugin(PALETTE))).unwrap();
    assert_eq!(keys(&host), 0);
}

#[test]
fn a_tools_quotes_share_the_store_of_its_catalogs() {
    const QUOTES: &str = "test.quotes";
    let (mut host, channel) = opened("dw-quotes");
    let path = built("dw-quotes", "achart-test-plugin-quotes");
    link(&mut host, &path, QUOTES);
    let entry = crate::EntryRef {
        plugin: QUOTES,
        id: "BTC",
    };
    host.set_quoted_entries([entry]);
    host.step(Timestamp(1)).unwrap();
    let store = |folder: PathBuf| folder.join(QUOTES).join("store");
    assert!(store(channel.folder().join("catalogs")).is_file());
    let apps = host.catalog_storage.borrow().folder().to_owned();
    assert!(!store(apps).exists());
}

#[test]
fn a_tools_catalog_has_a_store_of_its_own_too() {
    let (mut host, channel) = opened("dw-catalog");
    let path = built("dw-catalog", "achart-test-plugin-catalog");
    link(&mut host, &path, "test.catalog");
    let yours = YourDefaults {
        version: 1,
        values: &Settings::new().with("mode", "symbols"),
        variants: &[],
    };
    host.open_catalog("test.catalog", yours).unwrap();
    host.step(Timestamp(1)).unwrap();
    let store = |folder: PathBuf| folder.join("test.catalog").join("store");
    assert!(store(channel.folder().join("catalogs")).is_file());
    let apps = host.catalog_storage.borrow().folder().to_owned();
    assert!(!store(apps).exists());
}

#[test]
fn a_tools_source_runs_no_price_feed() {
    const FEED: &str = "test.feed";
    let (mut host, _channel) = opened("dw-feed");
    let store = empty_folder("dw-feed-feeds");
    host.open_feeds(FileStorage::new(store, 1_000_000));
    let path = built("dw-feed", "achart-test-plugin-feed");
    link(&mut host, &path, FEED);
    let module = wasm("achart-test-plugin-feed");
    let schema = read_settings_schema(&module).unwrap().unwrap();
    let settings = schema.defaults().encode().unwrap();
    let refused = host.start_feed(FEED, settings.clone(), 1);
    assert_eq!(refused, Err(FeedUnfit::DeveloperTool));
    host.unload_plugin(FEED).unwrap();
    host.load_plugin(&module, &[]).unwrap();
    assert!(host.start_feed(FEED, settings, 1).is_ok(), "the app's");
}

#[test]
fn a_panel_shows_nothing_once_a_tools_build_cant_run_its_source() {
    let (workspace, node) = workspace_at_version_1("dw-shown");
    let (mut host, _channel) = opened("dw-shown");
    host.open_workspace(&workspace).unwrap();
    let path = built("dw-shown", "achart-test-plugin-logger");
    std::fs::write(&path, logger_at::<1>()).unwrap();
    link(&mut host, &path, LOGGER);
    let graph = host.graph_mut();
    let panel = add_viewer(graph, &[node.output(0)]);
    let view = Connection::view(node.output(0), panel.input(0));
    graph.connect_view(view.from, view.to).unwrap();

    let other_ports = build_of::<1>("achart-test-plugin-counter-next", &encoded!(LOGGERS));
    for (module, unbuilt) in [(other_ports, vec![(node, 1)]), (logger_at::<1>(), vec![])] {
        std::fs::write(&path, module).unwrap();
        ask(&mut host, "plugins.reload", Some(plugin(LOGGER))).unwrap();
        finish(&mut host, LOGGER);
        assert_eq!(unbuilt_versions(&host), unbuilt);
        assert_eq!(host.graph().connections(panel), []);
        assert_eq!(host.unconnected(), [], "no save has the view wire");
    }
    let shown = host.graph_mut().connect_view(view.from, view.to);
    assert_eq!(shown, Ok(()), "the app connects it again");
}
