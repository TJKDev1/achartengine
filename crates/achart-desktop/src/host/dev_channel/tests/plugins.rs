//! Linking, loading, reloading and unloading plugins, and running commands, over the channel.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use achart_dev_channel::{ErrorKind, Json};
use achart_host::InvokedBy;

use super::super::super::tests::wasm;
use super::{args, ask, get, items, opened, text};
use crate::host::Host;
use crate::{Decision, PluginFolder};

pub(super) const LOGGER: &str = "test.logger";

/// `package`'s module written to a file of its own, as a developer's build leaves it.
pub(super) fn built(host_test: &str, package: &str) -> PathBuf {
    let folder = crate::tests::empty_folder(&format!("{host_test}-build"));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{package}.wasm"));
    std::fs::write(&path, wasm(package)).unwrap();
    path
}

pub(super) fn load(
    host: &mut Host,
    path: &std::path::Path,
) -> Result<Json, achart_dev_channel::ErrorAnswer> {
    let request = format!(r#"{{"path":{:?}}}"#, path.display().to_string());
    ask(host, "plugins.load", Some(args(&request)))
}

/// Finishes the loads compiling on `host`, waiting up to about 30 s. A compile takes well under
/// a second alone, but a busy machine (pre-push builds alongside other work) can slow it many
/// times over, and only a broken load should fail this wait. Once one test has waited in vain, the
/// others wait for a second: a mutant that breaks each load would run into CI's timeout otherwise.
pub(super) fn finish(host: &mut Host, plugin: &str) {
    static IN_VAIN: AtomicBool = AtomicBool::new(false);
    for turn in 0..3000 {
        let _finished = host.finish_loads();
        if !host.is_compiling(plugin) {
            return;
        }
        if turn >= 100 && IN_VAIN.load(Ordering::Relaxed) {
            break;
        }
        std::thread::park_timeout(std::time::Duration::from_millis(10));
    }
    IN_VAIN.store(true, Ordering::Relaxed);
    panic!("{plugin} still compiles");
}

pub(super) fn state_of(host: &mut Host, plugin: &str) -> Json {
    let list = ask(host, "plugins.list", None).unwrap();
    items(get(&list, "plugins"))
        .iter()
        .find(|entry| text(get(entry, "id")) == plugin)
        .map_or_else(
            || panic!("{plugin} isn't listed: {list:?}"),
            |entry| get(entry, "state").clone(),
        )
}

#[test]
fn a_plugin_that_asks_for_nothing_is_linked_and_loads_at_once() {
    let (mut host, channel) = opened("dev-link");
    let path = built("dev-link", "achart-test-plugin-logger");
    let outside = path.with_extension("out");
    let request = Json::Object(vec![
        ("path".to_owned(), Json::Str(path.display().to_string())),
        (
            "output".to_owned(),
            Json::Str(outside.display().to_string()),
        ),
    ]);
    let answer = ask(&mut host, "plugins.load", Some(request.clone())).unwrap();
    assert_eq!(text(get(&answer, "state")), "compiling", "{answer:?}");
    finish(&mut host, LOGGER);
    assert_eq!(state_of(&mut host, LOGGER), Json::Str("loaded".to_owned()));

    let error = ask(&mut host, "render.chart", Some(request)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadRequest);
    assert!(!outside.exists(), "no output beside the developer's build");
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
    let list = ask(&mut host, "plugins.list", None).unwrap();
    let entry = &items(get(&list, "plugins"))[0];
    assert_eq!(get(entry, "linked"), &Json::Bool(true), "linked");
    assert_eq!(
        text(get(entry, "path")),
        path.display().to_string(),
        "its path"
    );
    let installed = PluginFolder::new(channel.folder().join("plugins"));
    assert!(
        installed.plugin(LOGGER).unwrap().is_some(),
        "installed in dev/plugins"
    );
}

#[test]
fn graph_nodes_shows_free_text_for_a_linked_logger() {
    let (mut host, _channel) = opened("dev-text");
    let path = built("dev-text", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    finish(&mut host, LOGGER);
    let node = super::add_logger(&mut host, LOGGER);
    let graph = ask(&mut host, "graph.nodes", None).unwrap();
    let first = items(get(&graph, "nodes")).first().unwrap();
    assert_eq!(super::number(get(first, "id")), super::index(node));
    assert_eq!(text(get(get(first, "settings"), "url")), "private");
}

#[cfg(unix)]
#[test]
fn a_link_cannot_redirect_either_install_folder() {
    use std::os::unix::fs::symlink;

    for (case, relative) in [("root", "plugins"), ("leaf", "plugins/test.logger")] {
        let (mut host, channel) = opened(case);
        let path = built(case, "achart-test-plugin-logger");
        let outside = path.parent().unwrap();
        let link = channel.folder().join(relative);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(outside, link).unwrap();

        let error = load(&mut host, &path).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Refused, "{case}: {error}");
        assert!(!host.is_compiling(LOGGER), "{case}");
        assert_eq!(std::fs::read_dir(outside).unwrap().count(), 1, "{case}");
    }
}

#[cfg(unix)]
#[test]
fn the_install_folder_is_checked_again_after_the_prompt_and_before_removal() {
    let (mut host, channel) = opened("dev-swap");
    let path = built("dev-swap", "achart-test-plugin-marker");
    load(&mut host, &path).unwrap();
    let prompt = host.take_dev_prompt().unwrap();

    let root = channel.folder().join("plugins");
    std::fs::create_dir_all(&root).unwrap();
    let outside = path.parent().unwrap();
    let module = outside.join("plugin.wasm");
    std::fs::write(&module, b"keep").unwrap();
    std::os::unix::fs::symlink(outside, root.join(prompt.plugin())).unwrap();

    host.answer_dev_prompt(&prompt, &Decision::Approved(prompt.approval()));
    assert!(!host.is_compiling(prompt.plugin()));
    assert_eq!(std::fs::read(&module).unwrap(), b"keep");
    let plugin = args(r#"{"plugin":"test.marker"}"#);
    let error = ask(&mut host, "plugins.unload", Some(plugin)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
    assert_eq!(std::fs::read(module).unwrap(), b"keep");
}

#[test]
fn a_leftover_partial_file_cannot_redirect_an_install() {
    let (mut host, channel) = opened("dev-part");
    let path = built("dev-part", "achart-test-plugin-logger");
    let outside = path.with_extension("txt");
    std::fs::write(&outside, b"keep").unwrap();
    let folder = channel.folder().join("plugins").join(LOGGER);
    std::fs::create_dir_all(&folder).unwrap();
    for partial in ["plugin.wasm.partial", "grants.partial"] {
        std::fs::hard_link(&outside, folder.join(partial)).unwrap();
    }
    load(&mut host, &path).unwrap();
    finish(&mut host, LOGGER);
    assert_eq!(std::fs::read(outside).unwrap(), b"keep");
    assert_eq!(state_of(&mut host, LOGGER), Json::Str("loaded".to_owned()));
}

#[test]
fn a_path_must_be_absolute_and_readable() {
    let (mut host, _channel) = opened("dev-paths");
    let relative = load(&mut host, std::path::Path::new("plugin.wasm")).unwrap_err();
    assert_eq!(relative.kind, ErrorKind::BadRequest, "{relative}");
    let missing = load(
        &mut host,
        &crate::tests::empty_folder("dev-missing").join("x.wasm"),
    )
    .unwrap_err();
    assert_eq!(missing.kind, ErrorKind::Failed, "{missing}");
}

#[test]
fn a_plugin_the_app_installed_is_never_replaced() {
    let (mut host, _channel) = opened("dev-taken");
    host.load_plugin(&wasm("achart-test-plugin-logger"), &[])
        .unwrap();
    let path = built("dev-taken", "achart-test-plugin-logger");
    let refused = load(&mut host, &path).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Refused, "{refused}");
    let reload = ask(
        &mut host,
        "plugins.reload",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap_err();
    assert_eq!(reload.kind, ErrorKind::NotFound, "not linked: {reload}");
    let unload = ask(
        &mut host,
        "plugins.unload",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap_err();
    assert_eq!(unload.kind, ErrorKind::NotFound, "not linked: {unload}");
}

#[test]
fn a_plugin_that_asks_waits_for_the_user_and_one_prompt_is_open_at_a_time() {
    let (mut host, _channel) = opened("dev-prompt");
    let marker = built("dev-prompt", "achart-test-plugin-marker");
    let answer = load(&mut host, &marker).unwrap();
    assert_eq!(
        text(get(&answer, "state")),
        "waiting-for-user",
        "{answer:?}"
    );
    assert_eq!(
        state_of(&mut host, "test.marker"),
        Json::Str("waiting-for-user".to_owned())
    );

    let logger = built("dev-prompt-2", "achart-test-plugin-logger");
    let busy = load(&mut host, &logger).unwrap_err();
    assert_eq!(busy.kind, ErrorKind::Busy, "{busy}");
    assert!(
        busy.message.contains("test.marker"),
        "names the waiting plugin: {busy}"
    );

    let prompt = host.take_dev_prompt().expect("the prompt for the app");
    assert!(host.take_dev_prompt().is_none(), "handed over once");
    assert!(
        format!("{:?}", prompt.requester()).contains("test-tool"),
        "labelled with the tool: {:?}",
        prompt.requester()
    );
    host.answer_dev_prompt(&prompt, &Decision::Approved(prompt.approval()));
    finish(&mut host, "test.marker");
    assert_eq!(
        state_of(&mut host, "test.marker"),
        Json::Str("loaded".to_owned())
    );
    assert!(load(&mut host, &logger).is_ok(), "no longer busy");
}

#[test]
fn a_refused_plugin_stays_unloaded_and_says_why() {
    let (mut host, _channel) = opened("dev-refuse");
    let marker = built("dev-refuse", "achart-test-plugin-marker");
    load(&mut host, &marker).unwrap();
    let prompt = host.take_dev_prompt().unwrap();
    host.answer_dev_prompt(&prompt, &Decision::Refused);
    let state = state_of(&mut host, "test.marker");
    assert!(
        text(get(&state, "failed")).contains("refused"),
        "the reason: {state:?}"
    );
    assert!(!host.is_compiling("test.marker"), "nothing loads");

    let unload = ask(
        &mut host,
        "plugins.unload",
        Some(args(r#"{"plugin":"test.marker"}"#)),
    )
    .unwrap();
    assert_eq!(
        get(&unload, "removed_nodes"),
        &Json::Number("0".to_owned()),
        "{unload:?}"
    );
    let list = ask(&mut host, "plugins.list", None).unwrap();
    assert!(
        items(get(&list, "plugins")).is_empty(),
        "forgotten: {list:?}"
    );
}

#[test]
fn unload_cannot_dismiss_a_prompt_for_a_linked_plugin() {
    let (mut host, _channel) = opened("dev-busy");
    let path = built("dev-busy", "achart-test-plugin-marker");
    load(&mut host, &path).unwrap();
    let prompt = host.take_dev_prompt().unwrap();
    host.answer_dev_prompt(&prompt, &Decision::Refused);

    // Refusal keeps the link so a developer can retry the same build.
    let plugin = args(r#"{"plugin":"test.marker"}"#);
    let reload = ask(&mut host, "plugins.reload", Some(plugin.clone())).unwrap();
    assert_eq!(text(get(&reload, "state")), "waiting-for-user");
    let error = ask(&mut host, "plugins.unload", Some(plugin)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Busy, "{error}");
    let retry = host.take_dev_prompt().unwrap();
    host.answer_dev_prompt(&retry, &Decision::Approved(retry.approval()));
    finish(&mut host, retry.plugin());
    assert_eq!(
        state_of(&mut host, retry.plugin()),
        Json::Str("loaded".to_owned())
    );
}

#[test]
fn a_linked_plugin_reloads_from_its_path_and_unloads() {
    let (mut host, channel) = opened("dev-reload");
    let path = built("dev-reload", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    finish(&mut host, LOGGER);

    let node = logging_node(&mut host, LOGGER);
    let query = args(&format!(r#"{{"node":{}}}"#, node.index()));
    ask(&mut host, "record.start", Some(query.clone())).unwrap();
    let reload = ask(
        &mut host,
        "plugins.reload",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap();
    assert_eq!(text(get(&reload, "state")), "compiling", "{reload:?}");
    finish(&mut host, LOGGER);
    assert_eq!(state_of(&mut host, LOGGER), Json::Str("loaded".to_owned()));

    let list = ask(&mut host, "record.list", None).unwrap();
    assert!(items(get(&list, "nodes")).is_empty());
    assert_eq!(
        ask(&mut host, "record.stop", Some(query.clone()))
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    ask(&mut host, "record.start", Some(query)).unwrap();
    let unload = ask(
        &mut host,
        "plugins.unload",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap();
    assert_eq!(text(get(&unload, "plugin")), LOGGER, "{unload:?}");
    let counts = ["removed_nodes", "kept_nodes"].map(|name| super::number(get(&unload, name)));
    assert_eq!(counts, [0, 1]);
    let list = ask(&mut host, "plugins.list", None).unwrap();
    assert!(items(get(&list, "plugins")).is_empty(), "gone: {list:?}");
    let installed = PluginFolder::new(channel.folder().join("plugins"));
    assert!(
        installed.plugin(LOGGER).unwrap().is_none(),
        "its install is removed"
    );
}

#[test]
fn closing_the_channel_unloads_the_plugins_it_linked() {
    let (mut host, channel) = opened("dev-close-unload");
    let path = built("dev-close-unload", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    finish(&mut host, LOGGER);
    let folder = channel.folder().to_owned();
    drop(channel);
    host.serve_dev_channel(&super::AppView::default());
    assert!(!host.plugins.contains_key(LOGGER), "unloaded");
    let installed = PluginFolder::new(folder.join("plugins"));
    assert!(
        installed.plugin(LOGGER).unwrap().is_some(),
        "its install stays"
    );
}

const HISTOGRAM: &str = "test.histogram";

/// Loads the app's own series plugin [`HISTOGRAM`].
fn load_series(host: &mut Host) {
    let series = host.load_series_plugin(&wasm("achart-test-plugin-histogram"));
    assert_eq!(series.unwrap(), HISTOGRAM);
}

/// Closes `channel` and lets the loop see it.
pub(super) fn close(host: &mut Host, channel: crate::DevChannel) {
    drop(channel);
    host.serve_dev_channel(&super::AppView::default());
    assert!(!host.dev_channel_open());
}

#[test]
fn a_tool_cant_load_a_plugin_under_the_id_of_a_series_of_the_app() {
    let (mut host, channel) = opened("dev-series-id");
    load_series(&mut host);
    let path = built("dev-series-id", "achart-test-plugin-histogram");
    let error = load(&mut host, &path).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
    close(&mut host, channel);
    assert!(host.manifest(HISTOGRAM).is_some(), "it stays loaded");
}

#[test]
fn a_failed_load_gives_a_tool_no_right_to_the_apps_plugin() {
    let (mut host, channel) = opened("dev-failed-id");
    let path = built("dev-failed-id", "achart-test-plugin-histogram");
    let error = load(&mut host, &path).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "a series alone: {error}");
    load_series(&mut host);
    let named = || Some(args(&format!(r#"{{"plugin":{HISTOGRAM:?}}}"#)));
    for op in ["plugins.reload", "plugins.unload"] {
        let error = ask(&mut host, op, named()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotFound, "{op}: {error}");
    }
    close(&mut host, channel);
    assert!(host.manifest(HISTOGRAM).is_some(), "closing leaves it");
}

#[test]
fn a_refused_prompt_gives_a_tool_no_look_into_the_apps_broker() {
    let (mut host, channel) = opened("dev-refused-id");
    let path = built("dev-refused-id", "achart-test-plugin-logger");
    let module = trader("achart-test-plugin-logger");
    std::fs::write(&path, &module).unwrap();
    load(&mut host, &path).unwrap();
    let prompt = host.take_dev_prompt().unwrap();
    host.answer_dev_prompt(&prompt, &Decision::Refused);
    host.load_plugin(&module, &[]).unwrap();
    let node = logging_node(&mut host, "test.trader");

    let plugin = Some(args(r#"{"plugin":"test.trader"}"#));
    let error = ask(&mut host, "logs.read", plugin).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
    let page = ask(&mut host, "logs.read", None).unwrap();
    assert!(items(get(&page, "lines")).is_empty(), "{page:?}");
    let list = ask(&mut host, "plugins.list", None).unwrap();
    let entry = &items(get(&list, "plugins"))[0];
    assert_eq!(get(entry, "linked"), &Json::Bool(false));
    assert_eq!(get(entry, "path"), &Json::Null);
    let error = load(&mut host, &path).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
    close(&mut host, channel);
    assert!(host.graph().description(node).is_some(), "it runs on");
    assert!(host.manifest("test.trader").is_some());
}

#[test]
fn an_answer_that_comes_after_the_app_loaded_the_plugin_loads_nothing() {
    let (mut host, _channel) = opened("dev-late-answer");
    let path = built("dev-late-answer", "achart-test-plugin-marker");
    load(&mut host, &path).unwrap();
    let prompt = host.take_dev_prompt().unwrap();
    host.load_plugin(&wasm("achart-test-plugin-marker"), &[])
        .unwrap();
    host.answer_dev_prompt(&prompt, &Decision::Approved(prompt.approval()));
    assert!(!host.is_compiling(prompt.plugin()), "no reload began");
    let list = ask(&mut host, "plugins.list", None).unwrap();
    let entry = &items(get(&list, "plugins"))[0];
    for (name, value) in [("last_error", Json::Null), ("linked", Json::Bool(false))] {
        assert_eq!(get(entry, name), &value, "{name}");
    }
}

#[test]
fn the_app_loads_no_series_or_drawing_tool_under_a_linked_plugins_id() {
    use crate::DesktopError::DeveloperTools;
    use crate::install::fixtures::{PLAIN, encoded};
    use achart_abi::manifest::{Role, SECTION, StaticManifest};
    const SERIES: StaticManifest = StaticManifest {
        id: LOGGER,
        roles: &[Role::Series],
        ..PLAIN
    };
    const TOOL: StaticManifest = StaticManifest {
        roles: &[Role::Tool],
        ..SERIES
    };
    let (mut host, _channel) = opened("dev-linked-id");
    let series = wasm("achart-test-plugin-histogram");
    let series = achart_host::with_section(&series, SECTION, &encoded!(SERIES)).unwrap();
    let tool = wasm("achart-plugin-trendline");
    let tool = achart_host::with_section(&tool, SECTION, &encoded!(TOOL)).unwrap();
    let refused = |host: &mut Host| {
        for loaded in [
            host.load_series_plugin(&series),
            host.load_tool_plugin(&tool),
        ] {
            assert!(matches!(loaded, Err(DeveloperTools(id)) if id == LOGGER));
        }
    };
    let path = built("dev-linked-id", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    refused(&mut host);
    finish(&mut host, LOGGER);
    refused(&mut host);
    let named = args(&format!(r#"{{"plugin":{LOGGER:?}}}"#));
    ask(&mut host, "plugins.unload", Some(named)).unwrap();
    host.load_series_plugin(&series).unwrap();
}

#[test]
fn a_command_run_over_the_channel_is_marked_as_a_developer_tools() {
    let (mut host, _channel) = opened("dev-run");
    let marker = wasm("achart-test-plugin-marker");
    let manifest = achart_host::read_manifest(&marker).unwrap();
    host.load_plugin(&marker, &manifest.permissions).unwrap();

    let ran = ask(
        &mut host,
        "commands.run",
        Some(args(r#"{"plugin":"test.marker","command":"mark"}"#)),
    )
    .unwrap();
    assert_eq!(text(get(&ran, "command")), "mark", "{ran:?}");
    host.deliver();
    let unreached = host.take_unreached();
    assert_eq!(unreached.len(), 1, "no node handles it: {unreached:?}");
    assert_eq!(
        unreached[0].by,
        InvokedBy::DeveloperTool,
        "started by a developer tool, so a shell's calls during it are Denied"
    );

    let cases = [
        (
            r#"{"plugin":"app","command":"quit"}"#,
            ErrorKind::NotFound,
            "an app command",
        ),
        (
            r#"{"plugin":"test.marker","command":"mark-at"}"#,
            ErrorKind::Refused,
            "a sensitive command",
        ),
        (
            r#"{"plugin":"test.marker","command":"nope"}"#,
            ErrorKind::NotFound,
            "no such command",
        ),
        (
            r#"{"plugin":"nope","command":"mark"}"#,
            ErrorKind::NotFound,
            "no such plugin",
        ),
        (
            r#"{"plugin":"test.marker"}"#,
            ErrorKind::BadRequest,
            "no command",
        ),
    ];
    for (request, kind, case) in cases {
        let error = ask(&mut host, "commands.run", Some(args(request))).unwrap_err();
        assert_eq!(error.kind, kind, "{case}: {error}");
    }
}

#[test]
fn a_shells_commands_are_never_run_over_the_channel() {
    let (mut host, _channel) = opened("dev-run-shell");
    host.load_plugin(&wasm("achart-test-plugin-shell"), &[])
        .unwrap();
    let error = ask(
        &mut host,
        "commands.run",
        Some(args(r#"{"plugin":"test.shell","command":"split"}"#)),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
}

#[test]
fn reopening_before_the_loop_saw_the_close_still_unloads_the_linked_plugins() {
    let (mut host, channel) = opened("dev-ru");
    let path = built("dev-ru", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    finish(&mut host, LOGGER);
    drop(channel);
    let folder = crate::tests::empty_folder("dev-ru2");
    std::fs::create_dir_all(&folder).unwrap();
    let _channel = super::open_in(&mut host, &folder.join("dev"));
    assert!(
        !host.plugins.contains_key(LOGGER),
        "the old channel's plugin is unloaded"
    );
}

/// An app that leaves `developer_tool_prompt` at its default, as `App` and as
/// `MultiWindowApp`.
struct NoPrompts;

impl crate::App for NoPrompts {
    fn before_step(
        &mut self,
        _: &mut Host,
        _: achart_core::Timestamp,
    ) -> Result<(), crate::DesktopError> {
        Ok(())
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: &achart_draw::input::Input,
        _: crate::LogicalSize<u32>,
    ) -> Result<bool, crate::DesktopError> {
        Ok(false)
    }

    fn draw(
        &mut self,
        _: &mut Host,
        _: crate::LogicalSize<u32>,
    ) -> Result<Vec<achart_draw::Command>, crate::DesktopError> {
        Ok(Vec::new())
    }
}

impl crate::MultiWindowApp for NoPrompts {
    fn before_step(
        &mut self,
        _: &mut Host,
        _: achart_core::Timestamp,
    ) -> Result<(), crate::DesktopError> {
        Ok(())
    }

    fn windows(&self) -> Vec<(crate::WindowKey, String)> {
        Vec::new()
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: crate::WindowKey,
        _: &achart_draw::input::Input,
        _: crate::LogicalSize<u32>,
    ) -> Result<bool, crate::DesktopError> {
        Ok(false)
    }

    fn delivered(&mut self, _: &mut Host) -> Result<bool, crate::DesktopError> {
        Ok(false)
    }

    fn draw(
        &mut self,
        _: &mut Host,
        _: crate::WindowKey,
        _: crate::LogicalSize<u32>,
    ) -> Result<Vec<achart_draw::Command>, crate::DesktopError> {
        Ok(Vec::new())
    }

    fn close_requested(
        &mut self,
        _: &mut Host,
        _: crate::WindowKey,
    ) -> Result<(), crate::DesktopError> {
        Ok(())
    }

    fn focused(&mut self, _: &mut Host, _: crate::WindowKey, _: bool) -> bool {
        false
    }
}

#[test]
fn an_app_that_shows_no_prompt_refuses_the_plugin() {
    for multi_window in [false, true] {
        let (mut host, _channel) = opened(if multi_window { "dev-np-m" } else { "dev-np" });
        let marker = built(
            if multi_window { "dev-np-m" } else { "dev-np" },
            "achart-test-plugin-marker",
        );
        load(&mut host, &marker).unwrap();
        let prompt = host.take_dev_prompt().unwrap();
        let redraw = if multi_window {
            crate::MultiWindowApp::developer_tool_prompt(&mut NoPrompts, &mut host, prompt)
        } else {
            crate::App::developer_tool_prompt(&mut NoPrompts, &mut host, prompt)
        };
        assert!(!redraw.unwrap(), "nothing to draw again");
        let state = state_of(&mut host, "test.marker");
        assert!(
            text(get(&state, "failed")).contains("refused"),
            "refused by default, multi_window {multi_window}: {state:?}"
        );
    }
}

#[test]
fn plugins_list_shows_a_waiting_plugin_beside_the_loaded_ones_once() {
    let (mut host, _channel) = opened("dev-both");
    host.load_plugin(&wasm("achart-test-plugin-logger"), &[])
        .unwrap();
    let marker = built("dev-both", "achart-test-plugin-marker");
    load(&mut host, &marker).unwrap();
    let list = ask(&mut host, "plugins.list", None).unwrap();
    let ids: Vec<&str> = items(get(&list, "plugins"))
        .iter()
        .map(|entry| text(get(entry, "id")))
        .collect();
    assert_eq!(ids, ["test.logger", "test.marker"], "each once, by id");
}

#[test]
fn a_failed_load_of_a_linked_plugin_is_listed_with_why() {
    let (mut host, _channel) = opened("dev-failed");
    let marker = built("dev-failed", "achart-test-plugin-marker");
    load(&mut host, &marker).unwrap();
    let prompt = host.take_dev_prompt().unwrap();
    host.answer_dev_prompt(&prompt, &Decision::Approved(prompt.approval()));
    let _cancelled = host.cancel_load("test.marker");
    host.note_dev_loads(&[crate::PluginLoaded {
        plugin: "test.marker".to_owned(),
        result: Err(crate::DesktopError::UnknownPlugin("module".to_owned())),
    }]);
    let state = state_of(&mut host, "test.marker");
    assert!(
        text(get(&state, "failed")).contains("module"),
        "why it failed: {state:?}"
    );
    host.note_dev_loads(&[crate::PluginLoaded {
        plugin: "test.marker".to_owned(),
        result: Ok(None),
    }]);
    assert_eq!(
        state_of(&mut host, "test.marker"),
        Json::Str("unloaded".to_owned()),
        "a later success clears it"
    );
}

#[test]
fn a_command_runs_with_its_arguments() {
    let (mut host, _channel) = opened("dev-args");
    let palette = wasm("achart-test-plugin-palette");
    let manifest = achart_host::read_manifest(&palette).unwrap();
    host.load_plugin(&palette, &manifest.permissions).unwrap();
    ask(
        &mut host,
        "commands.run",
        Some(args(
            r#"{"plugin":"test.palette","command":"jump","arguments":{"symbol":"AAPL","bars":30}}"#,
        )),
    )
    .unwrap();
    host.deliver();
    let unreached = host.take_unreached();
    let arguments = unreached[0].invocation.arguments.as_ref().unwrap();
    assert_eq!(arguments.str("symbol"), Ok("AAPL"), "text");
    assert_eq!(arguments.int("bars"), Ok(30), "a whole number");
    let bad = ask(
        &mut host,
        "commands.run",
        Some(args(
            r#"{"plugin":"test.palette","command":"jump","arguments":{"symbol":[1]}}"#,
        )),
    )
    .unwrap_err();
    assert_eq!(bad.kind, ErrorKind::BadRequest, "{bad}");
}

/// Give a test plugin an order request without giving it any order code.
pub(super) fn trader(package: &str) -> Vec<u8> {
    use crate::install::fixtures::{TRADER, encoded};
    achart_host::with_section(
        &wasm(package),
        achart_abi::manifest::SECTION,
        &encoded!(TRADER),
    )
    .unwrap()
}

#[test]
fn an_order_request_hides_even_an_ordinary_command_before_any_grant() {
    let (mut host, _channel) = opened("dev-cmd");
    host.load_plugin(&trader("achart-test-plugin-marker"), &[])
        .unwrap();
    let list = ask(&mut host, "commands.list", None).unwrap();
    assert!(items(get(&list, "commands")).is_empty(), "{list:?}");
    let command = args(r#"{"plugin":"test.trader","command":"mark"}"#);
    let error = ask(&mut host, "commands.run", Some(command)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
    host.deliver();
    assert!(host.take_unreached().is_empty());
}

pub(super) fn logging_node(host: &mut Host, plugin: &str) -> achart_core::NodeId {
    use achart_abi::{Settings, SettingsCodec};
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.1)
        .encode()
        .unwrap();
    let node = host
        .add_node(plugin, settings, crate::YourDefaults::none())
        .unwrap();
    super::wake_and_step(host, node, 10);
    node
}

#[test]
fn an_unlinked_traders_settings_and_logs_stay_private_without_grants() {
    let (mut host, _channel) = opened("dev-hide");
    host.load_plugin(&trader("achart-test-plugin-logger"), &[])
        .unwrap();
    let node = logging_node(&mut host, "test.trader");
    let graph = ask(&mut host, "graph.nodes", None).unwrap();
    let first = items(get(&graph, "nodes")).first().unwrap();
    assert_eq!(get(first, "settings"), &Json::Null);
    let filter = args(&format!(r#"{{"node":{}}}"#, node.index()));
    let record = ask(&mut host, "record.start", Some(filter.clone())).unwrap_err();
    assert_eq!(record.kind, ErrorKind::Refused, "{record}");
    for query in [None, Some(filter)] {
        let page = ask(&mut host, "logs.read", query).unwrap();
        assert!(
            super::number(get(&page, "next")) > 0,
            "the logger wrote lines"
        );
        assert!(items(get(&page, "lines")).is_empty(), "{page:?}");
    }
}

#[test]
fn a_linked_trader_keeps_its_node_and_grants_when_the_tool_asks_to_unload() {
    let (mut host, channel) = opened("dev-keep");
    let path = built("dev-keep", "achart-test-plugin-logger");
    let module = trader("achart-test-plugin-logger");
    std::fs::write(&path, &module).unwrap();
    load(&mut host, &path).unwrap();
    let prompt = host.take_dev_prompt().unwrap();
    let mut approval = prompt.approval();
    approval.approved.clear();
    host.answer_dev_prompt(&prompt, &Decision::Approved(approval.clone()));
    finish(&mut host, prompt.plugin());
    let node = logging_node(&mut host, "test.trader");
    let query = args(&format!(r#"{{"node":{}}}"#, node.index()));
    let record = ask(&mut host, "record.start", Some(query)).unwrap_err();
    assert_eq!(record.kind, ErrorKind::Refused);
    assert!(!host.node_link(node).unwrap().is_recording());
    let plugin = args(r#"{"plugin":"test.trader"}"#);
    let page = ask(&mut host, "logs.read", Some(plugin.clone())).unwrap();
    assert!(!items(get(&page, "lines")).is_empty(), "linked logs");
    let error = ask(&mut host, "plugins.unload", Some(plugin.clone())).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Refused, "{error}");
    let graph = ask(&mut host, "graph.nodes", None).unwrap();
    let first = items(get(&graph, "nodes")).first().unwrap();
    assert_eq!(super::number(get(first, "id")), super::index(node));
    assert_eq!(get(first, "settings"), &Json::Null);
    let reload = ask(&mut host, "plugins.reload", Some(plugin)).unwrap();
    assert_eq!(text(get(&reload, "state")), "waiting-for-user");
    let installed = PluginFolder::new(channel.folder().join("plugins"));
    assert_eq!(installed.approval(prompt.plugin()).unwrap(), Some(approval));
    assert_eq!(std::fs::read(path).unwrap(), module);
}

#[test]
fn the_tool_cannot_answer_its_own_prompt_or_act_through_the_window() {
    let (mut host, channel) = opened("dev-user");
    let path = built("dev-user", "achart-test-plugin-marker");
    load(&mut host, &path).unwrap();
    let installed = PluginFolder::new(channel.folder().join("plugins"));
    let request = args(r#"{"plugin":"test.marker","approved":true,"key":"Enter"}"#);
    for op in [
        "prompt.answer",
        "prompt.close",
        "prompt.open",
        "orders.confirm",
        "broker.arm",
        "keys.enter",
        "panic",
        "safe-mode",
        "input.key",
        "input.chord",
        "input.click",
        "plugins.grant",
        "plugins.user-hosts",
        "grants.write",
        "secrets.read",
        "store.read",
        "preferences.read",
        "trust-mark.read",
        "orders.send",
        "orders.cancel",
        "orders.change",
        "graph.edit",
        "graph.wire",
        "brokers.list",
        "brokers.configure",
        "code.run",
    ] {
        let error = ask(&mut host, op, Some(request.clone())).unwrap_err();
        assert_eq!(error.kind, ErrorKind::UnknownOp, "{op}: {error}");
    }
    assert_eq!(
        state_of(&mut host, "test.marker"),
        Json::Str("waiting-for-user".to_owned())
    );
    assert!(installed.approval("test.marker").unwrap().is_none());
    assert_eq!(host.take_dev_prompt().unwrap().plugin(), "test.marker");
}
