use super::*;
use crate::{PaletteKeys, Platform, Preferences, ReservedChords, tests::empty_folder};

fn named(key_name: NamedKey) -> Input {
    key(Key::Named(key_name), KeyState::Pressed, Modifiers::NONE)
}

fn command(fixture: &Fixture) -> PaletteLayer {
    let mut layer = opened(fixture, Some(Scope::Commands));
    typed(&mut layer, fixture, "mark");
    input(&mut layer, fixture, WINDOW, &named(NamedKey::ArrowRight));
    assert_eq!(layer.palette().selected_row().unwrap().title, "Keys");
    layer
}

fn apply(
    layer: &mut PaletteLayer,
    fixture: &mut Fixture,
    prefs: &mut Preferences,
    event: &Input,
) -> bool {
    let response = input(layer, fixture, WINDOW, event);
    let [PaletteEffect::Rebind(edit)] = response.effects.as_slice() else {
        panic!("{response:?}")
    };
    let keys = PaletteKeys {
        app: &app_commands(),
        plugins: &[],
        reserved: &ReservedChords {
            save: chord_from_text("primary+s"),
            settings: chord_from_text("primary+,"),
            ..ReservedChords::default()
        },
        platform: Platform::Other,
    };
    let Some(map) = layer.apply_rebind(edit, &keys, prefs).unwrap() else {
        return false;
    };
    fixture.keymap = map;
    true
}

fn bound<'a>(fixture: &'a Fixture, event: &Input) -> Option<&'a str> {
    let Input::Key(event) = event else { panic!() };
    fixture
        .keymap
        .command_for(event)
        .map(|name| name.command.as_str())
}

#[test]
fn keep_is_default_and_taking_an_open_chord_can_be_undone_in_one_step() {
    let mut fixture = Fixture::new();
    let mut layer = command(&fixture);
    let path = empty_folder("keys-conflict").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    let enter = named(NamedKey::Enter);
    let old = key(
        Key::Character("m".into()),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    for take in [false, true] {
        conflict(&mut layer, &mut fixture, &mut prefs);
        assert!(!path.exists());
        if !take {
            assert!(
                input(&mut layer, &fixture, WINDOW, &enter)
                    .effects
                    .is_empty()
            );
            assert_eq!(layer.palette().selected_row().unwrap().title, "Keys");
        }
    }
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::ArrowUp));
    assert_eq!(
        layer.palette().selected_row().unwrap().title,
        "Use for Mark the crosshair"
    );
    assert!(apply(&mut layer, &mut fixture, &mut prefs, &enter));
    assert_eq!(
        layer.palette().rows()[0].hint,
        "Ctrl+P on Mark the crosshair"
    );
    assert_eq!(bound(&fixture, &control("p", false)), Some("mark"));
    assert_eq!(bound(&fixture, &old), None);
    let saved = Preferences::open(&path).unwrap();
    assert_eq!(saved.keys(), prefs.keys());
    assert!(
        saved
            .keys()
            .get(&chord_from_text("primary+p").unwrap())
            .is_some()
    );
    assert!(apply(
        &mut layer,
        &mut fixture,
        &mut prefs,
        &control("z", false)
    ));
    assert_eq!(
        layer.palette().rows()[0].hint,
        "Undone: Ctrl+P on Mark the crosshair"
    );
    assert!(Preferences::open(path).unwrap().keys().is_empty());
    assert_eq!(bound(&fixture, &control("p", false)), Some("palette"));
    assert_eq!(bound(&fixture, &old), Some("mark"));
}

#[test]
fn refusals_replace_the_warning_and_escape_cancels_without_writing() {
    let mut fixture = Fixture::new();
    let mut layer = command(&fixture);
    let path = empty_folder("keys-refuse").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Enter));
    for (event, hint) in [
        (control("s", false), "App key"),
        (named(NamedKey::Enter), "Reserved"),
        (control(",", false), "App key"),
        (named(NamedKey::Tab), "Reserved"),
        (
            key(
                Key::Named(NamedKey::Tab),
                KeyState::Pressed,
                Modifiers::SHIFT,
            ),
            "Reserved",
        ),
        (
            key(
                Key::Named(NamedKey::F10),
                KeyState::Pressed,
                Modifiers::SHIFT,
            ),
            "App key",
        ),
        (
            key(
                Key::Character("x".into()),
                KeyState::Pressed,
                Modifiers::NONE,
            ),
            "Reserved",
        ),
        (
            key(
                Key::Character("3".into()),
                KeyState::Pressed,
                Modifiers::NONE,
            ),
            "Reserved",
        ),
    ] {
        assert!(!apply(&mut layer, &mut fixture, &mut prefs, &event));
        assert_eq!(layer.palette().rows()[0].hint, hint);
        assert!(layer.palette().capturing_keys());
    }
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Escape));
    assert!(!path.exists());
    assert!(!layer.palette().capturing_keys());
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::ArrowLeft));
    assert_eq!(layer.palette().query(), "mark");
    assert_eq!(
        layer.palette().selected_row().unwrap().title,
        "Mark the crosshair"
    );
}

#[test]
fn remove_and_reset_restore_the_declared_binding() {
    let mut fixture = Fixture::new();
    let mut layer = command(&fixture);
    let mut prefs =
        Preferences::open(empty_folder("keys-remove").join("preferences.toml")).unwrap();
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Enter));
    assert!(apply(
        &mut layer,
        &mut fixture,
        &mut prefs,
        &named(NamedKey::Backspace)
    ));
    assert_eq!(
        prefs
            .keys()
            .get(&chord_from_text("m").unwrap())
            .unwrap()
            .command,
        None
    );
    for _ in 0..2 {
        input(&mut layer, &fixture, WINDOW, &named(NamedKey::ArrowDown));
    }
    assert!(apply(
        &mut layer,
        &mut fixture,
        &mut prefs,
        &named(NamedKey::Enter)
    ));
    assert!(prefs.keys().is_empty());
    assert_eq!(
        layer.palette().rows()[0].hint,
        "Reset keys on Mark the crosshair"
    );
}

fn conflict(layer: &mut PaletteLayer, fixture: &mut Fixture, prefs: &mut Preferences) {
    input(layer, fixture, WINDOW, &named(NamedKey::Enter));
    assert!(layer.palette().capturing_keys());
    assert!(!apply(layer, fixture, prefs, &control("p", false)));
    assert_eq!(layer.palette().rows()[0].hint, "Ctrl+P · Open the palette");
    assert_eq!(
        layer.palette().selected_row().unwrap().title,
        "Keep on Open the palette"
    );
}

#[test]
fn the_chevron_opens_a_locked_command_without_running_it() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, Some(Scope::Commands));
    layer.palette_mut().set_locked_commands(vec!["mark".into()]);
    typed(&mut layer, &fixture, "mark");
    let frame = with_context(&fixture, |ctx| layer.draw(WINDOW, SIZE, ctx)).unwrap();
    let rect = find(frame.semantic.as_ref().unwrap(), "Mark the crosshair")
        .unwrap()
        .rect;
    let point = Point::new(
        rect.x + rect.width - rect.height / 2.0,
        rect.y + rect.height / 2.0,
    );
    input(&mut layer, &fixture, WINDOW, &press(point));
    assert!(
        input(&mut layer, &fixture, WINDOW, &release(point))
            .effects
            .is_empty()
    );
    assert_eq!(layer.palette().rows()[0].hint, "App key");
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Enter));
    assert!(!layer.palette().capturing_keys());
    assert_eq!(layer.palette().rows().len(), 2);
    assert_eq!(layer.palette().rows()[1].title, "Run");
    let path = empty_folder("keys-locked").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    assert!(!edit_keys(
        &mut layer,
        &mut prefs,
        &app_commands(),
        &achart_palette::KeyEdit::Remove
    ));
    assert!(!path.exists());
}

#[test]
fn capture_uses_the_unmodified_key_and_preserves_unrelated_overrides() {
    let mut fixture = Fixture::new();
    let mut layer = command(&fixture);
    let path = empty_folder("keys-bind").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    let mut changes = KeyOverrides::new();
    changes.set(chord_from_text("alt+b").unwrap(), None);
    prefs.set_keys(changes.clone()).unwrap();
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Enter));
    let event = Input::Key(KeyEvent {
        key: Key::Character("≈".into()),
        unmodified: Key::Character("x".into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::ALT,
    });
    assert!(apply(&mut layer, &mut fixture, &mut prefs, &event));
    assert_eq!(bound(&fixture, &event), Some("mark"));
    assert_eq!(
        layer.palette().rows()[0].hint,
        "Alt+X on Mark the crosshair"
    );
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Enter));
    input(&mut layer, &fixture, WINDOW, &named(NamedKey::Escape));
    assert_eq!(layer.palette().rows()[0].hint, "Alt+X");
    assert!(
        prefs
            .keys()
            .get(&chord_from_text("alt+b").unwrap())
            .is_some()
    );
    for _ in 0..2 {
        input(&mut layer, &fixture, WINDOW, &named(NamedKey::ArrowDown));
    }
    assert!(apply(
        &mut layer,
        &mut fixture,
        &mut prefs,
        &named(NamedKey::Enter)
    ));
    assert_eq!(Preferences::open(path).unwrap().keys(), &changes);
}

fn edit_keys(
    layer: &mut PaletteLayer,
    prefs: &mut Preferences,
    app: &Commands,
    edit: &achart_palette::KeyEdit,
) -> bool {
    let keys = PaletteKeys {
        app,
        plugins: &[],
        reserved: &ReservedChords::default(),
        platform: Platform::Other,
    };
    layer.apply_rebind(edit, &keys, prefs).unwrap().is_some()
}

fn claimed_defaults(second: &str) -> KeyOverrides {
    let mut changes = KeyOverrides::new();
    for (chord, command) in [("m", "palette"), ("alt+m", second)] {
        changes.set(
            chord_from_text(chord).unwrap(),
            Some(crate::CommandRef {
                owner: crate::Owner::App,
                command: command.into(),
            }),
        );
    }
    changes
}

#[test]
fn a_plugin_conflict_shows_its_own_title_despite_a_locked_app_namesake() {
    let mut layer = command(&Fixture::new());
    layer.palette_mut().set_locked_commands(vec!["undo".into()]);
    let path = empty_folder("keys-plugin-owner").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    let keys = PaletteKeys {
        app: &app_commands(),
        plugins: &[PluginCommands {
            plugin: "test.plugin".into(),
            commands: Commands {
                commands: vec![AbiCommand::new("undo", "Undo plugin mark")],
                keybindings: vec![Keybinding {
                    command: "undo".into(),
                    chord: chord_from_text("primary+u").unwrap(),
                }],
                menu: Vec::new(),
            },
        }],
        reserved: &ReservedChords::default(),
        platform: Platform::Other,
    };
    let Input::Key(event) = control("u", false) else {
        panic!()
    };
    let edit = achart_palette::KeyEdit::Bind(event);
    assert!(
        layer
            .apply_rebind(&edit, &keys, &mut prefs)
            .unwrap()
            .is_none()
    );
    assert_eq!(layer.palette().rows()[0].hint, "Ctrl+U · Undo plugin mark");
    assert!(!path.exists());
}

#[test]
fn host_reservations_protect_both_current_and_removed_defaults() {
    use achart_palette::KeyEdit;

    let path = empty_folder("keys-host-default").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    let mut app = app_commands();
    let shells = ReservedChords::default().shells;
    app.keybindings[0].chord = shells.clone();
    let mut layer = command(&Fixture::new());
    assert!(!edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Remove));
    assert_eq!(layer.palette().rows()[0].hint, "App key");
    assert!(!path.exists());

    let mut removed = KeyOverrides::new();
    removed.set(shells, None);
    prefs.set_keys(removed.clone()).unwrap();
    let mut layer = command(&Fixture::new());
    assert!(!edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Reset));
    assert_eq!(layer.palette().rows()[0].hint, "App key");
    assert_eq!(Preferences::open(path).unwrap().keys(), &removed);
}

#[test]
fn reset_refuses_multiple_conflicting_chords_even_for_one_owner() {
    let mut app = app_commands();
    app.keybindings.push(Keybinding {
        command: "mark".into(),
        chord: chord_from_text("alt+m").unwrap(),
    });
    let path = empty_folder("keys-many-conflicts").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    for second in ["palette", "undo"] {
        let changes = claimed_defaults(second);
        prefs.set_keys(changes.clone()).unwrap();
        let mut layer = command(&Fixture::new());
        assert!(!edit_keys(
            &mut layer,
            &mut prefs,
            &app,
            &achart_palette::KeyEdit::Reset
        ));
        assert_eq!(
            layer.palette().rows()[0].hint,
            "Several shortcuts are taken"
        );
        assert!(!edit_keys(
            &mut layer,
            &mut prefs,
            &app,
            &achart_palette::KeyEdit::Take
        ));
        assert_eq!(Preferences::open(&path).unwrap().keys(), &changes);
    }
}

#[test]
fn take_rechecks_the_chord_and_locked_owner() {
    let mut layer = command(&Fixture::new());
    let path = empty_folder("keys-confirm-again").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    let changes = claimed_defaults("palette");
    prefs.set_keys(changes.clone()).unwrap();
    let mut app = app_commands();
    assert!(!edit_keys(
        &mut layer,
        &mut prefs,
        &app,
        &achart_palette::KeyEdit::Reset
    ));
    app.keybindings[0].chord = chord_from_text("alt+m").unwrap();
    assert!(!edit_keys(
        &mut layer,
        &mut prefs,
        &app,
        &achart_palette::KeyEdit::Take
    ));
    assert_eq!(layer.palette().rows()[0].hint, "Alt+M · Open the palette");
    layer
        .palette_mut()
        .set_locked_commands(vec!["palette".into()]);
    assert!(!edit_keys(
        &mut layer,
        &mut prefs,
        &app,
        &achart_palette::KeyEdit::Take
    ));
    assert_eq!(layer.palette().rows()[0].hint, "App key");
    assert_eq!(Preferences::open(&path).unwrap().keys(), &changes);
}

#[test]
fn take_needs_new_confirmation_when_only_the_owner_changes() {
    use achart_palette::KeyEdit;

    let mut layer = command(&Fixture::new());
    let path = empty_folder("keys-owner-change").join("preferences.toml");
    let mut prefs = Preferences::open(&path).unwrap();
    let mut app = app_commands();
    app.keybindings[0].chord = chord_from_text("alt+m").unwrap();
    prefs.set_keys(claimed_defaults("palette")).unwrap();
    assert!(!edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Reset));
    assert_eq!(layer.palette().rows()[0].hint, "Alt+M · Open the palette");

    let changes = claimed_defaults("undo");
    prefs.set_keys(changes.clone()).unwrap();
    assert!(!edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Take));
    assert_eq!(layer.palette().rows()[0].hint, "Alt+M · Undo");
    assert_eq!(Preferences::open(&path).unwrap().keys(), &changes);
    assert!(edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Take));
    assert!(
        prefs
            .keys()
            .get(&chord_from_text("alt+m").unwrap())
            .is_none()
    );
}

#[test]
fn stale_undo_preserves_newer_edits_and_retires_the_undo_row() {
    use achart_palette::KeyEdit;

    let app = app_commands();
    for (folder, another_window) in [("keys-stale-undo", true), ("keys-local-undo", false)] {
        let mut layer = command(&Fixture::new());
        let path = empty_folder(folder).join("preferences.toml");
        let mut prefs = Preferences::open(&path).unwrap();
        assert!(edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Remove));
        assert!(layer.palette().rows().iter().any(|row| row.title == "Undo"));
        let mut changes = prefs.keys().clone();
        changes.set(chord_from_text("alt+b").unwrap(), None);
        if another_window {
            Preferences::open(&path)
                .unwrap()
                .set_keys(changes.clone())
                .unwrap();
        } else {
            prefs.set_keys(changes.clone()).unwrap();
        }
        assert!(!edit_keys(&mut layer, &mut prefs, &app, &KeyEdit::Undo));
        assert_eq!(layer.palette().rows()[0].hint, "Keys changed. Try again");
        assert!(!layer.palette().rows().iter().any(|row| row.title == "Undo"));
        assert_eq!(Preferences::open(&path).unwrap().keys(), &changes);
        assert_eq!(prefs.keys(), &changes);
    }
}
