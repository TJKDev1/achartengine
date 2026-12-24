use achart_abi::panel::{Cursor, PanelResponse, Viewed};
use achart_abi::settings_schema::FieldKind;
use achart_abi::{MAX_SHADOWS, Setting, Settings, SettingsCodec};
use achart_chart::testing::leaves;
use achart_draw::input::{
    Button, Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction,
    PointerEvent, TextEvent, TouchEvent, TouchPhase,
};
use achart_draw::theme::{ColorToken, Lengths, Theme};
use achart_draw::{Command, Paint, Point, Rect};
use achart_ui::{Card, CardPlace, Key, Widget};

use super::{ColourPicker, HEX, PickerColours, hex, read};
use crate::form::tests::{
    App, PAGE, control, drawn, find, layer_form, plain, schema, semantic_in, texts, window,
};
use crate::form::{FormContext, FormEdit, SettingsScreen, colours_of};
use crate::trust::tests::measure;

/// An app whose colour is `value`, with its picker open. The field's default is `#2962ff`.
fn open(value: &str) -> App {
    let mut app = App::new();
    app.settings = Settings::new().with("colour", value);
    assert_eq!(
        app.click(control("colour")),
        [],
        "it opens, and sets nothing"
    );
    assert!(app.screen.picker.is_some());
    app
}

const COLOURS: PickerColours<'static> = PickerColours {
    value: "{color.up}",
    default: "{color.up}",
    held: true,
};

/// The tile at `index` in a picker with a default of its own: the default of the test's field, then
/// Series 1 to 8.
fn tile(index: usize) -> Key {
    let default = "#2962ff";
    let offered = PickerColours { default, ..COLOURS }.offered();
    super::tile(offered.get(index).expect("9 on offer"))
}

fn focus(app: &App) -> Option<Key> {
    app.screen.picker.as_ref()?.1.card.ui().focus()
}

fn set(value: &str) -> FormEdit {
    FormEdit::Set {
        field: "colour".into(),
        value: Setting::Str(value.into()),
    }
}

/// A press and a release at `point` of the window.
fn click_at(app: &mut App, point: Point) {
    for action in [
        PointerAction::Pressed(Button::Primary),
        PointerAction::Released(Button::Primary),
    ] {
        app.input(&Input::Pointer(PointerEvent {
            action,
            point,
            modifiers: Modifiers::default(),
        }));
    }
}

/// Goes to the hex field and types `text` over what it shows.
fn type_hex(app: &mut App, text: &str) {
    app.key(NamedKey::Tab);
    assert_eq!(
        focus(app),
        Some(HEX),
        "Tab goes from the colours to the field"
    );
    app.text(text);
}

#[test]
fn tab_selects_the_hex_value_so_that_typing_replaces_it() {
    for modifiers in [Modifiers::default(), Modifiers::SHIFT] {
        let mut app = open("#2962FF");
        app.key_with(NamedKey::Tab, modifiers);
        assert_eq!(focus(&app), Some(HEX), "{modifiers:?}");
        app.text("3a7bd5");
        app.key(NamedKey::Enter);
        assert_eq!(app.edits, [set("#3a7bd5")], "{modifiers:?}");
    }
}

#[test]
fn arrows_move_through_the_colours_and_enter_sets_one() {
    let mut app = open("{color.series-3}");
    // The default is 0, and Series 1 to 8 are 1 to 8.
    assert_eq!(focus(&app), Some(tile(3)), "the one in use");
    assert!(app.key(NamedKey::ArrowRight).redraw);
    app.key(NamedKey::ArrowLeft);
    for (key, to) in [
        (NamedKey::ArrowRight, 4),
        (NamedKey::ArrowDown, 4),
        (NamedKey::ArrowUp, 0),
        (NamedKey::ArrowLeft, 0),
        (NamedKey::ArrowDown, 1),
        (NamedKey::ArrowLeft, 0),
        (NamedKey::ArrowRight, 1),
        (NamedKey::ArrowRight, 2),
    ] {
        app.key(key);
        assert_eq!(focus(&app), Some(tile(to)), "{key:?}");
    }
    assert!(
        app.texts().contains(&"Series 2".to_owned()),
        "its name shows"
    );
    app.key(NamedKey::Enter);
    assert_eq!(app.edits, [set("{color.series-2}")]);
    assert!(app.screen.picker.is_none(), "and the picker closes");
    assert_eq!(app.screen.ui.focus(), Some(control("colour")));
}

#[test]
fn the_arrows_stop_at_the_last_colour() {
    let mut app = open("{color.series-8}");
    app.key(NamedKey::ArrowRight);
    assert_eq!(focus(&app), Some(tile(8)));
    // Picking the colour in use changes nothing.
    app.key(NamedKey::Enter);
    assert_eq!(app.edits, []);
    assert!(app.screen.picker.is_none());
}

#[test]
fn a_default_that_is_a_series_colour_is_offered_once() {
    let colours = |default| PickerColours {
        value: "#123456",
        default,
        held: true,
    };
    assert_eq!(colours("{color.series-2}").offered().len(), 8);
    let offered = colours("{color.up}").offered();
    assert_eq!(offered.len(), 9);
    assert_eq!(offered.first().map(String::as_str), Some("{color.up}"));
}

#[test]
fn the_heading_names_the_default() {
    let mut app = open("#2962ff");
    let shown = app.texts();
    assert!(shown.contains(&"Default".to_owned()), "{shown:?}");
    app.key(NamedKey::ArrowDown);
    let shown = app.texts();
    assert!(!shown.contains(&"Default".to_owned()), "{shown:?}");
    assert!(shown.contains(&"Series 1".to_owned()), "{shown:?}");
}

/// The pointer moving onto the colour at `index` of the open picker.
fn over(app: &mut App, index: usize) -> Input {
    let Some(Command::Clip { offset, .. }) = app.draw().commands.pop() else {
        panic!("the card's widgets come last");
    };
    let mut screen = app.screen.clone();
    let form = app.form();
    let colours = colours_of(&form, "colour").expect("a colour");
    let (_, picker) = screen.picker.as_mut().expect("an open picker");
    let tree = picker.tree(colours, &app.theme);
    let lengths = Lengths::from_theme(&app.theme);
    let ui = picker.card.ui_mut();
    let rect = ui.rect_of(&tree, tile(index), &lengths, measure());
    let rect = rect.expect("a colour on offer");
    Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: Point::new(offset.x + rect.x + 4.0, offset.y + rect.y + 4.0),
        modifiers: Modifiers::default(),
    })
}

#[test]
fn the_heading_follows_whichever_moved_last() {
    let mut app = open("{color.series-3}");
    let heading = |app: &mut App| {
        let card = app.draw().commands.pop().expect("the card's widgets");
        texts(&[card]).into_iter().next().unwrap_or_default()
    };
    assert_eq!(heading(&mut app), "Series 3");
    let (over_six, over_seven) = (over(&mut app, 6), over(&mut app, 7));
    app.input(&over_six);
    assert_eq!(heading(&mut app), "Series 6", "the pointer moved");
    app.key(NamedKey::ArrowRight);
    assert_eq!(heading(&mut app), "Series 4", "then the focus");
    app.input(&over_six);
    assert_eq!(heading(&mut app), "Series 4", "the pointer rests");
    app.input(&over_seven);
    assert_eq!(heading(&mut app), "Series 7", "and moves on");
    app.key(NamedKey::Enter);
    assert_eq!(app.edits, [set("{color.series-4}")]);
}

#[test]
fn a_hex_value_is_set_on_enter_with_or_without_its_hash() {
    for (typed, value) in [
        ("#3A7BD5", "#3A7BD5"),
        ("3a7bd5", "#3a7bd5"),
        (" #3a7bd580 ", "#3a7bd580"),
    ] {
        let mut app = open("{color.up}");
        type_hex(&mut app, typed);
        app.key(NamedKey::Enter);
        assert_eq!(app.edits, [set(value)], "{typed}");
        assert!(app.screen.picker.is_none());
    }
}

#[test]
fn a_refused_hex_value_keeps_the_picker_open_and_says_what_fits() {
    let mut app = open("{color.up}");
    type_hex(&mut app, "blue");
    app.key(NamedKey::Enter);
    assert_eq!(app.edits, []);
    let note = "Use a hex value, like #3A7BD5";
    let has_note = |app: &mut App| app.texts().join(" ").contains(note);
    assert!(has_note(&mut app));
    app.text("s");
    assert!(!has_note(&mut app), "typing clears it");
}

#[test]
fn the_hex_field_shows_the_colour_in_use() {
    let mut app = open("#2962FF");
    let shown = app.texts();
    // In the form's control, the picker's heading, the default's tile and the hex field.
    assert_eq!(shown.iter().filter(|text| *text == "#2962FF").count(), 4);
    assert!(shown.contains(&"Default".to_owned()), "in either case");
    app.key(NamedKey::Tab);
    app.key(NamedKey::Enter);
    assert_eq!(app.edits, [], "nothing was typed");
    assert!(app.screen.picker.is_none());
    let frame = open("#2962FF").draw();
    assert_eq!(frame.text_area, None, "the colours have focus first");
}

#[test]
fn escape_drops_what_was_typed_and_a_press_elsewhere_uses_it() {
    let mut app = open("{color.up}");
    type_hex(&mut app, "3a7bd5");
    app.key(NamedKey::Escape);
    assert_eq!(app.edits, [], "Escape closes the picker, not the form");
    assert!(app.screen.picker.is_none());

    let mut app = open("{color.up}");
    type_hex(&mut app, "3a7bd5");
    assert!(app.draw().text_area.is_some(), "the caret's place");
    click_at(&mut app, Point::new(2.0, 2.0));
    assert_eq!(app.edits, [set("#3a7bd5")]);
    assert!(app.screen.picker.is_none());
}

#[test]
fn tab_goes_between_the_colours_and_the_field() {
    let mut app = open("{color.series-3}");
    app.key(NamedKey::Tab);
    assert_eq!(focus(&app), Some(HEX));
    app.key(NamedKey::Tab);
    assert_eq!(focus(&app), Some(tile(3)), "the one in use");
    // The arrows move the caret there, not the focus.
    app.key(NamedKey::Tab);
    app.key(NamedKey::ArrowLeft);
    assert_eq!(focus(&app), Some(HEX));
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    for modifiers in [Modifiers::CONTROL, alt, meta] {
        app.key_with(NamedKey::Tab, modifiers);
        assert_eq!(focus(&app), Some(HEX), "{modifiers:?} isn't the picker's");
    }
}

#[test]
fn a_picker_goes_when_its_field_does() {
    let mut app = open("{color.up}");
    app.schema.groups.truncate(1);
    app.draw();
    assert!(app.screen.picker.is_none());
}

#[test]
fn a_typed_value_needs_every_digit() {
    for text in ["", "#", "#12", "12345", "#12345g", "{color.up}"] {
        assert_eq!(read(text), None, "{text}");
    }
}

#[test]
fn text_does_nothing_while_a_colour_has_focus() {
    let event = TextEvent::Commit("x".into());
    let mut picker = ColourPicker::new(COLOURS);
    let did = picker.text(COLOURS, &event, &Theme::default(), measure());
    assert!(did.picked.is_none() && !did.closed);
}

#[test]
fn a_series_default_leaves_one_row_of_colours() {
    let mut app = open("{color.series-5}");
    let colour = FieldKind::Colour {
        default: "{color.series-1}".into(),
    };
    app.schema.groups[1].fields[0].kind = colour;
    let shown = app.texts();
    assert!(!shown.contains(&"Series 1".to_owned()), "{shown:?}");
    app.key(NamedKey::ArrowLeft);
    app.key(NamedKey::ArrowUp);
    app.key(NamedKey::ArrowDown);
    assert_eq!(focus(&app), Some(tile(4)), "nothing above or below");
}

#[test]
fn only_the_colour_in_use_has_a_tick() {
    let ticks = |value| {
        let mut app = open(value);
        let mut ink = app.theme.ink_on(Paint::from_setting(value).unwrap(), 0);
        if let Paint::Token(token) = ink {
            ink = Paint::Raised(token, 2);
        }
        leaves(&app.draw().commands)
            .into_iter()
            .filter(|command| {
                matches!(command, Command::Polyline { stroke, points }
                    if stroke.color == ink && points.len() == 3)
            })
            .count()
    };
    assert_eq!(ticks("{color.series-3}"), 1);
    assert_eq!(ticks("#2962FF"), 1, "the default, in capitals");
    assert_eq!(ticks("#123456"), 0);
}

#[test]
fn an_edit_taken_back_leaves_the_colour_as_it_is() {
    for value in ["{color.series-1}", "#2962ff"] {
        let mut app = open(value);
        app.key(NamedKey::Tab);
        app.key(NamedKey::End);
        app.text("x");
        app.key(NamedKey::Backspace);
        app.key(NamedKey::Enter);
        assert_eq!(app.edits, [], "{value}");
        assert!(app.screen.picker.is_none());
    }
}

#[test]
fn tab_belongs_to_the_input_method_while_it_composes() {
    let mut app = open("{color.up}");
    app.key(NamedKey::Tab);
    let form = app.form();
    let mut screen = app.screen.clone();
    let preedit = TextEvent::Preedit {
        text: "a".into(),
        cursor: None,
    };
    screen.text(&plain(&form), &preedit, &app.theme, measure());
    app.screen = screen;
    app.key(NamedKey::Tab);
    assert_eq!(focus(&app), Some(HEX));
}

#[test]
fn another_layer_closes_the_picker() {
    let mut app = open("{color.up}");
    let form = app.form();
    let context = FormContext {
        target: 1,
        ..plain(&form)
    };
    let mut screen = app.screen.clone();
    screen.draw(&context, &app.theme, window(), measure());
    assert!(screen.picker.is_none());
    app.draw();
    assert!(app.screen.picker.is_some());
}

#[test]
fn a_finger_still_down_when_a_key_opens_the_picker_is_forgotten() {
    let mut app = App::new();
    let touch = |finger, phase, point| {
        Input::Touch(TouchEvent {
            phase,
            finger,
            point,
        })
    };
    app.key(NamedKey::Tab);
    app.screen.ui.set_focus(Some(control("colour")));
    app.input(&touch(1, TouchPhase::Started, Point::new(300.0, 500.0)));
    app.screen.ui.set_focus(Some(control("colour")));
    app.key(NamedKey::Enter);
    assert!(app.screen.picker.is_some());
    app.input(&touch(1, TouchPhase::Ended, Point::new(300.0, 500.0)));
    app.key(NamedKey::Escape);
    let bands = app.centre(control("bands"));
    app.input(&touch(2, TouchPhase::Started, bands));
    app.input(&touch(2, TouchPhase::Ended, bands));
    assert_eq!(app.edits.len(), 1, "another finger works: {:?}", app.edits);
}

/// What Enter on the colour in use, and then on its hex value typed again, set in the form of
/// `context`.
fn confirmed(context: &FormContext<'_>, hex: &str) -> [Vec<FormEdit>; 2] {
    let theme = Theme::default();
    let key = |named| {
        Input::Key(KeyEvent {
            key: KeyName::Named(named),
            unmodified: KeyName::Named(named),
            state: KeyState::Pressed,
            modifiers: Modifiers::default(),
        })
    };
    let run = |typed: Option<&str>| {
        let mut screen = SettingsScreen::new();
        screen.draw(context, &theme, window(), measure());
        screen.ui.set_focus(Some(control("colour")));
        screen.input(context, &key(NamedKey::Enter), &theme, measure());
        assert!(screen.picker.is_some());
        screen.draw(context, &theme, window(), measure());
        if let Some(typed) = typed {
            screen.input(context, &key(NamedKey::Tab), &theme, measure());
            screen.text(context, &TextEvent::Commit(typed.into()), &theme, measure());
        }
        screen
            .input(context, &key(NamedKey::Enter), &theme, measure())
            .edits
    };
    [run(None), run(Some(hex))]
}

#[test]
fn the_colour_shown_can_be_set_in_a_layer_that_does_not_hold_it() {
    let schema = schema();
    let form_of = |layers: [Settings; 2], target| {
        let values: Vec<Vec<u8>> = layers
            .iter()
            .map(|values| values.encode().expect("encodes"))
            .collect();
        layer_form(&schema, &values, target)
    };
    // On offer, so that Enter picks it, and set as the theme's colour even when its hex is typed.
    let orange = || Settings::new().with("colour", "{color.series-3}");
    let digits = hex(Theme::default().color(ColorToken::Series3));
    let empty = Settings::new;
    let cases = [
        ("held", [orange(), empty()], 0, false),
        (
            "overridden by the layer above",
            [empty(), orange()],
            0,
            true,
        ),
        ("overridden with the same", [orange(), orange()], 0, true),
        ("from the layer below", [orange(), empty()], 1, true),
    ];
    for (case, layers, target, is_set) in cases {
        let form = form_of(layers, target);
        let expected = if is_set {
            vec![set("{color.series-3}")]
        } else {
            vec![]
        };
        let [picked, typed] = confirmed(&plain(&form), &digits);
        assert_eq!(picked, expected, "picked, {case}");
        assert_eq!(typed, expected, "typed, {case}");
    }
    // A damaged value shows the default, which can be picked to repair it.
    let form = form_of([Settings::new().with("colour", "blue"), empty()], 0);
    let entry = form.sections.iter().flat_map(|section| &section.entries);
    let entry = entry.into_iter().find(|entry| entry.field.name == "colour");
    assert!(entry.expect("drawn").problem.is_some());
    let [picked, _] = confirmed(&plain(&form), "#2962ff");
    assert_eq!(picked, [set("#2962ff")]);
}

#[test]
fn a_picker_in_a_page_opens_inside_the_form() {
    let mut app = App::new();
    app.settings = Settings::new().with("colour", "{color.up}");
    let form = app.form();
    let context = plain(&form);
    let mut screen = SettingsScreen::new();
    // Just tall enough for the form, so there is no room for the card below the colour.
    let area = Rect {
        height: 330.0,
        ..PAGE
    };
    let mut open_at = |area| {
        screen.picker = None;
        screen.ui.set_focus(Some(control("colour")));
        screen.draw_in(&context, &app.theme, area, measure());
        let enter = Input::Key(KeyEvent {
            key: KeyName::Named(NamedKey::Enter),
            unmodified: KeyName::Named(NamedKey::Enter),
            state: KeyState::Pressed,
            modifiers: Modifiers::default(),
        });
        screen.input(&context, &enter, &app.theme, measure());
        let frame = screen.draw_in(&context, &app.theme, area, measure());
        let tree = semantic_in(&screen, &context, &app.theme, drawn(area));
        let field = find(&tree, control("colour").0).expect("drawn").rect;
        (field, card_rect(&frame.commands))
    };
    let (field, card) = open_at(area);
    assert!(card.y + card.height < field.y, "above {field:?}: {card:?}");
    assert!(card.y >= area.y - 4.0);
    let (field, card) = open_at(Rect {
        height: 700.0,
        ..PAGE
    });
    assert!(card.y > field.y + field.height, "below {field:?}: {card:?}");
}

/// Where the picker that `commands` draw is, which its shadow says.
fn card_rect(commands: &[Command]) -> Rect {
    let shadow = leaves(commands).into_iter().find_map(|command| {
        let Command::Shadow { rect, .. } = command else {
            return None;
        };
        Some(*rect)
    });
    shadow.expect("an open picker")
}

#[test]
fn a_card_with_an_open_list_fits_a_plugins_draw_list() {
    let options = ["a", "b"].map(Into::into).to_vec();
    let tree = Widget::dropdown(Key(1), "Source", options, 0, |index| index);
    let theme = Theme::default();
    let lengths = Lengths::from_theme(&theme);
    // Near the bottom, so the card opens above its anchor and the list above its field, where a
    // shadow is in the most pieces.
    let place = CardPlace {
        anchor: Rect {
            x: 300.0,
            y: 500.0,
            width: 96.0,
            height: 28.0,
        },
        room: Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 540.0,
        },
    };
    let mut card = Card::new();
    card.view(&tree, place, &lengths, measure());
    card.ui_mut().set_focus(Some(Key(1)));
    let enter = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    card.input(&tree, &enter, &lengths, measure());
    let mut commands = card.view(&tree, place, &lengths, measure()).commands;
    let is_shadow = |command: &&Command| matches!(command, Command::Shadow { .. });
    let one = leaves(&commands).into_iter().find(is_shadow).cloned();
    commands.push(one.expect("the card's"));
    let shadows = leaves(&commands).into_iter().filter(is_shadow).count();
    assert!(
        shadows > 10 && shadows + 10 <= MAX_SHADOWS,
        "{shadows} leaves room for more"
    );
    let viewed = PanelResponse::Viewed(Viewed {
        commands,
        ..Viewed::default()
    });
    let bytes = viewed.encode().expect("it encodes");
    assert_eq!(
        PanelResponse::decode(&bytes).expect("the host takes it"),
        viewed
    );
}

#[test]
fn only_the_picker_shows_focus_while_it_is_open() {
    let rings = |app: &mut App| {
        leaves(&app.draw().commands)
            .into_iter()
            .filter(|command| {
                matches!(command, Command::Polyline { stroke, .. }
                    if matches!(stroke.color, Paint::Raised(ColorToken::Focus, _)))
            })
            .count()
    };
    let mut app = open("{color.up}");
    assert_eq!(rings(&mut app), 1, "round a colour of the picker");
    app.key(NamedKey::Escape);
    assert_eq!(rings(&mut app), 1, "and then round the field");
}

#[test]
fn an_app_opens_a_picker_beside_a_colour_of_its_own() {
    let theme = Theme::default();
    let place = CardPlace {
        anchor: Rect {
            x: 500.0,
            y: 40.0,
            width: 96.0,
            height: 28.0,
        },
        room: Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        },
    };
    let mut picker = ColourPicker::new(COLOURS);
    let frame = picker.view(COLOURS, &theme, place, measure());
    assert_eq!(frame.text_area, None, "a colour has focus first");
    let rect = card_rect(&frame.commands);
    assert!((rect.x - 500.0).abs() < 0.01 && rect.y > 68.0, "{rect:?}");
    let press = |named| {
        Input::Key(KeyEvent {
            key: KeyName::Named(named),
            unmodified: KeyName::Named(named),
            state: KeyState::Pressed,
            modifiers: Modifiers::default(),
        })
    };
    let did = picker.input(COLOURS, &press(NamedKey::ArrowDown), &theme, measure());
    assert!(did.redraw && !did.closed && did.picked.is_none());
    let did = picker.input(COLOURS, &press(NamedKey::Enter), &theme, measure());
    assert_eq!(did.picked.as_deref(), Some("{color.series-1}"));
    assert!(did.closed);

    let mut picker = ColourPicker::new(COLOURS);
    picker.input(COLOURS, &press(NamedKey::Tab), &theme, measure());
    let frame = picker.view(COLOURS, &theme, place, measure());
    let area = frame.text_area.expect("the hex field has focus");
    assert!(area.field.x > 500.0 && area.caret.y > area.field.y);
    let typed = TextEvent::Commit("3a7bd5".into());
    let did = picker.text(COLOURS, &typed, &theme, measure());
    assert!(did.redraw && !did.closed);
    let did = picker.input(COLOURS, &press(NamedKey::Enter), &theme, measure());
    assert_eq!(did.picked.as_deref(), Some("#3a7bd5"));
    let mut picker = ColourPicker::new(COLOURS);
    let did = picker.input(COLOURS, &press(NamedKey::Escape), &theme, measure());
    assert!(did.closed && did.picked.is_none());
}

#[test]
fn the_pointer_is_a_hand_over_a_colour_and_a_beam_over_the_hex_field() {
    let mut app = open("{color.series-3}");
    let over_tile = over(&mut app, 6);
    assert_eq!(app.input(&over_tile).cursor, Cursor::Hand);
    app.key(NamedKey::Tab);
    let field = app.draw().text_area.expect("the hex field has focus").field;
    let at = |point| {
        Input::Pointer(PointerEvent {
            action: PointerAction::Moved,
            point,
            modifiers: Modifiers::default(),
        })
    };
    let over_field = at(Point::new(field.x + 20.0, field.y + 5.0));
    assert_eq!(app.input(&over_field).cursor, Cursor::Text);
    let away = at(Point::new(2.0, 2.0));
    assert_eq!(app.input(&away).cursor, Cursor::Arrow);
}

#[test]
fn a_default_that_changes_under_an_open_picker_moves_no_focus() {
    let theme = Theme::default();
    let enter = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let colours = |value, default| PickerColours {
        value,
        default,
        held: false,
    };
    let picked = |before, after| {
        let mut picker = ColourPicker::new(before);
        picker.input(after, &enter, &theme, measure()).picked
    };
    // The default's row goes, and then comes.
    let (up, series) = ("{color.up}", "{color.series-1}");
    let third = "{color.series-3}";
    let is_third = Some(third.to_owned());
    assert_eq!(picked(colours(third, up), colours(third, series)), is_third);
    assert_eq!(picked(colours(third, series), colours(third, up)), is_third);
    // A colour that is no longer on offer isn't picked, and neither is another in its place.
    assert_eq!(picked(colours(up, up), colours(up, series)), None);
}

#[test]
fn a_setting_changed_by_an_undo_can_be_picked_again() {
    let theme = Theme::default();
    let mut picker = ColourPicker::new(COLOURS);
    let changed = PickerColours {
        value: "{color.series-1}",
        ..COLOURS
    };
    let enter = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let did = picker.input(changed, &enter, &theme, measure());
    assert_eq!(did.picked.as_deref(), Some("{color.up}"));
}
