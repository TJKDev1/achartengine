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

/// Finishes the loads compiling on `host`, waiting up to about 30 s. A compile takes well under
/// a second alone, but a busy machine (pre-push builds alongside other work) can slow it many
/// times over, and only a broken load should fail this wait.
fn finish(host: &mut Host, plugin: &str) {
    for _ in 0..3000 {
        let _finished = host.finish_loads();
        if !host.is_compiling(plugin) {
            return;
        }
        std::thread::park_timeout(std::time::Duration::from_millis(10));
    }
    panic!("{plugin} still compiles after 30 s");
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
    host.answer_dev_prompt("test.marker", &Decision::Approved(prompt.approval()));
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
