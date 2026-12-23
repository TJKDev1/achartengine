use achart_abi::manifest::Permission;
use achart_abi::palette::{PanePlace, Scope};
use achart_abi::panel::Cursor;
use achart_abi::settings_schema::{Field, FieldKind, Group, GroupRole, Importance, SettingsSchema};
use achart_core::{Setting, Settings, Timestamp};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchEvent, TouchPhase,
};
use achart_draw::theme::{ColorToken, Mode, Theme};
use achart_draw::{Command, Paint, Point, Rect};
use achart_host::{Command as AbiCommand, Commands, Keybinding, PluginCommands, SettingsForm};
use achart_palette::{
    AddPlugin, AppCommand, CATALOG_WAIT_TIMEOUT_NANOS, History, NoIntents, PaletteAction,
    PaletteEffect, PrimaryKey, QueryContext, SettingTarget, Sources, SymbolSource,
};

use super::{PaletteContext, PaletteLayer, PaletteSources, palette_command};
use crate::keymap::{KeyOverrides, Keymap, PrimaryModifier, chord_from_text};
use crate::trust::tests::Halves;
use crate::{LogicalSize, WindowKey};

const WINDOW: WindowKey = WindowKey(1);
const OTHER: WindowKey = WindowKey(2);
const SIZE: LogicalSize<u32> = LogicalSize::new(960, 700);
/// A point in the window below the box.
const OUTSIDE: Point = Point { x: 2.0, y: 698.0 };

/// The app's commands: `mark`, the palette's open commands and undo, with chords.
fn app_commands() -> Commands {
    let bound = [
        ("mark", "Mark the crosshair", "m"),
        ("palette", "Open the palette", "primary+p"),
        ("palette.commands", "Search commands", "primary+shift+p"),
        ("undo", "Undo", "primary+z"),
        ("palette.pin", "Pin the source", "primary+k"),
    ];
    Commands {
        commands: bound
            .iter()
            .map(|&(id, title, _)| AbiCommand::new(id, title))
            .collect(),
        keybindings: bound
            .iter()
            .map(|&(id, _, chord)| Keybinding {
                chord: chord_from_text(chord).unwrap(),
                command: id.into(),
            })
            .collect(),
        menu: Vec::new(),
    }
}

/// The keymap of the app's commands and a plugin's own `undo` on `primary+u`.
fn keymap() -> Keymap {
    let plugin = PluginCommands {
        plugin: "test.plugin".into(),
        commands: Commands {
            commands: vec![AbiCommand::new("undo", "Undo the plugin's last mark")],
            keybindings: vec![Keybinding {
                chord: chord_from_text("primary+u").unwrap(),
                command: "undo".into(),
            }],
            menu: Vec::new(),
        },
    };
    Keymap::with_primary(
        &app_commands(),
        &[plugin],
        &KeyOverrides::new(),
        PrimaryModifier::Control,
    )
}

/// A contained plugin to add, whose form previews.
fn rsi() -> AddPlugin {
    AddPlugin {
        plugin_id: "achart.rsi".into(),
        name: "RSI".into(),
        aliases: Vec::new(),
        input_aliases: Vec::new(),
        keywords: Vec::new(),
        manifest: achart_abi::manifest::Manifest {
            id: "achart.rsi".into(),
            version: "0.1.0".into(),
            roles: vec![achart_abi::manifest::Role::Compute],
            permissions: vec![Permission::Storage],
            name: None,
            icon: None,
        },
        bundled: false,
        installed_at: Timestamp(1),
        schema: schema(),
        default_place: PanePlace::New,
    }
}

fn schema() -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: "Inputs".into(),
            role: GroupRole::Inputs,
            fields: vec![Field {
                name: "period".into(),
                label: "Period".into(),
                kind: FieldKind::Int {
                    default: 14,
                    min: 1,
                    max: 500,
                    step: 1,
                    slider: None,
                    unit: String::new(),
                },
                importance: Importance::Primary,
                help: String::new(),
                when: None,
                local: false,
                aliases: Vec::new(),
                keywords: vec!["length".into()],
            }],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

/// What the tests' palettes are built from.
struct Fixture {
    commands: Vec<AppCommand>,
    adds: Vec<AddPlugin>,
    tabs: Vec<SymbolSource>,
    history: History,
    keymap: Keymap,
    theme: Theme,
}

impl Fixture {
    /// The app's commands as [`PaletteSources::commands`] gives them, built by hand since
    /// these tests have no host.
    fn new() -> Self {
        let sources = PaletteSources {
            app_commands: app_commands()
                .commands
                .into_iter()
                .filter(|command| palette_command(&command.id).is_none())
                .map(|command| AppCommand {
                    command,
                    shortcut: None,
                    toggled_on: None,
                })
                .collect(),
            ..PaletteSources::default()
        };
        Self {
            commands: sources.app_commands,
            adds: vec![rsi()],
            tabs: vec![SymbolSource {
                plugin_id: "src.kraken".into(),
                name: "Kraken".into(),
                pinned: false,
                current: false,
            }],
            history: History::new(),
            keymap: keymap(),
            theme: Theme::new(Mode::Dark),
        }
    }

    fn sources(&self) -> Sources<'_> {
        Sources {
            app_commands: &self.commands,
            add_plugins: &self.adds,
            symbol_tabs: &self.tabs,
            ..Sources::default()
        }
    }
}

/// Runs `body` with a layer's context over `fixture`.
fn with_context<R>(fixture: &Fixture, body: impl FnOnce(&PaletteContext<'_>) -> R) -> R {
    with_context_at(fixture, Timestamp(100), body)
}

/// Runs `body` with a layer's context over `fixture` at the time `now`.
fn with_context_at<R>(
    fixture: &Fixture,
    now: Timestamp,
    body: impl FnOnce(&PaletteContext<'_>) -> R,
) -> R {
    let sources = fixture.sources();
    let context = PaletteContext {
        rows: QueryContext {
            sources: &sources,
            intents: &NoIntents,
            history: &fixture.history,
            now,
        },
        keymap: &fixture.keymap,
        theme: &fixture.theme,
        measure: &Halves,
    };
    body(&context)
}

/// A layer opened in [`WINDOW`] on `scope` and drawn once, so it knows where its box is.
fn opened(fixture: &Fixture, scope: Option<Scope>) -> PaletteLayer {
    let mut layer = PaletteLayer::new();
    open_in(&mut layer, fixture, scope);
    layer
}

/// Opens `layer` in [`WINDOW`] on `scope` and draws it once.
fn open_in(layer: &mut PaletteLayer, fixture: &Fixture, scope: Option<Scope>) {
    with_context(fixture, |context| {
        assert!(layer.open(WINDOW, scope, None, &context.rows).is_empty());
        assert!(layer.draw(WINDOW, SIZE, context).is_some());
    });
}

/// Opens the form of the contained plugin from the `+` scope, which previews it.
fn previewing(layer: &mut PaletteLayer, fixture: &Fixture) {
    typed(layer, fixture, "rsi");
    let drilled = input(layer, fixture, WINDOW, &enter(KeyState::Pressed));
    assert!(
        drilled
            .effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::UpdatePreview { .. })),
        "the form previews the contained plugin"
    );
}

fn input(
    layer: &mut PaletteLayer,
    fixture: &Fixture,
    window: WindowKey,
    event: &Input,
) -> super::PaletteLayerResponse {
    with_context(fixture, |context| layer.input(window, event, context))
}

fn typed(layer: &mut PaletteLayer, fixture: &Fixture, text: &str) {
    let commit = TextEvent::Commit(text.into());
    let response = with_context(fixture, |context| layer.text(WINDOW, &commit, context));
    assert!(response.used, "the box takes typed text");
}

fn key(key: Key, state: KeyState, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: key.clone(),
        unmodified: key,
        state,
        modifiers,
    })
}

fn enter(state: KeyState) -> Input {
    key(Key::Named(NamedKey::Enter), state, Modifiers::NONE)
}

fn control(text: &str, shift: bool) -> Input {
    key(
        Key::Character(text.into()),
        KeyState::Pressed,
        Modifiers {
            shift,
            control: true,
            alt: false,
            meta: false,
        },
    )
}

fn pointer(action: PointerAction, point: Point) -> Input {
    Input::Pointer(PointerEvent {
        point,
        action,
        modifiers: Modifiers::NONE,
    })
}

fn press(point: Point) -> Input {
    pointer(PointerAction::Pressed(Button::Primary), point)
}

fn release(point: Point) -> Input {
    pointer(PointerAction::Released(Button::Primary), point)
}

fn ran(effects: &[PaletteEffect]) -> Vec<&PaletteAction> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            PaletteEffect::Activate(action) => Some(action),
            PaletteEffect::Close
            | PaletteEffect::QueryChanged { .. }
            | PaletteEffect::DisableSearchAsYouType { .. }
            | PaletteEffect::UpdatePreview { .. }
            | PaletteEffect::PreviewRow { .. }
            | PaletteEffect::AbandonPreview
            | PaletteEffect::RunPlan { .. }
            | PaletteEffect::SubmitAsk { .. }
            | PaletteEffect::SymbolSearchChanged(_)
            | PaletteEffect::Rebind(_)
            | PaletteEffect::TogglePin { .. } => None,
        })
        .collect()
}

fn mark() -> PaletteAction {
    PaletteAction::RunAppCommand {
        command: "mark".into(),
        arguments: None,
    }
}

/// The centre of the first row titled `title` in the box as last drawn.
fn row_centre(layer: &mut PaletteLayer, fixture: &Fixture, title: &str) -> Point {
    let frame = with_context(fixture, |context| layer.draw(WINDOW, SIZE, context)).unwrap();
    let node = find(frame.semantic.as_ref().unwrap(), title).unwrap();
    Point::new(
        node.rect.x + node.rect.width / 2.0,
        node.rect.y + node.rect.height / 2.0,
    )
}

fn find<'a>(
    node: &'a achart_draw::semantic::Node,
    title: &str,
) -> Option<&'a achart_draw::semantic::Node> {
    if node.name.contains(title) {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, title))
}

#[test]
fn opens_in_one_window_and_closes_on_escape() {
    let fixture = Fixture::new();
    let mut layer = PaletteLayer::new();
    assert!(!layer.is_open());
    assert!(
        with_context(&fixture, |context| layer.draw(WINDOW, SIZE, context)).is_none(),
        "a closed layer draws nothing"
    );

    let mut layer = opened(&fixture, Some(Scope::Commands));
    assert_eq!(layer.window(), Some(WINDOW));
    assert_eq!(layer.palette().scope(), Some(Scope::Commands));
    assert!(
        with_context(&fixture, |context| layer.draw(OTHER, SIZE, context)).is_none(),
        "the box draws only in its window"
    );

    let escape = key(
        Key::Named(NamedKey::Escape),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    let back = input(&mut layer, &fixture, WINDOW, &escape);
    assert!(back.used && layer.is_open());
    assert_eq!(layer.palette().scope(), None, "Esc leaves the scope first");
    let closed = input(&mut layer, &fixture, WINDOW, &escape);
    assert!(closed.used);
    assert_eq!(closed.effects, vec![PaletteEffect::Close]);
    assert!(!layer.is_open());
    assert_eq!(layer.window(), None);
    assert!(layer.text_area().is_none());
    assert!(with_context(&fixture, |context| layer.draw(WINDOW, SIZE, context)).is_none());

    let mut layer = opened(&fixture, None);
    assert_eq!(layer.close(), vec![PaletteEffect::Close]);
    assert!(!layer.is_open());
}

#[test]
fn takes_every_key_of_its_window_and_none_of_another() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);

    // `m` runs `mark` in the keymap, but in the box it's a key of the field, whose text
    // comes from the input method.
    let m = key(
        Key::Character("m".into()),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    let typed_m = input(&mut layer, &fixture, WINDOW, &m);
    assert!(typed_m.used, "the box takes a key the keymap binds");
    assert!(
        ran(&typed_m.effects).is_empty(),
        "and runs no command with it"
    );
    let up = key(
        Key::Character("m".into()),
        KeyState::Released,
        Modifiers::NONE,
    );
    assert!(input(&mut layer, &fixture, WINDOW, &up).used);

    let elsewhere = key(
        Key::Character("x".into()),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    assert!(
        !input(&mut layer, &fixture, OTHER, &elsewhere).used,
        "a key in another window isn't the box's"
    );
    assert!(layer.is_open());

    let moved = pointer(PointerAction::Moved, Point::new(1.0, 1.0));
    assert!(input(&mut layer, &fixture, WINDOW, &moved).used);
    assert!(!input(&mut layer, &fixture, OTHER, &moved).used);

    // While it's open the box also takes the input method's text.
    typed(&mut layer, &fixture, "mark");
    assert_eq!(layer.palette().query(), "mark");
    let commit = TextEvent::Commit("x".into());
    assert!(
        !with_context(&fixture, |context| layer.text(OTHER, &commit, context)).used,
        "text in another window isn't the box's"
    );
    let frame = with_context(&fixture, |context| layer.draw(WINDOW, SIZE, context)).unwrap();
    let field = frame
        .text_area
        .expect("the query field has the caret")
        .field;
    assert_eq!(layer.text_area(), frame.text_area);
    let over = pointer(
        PointerAction::Moved,
        Point::new(field.x + field.width / 2.0, field.y + field.height / 2.0),
    );
    drop(input(&mut layer, &fixture, WINDOW, &over));
    assert_eq!(
        layer.cursor(),
        Cursor::Text,
        "the pointer shows text over the field"
    );

    assert_eq!(layer.close(), vec![PaletteEffect::Close]);
    assert_eq!(layer.text_area(), None);
    assert_eq!(layer.cursor(), Cursor::Arrow);
}

#[test]
fn an_enter_that_waits_for_catalogs_runs_when_its_time_is_up() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    typed(&mut layer, &fixture, "mark");
    layer
        .palette_mut()
        .set_pending_catalogs(["test.catalog".to_owned()]);
    let waiting = input(&mut layer, &fixture, WINDOW, &enter(KeyState::Pressed));
    assert!(waiting.effects.is_empty(), "Enter waits for the catalog");
    assert!(layer.palette().is_waiting_for_catalogs());

    let early = with_context_at(&fixture, Timestamp(101), |context| {
        layer.tick(&context.rows)
    });
    assert_eq!(early, super::PaletteLayerResponse::default());
    assert!(layer.is_open());
    let late = Timestamp(100 + CATALOG_WAIT_TIMEOUT_NANOS);
    let ticked = with_context_at(&fixture, late, |context| layer.tick(&context.rows));
    assert_eq!(ran(&ticked.effects), vec![&mark()]);
    assert!(ticked.redraw, "the closed box needs a frame");
    assert!(!layer.is_open(), "the layer follows the box closing");
    assert_eq!(layer.window(), None);
}

#[test]
fn the_keymap_opens_scopes_and_closes_the_box() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    typed(&mut layer, &fixture, "ma");

    let commands = input(&mut layer, &fixture, WINDOW, &control("p", true));
    assert!(commands.used && commands.redraw);
    assert!(
        commands.effects.is_empty(),
        "switching scope keeps the box open"
    );
    assert_eq!(layer.palette().scope(), Some(Scope::Commands));
    assert_eq!(layer.palette().query(), "", "a new scope starts empty");
    assert_eq!(layer.window(), Some(WINDOW));

    let again = input(&mut layer, &fixture, WINDOW, &control("p", true));
    assert_eq!(again.effects, vec![PaletteEffect::Close]);
    assert!(
        again.used && !layer.is_open(),
        "the same scope's chord closes it"
    );

    let mut layer = opened(&fixture, Some(Scope::Commands));
    let every = input(&mut layer, &fixture, WINDOW, &control("p", false));
    assert!(every.effects.is_empty());
    assert_eq!(layer.palette().scope(), None);
    let closed = input(&mut layer, &fixture, WINDOW, &control("p", false));
    assert_eq!(closed.effects, vec![PaletteEffect::Close]);
}

#[test]
fn the_undo_chord_abandons_a_preview() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, Some(Scope::Add));
    let nothing = input(&mut layer, &fixture, WINDOW, &control("z", false));
    assert!(nothing.used, "without a preview, undo is the field's");
    assert!(nothing.effects.is_empty());

    previewing(&mut layer, &fixture);
    let m = key(
        Key::Character("m".into()),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    for (name, chord) in [
        ("an unbound chord", control("y", false)),
        ("another of the app's commands", m),
        ("a plugin's command called undo", control("u", false)),
    ] {
        let other = input(&mut layer, &fixture, WINDOW, &chord);
        assert!(
            !other.effects.contains(&PaletteEffect::AbandonPreview),
            "{name} keeps the preview"
        );
    }
    let undo = input(&mut layer, &fixture, WINDOW, &control("z", false));
    assert!(undo.used);
    assert_eq!(undo.effects, vec![PaletteEffect::AbandonPreview]);
    assert!(layer.is_open(), "undo leaves the box open");
}

#[test]
fn the_pin_chord_pins_the_source_whose_tab_shows() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, Some(Scope::Symbols));
    let on_pinned = input(&mut layer, &fixture, WINDOW, &control("k", false));
    assert!(
        on_pinned.effects.is_empty(),
        "the Pinned tab has nothing to pin"
    );
    let tab = key(
        Key::Named(NamedKey::Tab),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    drop(input(&mut layer, &fixture, WINDOW, &tab));
    let pinned = input(&mut layer, &fixture, WINDOW, &control("k", false));
    assert!(pinned.used);
    assert_eq!(
        pinned.effects,
        vec![PaletteEffect::TogglePin {
            plugin: "src.kraken".into()
        }]
    );
    assert!(layer.is_open(), "pinning leaves the box open");
}

#[test]
fn opening_elsewhere_abandons_a_preview() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, Some(Scope::Add));
    previewing(&mut layer, &fixture);
    let switched = input(&mut layer, &fixture, WINDOW, &control("p", true));
    assert_eq!(switched.effects, vec![PaletteEffect::AbandonPreview]);
    assert_eq!(layer.palette().scope(), Some(Scope::Commands));
    assert!(layer.is_open(), "switching scope keeps the box open");

    let mut layer = opened(&fixture, Some(Scope::Add));
    previewing(&mut layer, &fixture);
    let moved = with_context(&fixture, |context| {
        layer.open(OTHER, None, None, &context.rows)
    });
    assert_eq!(moved, vec![PaletteEffect::AbandonPreview]);
    assert_eq!(layer.window(), Some(OTHER));
    let fresh = with_context(&fixture, |context| {
        layer.open(OTHER, None, None, &context.rows)
    });
    assert!(
        fresh.is_empty(),
        "a box without a preview has nothing to abandon"
    );
}

#[test]
fn a_click_outside_closes_the_box_and_reaches_nothing() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    let rect = layer.palette().rect();
    assert!(OUTSIDE.y > rect.y + rect.height, "below the box");

    let pressed = input(&mut layer, &fixture, WINDOW, &press(OUTSIDE));
    assert!(pressed.used, "the press reaches nothing under the box");
    assert_eq!(pressed.effects, vec![PaletteEffect::Close]);
    assert!(!layer.is_open());

    let released = input(&mut layer, &fixture, WINDOW, &release(OUTSIDE));
    assert!(released.used, "nor does its release, after the box closed");
    assert!(released.effects.is_empty());
    assert!(
        !input(&mut layer, &fixture, WINDOW, &release(OUTSIDE)).used,
        "the next release is the window's again"
    );
    assert!(!input(&mut layer, &fixture, WINDOW, &press(OUTSIDE)).used);
}

#[test]
fn a_click_in_another_window_closes_the_box_and_reaches_nothing() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    let other = input(&mut layer, &fixture, OTHER, &press(OUTSIDE));
    assert!(other.used);
    assert_eq!(other.effects, vec![PaletteEffect::Close]);
    assert!(input(&mut layer, &fixture, OTHER, &release(OUTSIDE)).used);

    // Even where the box would be in its own window.
    let mut layer = opened(&fixture, None);
    let rect = layer.palette().rect();
    let centre = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let other = input(&mut layer, &fixture, OTHER, &press(centre));
    assert_eq!(other.effects, vec![PaletteEffect::Close]);
    assert!(!layer.is_open());
}

#[test]
fn the_context_shows_its_rows_and_keymap() {
    let fixture = Fixture::new();
    let shown = with_context(&fixture, |context| format!("{context:?}"));
    assert!(shown.starts_with("PaletteContext {"), "{shown}");
    assert!(
        shown.contains("rows: ") && shown.contains("keymap: "),
        "{shown}"
    );
}

#[test]
fn a_touch_outside_closes_the_box_and_reaches_nothing() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    let touch = |phase| {
        Input::Touch(TouchEvent {
            phase,
            finger: 7,
            point: OUTSIDE,
        })
    };
    let started = input(&mut layer, &fixture, WINDOW, &touch(TouchPhase::Started));
    assert!(started.used && !layer.is_open());
    assert!(input(&mut layer, &fixture, WINDOW, &touch(TouchPhase::Ended)).used);
    assert!(!input(&mut layer, &fixture, WINDOW, &touch(TouchPhase::Ended)).used);
}

#[test]
fn a_key_held_before_the_box_opened_runs_no_row() {
    let fixture = Fixture::new();
    let mut layer = PaletteLayer::new();
    assert!(
        !input(&mut layer, &fixture, WINDOW, &enter(KeyState::Pressed)).used,
        "the window gets Enter while the box is closed"
    );
    open_in(&mut layer, &fixture, None);
    typed(&mut layer, &fixture, "mark");
    assert!(
        layer.palette().selected_row().is_some(),
        "a row Enter would run"
    );

    let repeat = input(&mut layer, &fixture, WINDOW, &enter(KeyState::Repeated));
    assert!(repeat.used, "the box takes the held Enter's repeat");
    assert!(repeat.effects.is_empty(), "which runs nothing");
    let lifted = input(&mut layer, &fixture, WINDOW, &enter(KeyState::Released));
    assert!(
        !lifted.used,
        "its release goes to the window, which saw it go down"
    );
    assert!(lifted.effects.is_empty());
    assert!(layer.is_open());

    let pressed = input(&mut layer, &fixture, WINDOW, &enter(KeyState::Pressed));
    assert_eq!(
        ran(&pressed.effects),
        vec![&mark()],
        "a new Enter runs the row"
    );
    assert_eq!(pressed.effects.last(), Some(&PaletteEffect::Close));
    assert!(!layer.is_open());
    assert!(
        input(&mut layer, &fixture, WINDOW, &enter(KeyState::Released)).used,
        "the release of the Enter that closed the box reaches nothing"
    );
    assert!(!input(&mut layer, &fixture, WINDOW, &enter(KeyState::Released)).used);
}

#[test]
fn a_click_pressed_before_the_box_opened_runs_no_row() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    typed(&mut layer, &fixture, "mark");
    let row = row_centre(&mut layer, &fixture, "Mark the crosshair");

    let mut layer = PaletteLayer::new();
    assert!(!input(&mut layer, &fixture, WINDOW, &press(row)).used);
    open_in(&mut layer, &fixture, None);
    typed(&mut layer, &fixture, "mark");
    assert_eq!(row_centre(&mut layer, &fixture, "Mark the crosshair"), row);
    let up = input(&mut layer, &fixture, WINDOW, &release(row));
    assert!(
        !up.used,
        "its release goes to the window, which saw it go down"
    );
    assert!(up.effects.is_empty());
    assert!(layer.is_open());
}

#[test]
fn what_the_layer_kept_is_forgotten_when_it_comes_up_unseen() {
    let fixture = Fixture::new();
    let escape = |state| key(Key::Named(NamedKey::Escape), state, Modifiers::NONE);

    // Escape closes the box, and its release never arrives; the next press is the window's,
    // and so is its release.
    let mut layer = opened(&fixture, None);
    drop(input(
        &mut layer,
        &fixture,
        WINDOW,
        &escape(KeyState::Pressed),
    ));
    assert!(!layer.is_open());
    assert!(!input(&mut layer, &fixture, WINDOW, &escape(KeyState::Pressed)).used);
    assert!(!input(&mut layer, &fixture, WINDOW, &escape(KeyState::Released)).used);

    // Losing focus forgets what was down.
    let mut layer = opened(&fixture, None);
    drop(input(
        &mut layer,
        &fixture,
        WINDOW,
        &escape(KeyState::Pressed),
    ));
    let lost = with_context(&fixture, |context| {
        layer.text(OTHER, &TextEvent::FocusLost, context)
    });
    assert!(!lost.used);
    assert!(!input(&mut layer, &fixture, WINDOW, &escape(KeyState::Released)).used);
}

#[test]
fn a_box_closed_through_the_palette_is_closed() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, None);
    let effects = layer.palette_mut().close();
    assert_eq!(effects, vec![PaletteEffect::Close]);
    assert!(!layer.is_open());
    assert_eq!(layer.window(), None);
    let m = key(
        Key::Character("m".into()),
        KeyState::Pressed,
        Modifiers::NONE,
    );
    assert!(!input(&mut layer, &fixture, WINDOW, &m).used);
    assert!(with_context(&fixture, |context| layer.draw(WINDOW, SIZE, context)).is_none());
}

#[test]
fn a_click_on_a_command_row_runs_it() {
    let fixture = Fixture::new();
    let mut layer = opened(&fixture, Some(Scope::Commands));
    typed(&mut layer, &fixture, "mark");
    let row = row_centre(&mut layer, &fixture, "Mark the crosshair");
    let down = input(&mut layer, &fixture, WINDOW, &press(row));
    assert!(down.used && ran(&down.effects).is_empty());
    let up = input(&mut layer, &fixture, WINDOW, &release(row));
    assert_eq!(ran(&up.effects), vec![&mark()]);
    assert!(!layer.is_open());
}

#[test]
fn the_box_stays_whole_inside_small_windows() {
    let fixture = Fixture::new();
    let anchors = [
        None,
        Some(Rect {
            x: 900.0,
            y: 650.0,
            width: 200.0,
            height: 30.0,
        }),
        Some(Rect {
            x: -50.0,
            y: -50.0,
            width: 10.0,
            height: 10.0,
        }),
    ];
    for (width, height) in [(960_u16, 700_u16), (320, 200), (120, 80), (1, 1), (0, 0)] {
        for anchor in anchors {
            let size = LogicalSize::new(u32::from(width), u32::from(height));
            let mut layer = PaletteLayer::new();
            let frame = with_context(&fixture, |context| {
                drop(layer.open(WINDOW, None, anchor, &context.rows));
                layer.draw(WINDOW, size, context).unwrap()
            });
            let (w, h) = (f32::from(width), f32::from(height));
            let rect = frame.rect;
            assert!(
                rect.x >= 0.0
                    && rect.y >= 0.0
                    && rect.x + rect.width <= w
                    && rect.y + rect.height <= h,
                "{rect:?} inside {width}x{height} with {anchor:?}"
            );
        }
    }

    // Below an anchor that fits, the box opens under it.
    let anchor = Rect {
        x: 40.0,
        y: 30.0,
        width: 200.0,
        height: 24.0,
    };
    let mut layer = PaletteLayer::new();
    let frame = with_context(&fixture, |context| {
        drop(layer.open(WINDOW, None, Some(anchor), &context.rows));
        layer.draw(WINDOW, SIZE, context).unwrap()
    });
    assert!((frame.rect.x - anchor.x).abs() < f32::EPSILON);
    assert!(frame.rect.y >= anchor.y + anchor.height);
}

#[test]
fn draws_with_the_themes_values_on_the_surface_steps() {
    fn tokens(commands: &[Command]) -> usize {
        commands
            .iter()
            .map(|command| match command {
                Command::FillRects { color, .. }
                | Command::FillTriangles { color, .. }
                | Command::Text { color, .. }
                | Command::Shadow { color, .. } => usize::from(matches!(color, Paint::Token(_))),
                Command::Segments { stroke, .. }
                | Command::Polyline { stroke, .. }
                | Command::StrokeRects { stroke, .. } => {
                    usize::from(matches!(stroke.color, Paint::Token(_)))
                }
                Command::Clip { commands, .. } => tokens(commands),
            })
            .sum()
    }
    for (mode, step) in [(Mode::Dark, 1), (Mode::Light, 2)] {
        let mut fixture = Fixture::new();
        fixture.theme = Theme::new(mode);
        let mut layer = opened(&fixture, None);
        let frame = with_context(&fixture, |context| layer.draw(WINDOW, SIZE, context)).unwrap();
        assert_eq!(tokens(&frame.commands), 0, "every colour is resolved");
        let [
            _,
            Command::FillTriangles { color, .. },
            Command::Polyline { stroke, .. },
            ..,
        ] = frame.commands.as_slice()
        else {
            panic!("the box is a filled rounded rectangle with an edge");
        };
        let painted = |token| Paint::Color(fixture.theme.paint(Paint::Token(token), step));
        assert_eq!(
            *color,
            Paint::Color(fixture.theme.color(ColorToken::surface(step))),
            "{mode}"
        );
        assert_eq!(
            stroke.color,
            painted(ColorToken::Divider),
            "{mode}: on its own step"
        );
    }
}

#[test]
fn settings_rows_come_from_an_editable_form() {
    let mut sources = PaletteSources::default();
    let schema = schema();
    let settings = Settings::new();
    let form = SettingsForm::new(&schema, &settings, None);
    sources.add_settings(&form, &SettingTarget::App);
    assert_eq!(sources.settings.len(), 1);
    let setting = &sources.settings[0];
    assert_eq!(setting.target, SettingTarget::App);
    assert_eq!(setting.group_label, "Inputs");
    assert_eq!(setting.field.name, "period");
    assert_eq!(setting.current, Setting::Int(14));
    assert_eq!(sources.sources().settings.len(), 1);
}

#[test]
fn each_scope_has_an_open_command() {
    let scope = |id| palette_command(id).map(|command| command.scope);
    assert_eq!(scope("palette"), Some(None));
    for (id, expected) in [
        ("palette.commands", Scope::Commands),
        ("palette.symbols", Scope::Symbols),
        ("palette.add", Scope::Add),
        ("palette.settings", Scope::Settings),
        ("palette.workspaces", Scope::Workspaces),
        ("palette.ask", Scope::Ask),
    ] {
        assert_eq!(scope(id), Some(Some(expected)), "{id}");
    }
    assert_eq!(scope("mark"), None);
    assert_eq!(scope("palette.other"), None);
}

#[test]
fn mod_enter_is_the_platforms_primary_modifier() {
    let fixture = Fixture::new();
    let layer = opened(&fixture, None);
    let expected = if cfg!(target_os = "macos") {
        PrimaryKey::Command
    } else {
        PrimaryKey::Control
    };
    assert_eq!(layer.palette().primary_key(), expected);
}

mod keys;
