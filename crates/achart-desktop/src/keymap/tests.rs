use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_host::{
    Bus, Chord, ChordKey, Command, Commands, InvokeError, Keybinding, PluginCommands,
};

use super::*;

fn chord(text: &str) -> Chord {
    chord_from_text(text).unwrap()
}

/// Commands with the ids in `ids`, each bound to the chord beside it, if any.
fn commands(ids: &[(&str, Option<&str>)]) -> Commands {
    Commands {
        commands: ids.iter().map(|&(id, _)| Command::new(id, id)).collect(),
        keybindings: ids
            .iter()
            .filter_map(|&(id, text)| {
                Some(Keybinding {
                    chord: chord(text?),
                    command: id.into(),
                })
            })
            .collect(),
        menu: Vec::new(),
    }
}

fn plugin(id: &str, ids: &[(&str, Option<&str>)]) -> PluginCommands {
    PluginCommands {
        plugin: id.into(),
        commands: commands(ids),
    }
}

fn app_command(id: &str) -> CommandRef {
    CommandRef {
        owner: Owner::App,
        command: id.into(),
    }
}

fn plugin_command(plugin: &str, id: &str) -> CommandRef {
    CommandRef {
        owner: Owner::Plugin(plugin.into()),
        command: id.into(),
    }
}

/// A key going down, on a platform that reports no unmodified key.
fn press(modifiers: Modifiers, key: Key) -> KeyEvent {
    press_typing(modifiers, key.clone(), key)
}

/// A key going down that types `key`, and `unmodified` with no modifier held.
fn press_typing(modifiers: Modifiers, key: Key, unmodified: Key) -> KeyEvent {
    KeyEvent {
        key,
        unmodified,
        state: KeyState::Pressed,
        modifiers,
    }
}

fn typed(text: &str) -> Key {
    Key::Character(text.into())
}

/// The command each chord in `texts` runs, by its id, or `-` for none.
fn runs(keymap: &Keymap, texts: &[&str]) -> Vec<String> {
    texts
        .iter()
        .map(|text| {
            let Chord { modifiers, key, .. } = keymap.primary.resolve(&chord(text));
            let key = match key {
                ChordKey::Named(named) => Key::Named(named),
                ChordKey::Character(character) => Key::Character(character),
            };
            keymap
                .command_for(&press(modifiers, key))
                .map_or_else(|| "-".into(), |command| command.command.clone())
        })
        .collect()
}

#[test]
fn the_app_beats_plugins_and_plugins_go_by_id() {
    let app = commands(&[("app-k", Some("control+k"))]);
    let plugins = [
        // Listed out of order: the keymap sorts them.
        plugin(
            "b.plugin",
            &[("b-k", Some("control+k")), ("b-j", Some("j"))],
        ),
        plugin("a.plugin", &[("a-j", Some("j")), ("a-l", Some("l"))]),
    ];
    let keymap = Keymap::new(&app, &plugins, &KeyOverrides::new());
    assert_eq!(
        runs(&keymap, &["control+k", "j", "l"]),
        ["app-k", "a-j", "a-l"]
    );
    assert_eq!(
        keymap
            .bindings()
            .iter()
            .map(|b| &b.command)
            .collect::<Vec<_>>(),
        [
            &app_command("app-k"),
            &plugin_command("a.plugin", "a-j"),
            &plugin_command("a.plugin", "a-l"),
        ],
        "bindings in order"
    );
    let shadowed: Vec<_> = keymap.shadowed().iter().map(|b| &b.command).collect();
    assert_eq!(
        shadowed,
        [
            &plugin_command("b.plugin", "b-k"),
            &plugin_command("b.plugin", "b-j"),
        ]
    );
    assert!(
        keymap
            .bindings()
            .iter()
            .all(|binding| binding.bound_by == BoundBy::Declared)
    );
}

#[test]
fn the_user_rebinds_and_unbinds_chords() {
    let app = commands(&[("app-k", Some("control+k")), ("app-m", None)]);
    let plugins = [plugin(
        "a.plugin",
        &[("a-j", Some("j")), ("a-l", Some("l"))],
    )];
    let mut overrides = KeyOverrides::new();
    overrides.set(chord("control+k"), Some(plugin_command("a.plugin", "a-l")));
    overrides.set(chord("j"), None);
    overrides.set(chord("m"), Some(app_command("app-m")));
    let keymap = Keymap::new(&app, &plugins, &overrides);
    assert_eq!(
        runs(&keymap, &["control+k", "j", "l", "m"]),
        ["a-l", "-", "a-l", "app-m"]
    );
    let user: Vec<_> = keymap
        .bindings()
        .iter()
        .filter(|binding| binding.bound_by == BoundBy::User)
        .map(|binding| binding.command.command.as_str())
        .collect();
    assert_eq!(user, ["a-l", "app-m"]);
    let shadowed: Vec<_> = keymap
        .shadowed()
        .iter()
        .map(|b| b.command.command.as_str())
        .collect();
    assert_eq!(shadowed, ["app-k", "a-j"]);
}

#[test]
fn a_chord_bound_to_a_missing_command_runs_nothing() {
    let app = commands(&[("app-k", Some("k"))]);
    let plugins = [plugin("a.plugin", &[("a-j", Some("j"))])];
    let mut overrides = KeyOverrides::new();
    overrides.set(chord("k"), Some(plugin_command("gone.plugin", "x")));
    overrides.set(chord("j"), Some(plugin_command("a.plugin", "gone")));
    overrides.set(chord("x"), Some(app_command("gone")));
    let keymap = Keymap::new(&app, &plugins, &overrides);
    assert_eq!(runs(&keymap, &["k", "j", "x"]), ["-", "-", "-"]);
    assert_eq!(keymap.shadowed().len(), 2, "both declared chords lost");
}

#[test]
fn overrides_replace_and_reset() {
    let mut overrides = KeyOverrides::new();
    assert!(overrides.is_empty());
    overrides.set(chord("k"), None);
    overrides.set(chord("j"), None);
    overrides.set(chord("k"), Some(app_command("a")));
    assert!(!overrides.is_empty());
    assert_eq!(overrides.iter().count(), 2, "k replaced, not added");
    assert_eq!(
        overrides.get(&chord("k")).and_then(|o| o.command.clone()),
        Some(app_command("a"))
    );
    assert!(overrides.reset(&chord("k")));
    assert!(!overrides.reset(&chord("k")), "already reset");
    assert_eq!(overrides.get(&chord("k")), None);
    assert!(overrides.get(&chord("j")).is_some());
}

#[test]
fn a_key_matches_its_chord_exactly() {
    let app = commands(&[
        ("plain-k", Some("k")),
        ("control-shift-k", Some("control+shift+k")),
        ("home", Some("home")),
    ]);
    let keymap = Keymap::new(&app, &[], &KeyOverrides::new());
    let control_shift = Modifiers {
        shift: true,
        ..Modifiers::CONTROL
    };
    let cases = [
        (press(Modifiers::NONE, typed("k")), Some("plain-k")),
        // Caps Lock types an upper-case letter with no Shift.
        (press(Modifiers::NONE, typed("K")), Some("plain-k")),
        (press(control_shift, typed("K")), Some("control-shift-k")),
        (press(Modifiers::CONTROL, typed("k")), None),
        // Shift+K on a platform that reports no unmodified key.
        (press(Modifiers::SHIFT, typed("K")), None),
        (
            press(Modifiers::NONE, Key::Named(NamedKey::Home)),
            Some("home"),
        ),
        (press(Modifiers::NONE, Key::Named(NamedKey::End)), None),
        (press(Modifiers::NONE, Key::Other), None),
        (press(Modifiers::NONE, typed("h")), None),
        (
            KeyEvent {
                state: KeyState::Repeated,
                ..press(Modifiers::NONE, typed("k"))
            },
            None,
        ),
        (
            KeyEvent {
                state: KeyState::Released,
                ..press(Modifiers::NONE, typed("k"))
            },
            None,
        ),
    ];
    for (key, expected) in cases {
        let command = keymap.command_for(&key).map(|c| c.command.as_str());
        assert_eq!(command, expected, "{key:?}");
    }
}

#[test]
fn a_character_matches_the_key_the_layout_gives_without_modifiers() {
    let app = commands(&[
        ("plain-k", Some("k")),
        ("shift-1", Some("shift+1")),
        ("shift-ampersand", Some("shift+&")),
        ("bang", Some("!")),
    ]);
    let keymap = Keymap::new(&app, &[], &KeyOverrides::new());
    let cases = [
        // Caps Lock where the platform reports the unmodified key.
        (
            press_typing(Modifiers::NONE, typed("K"), typed("k")),
            Some("plain-k"),
        ),
        // Shift+1 on a US layout types `!`.
        (
            press_typing(Modifiers::SHIFT, typed("!"), typed("1")),
            Some("shift-1"),
        ),
        // Shift and the `&` key on a French layout types `1`.
        (
            press_typing(Modifiers::SHIFT, typed("1"), typed("&")),
            Some("shift-ampersand"),
        ),
        // The `!` key of a French layout.
        (press(Modifiers::NONE, typed("!")), Some("bang")),
        (press(Modifiers::NONE, typed("1")), None),
    ];
    for (key, expected) in cases {
        let command = keymap.command_for(&key).map(|c| c.command.as_str());
        assert_eq!(command, expected, "{key:?}");
    }
}

#[test]
fn press_invokes_a_plugins_command_on_the_bus() {
    let bus = Bus::new();
    let marker = commands(&[("mark", Some("m"))]);
    bus.install_commands("a.plugin", marker.clone());
    let app = commands(&[("theme", Some("t"))]);
    let keymap = Keymap::new(&app, &bus.commands(), &KeyOverrides::new());

    let pressed = keymap.press(&press(Modifiers::NONE, typed("m")), &bus);
    assert_eq!(pressed, Ok(Some(&plugin_command("a.plugin", "mark"))));
    let pressed = keymap.press(&press(Modifiers::NONE, typed("t")), &bus);
    assert_eq!(pressed, Ok(Some(&app_command("theme"))));
    let pressed = keymap.press(&press(Modifiers::NONE, typed("x")), &bus);
    assert_eq!(pressed, Ok(None));

    // The keymap was built while the plugin was installed. Once it's gone, the bus refuses the
    // command, and the keymap says so.
    bus.remove_commands("a.plugin");
    let pressed = keymap.press(&press(Modifiers::NONE, typed("m")), &bus);
    assert_eq!(pressed, Err(InvokeError::UnknownCommand));
}

#[test]
fn only_the_apps_reserved_commands_are_reserved() {
    let app = commands(&[("save", Some("s")), ("theme", Some("t"))]);
    let plugins = [plugin("a.plugin", &[("save", Some("p"))])];
    let keymap = Keymap::new(&app, &plugins, &KeyOverrides::new());
    let reserved = |text: &str| {
        keymap
            .reserved(&press(Modifiers::NONE, typed(text)), &["save"])
            .cloned()
    };
    assert_eq!(reserved("s"), Some(app_command("save")));
    assert_eq!(reserved("t"), None, "the app's, not reserved");
    assert_eq!(reserved("p"), None, "a plugin's of the same id");
    assert_eq!(reserved("x"), None, "bound to nothing");
    let repeated = KeyEvent {
        state: KeyState::Repeated,
        ..press(Modifiers::NONE, typed("s"))
    };
    let released = KeyEvent {
        state: KeyState::Released,
        ..press(Modifiers::NONE, typed("s"))
    };
    assert_eq!(keymap.reserved(&repeated, &["save"]), None);
    assert_eq!(keymap.reserved(&released, &["save"]), None);
    assert!(keymap.is_reserved(&press(Modifiers::NONE, typed("s")), &["save"]));
    assert!(keymap.is_reserved(&repeated, &["save"]));
    assert!(keymap.is_reserved(&released, &["save"]));
    assert!(!keymap.is_reserved(&press(Modifiers::NONE, typed("t")), &["save"]));
    assert!(!keymap.is_reserved(&press(Modifiers::NONE, typed("p")), &["save"]));
    assert!(!keymap.is_reserved(&press(Modifiers::NONE, typed("x")), &["save"]));
}

/// Control and Meta, the primary modifier's resolutions, in a test's order.
const BOTH: [(PrimaryModifier, Modifiers, Modifiers); 2] = [
    (
        PrimaryModifier::Control,
        Modifiers::CONTROL,
        Modifiers::META,
    ),
    (PrimaryModifier::Meta, Modifiers::META, Modifiers::CONTROL),
];

#[test]
fn primary_is_control_or_meta_by_platform() {
    let app = commands(&[
        ("undo", Some("primary+z")),
        ("redo", Some("primary+shift+z")),
    ]);
    for (primary, held, other) in BOTH {
        let keymap = Keymap::with_primary(&app, &[], &KeyOverrides::new(), primary);
        let with_shift = |modifiers: Modifiers| Modifiers {
            shift: true,
            ..modifiers
        };
        let cases = [
            (press(held, typed("z")), Some("undo")),
            (press(with_shift(held), typed("Z")), Some("redo")),
            (press(other, typed("z")), None),
            (press(Modifiers::NONE, typed("z")), None),
            (press(with_shift(other), typed("Z")), None),
        ];
        for (key, expected) in cases {
            let command = keymap.command_for(&key).map(|c| c.command.as_str());
            assert_eq!(command, expected, "{primary:?}: {key:?}");
        }
        assert_eq!(
            keymap.bindings().first().map(|binding| &binding.chord),
            Some(&chord("primary+z")),
            "{primary:?}: a binding keeps `primary`"
        );
    }
}

#[test]
fn primary_claims_the_chord_it_stands_for() {
    let app = commands(&[("undo", Some("primary+z"))]);
    let plugins = [plugin(
        "a.plugin",
        &[("control-z", Some("control+z")), ("meta-z", Some("meta+z"))],
    )];
    // With each resolution, the plugin's command on the chord `primary+z` claims and on the
    // other.
    for ((primary, held, other), lost, won) in [
        (BOTH[0], "control-z", "meta-z"),
        (BOTH[1], "meta-z", "control-z"),
    ] {
        let keymap = Keymap::with_primary(&app, &plugins, &KeyOverrides::new(), primary);
        let shadowed: Vec<_> = keymap
            .shadowed()
            .iter()
            .map(|b| b.command.command.as_str())
            .collect();
        assert_eq!(shadowed, [lost], "{primary:?}");
        let command = |modifiers| {
            keymap
                .command_for(&press(modifiers, typed("z")))
                .map(|c| c.command.as_str())
        };
        assert_eq!(command(held), Some("undo"), "{primary:?}");
        assert_eq!(command(other), Some(won), "{primary:?}");

        // The user unbinding `primary+z` unbinds the chord it stands for, and only that one.
        let mut overrides = KeyOverrides::new();
        overrides.set(chord("primary+z"), None);
        let keymap = Keymap::with_primary(&app, &plugins, &overrides, primary);
        let command = |modifiers| {
            keymap
                .command_for(&press(modifiers, typed("z")))
                .map(|c| c.command.as_str())
        };
        assert_eq!(command(held), None, "{primary:?}: unbound");
        assert_eq!(command(other), Some(won), "{primary:?}");
    }
}

#[test]
fn resolving_keeps_a_chord_without_primary() {
    for (primary, held, _) in BOTH {
        assert_eq!(
            primary.resolve(&chord("primary+alt+k")),
            Chord {
                modifiers: Modifiers { alt: true, ..held },
                primary: false,
                key: ChordKey::Character("k".into()),
            }
        );
        for text in ["alt+k", "control+k", "meta+k", "k"] {
            assert_eq!(primary.resolve(&chord(text)), chord(text), "{text}");
        }
    }
}

#[test]
fn the_default_primary_is_this_platforms() {
    let expected = if cfg!(target_os = "macos") {
        PrimaryModifier::Meta
    } else {
        PrimaryModifier::Control
    };
    assert_eq!(PrimaryModifier::of_this_platform(), expected);
    assert_eq!(PrimaryModifier::default(), expected);
    let app = commands(&[("undo", Some("primary+z"))]);
    assert_eq!(
        Keymap::new(&app, &[], &KeyOverrides::new()),
        Keymap::with_primary(&app, &[], &KeyOverrides::new(), expected)
    );
    assert_eq!(Keymap::default().primary, expected);
}

#[test]
fn the_users_explicit_chord_beats_their_primary_one() {
    let app = commands(&[("undo", None), ("redo", None)]);
    for (primary, held, _) in BOTH {
        let explicit = if held == Modifiers::CONTROL {
            "control+z"
        } else {
            "meta+z"
        };
        // In either order in the file, the explicit chord wins the chord both stand for.
        for explicit_first in [true, false] {
            let mut overrides = KeyOverrides::new();
            let changes = [("primary+z", "undo"), (explicit, "redo")];
            let changes: Vec<_> = if explicit_first {
                changes.into_iter().rev().collect()
            } else {
                changes.into_iter().collect()
            };
            for (text, command) in &changes {
                overrides.set(chord(text), Some(app_command(command)));
            }
            let keymap = Keymap::with_primary(&app, &[], &overrides, primary);
            let case = format!("{primary:?}, explicit first: {explicit_first}");
            let command = keymap
                .command_for(&press(held, typed("z")))
                .map(|c| c.command.as_str());
            assert_eq!(command, Some("redo"), "{case}");
            let bound: Vec<_> = keymap.bindings().iter().map(|b| &b.chord).collect();
            assert_eq!(bound, [&chord(explicit)], "{case}");
            let shadowed: Vec<_> = keymap
                .shadowed()
                .iter()
                .map(|b| (&b.chord, b.command.command.as_str(), b.bound_by))
                .collect();
            assert_eq!(
                shadowed,
                [(&chord("primary+z"), "undo", BoundBy::User)],
                "{case}"
            );
        }
    }
}

#[test]
fn primary_and_the_other_modifier_are_two_user_chords() {
    let app = commands(&[("undo", None), ("redo", None)]);
    for (primary, held, other) in BOTH {
        let other_text = if other == Modifiers::CONTROL {
            "control+z"
        } else {
            "meta+z"
        };
        let mut overrides = KeyOverrides::new();
        overrides.set(chord("primary+z"), Some(app_command("undo")));
        overrides.set(chord(other_text), Some(app_command("redo")));
        let keymap = Keymap::with_primary(&app, &[], &overrides, primary);
        assert_eq!(keymap.primary(), primary);
        assert_eq!(keymap.bindings().len(), 2, "{primary:?}");
        assert!(keymap.shadowed().is_empty(), "{primary:?}");
        let command = |modifiers| {
            keymap
                .command_for(&press(modifiers, typed("z")))
                .map(|c| c.command.as_str())
        };
        assert_eq!(command(held), Some("undo"), "{primary:?}");
        assert_eq!(command(other), Some("redo"), "{primary:?}");
    }
}

#[test]
fn menu_follows_the_default_inspect_chord_and_its_priority() {
    let primary = PrimaryModifier::Control;
    let menu = press(Modifiers::NONE, Key::Named(NamedKey::ContextMenu));
    let shifted = press(Modifiers::SHIFT, Key::Named(NamedKey::F10));
    let mut reserved = ReservedChords::default();
    let action = |reserved: &ReservedChords| reserved.action_for(&menu, primary);
    assert_eq!(action(&reserved), Some(ReservedAction::Inspect));
    assert_eq!(
        reserved.action_for(&shifted, primary),
        Some(ReservedAction::Inspect)
    );
    let modified = press(Modifiers::SHIFT, Key::Named(NamedKey::ContextMenu));
    assert_eq!(reserved.matches(&modified, primary), None);
    for state in [KeyState::Repeated, KeyState::Released] {
        let event = KeyEvent {
            state,
            ..menu.clone()
        };
        assert_eq!(
            reserved.matches(&event, primary),
            Some(ReservedAction::Inspect)
        );
        assert_eq!(reserved.action_for(&event, primary), None);
    }
    reserved.inspect = Some(chord("shift+menu"));
    assert_eq!(
        reserved.action_for(&modified, primary),
        Some(ReservedAction::Inspect)
    );
    assert_eq!(reserved.matches(&shifted, primary), None);
    assert_eq!(action(&reserved), None);
    reserved.inspect = None;
    assert_eq!(action(&reserved), None);
    reserved.inspect = Some(default_inspect_chord());
    reserved.focus_next = chord("menu");
    assert_eq!(action(&reserved), Some(ReservedAction::Inspect));
    reserved.shells = chord("menu");
    assert_eq!(action(&reserved), Some(ReservedAction::Shells));
}
