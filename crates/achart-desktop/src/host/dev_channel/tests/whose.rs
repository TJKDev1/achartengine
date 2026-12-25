//! Whose an id is: the app's or a developer tool's, never both in one run of the app (ADR 0074).

use std::path::{Path, PathBuf};

use achart_abi::Settings;
use achart_core::{NodeId, Timestamp};
use achart_dev_channel::{ErrorKind, Json};
use achart_host::manifest::Permission;

use super::plugins::{LOGGER, built, close, finish, load, logging_node, state_of, trader};
use super::{add_logger, args, ask, get, items, number, opened, text};
use crate::host::Host;
use crate::host::tests::{host, i64s, no_settings, wasm};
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
            host.unload_plugin(&id.unwrap()).unwrap();
        }),
        ("achart-plugin-trendline", "a drawing tool", |host| {
            let id = host.load_tool_plugin(&wasm("achart-plugin-trendline"));
            host.unload_plugin(&id.unwrap()).unwrap();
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
    let node = crate::host::tests::add(&mut before, package);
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
