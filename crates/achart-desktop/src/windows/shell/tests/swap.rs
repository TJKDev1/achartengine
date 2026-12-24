//! Tests of the shell app setting, session shell-state map, and swapping shells (#333, ADR 0064).

use std::collections::BTreeMap;

use achart_abi::Settings;
use achart_abi::manifest::{Role, StaticManifest};
use achart_abi::settings_schema::ToSchema as _;
use achart_core::WindowId;
use achart_host::settings_schema::StaticSettingsSchema;
use achart_host::{Commands, with_section};

use super::{App, SHELL, SIZE, alone, press, texts};
use crate::host::tests::wasm;
use crate::tests::empty_folder;
use crate::{
    DesktopError, Keymap, Preferences, SHELL as SHELL_GROUP, SHELL_SETTING, ShellChoice,
    ShellContext, shell_field,
};

/// A second shell plugin id created by patching `achart-test-plugin-shell`'s manifest.
pub(super) const SHELL_B: &str = "test.shell.b";

/// Builds a copy of the test shell WASM with plugin id `SHELL_B`.
pub(super) fn shell_b_wasm() -> Vec<u8> {
    const MANIFEST_B: StaticManifest = StaticManifest {
        id: SHELL_B,
        version: "0.1.0",
        roles: &[Role::Shell],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    let manifest_bytes = MANIFEST_B.encode::<{ MANIFEST_B.encoded_len() }>().unwrap();
    with_section(
        &wasm("achart-test-plugin-shell"),
        achart_abi::manifest::SECTION,
        &manifest_bytes,
    )
    .unwrap()
}

pub(super) fn load_shell_b(app: &mut App) {
    let bytes = shell_b_wasm();
    app.host.load_plugin(&bytes, &[]).unwrap();
}

#[test]
fn shell_setting_round_trips_through_preferences_and_resets() {
    const CUSTOM_FIELDS: [achart_host::settings_schema::StaticField; 1] = [shell_field(SHELL)];
    const CUSTOM_GROUP: achart_host::settings_schema::StaticGroup =
        achart_host::settings_schema::StaticGroup::inputs("Shell", &CUSTOM_FIELDS);

    let schema = StaticSettingsSchema::new(&[SHELL_GROUP]).to_schema();
    let folder = empty_folder("shell-setting-prefs");
    let path = folder.join("preferences.txt");
    let mut prefs = Preferences::open(&path).unwrap();

    // Unset reads as None.
    assert_eq!(
        ShellChoice::from_settings(&prefs.app(&schema)),
        ShellChoice::None
    );
    assert_eq!(ShellChoice::None.value(), "");
    assert_eq!(ShellChoice::None.as_plugin(), None);
    assert_eq!(ShellChoice::from_value("   "), ShellChoice::None);

    // Saving a plugin choice writes and reloads cleanly.
    let chosen = ShellChoice::Plugin(SHELL.to_owned());
    assert_eq!(chosen.value(), SHELL);
    assert_eq!(chosen.as_plugin(), Some(SHELL));
    assert_eq!(
        ShellChoice::from_settings(&chosen.write(Settings::new())),
        chosen
    );
    chosen.save(&mut prefs, &schema).unwrap();
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(ShellChoice::from_settings(&reopened.app(&schema)), chosen);

    // Saving None writes empty and reloads as None.
    ShellChoice::None.save(&mut prefs, &schema).unwrap();
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(
        ShellChoice::from_settings(&reopened.app(&schema)),
        ShellChoice::None
    );

    // Custom default via `shell_field`.
    let custom_schema = StaticSettingsSchema::new(&[CUSTOM_GROUP]).to_schema();
    // Explicit None overrides custom default until reset.
    assert_eq!(
        ShellChoice::from_settings(&prefs.app(&custom_schema)),
        ShellChoice::None
    );
    ShellChoice::reset(&mut prefs).unwrap();
    assert_eq!(
        ShellChoice::from_settings(&prefs.app(&custom_schema)),
        ShellChoice::Plugin(SHELL.to_owned())
    );
    assert_eq!(SHELL_SETTING, "shell");
}

#[test]
fn swapping_shells_saves_and_restores_state_while_preserving_windows_charts_and_panels() {
    let mut app = App::new("shell-swap-state", true);
    load_shell_b(&mut app);
    assert_eq!(
        app.host.installed_shells(),
        vec![SHELL.to_owned(), SHELL_B.to_owned()]
    );

    let (win1, left, right) = app.two_charts();
    let panel = app.panel(win1);
    let (win2, solo) = app.chart_window();
    app.draw(win1);
    app.draw(win2);

    // In Shell A, select ETH alone in win1.
    app.click(win1, "ETH 1h");
    assert!(!app.has_divider(win1));

    // Swap to Shell B: Shell A's state saves; windows, charts and panels stay intact.
    let theme = app.theme.clone();
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&theme, &commands, &keymap, &[]);
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL_B.to_owned()), &ctx)
        .unwrap();
    assert_eq!(app.host.shell(), Some(SHELL_B));
    assert_eq!(
        app.host.shell_choice(),
        ShellChoice::Plugin(SHELL_B.to_owned())
    );
    assert_eq!(
        app.host.shell_state(SHELL),
        Some(alone(&[(win1, right)]).as_slice())
    );
    assert_eq!(app.host.shell_state(SHELL_B), None);
    assert!(app.windows.follow_shell(&app.host));
    assert_eq!(app.windows.keys(), vec![win1, win2]);
    assert_eq!(app.windows.window(win1).unwrap().panels(), &[panel]);
    assert_eq!(app.windows.shown_charts(win2), vec![solo]);

    // Shell B starts fresh, then selects BTC alone in win1.
    assert!(app.has_divider(win1));
    app.click(win1, "BTC 1h");
    assert!(!app.has_divider(win1));
    app.input(win1, &press(100.0, 200.0));
    assert_eq!(app.focus(win1), Some(left));

    // Swap back to Shell A: restores ETH alone from the session map.
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL.to_owned()), &ctx)
        .unwrap();
    assert_eq!(
        app.host.shell_state(SHELL_B),
        Some(alone(&[(win1, left)]).as_slice())
    );
    assert!(app.windows.follow_shell(&app.host));
    assert!(!app.has_divider(win1));
    app.input(win1, &press(100.0, 200.0));
    assert_eq!(app.focus(win1), Some(right));

    // Swap back to Shell B: restores BTC alone.
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL_B.to_owned()), &ctx)
        .unwrap();
    app.windows.follow_shell(&app.host);
    assert!(!app.has_divider(win1));
    app.input(win1, &press(100.0, 200.0));
    assert_eq!(app.focus(win1), Some(left));
}

#[test]
fn swapping_to_unknown_or_non_shell_keeps_running_shell() {
    let mut app = App::new("shell-swap-invalid", true);
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&app.theme, &commands, &keymap, &[]);
    let debug = format!("{ctx:?}");
    assert!(
        debug.contains("ShellContext") && debug.contains("has_actions"),
        "{debug}"
    );
    assert!(matches!(
        app.host
            .swap_shell(&ShellChoice::Plugin("no.such.shell".into()), &ctx),
        Err(DesktopError::UnknownPlugin(_))
    ));
    assert!(matches!(
        app.host
            .swap_shell(&ShellChoice::Plugin("test.panel".into()), &ctx),
        Err(DesktopError::NotAShell(_))
    ));
    assert_eq!(app.host.shell(), Some(SHELL));
    assert_eq!(app.host.shell_failure(), None);
}

#[test]
fn failed_save_during_swap_keeps_previous_state_and_completes_swap() {
    for fault in ["fail-save", "bloat", "trap-save"] {
        let mut app = App::new(&format!("shell-swap-{fault}"), true);
        load_shell_b(&mut app);
        let (key, left, right) = app.two_charts();
        let previous = alone(&[(key, right)]);
        app.host.set_shell_state(SHELL, Some(previous.clone()));
        app.draw(key);
        // Change Shell A's live state to `left`, then arm the Save fault.
        app.click(key, "BTC 1h");
        assert!(app.host.shell_command(WindowId(key.0), fault));

        let commands = Commands::default();
        let keymap = Keymap::default();
        let ctx = ShellContext::new(&app.theme, &commands, &keymap, &[]);
        app.host
            .swap_shell(&ShellChoice::Plugin(SHELL_B.to_owned()), &ctx)
            .unwrap();
        assert_eq!(
            app.host.shell(),
            Some(SHELL_B),
            "{fault}: swap still completes"
        );
        assert_eq!(
            app.host.shell_failure(),
            None,
            "{fault}: new shell is healthy"
        );
        assert_eq!(
            app.host.shell_state(SHELL),
            Some(previous.as_slice()),
            "{fault}: previous saved state kept in session map"
        );

        // Swapping back restores the preserved previous state (`right` alone, not `left`).
        app.host
            .swap_shell(&ShellChoice::Plugin(SHELL.to_owned()), &ctx)
            .unwrap();
        app.windows.follow_shell(&app.host);
        app.draw(key);
        app.input(key, &press(100.0, 200.0));
        assert_eq!(
            app.focus(key),
            Some(right),
            "{fault}: restored preserved state"
        );
        let _ = left;
    }
}

#[test]
fn picking_none_shows_plain_window_bar_without_notice_while_no_shell_app_omits_bar() {
    // An app that never enables shells shows the plain window WITHOUT the host bar.
    let mut no_shell = App::new("no-shell-app", false);
    assert!(!no_shell.host.uses_shells());
    assert_eq!(no_shell.host.shell_choice(), ShellChoice::None);
    assert!(!no_shell.host.save_shell_state());
    let (key, _) = no_shell.chart_window();
    let drawn = no_shell.draw(key);
    let labels = texts(&drawn);
    assert!(!labels.contains(&"Charts".to_owned()), "{labels:?}");
    assert!(!labels.contains(&"None".to_owned()), "{labels:?}");
    assert!(!labels.contains(&"Restart".to_owned()), "{labels:?}");

    // Swapping to ShellChoice::None saves state, stops the shell, and shows the host bar with no
    // failure notice.
    let mut app = App::new("shell-none-mode", true);
    let (key, _, right) = app.two_charts();
    let _panel = app.panel(key);
    app.draw(key);
    app.click(key, "ETH 1h");
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&app.theme, &commands, &keymap, &[]);
    let debug = format!("{ctx:?}");
    assert!(
        debug.contains("ShellContext") && debug.contains("has_actions"),
        "{debug}"
    );
    app.host.swap_shell(&ShellChoice::None, &ctx).unwrap();
    assert!(app.host.uses_shells());
    assert_eq!(app.host.shell(), None);
    assert_eq!(app.host.shell_choice(), ShellChoice::None);
    assert_eq!(app.host.shell_failure(), None);
    assert_eq!(
        app.host.shell_state(SHELL),
        Some(alone(&[(key, right)]).as_slice()),
        "state saved before stopping to None"
    );

    let drawn = app.draw(key);
    let labels = texts(&drawn);
    assert!(labels.contains(&"Charts".to_owned()), "{labels:?}");
    assert!(labels.contains(&"Clicks".to_owned()), "{labels:?}");
    assert!(labels.contains(&"None".to_owned()), "{labels:?}");
    assert!(
        !labels
            .iter()
            .any(|text| text.starts_with(&format!("{SHELL} "))),
        "no failure notice in None mode: {labels:?}"
    );
    assert!(!labels.contains(&"Restart".to_owned()), "{labels:?}");
    assert!(!labels.contains(&"Reset layout".to_owned()), "{labels:?}");
    assert!(!labels.contains(&"Return".to_owned()), "{labels:?}");
    assert!(app.has_divider(key), "chart layout fills content area");

    // Charts below the host bar take input cleanly.
    let _ = app.input(key, &press(600.0, 200.0));
    assert_eq!(app.focus(key), Some(right));
}

#[test]
fn shell_states_map_round_trips_through_workspace_save_and_open() {
    let mut app = App::new("shell-workspace-map", true);
    let (key, _, right) = app.two_charts();
    app.draw(key);
    app.click(key, "ETH 1h");
    assert!(app.host.save_shell_state());
    app.host.set_shell_state(SHELL_B, Some(vec![7, 8, 9]));
    let expected = BTreeMap::from([
        (SHELL.to_owned(), alone(&[(key, right)])),
        (SHELL_B.to_owned(), vec![7, 8, 9]),
    ]);
    assert_eq!(app.host.shell_states(), &expected);

    let folder = empty_folder("shell-workspace-saved");
    app.host
        .save_workspace(&folder, &app.windows.saved())
        .unwrap();

    // Reopen into a fresh host: `shell_states` restores the map for #309.
    let mut reopened = App::new("shell-workspace-reopen", false);
    let _opened = reopened.host.open_workspace(&folder).unwrap();
    assert_eq!(reopened.host.shell_states(), &expected);

    // Removing a state entry via `set_shell_state(..., None)` removes only that key.
    reopened.host.set_shell_state(SHELL_B, None);
    assert_eq!(reopened.host.shell_state(SHELL_B), None);
    assert_eq!(
        reopened.host.shell_state(SHELL),
        Some(alone(&[(key, right)]).as_slice())
    );
    let _ = SIZE;
}

#[test]
fn a_workspace_save_asks_the_running_shell_for_its_state() {
    for fault in ["fail-save", "trap-save"] {
        let mut app = App::new(&format!("shell-workspace-ask-{fault}"), true);
        load_shell_b(&mut app);
        let (key, _, right) = app.two_charts();
        app.host.set_shell_state(SHELL_B, Some(vec![7, 8, 9]));
        app.draw(key);
        app.click(key, "ETH 1h");
        let folder = empty_folder(&format!("shell-workspace-asked-{fault}"));
        app.host
            .save_workspace(&folder, &app.windows.saved())
            .unwrap();
        let expected = BTreeMap::from([
            (SHELL.to_owned(), alone(&[(key, right)])),
            (SHELL_B.to_owned(), vec![7, 8, 9]),
        ]);
        let mut reopened = App::new(&format!("shell-workspace-ask-{fault}-reopen"), false);
        let _opened = reopened.host.open_workspace(&folder).unwrap();
        assert_eq!(
            reopened.host.shell_states(),
            &expected,
            "{fault}: the save asked the shell, and kept the other shell's state"
        );

        app.click(key, "BTC 1h");
        assert!(app.host.shell_command(WindowId(key.0), fault));
        app.host
            .save_workspace(&folder, &app.windows.saved())
            .unwrap();
        let mut again = App::new(&format!("shell-workspace-ask-{fault}-again"), false);
        let _opened = again.host.open_workspace(&folder).unwrap();
        assert_eq!(
            again.host.shell_states(),
            &expected,
            "{fault}: a failed Save keeps the previous state, and the save goes on"
        );
    }
}

#[test]
fn opening_a_workspace_starts_the_running_shell_with_its_saved_state() {
    let mut app = App::new("shell-workspace-open-restart", true);
    let (key, _, right) = app.two_charts();
    app.draw(key);
    app.click(key, "ETH 1h");
    let folder = empty_folder("shell-workspace-open-saved");
    app.host
        .save_workspace(&folder, &app.windows.saved())
        .unwrap();
    let saved = alone(&[(key, right)]);
    let started = app.host.running_shell();

    app.click(key, "BTC 1h");
    let _opened = app.host.open_workspace(&folder).unwrap();
    assert_ne!(app.host.running_shell(), started, "the shell started again");
    assert!(app.host.save_shell_state());
    assert_eq!(
        app.host.shell_state(SHELL),
        Some(saved.as_slice()),
        "the shell runs the opened state, not the one it had before"
    );

    let unshelled = empty_folder("shell-workspace-open-none");
    let mut plain = App::new("shell-workspace-open-plain", false);
    plain
        .host
        .save_workspace(&unshelled, &plain.windows.saved())
        .unwrap();
    let _opened = app.host.open_workspace(&unshelled).unwrap();
    assert!(app.host.save_shell_state());
    assert_eq!(
        app.host.shell_state(SHELL),
        Some([].as_slice()),
        "a workspace without the shell's state starts it with none"
    );
}
