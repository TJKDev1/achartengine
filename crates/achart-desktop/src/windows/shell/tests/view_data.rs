//! What the shell's Installed and View carry for its chrome: chord labels for this platform, the
//! tool plugins and the active tool (ADR 0064's amendment for #684 to #689).

use achart_abi::commands::Command as AppCommand;
use achart_abi::shell::{Installed, ToolPlugin};
use achart_core::WindowId;
use achart_draw::input::Modifiers;
use achart_host::{Chord, ChordKey, Commands, Keybinding, read_manifest};

use super::{App, SHELL};
use crate::host::tests::wasm;
use crate::keymap::{Platform, chord_label};
use crate::{DesktopError, KeyOverrides, Keymap};

/// The trendline tool plugin's id, and its name: it declares no display name.
const TRENDLINE: &str = "achart.trendline";

/// An app with the test shell, the trendline tool loaded and Installed sent with no commands.
fn app_with_trendline(test: &str) -> App {
    let mut app = App::new(test, true);
    let id = app
        .host
        .load_tool_plugin(&wasm("achart-plugin-trendline"))
        .unwrap();
    assert_eq!(id, TRENDLINE);
    app.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    app
}

/// What the test shell logs for its `report` command, run in window 0.
fn reported(app: &mut App) -> String {
    let _cleared = app.host.logs().take();
    assert!(app.host.shell_command(WindowId(0), "report"));
    let lines: Vec<String> = app
        .host
        .logs()
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(lines.len(), 1, "one report: {lines:?}");
    lines.into_iter().next().unwrap()
}

#[test]
fn installed_labels_each_chord_for_this_platform() {
    let mut app = App::new("shell-chord-labels", true);
    let chord = |shift: bool, key: &str| Chord {
        modifiers: if shift {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        },
        primary: true,
        key: ChordKey::Character(key.into()),
    };
    let chords = [chord(false, "k"), chord(true, "p")];
    let commands = Commands {
        commands: vec![AppCommand::new("palette", "Command palette")],
        keybindings: chords
            .iter()
            .map(|chord| Keybinding {
                chord: chord.clone(),
                command: "palette".into(),
            })
            .collect(),
        menu: Vec::new(),
    };
    let keymap = Keymap::new(&commands, &[], &KeyOverrides::default());
    let installed = app.host.installed(&commands, &keymap, &[]);
    let listed = &installed.commands[0];
    assert_eq!(listed.chords, chords, "the keymap's order");
    let labels: Vec<String> = chords
        .iter()
        .map(|chord| chord_label(chord, Platform::current()))
        .collect();
    assert_eq!(listed.chord_labels, labels, "one label a chord, in order");

    app.host.shell_installed(&commands, &keymap, &[]);
    assert!(
        reported(&mut app).contains(&format!("palette={}", labels[0])),
        "the shell got the first label as the shortcut"
    );
}

#[test]
fn installed_lists_the_tool_plugins_and_the_active_tool() {
    let mut app = app_with_trendline("shell-tools");
    let sent = app.host.shell_installed_sent().unwrap();
    assert_eq!(
        sent.tools,
        [ToolPlugin {
            plugin: TRENDLINE.into(),
            name: TRENDLINE.into(),
        }]
    );
    assert_eq!(sent.active_tool, None, "no tool is active yet");
    assert_eq!(
        reported(&mut app),
        format!("tools: {TRENDLINE}={TRENDLINE}; active: -; shortcuts: ")
    );

    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert_eq!(app.host.active_tool(), Some(TRENDLINE));
    assert!(reported(&mut app).contains(&format!("active: {TRENDLINE};")));
}

#[test]
fn changing_the_active_tool_sends_installed_again() {
    let mut app = app_with_trendline("shell-active-tool");
    let (key, _) = app.chart_window();
    app.draw(key);
    let views = app.host.shell_views();
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(
        app.host
            .shell_installed_sent()
            .unwrap()
            .is_active_tool(TRENDLINE)
    );
    app.draw(key);
    assert_eq!(app.host.shell_views(), views + 1, "the shell draws again");

    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views + 1,
        "the same tool again sends nothing"
    );

    app.host.set_active_tool(None).unwrap();
    assert_eq!(app.host.shell_installed_sent().unwrap().active_tool, None);
    app.draw(key);
    assert_eq!(app.host.shell_views(), views + 2, "no tool sends it again");
}

#[test]
fn only_a_loaded_tool_plugin_becomes_active() {
    let mut app = app_with_trendline("shell-unknown-tool");
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    for (tool, case) in [("achart.ray", "not loaded"), (SHELL, "loaded, not a tool")] {
        assert!(
            matches!(
                app.host.set_active_tool(Some(tool)),
                Err(DesktopError::NotATool(id)) if id == tool
            ),
            "{case}"
        );
    }
    assert_eq!(
        app.host.active_tool(),
        Some(TRENDLINE),
        "it stays as it was"
    );
}

#[test]
fn only_a_tool_plugin_loads_as_one() {
    let mut app = app_with_trendline("shell-load-tool");
    let shell = wasm("achart-test-plugin-shell");
    let id = read_manifest(&shell).unwrap().id;
    assert!(matches!(
        app.host.load_tool_plugin(&shell),
        Err(DesktopError::NotATool(refused)) if refused == id
    ));
    assert!(matches!(
        app.host.load_tool_plugin(&wasm("achart-plugin-trendline")),
        Err(DesktopError::AlreadyLoaded(refused)) if refused == TRENDLINE
    ));
    let installed = app
        .host
        .installed(&Commands::default(), &Keymap::default(), &[]);
    assert_eq!(installed.tools.len(), 1, "{installed:?}");
}

#[test]
fn a_restarted_shell_gets_the_active_tool() {
    let mut app = app_with_trendline("shell-restart-tool");
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert!(app.host.restart_shell_in_place());
    assert!(
        reported(&mut app).contains(&format!("active: {TRENDLINE};")),
        "the new instance got the Installed with it"
    );
}

#[test]
fn a_tool_the_shell_hasnt_heard_of_stays_unmarked_until_installed() {
    let mut app = App::new("shell-tool-later", true);
    app.host
        .load_tool_plugin(&wasm("achart-plugin-trendline"))
        .unwrap();
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    assert_eq!(app.host.shell_failure(), None, "nothing it can't decode");
    let sent: &Installed = app.host.shell_installed_sent().unwrap();
    assert_eq!(
        (sent.tools.len(), sent.active_tool.as_deref()),
        (0, None),
        "its Installed doesn't list the tool"
    );

    app.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    assert!(
        app.host
            .shell_installed_sent()
            .unwrap()
            .is_active_tool(TRENDLINE)
    );
}
