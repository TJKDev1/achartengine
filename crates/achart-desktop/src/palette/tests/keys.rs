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
