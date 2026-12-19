//! Linking, loading, reloading and unloading plugins, and running commands, over the channel.

use std::path::PathBuf;

use achart_dev_channel::{ErrorKind, Json};
use achart_host::InvokedBy;

use super::super::super::tests::wasm;
use super::{args, ask, get, items, opened, text};
use crate::host::Host;
use crate::{Decision, PluginFolder};

const LOGGER: &str = "test.logger";

/// `package`'s module written to a file of its own, as a developer's build leaves it.
fn built(host_test: &str, package: &str) -> PathBuf {
    let folder = crate::tests::empty_folder(&format!("{host_test}-build"));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{package}.wasm"));
    std::fs::write(&path, wasm(package)).unwrap();
    path
}

fn load(host: &mut Host, path: &std::path::Path) -> Result<Json, achart_dev_channel::ErrorAnswer> {
    let request = format!(r#"{{"path":{:?}}}"#, path.display().to_string());
    ask(host, "plugins.load", Some(args(&request)))
}

/// Finishes the loads compiling on `host`, waiting up to about 5 s.
fn finish(host: &mut Host, plugin: &str) {
    for _ in 0..500 {
        let _finished = host.finish_loads();
        if !host.is_compiling(plugin) {
            return;
        }
        std::thread::park_timeout(std::time::Duration::from_millis(10));
    }
    panic!("{plugin} still compiles after 5 s");
}

fn state_of(host: &mut Host, plugin: &str) -> Json {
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
    let answer = load(&mut host, &path).unwrap();
    assert_eq!(text(get(&answer, "state")), "compiling", "{answer:?}");
    finish(&mut host, LOGGER);
    assert_eq!(state_of(&mut host, LOGGER), Json::Str("loaded".to_owned()));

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
    host.answer_dev_prompt("test.marker", &Decision::Approved(prompt.approval()));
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
    host.answer_dev_prompt("test.other", &Decision::Refused);
    assert_eq!(
        state_of(&mut host, "test.marker"),
        Json::Str("waiting-for-user".to_owned()),
        "an answer for another plugin's prompt does nothing"
    );
    host.answer_dev_prompt(prompt.plugin(), &Decision::Refused);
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
fn a_linked_plugin_reloads_from_its_path_and_unloads() {
    let (mut host, channel) = opened("dev-reload");
    let path = built("dev-reload", "achart-test-plugin-logger");
    load(&mut host, &path).unwrap();
    finish(&mut host, LOGGER);

    let reload = ask(
        &mut host,
        "plugins.reload",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap();
    assert_eq!(text(get(&reload, "state")), "compiling", "{reload:?}");
    finish(&mut host, LOGGER);
    assert_eq!(state_of(&mut host, LOGGER), Json::Str("loaded".to_owned()));

    let unload = ask(
        &mut host,
        "plugins.unload",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap();
    assert_eq!(text(get(&unload, "plugin")), LOGGER, "{unload:?}");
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
