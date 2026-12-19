//! Tests of the palette's rows from a host and of running a picked command row (#500).

use achart_abi::commands::{Command as AbiCommand, CommandFlags, Keybinding};
use achart_abi::settings_schema::{Field, FieldKind, Group, GroupRole, Importance, SettingsSchema};
use achart_abi::{Setting, Settings};
use achart_core::Timestamp;
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent};
use achart_host::{Commands, InvokeError, read_manifest};
use achart_palette::{History, NoIntents, QueryContext};

use super::{App, SHELL};
use crate::YourDefaults;
use crate::host::tests::{no_settings, wasm};
use crate::keymap::{KeyOverrides, Keymap, Platform, PrimaryModifier, chord_from_text};
use crate::trust::tests::Halves;
use crate::{
    CommandRun, PaletteAction, PaletteContext, PaletteEffect, PaletteLayer, PaletteSources,
    ShellEffect, run_palette_command,
};

const PANEL: &str = "test.panel";

fn app_commands() -> Commands {
    Commands {
        commands: vec![
            AbiCommand::new("mark", "Mark the crosshair"),
            AbiCommand::new("palette", "Open the palette"),
        ],
        keybindings: vec![Keybinding {
            chord: chord_from_text("primary+m").unwrap(),
            command: "mark".into(),
        }],
        menu: Vec::new(),
    }
}

/// A command of the panel plugin that takes a period from 1 to 10.
fn smooth() -> AbiCommand {
    let period = Field {
        name: "period".into(),
        label: "Period".into(),
        kind: FieldKind::Int {
            default: 3,
            min: 1,
            max: 10,
            step: 1,
            slider: None,
            unit: String::new(),
        },
        importance: Importance::Primary,
        help: String::new(),
        when: None,
        local: false,
        aliases: Vec::new(),
        keywords: Vec::new(),
    };
    AbiCommand::new("smooth", "Smooth").with_parameters(SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: "Inputs".into(),
            role: GroupRole::Inputs,
            fields: vec![period],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    })
}

fn period(value: i64) -> Settings {
    Settings::new().with("period", Setting::Int(value))
}

#[test]
fn the_sources_list_the_apps_and_the_loaded_plugins_commands() {
    let app = App::new("palette-sources", true);
    let commands = app_commands();
    let keymap = Keymap::with_primary(
        &commands,
        &app.host.bus().commands(),
        &KeyOverrides::new(),
        PrimaryModifier::Control,
    );
    let sources = PaletteSources::commands(&app.host, &commands, &keymap, Platform::Windows);

    let app_ids: Vec<&str> = sources
        .app_commands
        .iter()
        .map(|command| command.command.id.as_str())
        .collect();
    assert_eq!(app_ids, ["mark"], "the palette's own command isn't a row");
    assert_eq!(
        sources.app_commands[0].shortcut.as_deref(),
        Some("Ctrl+M"),
        "with its chord as the platform shows it"
    );

    let shell = sources
        .plugin_commands
        .iter()
        .find(|command| command.command.id == "open-palette")
        .expect("the shell's commands are rows");
    assert_eq!(shell.plugin_id, SHELL);
    assert!(!shell.plugin_name.is_empty());
    assert_eq!(shell.manifest.id, SHELL);
    assert!(
        sources
            .plugin_commands
            .iter()
            .all(|command| command.plugin_id == SHELL),
        "the panel plugin offers no commands"
    );
    assert_eq!(
        sources.sources().plugin_commands.len(),
        sources.plugin_commands.len()
    );
    assert_eq!(sources.sources().app_commands.len(), 1);

    // A plugin the host holds no manifest for offers no rows.
    app.host.bus().install_commands(
        "test.unknown",
        Commands {
            commands: vec![AbiCommand::new("ghost", "Ghost")],
            ..Commands::default()
        },
    );
    let sources = PaletteSources::commands(&app.host, &commands, &keymap, Platform::Windows);
    assert!(
        sources
            .plugin_commands
            .iter()
            .all(|command| command.plugin_id != "test.unknown")
    );
}

#[test]
fn command_rows_carry_each_toggles_state() {
    let mut app = App::new("palette-toggles", false);
    let bytes = wasm("achart-test-plugin-marker");
    let manifest = read_manifest(&bytes).unwrap();
    app.host.load_plugin(&bytes, &manifest.permissions).unwrap();
    // The marker reports its toggle on when its node is built.
    let _marker = app
        .host
        .add_node("test.marker", no_settings(), YourDefaults::none())
        .unwrap();
    let commands = Commands {
        commands: vec![
            AbiCommand::new("crosshair", "Crosshair").with_flags(CommandFlags::TOGGLE),
            AbiCommand::new("mark", "Mark the crosshair"),
        ],
        ..Commands::default()
    };
    app.host.set_app_command_state("crosshair", Some(true));
    let keymap = Keymap::default();
    let sources = PaletteSources::commands(&app.host, &commands, &keymap, Platform::Windows);
    let app_state = |id: &str| {
        sources
            .app_commands
            .iter()
            .find(|command| command.command.id == id)
            .unwrap()
            .toggled_on
    };
    assert_eq!(app_state("crosshair"), Some(true));
    assert_eq!(app_state("mark"), None, "not a toggle");
    let marker_state = |id: &str| {
        sources
            .plugin_commands
            .iter()
            .find(|command| command.plugin_id == "test.marker" && command.command.id == id)
            .unwrap()
            .toggled_on
    };
    assert_eq!(marker_state("show-marks"), Some(true));
    assert_eq!(marker_state("mark"), None, "not a toggle");
}

#[test]
fn a_picked_shell_command_row_runs_in_the_shell() {
    let mut app = App::new("palette-runs-shell", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    let commands = app_commands();
    let keymap = Keymap::with_primary(
        &commands,
        &app.host.bus().commands(),
        &KeyOverrides::new(),
        PrimaryModifier::Control,
    );
    let sources = PaletteSources::commands(&app.host, &commands, &keymap, Platform::Windows);
    let sources = sources.sources();
    let history = History::new();
    let context = PaletteContext {
        rows: QueryContext {
            sources: &sources,
            intents: &NoIntents,
            history: &history,
            now: Timestamp(1),
        },
        keymap: &keymap,
        theme: &app.theme,
        measure: &Halves,
    };

    let mut layer = PaletteLayer::new();
    assert!(layer.open(key, None, None, &context.rows).is_empty());
    drop(layer.draw(key, super::SIZE, &context));
    let typed = TextEvent::Commit("open the command palette".into());
    assert!(layer.text(key, &typed, &context).used);
    let enter = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Enter),
        unmodified: Key::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    });
    let picked = layer.input(key, &enter, &context);
    let action = PaletteAction::RunPluginCommand {
        plugin: SHELL.into(),
        command: "open-palette".into(),
        arguments: None,
    };
    assert_eq!(
        picked.effects,
        vec![
            PaletteEffect::Activate(action.clone()),
            PaletteEffect::Close
        ]
    );

    let run = run_palette_command(&mut app.windows, &mut app.host, key, &action);
    assert_eq!(run, Some(Ok(CommandRun::Shell { redraw: true })));
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::OpenPalette {
            window: key,
            scope: None,
            anchor: None,
        }],
        "the shell ran its command"
    );
}

#[test]
fn a_shell_command_row_runs_without_its_arguments() {
    let mut app = App::new("palette-shell-arguments", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    // A shell call carries no arguments, so the shell runs the command without them.
    let with_arguments = PaletteAction::RunPluginCommand {
        plugin: SHELL.into(),
        command: "open-palette".into(),
        arguments: Some(period(2)),
    };
    let run = run_palette_command(&mut app.windows, &mut app.host, key, &with_arguments);
    assert_eq!(run, Some(Ok(CommandRun::Shell { redraw: true })));
    assert_eq!(app.windows.take_shell_effects().len(), 1);
}

#[test]
fn a_picked_plugin_command_row_goes_on_the_bus_with_its_arguments() {
    let mut app = App::new("palette-runs-plugin", false);
    let (key, _) = app.chart_window();
    app.host.bus().install_commands(
        PANEL,
        Commands {
            commands: vec![smooth()],
            ..Commands::default()
        },
    );
    let run = |app: &mut App, arguments| {
        let action = PaletteAction::RunPluginCommand {
            plugin: PANEL.into(),
            command: "smooth".into(),
            arguments,
        };
        run_palette_command(&mut app.windows, &mut app.host, key, &action)
    };
    assert_eq!(run(&mut app, None), Some(Ok(CommandRun::Queued)));
    assert_eq!(run(&mut app, Some(period(4))), Some(Ok(CommandRun::Queued)));
    assert!(
        matches!(
            run(&mut app, Some(period(40))),
            Some(Err(InvokeError::InvalidArguments(_)))
        ),
        "the bus checks the arguments against the command's parameters"
    );
    let unknown = PaletteAction::RunPluginCommand {
        plugin: "test.missing".into(),
        command: "smooth".into(),
        arguments: Some(period(4)),
    };
    assert_eq!(
        run_palette_command(&mut app.windows, &mut app.host, key, &unknown),
        Some(Err(InvokeError::UnknownCommand))
    );

    let app_row = PaletteAction::RunAppCommand {
        command: "mark".into(),
        arguments: None,
    };
    assert_eq!(
        run_palette_command(&mut app.windows, &mut app.host, key, &app_row),
        Some(Ok(CommandRun::App)),
        "the app runs its own"
    );
    assert_eq!(
        run_palette_command(&mut app.windows, &mut app.host, key, &PaletteAction::NoOp),
        None
    );
}
