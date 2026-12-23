use achart_abi::settings_schema::{
    Choice, Field, FieldKind, Group, GroupRole, Importance, Problem, When,
};
use achart_abi::{Setting, Settings, SettingsCodec, SettingsSchema};
use achart_chart::testing::leaves;
use achart_core::{ChartId, ColumnSpec, ColumnType, NodeId, Schema, WindowId};
use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey,
    PointerAction, PointerEvent, TextEvent,
};
use achart_draw::semantic::{Node, Role};
use achart_draw::theme::{
    ColorToken, DashToken, LengthToken, Lengths, Mode, Theme, ThemeFile, Token, Value,
};
use achart_draw::{Command, Length, Paint, Point, Rect};
use achart_host::{Layer, SettingsForm, View, resolve};
use achart_ui::Area;

use super::{
    FormContext, FormEdit, Part, SettingsScreen, colour_label, f64_to_int, fits_side_by_side,
    inside, key_of, target_label, tree,
};
use crate::LogicalSize;
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::trust::panel_rect;
use crate::trust::tests::{measure, on_panel, outside_the_column_of};

fn field(name: &str, label: &str, kind: FieldKind, importance: Importance) -> Field {
    Field {
        name: name.into(),
        label: label.into(),
        kind,
        importance,
        help: String::new(),
        when: None,
        local: false,
        aliases: Vec::new(),
        keywords: Vec::new(),
    }
}

/// A schema with a field of every kind, an advanced one, and one that applies only with
/// another on.
#[expect(clippy::too_many_lines, reason = "a field of every kind, written out")]
pub(super) fn schema() -> SettingsSchema {
    let int = FieldKind::Int {
        default: 14,
        min: 1,
        max: 500,
        step: 2,
        slider: None,
        unit: "bars".into(),
    };
    let f64 = FieldKind::F64 {
        default: 2.0,
        min: 0.5,
        max: 5.0,
        step: 0.5,
        slider: None,
        unit: String::new(),
    };
    let choice = FieldKind::Choice {
        default: "close".into(),
        options: [
            ("open", "Open"),
            ("high", "High"),
            ("low", "Low"),
            ("close", "Close"),
        ]
        .into_iter()
        .map(|(value, label)| Choice {
            value: value.into(),
            label: label.into(),
        })
        .collect(),
    };
    let mut width = field("width", "Band width", f64, Importance::Secondary);
    width.when = Some(When {
        field: "bands".into(),
        values: vec![Setting::Bool(true)],
    });
    SettingsSchema {
        version: 1,
        groups: vec![
            Group {
                label: "Inputs".into(),
                role: GroupRole::Inputs,
                fields: vec![
                    field("period", "Period", int, Importance::Primary),
                    field(
                        "source",
                        "Source",
                        FieldKind::Column {
                            default: "close".into(),
                            types: vec![ColumnType::F64],
                        },
                        Importance::Primary,
                    ),
                    field("price", "Price", choice, Importance::Secondary),
                    field(
                        "bands",
                        "Bands",
                        FieldKind::Bool { default: false },
                        Importance::Secondary,
                    ),
                    width,
                ],
            },
            Group {
                label: "Style".into(),
                role: GroupRole::Style,
                fields: vec![
                    field(
                        "colour",
                        "Colour",
                        FieldKind::Colour {
                            default: "#2962ff".into(),
                        },
                        Importance::Secondary,
                    ),
                    field(
                        "line",
                        "Line",
                        FieldKind::LineStyle {
                            default: "solid".into(),
                        },
                        Importance::Secondary,
                    ),
                    field(
                        "name",
                        "Name",
                        FieldKind::Text {
                            default: String::new(),
                        },
                        Importance::Advanced,
                    ),
                ],
            },
        ],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

fn bars() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
            ColumnSpec::new("high", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// `form` with no target picker, as the app's preferences show.
pub(super) fn plain<'a>(form: &'a SettingsForm<'a>) -> FormContext<'a> {
    FormContext {
        form,
        title: "Moving average",
        targets: &[],
        target: 0,
    }
}

pub(super) fn window() -> LogicalSize<u32> {
    LogicalSize::new(800, 900)
}

/// A form, its screen and what the user asked for, as an app keeps them: each edit is set in
/// the settings, and the form built again from them.
pub(super) struct App {
    pub(super) schema: SettingsSchema,
    pub(super) settings: Settings,
    pub(super) input: Option<Schema>,
    pub(super) screen: SettingsScreen,
    pub(super) theme: Theme,
    pub(super) edits: Vec<FormEdit>,
}

impl App {
    pub(super) fn new() -> Self {
        Self {
            schema: schema(),
            settings: Settings::new(),
            input: Some(bars()),
            screen: SettingsScreen::new(),
            theme: Theme::default(),
            edits: Vec::new(),
        }
    }

    pub(super) fn form(&self) -> SettingsForm<'_> {
        SettingsForm::new(&self.schema, &self.settings, self.input.as_ref())
    }

    pub(super) fn draw(&mut self) -> super::FormFrame {
        let form = SettingsForm::new(&self.schema, &self.settings, self.input.as_ref());
        self.screen
            .draw(&plain(&form), &self.theme, window(), measure())
    }

    fn take(&mut self, edits: &[FormEdit]) {
        for edit in edits {
            match edit {
                FormEdit::Set { field, value } => {
                    self.settings = self.settings.clone().with(field.as_str(), value.clone());
                }
                FormEdit::Origin { field, .. } => {
                    self.settings = self
                        .settings
                        .iter()
                        .filter(|(name, _)| name != field)
                        .fold(Settings::new(), |kept, (name, value)| {
                            kept.with(name, value.clone())
                        });
                }
                FormEdit::Target(_) | FormEdit::Close => {}
            }
            self.edits.push(edit.clone());
        }
    }

    pub(super) fn input(&mut self, input: &Input) -> super::FormResponse {
        self.draw();
        let form = SettingsForm::new(&self.schema, &self.settings, self.input.as_ref());
        let response = self
            .screen
            .input(&plain(&form), input, &self.theme, measure());
        self.take(&response.edits);
        response
    }

    pub(super) fn text(&mut self, text: &str) {
        self.draw();
        let form = SettingsForm::new(&self.schema, &self.settings, self.input.as_ref());
        let event = TextEvent::Commit(text.into());
        let response = self
            .screen
            .text(&plain(&form), &event, &self.theme, measure());
        self.take(&response.edits);
    }

    pub(super) fn key(&mut self, key: NamedKey) -> super::FormResponse {
        self.key_with(key, Modifiers::default())
    }

    pub(super) fn key_with(&mut self, key: NamedKey, modifiers: Modifiers) -> super::FormResponse {
        let event = |state| {
            Input::Key(KeyEvent {
                key: KeyName::Named(key),
                unmodified: KeyName::Named(key),
                state,
                modifiers,
            })
        };
        let response = self.input(&event(KeyState::Pressed));
        let released = self.input(&event(KeyState::Released));
        super::FormResponse {
            edits: [response.edits, released.edits].concat(),
            ..response
        }
    }

    /// Clicks the centre of the widget with `key`, and returns the edits it made.
    pub(super) fn click(&mut self, key: achart_ui::Key) -> Vec<FormEdit> {
        let point = self.centre(key);
        let before = self.edits.len();
        for action in [
            PointerAction::Pressed(MouseButton::Primary),
            PointerAction::Released(MouseButton::Primary),
        ] {
            self.input(&Input::Pointer(PointerEvent {
                action,
                point,
                modifiers: Modifiers::default(),
            }));
        }
        self.edits.split_off(before)
    }

    /// The semantic tree of the form as drawn, in the window's pixels.
    fn semantic(&self) -> Node {
        semantic_of(&self.screen, &plain(&self.form()), &self.theme)
    }

    /// A point in the widget with `key`, on its text for a field: past a number field's minus.
    pub(super) fn centre(&self, key: achart_ui::Key) -> Point {
        let tree = self.semantic();
        let node = find(&tree, key.0).unwrap_or_else(|| panic!("no widget {key:?} in {tree:#?}"));
        Point::new(
            node.rect.x + (node.rect.width / 2.0).min(30.0),
            node.rect.y + node.rect.height / 2.0,
        )
    }

    pub(super) fn texts(&mut self) -> Vec<String> {
        texts(&self.draw().commands)
    }

    /// What a fresh screen draws of the form, leaving this one as it is.
    fn clone_texts(&self) -> Vec<String> {
        let form = self.form();
        let mut screen = self.screen.clone();
        texts(
            &screen
                .draw(&plain(&form), &self.theme, window(), measure())
                .commands,
        )
    }
}

/// The semantic tree of `form` as `screen` would draw it in the test window, moved into the
/// window's pixels.
fn semantic_of(screen: &SettingsScreen, context: &FormContext<'_>, theme: &Theme) -> Node {
    let inner = inside(theme, panel_rect(theme, window()));
    semantic_in(screen, context, theme, inner)
}

/// The semantic tree of `context`'s form with the state `screen` holds, laid out in `inner` of
/// the window.
pub(super) fn semantic_in(
    screen: &SettingsScreen,
    context: &FormContext<'_>,
    theme: &Theme,
    inner: Rect,
) -> Node {
    let mut ui = screen.ui.clone();
    ui.set_semantic_tree(true);
    let area = Area {
        width: inner.width,
        height: inner.height,
        focused: true,
    };
    let frame = ui.view(
        &tree(context, &screen.kept, theme, inner.height),
        area,
        &Lengths::from_theme(theme),
        measure(),
    );
    let mut root = frame.semantic.expect("asked for");
    shift(&mut root, inner.x, inner.y);
    root
}

fn shift(node: &mut Node, dx: f32, dy: f32) {
    node.rect.x += dx;
    node.rect.y += dy;
    for child in &mut node.children {
        shift(child, dx, dy);
    }
}

pub(super) fn find(node: &Node, id: u64) -> Option<&Node> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, id))
}

pub(super) fn texts(commands: &[Command]) -> Vec<String> {
    leaves(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text { content, .. } => Some(content.clone()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

pub(super) fn control(name: &str) -> achart_ui::Key {
    key_of(name, Part::Control)
}

#[test]
fn each_kind_of_field_gets_its_widget() {
    let app = App::new();
    let tree = app.semantic();
    let role = |name: &str| find(&tree, control(name).0).map(|node| node.role);
    assert_eq!(role("period"), Some(Role::TextField), "a number field");
    assert_eq!(role("price"), Some(Role::RadioGroup), "four short options");
    assert_eq!(
        role("source"),
        Some(Role::Button),
        "a dropdown of the input's columns"
    );
    assert_eq!(role("bands"), Some(Role::Checkbox), "a switch");
    assert_eq!(role("width"), Some(Role::TextField), "a number field");
    assert_eq!(role("colour"), Some(Role::Button), "a swatch and a name");
    assert_eq!(role("line"), Some(Role::RadioGroup), "a segmented control");
    assert_eq!(role("name"), None, "advanced, hidden");
    let mut shown = app.clone_texts();
    shown.retain(|text| ["Solid", "Dashed", "Dotted"].contains(&text.as_str()));
    assert_eq!(
        shown,
        ["Solid", "Dashed", "Dotted"],
        "the line styles by name"
    );
    let value = |name: &str| find(&tree, control(name).0).map(|node| node.value.clone());
    assert_eq!(value("period").as_deref(), Some("14 bars"));
    assert_eq!(value("source").as_deref(), Some("Close"), "not `close`");
    assert_eq!(value("colour").as_deref(), Some("#2962FF"));

    let mut no_input = App::new();
    no_input.input = None;
    let tree = no_input.semantic();
    assert_eq!(
        find(&tree, control("source").0).map(|node| node.role),
        Some(Role::TextField),
        "a column typed by name without an input"
    );
}

#[test]
fn a_swatch_shows_the_colour() {
    let mut app = App::new();
    let frame = app.draw();
    let blue = Paint::Color(achart_draw::Color {
        r: 0x29,
        g: 0x62,
        b: 0xff,
        a: 0xff,
    });
    assert!(
        has_fill(&frame.commands, blue),
        "the swatch is filled with the colour"
    );
}

#[test]
fn a_colour_goes_by_its_name() {
    let cases = [
        ("{color.up}", "Up"),
        ("{color.candle-up-body}", "Up"),
        ("{color.candle-up-border}", "Up"),
        ("{color.candle-up-wick}", "Up"),
        ("{color.candle-down-body}", "Down"),
        ("{color.candle-down-border}", "Down"),
        ("{color.candle-down-wick}", "Down"),
        ("{color.series-2}", "Series 2"),
        ("{color.selected-row-text}", "Selected row text"),
        ("{plugin/acme.ma/fast-line}", "Fast line"),
        ("#2962ff", "#2962FF"),
        ("#2962ff80", "#2962FF80"),
        ("oklch(1 0 0)", "#FFFFFF"),
        ("neither", "Invalid"),
        ("{color.neither}", "Invalid"),
        ("{plugin/acme.ma/accent", "Invalid"),
        ("{plugin/acme/-}", "-"),
        ("{plugin/acme/accent.}", "Accent."),
        ("{plugin/acme/line.fast_1}", "Fast 1"),
        ("{plugin/a b/x}", "Invalid"),
        ("{plugin/acme/Fast}", "Invalid"),
        ("{plugin/accent}", "Invalid"),
        ("{plugin//accent}", "Invalid"),
        ("{plugin/acme.ma/}", "Invalid"),
        ("{plugin/acme.ma/a/b}", "Invalid"),
    ];
    for (value, label) in cases {
        assert_eq!(colour_label(value), label, "{value}");
    }
}

#[test]
fn no_form_shows_a_raw_token() {
    let mut app = App::new();
    app.settings = Settings::new().with("colour", "{color.candle-up-body}");
    let shown = app.texts();
    assert!(shown.contains(&"Up".to_owned()), "{shown:?}");
    assert!(!shown.iter().any(|text| text.contains('{')), "{shown:?}");
}

#[test]
fn numbers_switches_and_choices_send_their_value() {
    let mut app = App::new();
    assert_eq!(
        app.click(control("period")),
        [],
        "a click in the text sends nothing"
    );
    let response = app.key(NamedKey::ArrowUp);
    assert!(response.used, "the field takes the arrow");
    assert_eq!(
        app.edits,
        [FormEdit::Set {
            field: "period".into(),
            value: Setting::Int(16),
        }],
        "an arrow steps the number by its step"
    );
    assert_eq!(app.settings.get("period"), Some(&Setting::Int(16)));

    app.edits.clear();
    assert_eq!(
        app.click(control("bands")),
        [FormEdit::Set {
            field: "bands".into(),
            value: Setting::Bool(true),
        }],
        "a click on the switch"
    );

    // A click opens the dropdown; Escape closes it, Enter opens it again, and the user moves
    // down from Close and picks High.
    app.click(control("source"));
    app.key(NamedKey::Escape);
    app.edits.clear();
    app.key(NamedKey::Enter);
    app.key(NamedKey::ArrowDown);
    app.key(NamedKey::Enter);
    assert_eq!(
        app.edits,
        [FormEdit::Set {
            field: "source".into(),
            value: Setting::Str("high".into()),
        }],
        "the column's name as the input has it"
    );

    app.edits.clear();
    assert_eq!(
        app.click(control("price")),
        [FormEdit::Set {
            field: "price".into(),
            value: Setting::Str("open".into()),
        }],
        "the first option"
    );
}

#[test]
fn a_line_style_is_picked_from_its_options() {
    let mut app = App::new();
    let node = find(&app.semantic(), control("line").0)
        .cloned()
        .expect("drawn");
    let dashed = node.children.get(1).expect("three options");
    let point = Point::new(
        dashed.rect.x + dashed.rect.width / 2.0,
        dashed.rect.y + dashed.rect.height / 2.0,
    );
    for action in [
        PointerAction::Pressed(MouseButton::Primary),
        PointerAction::Released(MouseButton::Primary),
    ] {
        app.input(&Input::Pointer(PointerEvent {
            action,
            point,
            modifiers: Modifiers::default(),
        }));
    }
    assert_eq!(
        app.edits,
        [FormEdit::Set {
            field: "line".into(),
            value: Setting::Str("dashed".into()),
        }]
    );
}

/// The index of the line style `app` shows as chosen.
fn chosen_style(app: &App) -> Option<usize> {
    let tree = app.semantic();
    let node = find(&tree, control("line").0).expect("drawn");
    node.children
        .iter()
        .position(|option| option.states.selected)
}

/// Presses the option at `index` of the line styles.
fn press_style(app: &mut App, index: usize) -> Vec<FormEdit> {
    let tree = app.semantic();
    let node = find(&tree, control("line").0).expect("drawn");
    let option = node.children.get(index).expect("three options").rect;
    let point = Point::new(
        option.x + option.width / 2.0,
        option.y + option.height / 2.0,
    );
    let before = app.edits.len();
    app.input(&Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(MouseButton::Primary),
        point,
        modifiers: Modifiers::default(),
    }));
    app.edits.split_off(before)
}

#[test]
fn a_line_style_from_the_theme_shows_the_one_it_resolves_to() {
    let token = Token::Dash(DashToken::Series2);
    for (dash, shown) in [
        ("none", Some(0)),
        ("4 2", Some(1)),
        ("0 2", Some(2)),
        ("6 2 0 2", None),
    ] {
        let mut layer = achart_draw::theme::Layer::new("dash");
        layer.set(token, Value::parse_for(token.kind(), dash).unwrap());
        let mut app = App::new();
        app.theme = Theme::default().with(layer);
        app.settings = Settings::new().with("line", "{dash.series-2}");
        assert_eq!(chosen_style(&app), shown, "{dash}");
    }
    let mut app = App::new();
    app.settings = Settings::new().with("line", "{plugin/a b/x}");
    assert_eq!(chosen_style(&app), None, "a damaged value");
}

#[test]
fn picking_the_value_shown_sets_it_when_the_layer_doesnt_hold_it() {
    let set = |field: &str, value: Setting| {
        [FormEdit::Set {
            field: field.into(),
            value,
        }]
    };
    let solid = || Setting::Str("solid".into());
    let mut app = App::new();
    assert_eq!(press_style(&mut app, 0), set("line", solid()), "a default");
    assert_eq!(press_style(&mut app, 0), [], "held now");
    app.settings = Settings::new().with("line", "{dash.series-1}");
    let held = "a style that follows the theme";
    assert_eq!(press_style(&mut app, 0), set("line", solid()), "{held}");

    for (field, value) in [
        ("period", Setting::Int(14)),
        ("price", Setting::Str("close".into())),
    ] {
        app.screen.ui.set_focus(Some(control(field)));
        app.edits.clear();
        app.key(NamedKey::Enter);
        assert_eq!(app.edits, set(field, value), "{field}: a default");
        app.key(NamedKey::Enter);
        assert_eq!(app.edits.len(), 1, "{field}: held now");
    }
    app.settings = app.settings.with("bands", true);
    app.screen.ui.set_focus(Some(control("width")));
    app.edits.clear();
    app.key(NamedKey::Enter);
    assert_eq!(
        app.edits,
        set("width", Setting::F64(2.0)),
        "width: a default"
    );
}

#[test]
fn a_value_that_a_higher_layer_overrides_can_be_set_to_the_one_shown() {
    let schema = schema();
    let close = Settings::new()
        .with("price", "close")
        .encode()
        .expect("encodes");
    let open = Settings::new()
        .with("price", "open")
        .encode()
        .expect("encodes");
    // The edited layer holds Open, and the layer above it gives the Close that shows.
    let values = [Vec::new(), open, close];
    let form = layer_form(&schema, &values, 1);
    let theme = Theme::default();
    let mut screen = SettingsScreen::new();
    screen.draw(&plain(&form), &theme, window(), measure());
    screen.ui.set_focus(Some(control("price")));
    let enter = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let edits = screen.input(&plain(&form), &enter, &theme, measure()).edits;
    let set = FormEdit::Set {
        field: "price".into(),
        value: Setting::Str("close".into()),
    };
    assert_eq!(edits, [set]);
}

#[test]
fn text_is_sent_on_enter_or_when_the_field_is_left_and_only_if_it_fits() {
    let mut app = App::new();
    app.input = None;
    app.click(control("source"));
    app.key(NamedKey::End);
    for _ in 0.."close".len() {
        app.key(NamedKey::Backspace);
    }
    app.text("high");
    assert_eq!(app.edits, [], "nothing sent while typing");
    assert!(
        app.texts().contains(&"high".to_owned()),
        "the field shows it"
    );
    app.key(NamedKey::Enter);
    assert_eq!(
        app.edits,
        [FormEdit::Set {
            field: "source".into(),
            value: Setting::Str("high".into()),
        }],
        "Enter sends it"
    );

    app.edits.clear();
    app.click(control("source"));
    app.key(NamedKey::End);
    for _ in 0.."high".len() {
        app.key(NamedKey::Backspace);
    }
    app.key(NamedKey::Tab);
    assert_eq!(app.edits, [], "an empty column name isn't sent");
    let shown = app.texts();
    assert!(
        shown.contains(&"Must name a column".to_owned()),
        "says why: {shown:?}"
    );
    app.click(control("source"));
    app.text("low");
    app.key(NamedKey::Tab);
    assert_eq!(
        app.edits,
        [FormEdit::Set {
            field: "source".into(),
            value: Setting::Str("low".into()),
        }],
        "leaving the field sends what fits"
    );
    assert!(
        !app.texts().iter().any(|text| text.starts_with("Must name")),
        "and the warning goes"
    );
}

#[test]
fn enter_sets_the_text_shown_in_a_layer_that_does_not_hold_it() {
    let typed = |settings: Settings, leave: NamedKey| {
        let mut app = App::new();
        app.input = None;
        app.settings = settings;
        app.click(control("source"));
        app.key(NamedKey::End);
        app.text("x");
        app.key(NamedKey::Backspace);
        app.key(leave);
        app.edits
    };
    let close = FormEdit::Set {
        field: "source".into(),
        value: Setting::Str("close".into()),
    };
    assert_eq!(
        typed(Settings::new(), NamedKey::Enter),
        [close],
        "the default"
    );
    assert_eq!(typed(Settings::new(), NamedKey::Tab), [], "taken back");
    let held = Settings::new().with("source", "close");
    assert_eq!(typed(held, NamedKey::Enter), [], "held already");
}

#[test]
fn tab_moves_through_the_controls_in_order_and_escape_closes() {
    let mut app = App::new();
    let mut visited = Vec::new();
    for _ in 0..8 {
        app.key(NamedKey::Tab);
        visited.push(app.screen.ui.focus());
    }
    let expected = [
        Some(super::ADVANCED),
        Some(control("period")),
        Some(control("source")),
        Some(control("price")),
        Some(control("bands")),
        Some(control("colour")),
        Some(control("line")),
        Some(super::ADVANCED),
    ];
    assert_eq!(
        visited, expected,
        "the band width doesn't apply, so it's skipped"
    );
    let back = app.key_with(NamedKey::Tab, Modifiers::SHIFT);
    assert!(back.used);
    assert_eq!(
        app.screen.ui.focus(),
        Some(control("line")),
        "Shift+Tab goes back"
    );

    app.click(control("source"));
    let response = app.key(NamedKey::Escape);
    assert!(response.used, "the click opened the dropdown");
    assert!(
        !app.edits.contains(&FormEdit::Close),
        "Escape closes the open dropdown first"
    );
    app.key(NamedKey::Escape);
    assert_eq!(app.edits.last(), Some(&FormEdit::Close), "then the form");
}

#[test]
fn the_advanced_switch_shows_the_advanced_fields() {
    let mut app = App::new();
    assert!(!app.screen.advanced(), "hidden at first");
    assert!(!app.texts().contains(&"Name".to_owned()));
    let edits = app.click(super::ADVANCED);
    assert_eq!(edits, [], "the switch changes no setting");
    assert!(app.screen.advanced());
    assert!(
        app.texts().contains(&"Name".to_owned()),
        "the advanced field shows"
    );

    let mut plain = App::new();
    for group in &mut plain.schema.groups {
        group
            .fields
            .retain(|field| field.importance != Importance::Advanced);
    }
    assert!(
        !plain.texts().contains(&"Advanced".to_owned()),
        "no switch without an advanced field"
    );
}

#[test]
fn a_field_that_doesnt_apply_is_dimmed_and_disabled() {
    let mut app = App::new();
    let tree = app.semantic();
    let width = find(&tree, control("width").0).expect("drawn");
    assert!(width.states.disabled, "the band width waits for bands");
    app.settings = app.settings.clone().with("bands", true);
    let tree = app.semantic();
    let width = find(&tree, control("width").0).expect("drawn");
    assert!(!width.states.disabled, "and applies with them on");
}

/// The values of each layer of a stack, from the bottom.
fn stack() -> Vec<Vec<u8>> {
    [
        Settings::new()
            .with("period", 21_i64)
            .with("line", "dashed"),
        Settings::new()
            .with("price", "open")
            .with("period", 900_i64),
        Settings::new().with("bands", true),
    ]
    .iter()
    .map(|values| values.encode().expect("encodes"))
    .collect()
}

const NAMES: [&str; 3] = ["Workspace", "This chart", "This one"];

pub(super) fn layer_form<'a>(
    schema: &'a SettingsSchema,
    values: &[Vec<u8>],
    target: usize,
) -> SettingsForm<'a> {
    let layers: Vec<Layer<'_>> = values
        .iter()
        .zip(NAMES)
        .map(|(values, name)| Layer {
            name,
            version: 1,
            values,
        })
        .collect();
    SettingsForm::for_layer(schema, &resolve(schema, &layers), target, View::Full, None)
}

#[test]
fn a_layer_marks_each_value_a_layer_set_and_names_the_one_above_it() {
    let schema = schema();
    let values = stack();
    let targets: Vec<String> = NAMES.iter().map(|&name| name.into()).collect();
    let theme = Theme::default();
    let form = layer_form(&schema, &values, 1);
    let context = FormContext {
        form: &form,
        title: "Moving average",
        targets: &targets,
        target: 1,
    };
    let mut screen = SettingsScreen::new();
    let frame = screen.draw(&context, &theme, window(), measure());
    let shown = texts(&frame.commands);
    for expected in [
        "This chart",
        "Must be from 1 to 500",
        "Overridden by This one",
    ] {
        assert!(
            shown.contains(&expected.to_owned()),
            "{expected} in {shown:?}"
        );
    }
    assert!(
        !shown.contains(&"This one".to_owned()),
        "a value from above is named once, in its note"
    );
    let tree = semantic_of(&screen, &context, &theme);
    let dots: Vec<&str> = ["period", "source", "price", "bands", "colour", "line"]
        .into_iter()
        .filter(|name| find(&tree, key_of(name, Part::Origin).0).is_some())
        .collect();
    assert_eq!(
        dots,
        ["period", "price", "bands", "line"],
        "a dot for a value of its own, or of the layer above or below"
    );

    let dot = find(&tree, key_of("price", Part::Origin).0).expect("drawn");
    assert_eq!(dot.name, "Price, changed");
    let point = Point::new(dot.rect.x + 2.0, dot.rect.y + 2.0);
    let mut edits = Vec::new();
    for action in [
        PointerAction::Pressed(MouseButton::Primary),
        PointerAction::Released(MouseButton::Primary),
    ] {
        let input = pointer(action, point);
        edits.extend(screen.input(&context, &input, &theme, measure()).edits);
    }
    assert_eq!(
        edits,
        [FormEdit::Origin {
            field: "price".into(),
            anchor: dot.rect,
        }],
        "with where the dot is in the window"
    );
}

#[test]
fn the_picker_switches_layers_and_drops_what_was_typed_for_the_last() {
    let schema = schema();
    let values = stack();
    let targets: Vec<String> = NAMES.iter().map(|&name| name.into()).collect();
    let theme = Theme::default();
    let mut screen = SettingsScreen::new();
    let form = layer_form(&schema, &values, 2);
    let context = |form, target| FormContext {
        form,
        title: "Moving average",
        targets: &targets,
        target,
    };
    screen.draw(&context(&form, 2), &theme, window(), measure());
    screen.kept.drafts.insert("source".into(), "hi".into());
    let key = |named| {
        Input::Key(KeyEvent {
            key: KeyName::Named(named),
            unmodified: KeyName::Named(named),
            state: KeyState::Pressed,
            modifiers: Modifiers::default(),
        })
    };
    screen.ui.set_focus(Some(super::TARGET));
    let mut edits = Vec::new();
    for named in [
        NamedKey::Enter,
        NamedKey::ArrowUp,
        NamedKey::ArrowUp,
        NamedKey::Enter,
    ] {
        edits.extend(
            screen
                .input(&context(&form, 2), &key(named), &theme, measure())
                .edits,
        );
    }
    assert_eq!(edits, [FormEdit::Target(0)]);
    let form = layer_form(&schema, &values, 0);
    screen.draw(&context(&form, 0), &theme, window(), measure());
    assert!(
        screen.kept.drafts.is_empty(),
        "the other layer's drafts are gone"
    );
}

#[test]
fn a_layer_the_host_cant_edit_says_why_and_takes_no_edits() {
    let schema = schema();
    let mut values = stack();
    if let Some(layer) = values.get_mut(1) {
        *layer = vec![0xc1];
    }
    let targets: Vec<String> = NAMES.iter().map(|&name| name.into()).collect();
    let theme = Theme::default();
    let form = layer_form(&schema, &values, 1);
    let context = FormContext {
        form: &form,
        title: "Moving average",
        targets: &targets,
        target: 1,
    };
    let mut screen = SettingsScreen::new();
    let frame = screen.draw(&context, &theme, window(), measure());
    assert!(texts(&frame.commands).contains(&"Can't read this layer".to_owned()));
    let tree = semantic_of(&screen, &context, &theme);
    let period = find(&tree, control("period").0).expect("drawn");
    assert!(period.states.disabled, "a field can't be edited");
}

#[test]
fn long_labels_in_any_script_wrap_inside_the_panel() {
    let mut app = App::new();
    if let Some(group) = app.schema.groups.first_mut() {
        if let Some(field) = group.fields.first_mut() {
            field.label =
                "Период скользящей средней по закрытию свечей за выбранный интервал".into();
        }
        group.label = "移動平均線の計算に使う入力項目と期間の設定".into();
    }
    let frame = app.draw();
    let theme = Theme::default();
    let panel = panel_rect(&theme, window());
    assert_eq!(
        outside_the_column_of(&frame.commands, panel, &theme, measure()),
        [],
        "no line reaches past the panel"
    );
    let shown = texts(&frame.commands).concat();
    assert!(shown.contains("скользящей"), "{shown}");
}

#[test]
fn layers_are_named_for_the_picker() {
    let target = |scope, variant| LayerTarget {
        plugin: "sma".into(),
        scope,
        variant,
    };
    let cases = [
        (target(TargetScope::Defaults, Variant::All), "Your defaults"),
        (target(TargetScope::Workspace, Variant::All), "Workspace"),
        (
            target(
                TargetScope::Window(WindowId(1)),
                Variant::Timeframe("1h".into()),
            ),
            "This window, 1h",
        ),
        (
            target(
                TargetScope::Chart(ChartId(1)),
                Variant::Symbol("BTC".into()),
            ),
            "This chart, BTC",
        ),
        (
            target(
                TargetScope::Node(NodeId::from_index(1)),
                Variant::Both {
                    symbol: "BTC".into(),
                    timeframe: "1h".into(),
                },
            ),
            "This one, BTC 1h",
        ),
        (
            target(TargetScope::Series(achart_core::SeriesId(1)), Variant::All),
            "This one",
        ),
    ];
    for (target, label) in cases {
        assert_eq!(target_label(&target), label);
    }
}

#[test]
fn a_number_comes_back_as_an_integer_within_its_limits() {
    let cases = [
        (14.0, 1, 500, 14, "inside"),
        (0.0, 1, 500, 1, "below"),
        (1.0e20, 1, 500, 500, "far above"),
        (f64::NAN, -3, 5, 0, "not a number saturates to 0"),
        (9.0e18, 0, i64::MAX, 9_000_000_000_000_000_000, "past 2^53"),
    ];
    for (value, min, max, int, case) in cases {
        assert_eq!(f64_to_int(value, min, max), int, "{case}");
    }
}

#[test]
fn the_form_sits_inside_the_panels_padding_and_its_caret_in_the_window() {
    let mut app = App::new();
    app.input = None;
    let frame = app.draw();
    let theme = Theme::default();
    let panel = panel_rect(&theme, window());
    let padding = theme.length(LengthToken::LargeSpace);
    let Some(Command::Clip { offset, rect, .. }) = frame.commands.get(3) else {
        panic!("the form's widgets in a clip: {:?}", frame.commands.get(3));
    };
    assert_eq!(
        (offset.x, offset.y, rect.width, rect.height),
        (
            panel.x + padding,
            panel.y + padding,
            panel.width - 2.0 * padding,
            panel.height - 2.0 * padding
        )
    );
    assert_eq!(frame.text_area, None, "no field has focus");
    app.click(control("source"));
    let frame = app.draw();
    let tree = app.semantic();
    let field = find(&tree, control("source").0).expect("drawn").rect;
    let area = frame.text_area.expect("the column field has focus");
    assert_eq!(
        (area.field.x, area.field.y, area.field.height),
        (field.x, field.y, field.height),
        "in the window's pixels"
    );
    assert!(
        area.caret.x >= field.x && area.caret.y >= field.y,
        "{area:?}"
    );
}

/// Where the test page puts its form.
pub(super) const PAGE: Rect = Rect {
    x: 240.0,
    y: 60.0,
    width: 400.0,
    height: 500.0,
};

/// Where a form in [`PAGE`] is laid out: 4 pixels further out on each side, one `width.focus` for
/// the form's focus ring and one for its scroll area's.
fn drawn_page() -> Rect {
    drawn(PAGE)
}

/// The same for a form in `area`.
pub(super) fn drawn(area: Rect) -> Rect {
    Rect {
        x: area.x - 4.0,
        y: area.y - 4.0,
        width: area.width + 8.0,
        height: area.height + 8.0,
    }
}

#[test]
fn a_form_in_a_page_draws_only_its_sections() {
    let app = App::new();
    let form = app.form();
    let targets = ["Your defaults".to_owned(), "This one".to_owned()];
    let context = FormContext {
        targets: &targets,
        ..plain(&form)
    };
    let mut screen = SettingsScreen::new();
    let alone = screen.draw(&context, &app.theme, window(), measure());
    assert!(texts(&alone.commands).contains(&"Moving average".to_owned()));
    let frame = screen.draw_in(&context, &app.theme, PAGE, measure());
    let [Command::Clip { .. }] = frame.commands.as_slice() else {
        panic!(
            "expected only a clip, with no fill or outline: {:?}",
            frame.commands
        );
    };
    let shown = texts(&frame.commands);
    let first = shown.iter().find(|text| !text.is_empty());
    assert_eq!(first.map(String::as_str), Some("Period"), "a primary field");
    for left_out in ["Moving average", "Your defaults", "Advanced"] {
        assert!(!shown.iter().any(|text| text == left_out), "{left_out}");
    }
}

#[test]
fn a_form_in_a_page_lines_up_with_its_area() {
    let app = App::new();
    let form = app.form();
    let mut screen = SettingsScreen::new();
    let frame = screen.draw_in(&plain(&form), &app.theme, PAGE, measure());
    let Some(Command::Clip { offset, rect, .. }) = frame.commands.first() else {
        panic!("a clip: {:?}", frame.commands);
    };
    let drawn = drawn_page();
    assert_eq!((offset.x, offset.y), (drawn.x, drawn.y));
    assert_eq!((rect.width, rect.height), (drawn.width, drawn.height));
    assert!(
        frame.height > 0.0 && frame.height < PAGE.height,
        "a short form leaves room: {}",
        frame.height
    );
    let low = Rect {
        height: 80.0,
        ..PAGE
    };
    let scrolled = screen.draw_in(&plain(&form), &app.theme, low, measure());
    let is_close = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(
        is_close(scrolled.height, low.height),
        "a form that scrolls takes it all: {}",
        scrolled.height
    );
    // Room for exactly the form's height leaves nothing to scroll.
    let exact = Rect {
        height: frame.height,
        ..PAGE
    };
    let fitted = screen.draw_in(&plain(&form), &app.theme, exact, measure());
    assert!(
        is_close(fitted.height, frame.height),
        "{} of {}",
        fitted.height,
        frame.height
    );
}

#[test]
fn a_form_keeps_room_for_its_themes_focus_ring() {
    let app = App::new();
    let form = app.form();
    let theme = ThemeFile::parse("wide ring", "width.focus = 3")
        .unwrap()
        .theme(Mode::Dark)
        .unwrap();
    let low = Rect {
        height: 80.0,
        ..PAGE
    };
    let mut screen = SettingsScreen::new();
    let frame = screen.draw_in(&plain(&form), &theme, low, measure());
    let Some(Command::Clip { offset, rect, .. }) = frame.commands.first() else {
        panic!("a clip: {:?}", frame.commands);
    };
    // Two rings of 3 pixels on each side.
    assert_eq!((offset.x, offset.y), (low.x - 6.0, low.y - 6.0));
    assert_eq!(
        (rect.width, rect.height),
        (low.width + 12.0, low.height + 12.0)
    );
    assert!((frame.height - 80.0).abs() < 0.01, "{}", frame.height);
    assert!((screen.height - 86.0).abs() < 0.01, "{}", screen.height);
}

/// Where `commands` write `label`, and how large.
fn text_of(commands: &[Command], label: &str) -> Option<(Point, Length)> {
    leaves(commands).into_iter().find_map(|command| {
        if let Command::Text {
            content,
            origin,
            size,
            ..
        } = command
            && content == label
        {
            Some((*origin, *size))
        } else {
            None
        }
    })
}

#[test]
fn primary_fields_come_first_then_each_section_under_its_name() {
    let mut app = App::new();
    // A primary field that its section lists last.
    app.schema.groups[1].fields[1].importance = Importance::Primary;
    let form = app.form();
    let mut screen = SettingsScreen::new();
    let frame = screen.draw_in(&plain(&form), &app.theme, PAGE, measure());
    let labels = [
        "Period",
        "Source",
        "Line",
        "Inputs",
        "Price",
        "Bands",
        "Band width",
        "Style",
        "Colour",
    ];
    let mut shown = texts(&frame.commands);
    shown.retain(|text| labels.contains(&text.as_str()));
    assert_eq!(shown, labels);

    let size_of = |label| text_of(&frame.commands, label).map(|(_, size)| size);
    let pixels = |token| Some(Length::Pixels(app.theme.length(token)));
    assert_eq!(size_of("Period"), pixels(LengthToken::TextLg));
    assert_eq!(size_of("Price"), pixels(LengthToken::TextMd));
    assert_eq!(size_of("Inputs"), pixels(LengthToken::TextSm));
    let y_of = |label| text_of(&frame.commands, label).map(|(origin, _)| origin.y);
    let dividers: Vec<f32> = leaves(&frame.commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::Segments { stroke, segments } = command
                && stroke.color == Paint::Token(ColorToken::Divider)
                && let [[from, to]] = segments.as_slice()
                && (from.y - to.y).abs() < 0.01
            {
                Some(from.y)
            } else {
                None
            }
        })
        .collect();
    let [divider] = dividers.as_slice() else {
        panic!("one line, between the two sections: {dividers:?}");
    };
    assert!(y_of("Band width") < Some(*divider));
    assert!(Some(*divider) < y_of("Style"));
}

/// The steps the outlines in `color.border` are drawn on, or 0 for one on the frame's own.
fn border_steps(frame: &super::FormFrame) -> Vec<u8> {
    let mut steps: Vec<u8> = leaves(&frame.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Polyline { stroke, .. } | Command::StrokeRects { stroke, .. } => {
                match stroke.color {
                    Paint::Token(ColorToken::Border) => Some(0),
                    Paint::Raised(ColorToken::Border, step) => Some(step),
                    Paint::Token(_) | Paint::Raised(..) | Paint::Color(_) | Paint::Surface(_) => {
                        None
                    }
                }
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    steps.sort_unstable();
    steps.dedup();
    steps
}

#[test]
fn a_form_and_its_lists_follow_the_surface_under_them() {
    let mut app = App::new();
    // The surfaces drawn: a panel's or a list's.
    let surfaces = |frame: &super::FormFrame| -> Vec<Paint> {
        leaves(&frame.commands)
            .into_iter()
            .filter_map(|command| match command {
                Command::FillTriangles { color, .. } => Some(*color),
                Command::FillRects { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Shadow { .. }
                | Command::Text { .. }
                | Command::Clip { .. } => None,
            })
            .filter(|color| matches!(color, Paint::Surface(_)))
            .collect()
    };
    for mode in Mode::ALL {
        app.theme.set_mode(mode);
        let panel = app.draw();
        assert_eq!(surfaces(&panel), [Paint::Surface(2)], "{mode}: the panel");
        assert_eq!(border_steps(&panel), [2], "{mode}: its fields");
    }
    app.click(control("source"));
    let both = [Paint::Surface(2), Paint::Surface(2)];
    assert_eq!(surfaces(&app.draw()), both, "the panel and the list");

    let form = SettingsForm::new(&app.schema, &app.settings, app.input.as_ref());
    let mut screen = SettingsScreen::new();
    let page = screen.draw_in(&plain(&form), &app.theme, PAGE, measure());
    assert_eq!(border_steps(&page), [0], "an app's page is the background");
}

#[test]
fn a_form_of_primary_fields_shows_no_section_names() {
    let mut app = App::new();
    for group in &mut app.schema.groups {
        for field in &mut group.fields {
            field.importance = Importance::Primary;
        }
    }
    let shown = app.texts();
    assert!(shown.contains(&"Name".to_owned()), "{shown:?}");
    assert!(!shown.contains(&"Inputs".to_owned()), "{shown:?}");
}

#[test]
fn only_a_few_short_options_go_side_by_side() {
    let options = |labels: &[&str]| -> Vec<Choice> {
        labels
            .iter()
            .map(|&label| Choice {
                value: label.into(),
                label: label.into(),
            })
            .collect()
    };
    for (labels, side_by_side) in [
        (&["One"][..], false),
        (&["SMA", "EMA"], true),
        (&["SMA", "EMA", "WMA", "VWMA"], true),
        (&["Open", "High", "Low", "Typical"], true),
        (&["Open", "High", "Low", "Typically"], false),
        (&["A", "B", "C", "D", "E"], false),
        (&["Twelve chars", "Twelve chars"], true),
        (&["Thirteen char", "Twelve chars"], false),
    ] {
        assert_eq!(
            fits_side_by_side(&options(labels)),
            side_by_side,
            "{labels:?}"
        );
    }
}

#[test]
fn labels_and_controls_start_at_the_same_place_in_every_section() {
    let app = App::new();
    let form = app.form();
    let screen = SettingsScreen::new();
    // Wide enough that no label has to wrap.
    let page = Rect {
        width: 500.0,
        ..drawn_page()
    };
    let tree = semantic_in(&screen, &plain(&form), &app.theme, page);
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    // A mark, a label of 15.4 text sizes of 12 pixels, and two gaps.
    let controls = PAGE.x + 16.0 + 185.0 + 2.0 * 4.0;
    let grids: [&[&str]; 2] = [&["period", "source"], &["price", "bands", "width"]];
    for grid in grids {
        let mut last_middle = None;
        for name in grid {
            let rect = find(&tree, control(name).0).expect("drawn").rect;
            assert!(near(rect.x, controls), "{name}: {rect:?}");
            let middle = rect.y + rect.height / 2.0;
            if let Some(last) = last_middle.replace(middle) {
                assert!(near(middle - last, 40.0), "{name}: {last} to {middle}");
            }
        }
    }
    let line = find(&tree, control("line").0).expect("in the next section");
    assert!(near(line.rect.x, controls), "{:?}", line.rect);
}

#[test]
fn a_dot_or_a_note_moves_no_control_in_a_narrow_form() {
    let mut app = App::new();
    let page = Rect {
        width: 400.0,
        ..PAGE
    };
    // One in each section, beside controls of different widths.
    app.settings = Settings::new()
        .with("period", 15_i64)
        .with("line", "dotted");
    let form = app.form();
    let tree = semantic_in(&app.screen, &plain(&form), &app.theme, page);
    let x_of = |key: achart_ui::Key| find(&tree, key.0).expect("drawn").rect.x;
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    for name in ["bands", "line"] {
        assert!(near(x_of(control(name)), x_of(control("period"))), "{name}");
    }
    // A note wider than the controls' column wraps in it.
    let mut noted = app.screen.clone();
    noted
        .kept
        .refused
        .insert("period".into(), Problem::NotAColour);
    let with_note = semantic_in(&noted, &plain(&form), &app.theme, page);
    let period = find(&with_note, control("period").0).expect("drawn").rect.x;
    assert!(near(period, x_of(control("line"))), "with a note: {period}");
    let without = Settings::new();
    let form = SettingsForm::new(&app.schema, &without, app.input.as_ref());
    let plainly = semantic_in(&app.screen, &plain(&form), &app.theme, page);
    let period = find(&plainly, control("period").0).expect("drawn").rect.x;
    assert!(near(period, x_of(control("period"))), "{period}");
}

#[test]
fn a_dot_sits_before_its_control_in_the_middle_of_the_row() {
    let mut app = App::new();
    app.settings = Settings::new().with("line", "dotted");
    let tree = app.semantic();
    let rect = |key: achart_ui::Key| find(&tree, key.0).expect("drawn").rect;
    let dot = rect(key_of("line", Part::Origin));
    let line = rect(control("line"));
    assert!(dot.x < line.x, "{dot:?} and {line:?}");
    let middle = |rect: Rect| rect.y + rect.height / 2.0;
    assert!((middle(dot) - middle(line)).abs() < 0.01);
}

#[test]
fn a_dot_on_a_field_that_doesnt_apply_is_faint_and_still_opens_its_card() {
    let mut app = App::new();
    app.settings = Settings::new().with("width", 1.0);
    let faint = on_panel(ColorToken::TextFaint);
    assert!(has_fill(&app.draw().commands, faint));
    app.settings = app.settings.clone().with("bands", true);
    assert!(!has_fill(&app.draw().commands, faint), "it applies now");
    app.settings = Settings::new().with("width", 1.0);
    let edits = app.click(key_of("width", Part::Origin));
    assert!(
        matches!(edits.as_slice(), [FormEdit::Origin { field, .. }] if field == "width"),
        "{edits:?}"
    );
}

#[test]
fn a_tap_on_a_dot_sends_what_was_typed_first() {
    let mut app = App::new();
    app.input = None;
    app.settings = Settings::new().with("source", "high");
    let form = SettingsForm::new(&app.schema, &app.settings, None);
    let context = plain(&form);
    // Low enough that the form scrolls, so the tap acts when the finger lifts.
    let low = Rect {
        height: 120.0,
        ..PAGE
    };
    let mut screen = SettingsScreen::new();
    screen.ui.set_focus(Some(control("source")));
    screen.kept.drafts.insert("source".into(), "low".into());
    screen.draw_in(&context, &app.theme, low, measure());
    let drawn = Rect {
        height: low.height + 8.0,
        ..drawn_page()
    };
    let tree = semantic_in(&screen, &context, &app.theme, drawn);
    let dot = find(&tree, key_of("source", Part::Origin).0)
        .expect("drawn")
        .rect;
    let mut edits = Vec::new();
    for phase in [
        achart_draw::input::TouchPhase::Started,
        achart_draw::input::TouchPhase::Ended,
    ] {
        let touch = Input::Touch(achart_draw::input::TouchEvent {
            phase,
            finger: 1,
            point: Point::new(dot.x + 4.0, dot.y + 4.0),
        });
        edits.extend(screen.input(&context, &touch, &app.theme, measure()).edits);
    }
    assert!(
        matches!(edits.as_slice(), [FormEdit::Set { value, .. }, FormEdit::Origin { .. }]
            if *value == Setting::Str("low".into())),
        "{edits:?}"
    );
}

#[test]
fn the_anchor_of_a_dot_scrolled_away_is_at_the_forms_edge() {
    let mut app = App::new();
    app.settings = Settings::new()
        .with("period", 15_i64)
        .with("line", "dotted");
    let form = app.form();
    let context = plain(&form);
    let low = Rect {
        height: 120.0,
        ..PAGE
    };
    let mut screen = SettingsScreen::new();
    let mut anchor_of = |name, scrolled: f32| {
        screen.draw_in(&context, &app.theme, low, measure());
        let wheel = Input::Wheel(achart_draw::input::WheelEvent {
            point: Point::new(low.x + 50.0, low.y + 50.0),
            delta: achart_draw::input::WheelDelta::Pixels {
                x: 0.0,
                y: -scrolled,
            },
            modifiers: Modifiers::default(),
        });
        screen.input(&context, &wheel, &app.theme, measure());
        screen.ui.set_focus(Some(key_of(name, Part::Origin)));
        let enter = Input::Key(KeyEvent {
            key: KeyName::Named(NamedKey::Enter),
            unmodified: KeyName::Named(NamedKey::Enter),
            state: KeyState::Pressed,
            modifiers: Modifiers::default(),
        });
        let edits = screen.input(&context, &enter, &app.theme, measure()).edits;
        let [FormEdit::Origin { anchor, .. }] = edits.as_slice() else {
            panic!("the dot of {name}: {edits:?}");
        };
        *anchor
    };
    // The form is drawn from 4 above the page's area to 4 below it, and its scroll area ends 4
    // before that.
    let below = anchor_of("line", 0.0);
    let bottom = PAGE.y - 4.0 + 120.0 + 4.0;
    assert!((below.y + below.height - bottom).abs() < 0.01, "{below:?}");
    let above = anchor_of("period", 500.0);
    assert!((above.y - (PAGE.y - 4.0)).abs() < 0.01, "{above:?}");
}

#[test]
fn a_dot_drops_what_was_typed_and_refused() {
    let mut app = App::new();
    app.input = None;
    app.settings = Settings::new().with("source", "high");
    app.click(control("source"));
    app.key(NamedKey::End);
    for _ in 0.."high".len() {
        app.key(NamedKey::Backspace);
    }
    app.key(NamedKey::Enter);
    assert!(app.texts().contains(&"Must name a column".to_owned()));
    app.click(key_of("source", Part::Origin));
    let shown = app.texts();
    assert!(shown.contains(&"close".to_owned()), "{shown:?}");
    assert!(!shown.contains(&"Must name a column".to_owned()));
}

#[test]
fn a_click_lands_on_a_form_in_a_page() {
    let app = App::new();
    let form = app.form();
    let mut screen = SettingsScreen::new();
    screen.draw_in(&plain(&form), &app.theme, PAGE, measure());
    let tree = semantic_in(&screen, &plain(&form), &app.theme, drawn_page());
    let switch = find(&tree, control("bands").0).expect("the switch").rect;
    let mut edits = Vec::new();
    for action in [
        PointerAction::Pressed(MouseButton::Primary),
        PointerAction::Released(MouseButton::Primary),
    ] {
        let click = pointer(action, Point::new(switch.x + 2.0, switch.y + 2.0));
        let response = screen.input(&plain(&form), &click, &app.theme, measure());
        edits.extend(response.edits);
    }
    assert_eq!(
        edits,
        [FormEdit::Set {
            field: "bands".into(),
            value: Setting::Bool(true),
        }]
    );
}

/// A press or a release of the main button at `point`.
fn pointer(action: PointerAction, point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point,
        modifiers: Modifiers::default(),
    })
}

#[test]
fn a_press_on_the_apps_page_sends_what_was_typed() {
    let app = App::new();
    let form = app.form();
    let context = plain(&form);
    let mut screen = SettingsScreen::new();
    screen.draw_in(&context, &app.theme, PAGE, measure());
    let tree = semantic_in(&screen, &context, &app.theme, drawn_page());
    let period = find(&tree, control("period").0).expect("drawn").rect;
    let press = |point| pointer(PointerAction::Pressed(MouseButton::Primary), point);
    let on_field = press(Point::new(period.x + 30.0, period.y + 6.0));
    screen.input(&context, &on_field, &app.theme, measure());
    let typed = TextEvent::Commit("1".into());
    screen.text(&context, &typed, &app.theme, measure());
    let on_page = press(Point::new(10.0, 10.0));
    let edits = screen
        .input(&context, &on_page, &app.theme, measure())
        .edits;
    assert!(
        matches!(edits.as_slice(), [FormEdit::Set { field, .. }] if field == "period"),
        "{edits:?}"
    );
}

#[test]
fn an_app_shows_the_advanced_fields() {
    let app = App::new();
    let form = app.form();
    let advanced = form
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .find(|entry| entry.field.importance == Importance::Advanced)
        .expect("an advanced field")
        .field
        .label
        .clone();
    let mut screen = SettingsScreen::new();
    for shown in [false, true, false] {
        screen.set_advanced(shown);
        assert_eq!(screen.advanced(), shown);
        let frame = screen.draw_in(&plain(&form), &app.theme, PAGE, measure());
        assert_eq!(texts(&frame.commands).contains(&advanced), shown);
    }
}

#[test]
fn the_wheel_and_a_finger_land_where_the_form_is_drawn() {
    let mut app = App::new();
    let theme = Theme::default();
    let inner = inside(&theme, panel_rect(&theme, LogicalSize::new(800, 300)));
    let small = LogicalSize::new(800, 300);
    let form = SettingsForm::new(&app.schema, &app.settings, app.input.as_ref());
    let context = plain(&form);
    let before = app.screen.draw(&context, &theme, small, measure());
    // Near the bottom right of the form, which is past the form's own size in the window's
    // pixels, so only a point moved into the form's pixels reaches its scroll area.
    let corner = Point::new(inner.x + inner.width - 8.0, inner.y + inner.height - 8.0);
    let wheel = Input::Wheel(achart_draw::input::WheelEvent {
        point: corner,
        delta: achart_draw::input::WheelDelta::Lines { x: 0.0, y: -3.0 },
        modifiers: Modifiers::default(),
    });
    let response = app.screen.input(&context, &wheel, &theme, measure());
    assert!(response.used, "the form scrolls");
    let after = app.screen.draw(&context, &theme, small, measure());
    assert_ne!(before, after, "and what it shows moved");

    let mut touched = App::new();
    touched.draw();
    let tap = touched.centre(control("bands"));
    for phase in [
        achart_draw::input::TouchPhase::Started,
        achart_draw::input::TouchPhase::Ended,
    ] {
        touched.input(&Input::Touch(achart_draw::input::TouchEvent {
            phase,
            finger: 1,
            point: tap,
        }));
    }
    assert_eq!(
        touched.edits,
        [FormEdit::Set {
            field: "bands".into(),
            value: Setting::Bool(true),
        }],
        "a tap on the switch"
    );
}

/// A schema with one number field, `gap`, whose limits have more decimals than its step.
fn gap_schema() -> SettingsSchema {
    let gap = FieldKind::F64 {
        default: 0.14,
        min: 0.04,
        max: 1.0,
        step: 0.1,
        slider: None,
        unit: String::new(),
    };
    let count = FieldKind::Int {
        default: 7,
        min: 3,
        max: 40,
        step: 5,
        slider: None,
        unit: String::new(),
    };
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: "Style".into(),
            role: GroupRole::Style,
            fields: vec![
                field("gap", "Gap", gap, Importance::Primary),
                field("count", "Count", count, Importance::Primary),
            ],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

/// Every value `app` set that its field refuses.
fn refused_edits(app: &App) -> Vec<FormEdit> {
    app.edits
        .iter()
        .filter(|edit| match edit {
            FormEdit::Set { field, value } => app
                .schema
                .groups
                .iter()
                .flat_map(|group| &group.fields)
                .find(|known| known.name == *field)
                .is_none_or(|known| known.check(Some(value)).is_err()),
            FormEdit::Origin { .. } | FormEdit::Target(_) | FormEdit::Close => false,
        })
        .cloned()
        .collect()
}

#[test]
fn a_step_never_sends_a_number_past_its_limits() {
    let mut app = App::new();
    app.schema = gap_schema();
    app.click(control("gap"));
    app.key(NamedKey::ArrowDown);
    app.key(NamedKey::ArrowDown);
    assert_eq!(refused_edits(&app), [], "sent: {:?}", app.edits);
    assert_eq!(
        app.settings.get("gap"),
        Some(&Setting::F64(0.04)),
        "the bottom, not 0.0"
    );
}

#[test]
fn no_steps_or_typed_numbers_send_a_value_the_field_refuses() {
    let typed = [
        "0", "0.01", "-3", "1.04", "0.96", "0.55", "99", "2", "40.6", "abc", "",
    ];
    // A fixed pseudo-random walk, so a failure reproduces.
    let mut seed = 0x2545_f491_u32;
    let mut next = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        usize::try_from(seed).unwrap_or_default() % below
    };
    let mut app = App::new();
    app.schema = gap_schema();
    for _ in 0..300 {
        let name = ["gap", "count"].get(next(2)).copied().unwrap_or("gap");
        app.click(control(name));
        match next(3) {
            0 => {
                app.key(NamedKey::ArrowUp);
            }
            1 => {
                app.key(NamedKey::ArrowDown);
            }
            _ => {
                app.key(NamedKey::End);
                for _ in 0..8 {
                    app.key(NamedKey::Backspace);
                }
                app.text(typed.get(next(typed.len())).copied().unwrap_or_default());
                app.key(NamedKey::Enter);
            }
        }
        assert_eq!(refused_edits(&app), [], "sent: {:?}", app.edits);
    }
    assert!(
        app.edits.len() > 100,
        "the walk sent values: {:?}",
        app.edits
    );
}

#[test]
fn a_value_a_widget_sends_goes_through_the_fields_check() {
    let mut app = App::new();
    app.draw();
    let form = app.form();
    let response = |set| super::Applied {
        messages: vec![set],
        used: true,
        redraw: true,
        cursor: super::Cursor::Arrow,
    };
    let mut screen = app.screen.clone();
    let out = screen.apply(
        &form,
        response(super::Owned::Set("period".into(), Setting::Int(9000))),
    );
    assert_eq!(out.edits, [], "too large for the period");
    let shown = texts(
        &screen
            .draw(&plain(&form), &app.theme, window(), measure())
            .commands,
    );
    assert!(
        shown
            .iter()
            .any(|text| text.starts_with("Must be from 1 to 500")),
        "says why: {shown:?}"
    );
    let out = screen.apply(
        &form,
        response(super::Owned::Set("period".into(), Setting::Int(20))),
    );
    assert_eq!(
        out.edits,
        [FormEdit::Set {
            field: "period".into(),
            value: Setting::Int(20),
        }],
        "a value that fits"
    );
    let shown = texts(
        &screen
            .draw(&plain(&form), &app.theme, window(), measure())
            .commands,
    );
    assert!(
        !shown.iter().any(|text| text.starts_with("Must be")),
        "and the warning goes: {shown:?}"
    );
}

#[test]
fn escape_drops_a_typed_draft_before_it_closes_the_form() {
    let mut app = App::new();
    app.input = None;
    app.click(control("source"));
    app.key(NamedKey::End);
    app.text("zz");
    let before = app.texts();
    assert!(
        before.iter().any(|text| text.ends_with("zz")),
        "the draft shows: {before:?}"
    );
    let response = app.key(NamedKey::Escape);
    assert!(response.used && response.redraw, "Escape is taken");
    assert_eq!(app.edits, [], "the draft is dropped, not sent");
    let after = app.texts();
    assert!(
        !after.iter().any(|text| text.ends_with("zz")),
        "the field shows its value again: {after:?}"
    );
    assert_eq!(
        app.screen.ui.focus(),
        Some(control("source")),
        "and keeps the focus"
    );
    app.key(NamedKey::Escape);
    assert_eq!(app.edits, [FormEdit::Close], "the next one closes");
}

#[test]
fn escape_drops_a_refused_draft_and_its_warning() {
    let mut app = App::new();
    app.input = None;
    app.click(control("source"));
    app.key(NamedKey::End);
    for _ in 0.."close".len() {
        app.key(NamedKey::Backspace);
    }
    app.key(NamedKey::Enter);
    assert!(
        app.texts().iter().any(|text| text.starts_with("Must name")),
        "the draft is refused"
    );
    app.key(NamedKey::Escape);
    let shown = app.texts();
    assert!(
        !shown.iter().any(|text| text.starts_with("Must name")),
        "the warning goes with it: {shown:?}"
    );
    assert_eq!(app.edits, []);
}

fn has_fill(commands: &[Command], paint: Paint) -> bool {
    commands.iter().any(|cmd| match cmd {
        Command::FillRects { color, .. } | Command::FillTriangles { color, .. } => *color == paint,
        Command::Clip { commands, .. } => has_fill(commands, paint),
        Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Shadow { .. }
        | Command::Text { .. } => false,
    })
}

#[test]
fn colour_and_line_style_fields_accept_oklch_engine_tokens_and_own_plugin_tokens() {
    let mut app = App::new();
    app.schema.groups[1].fields[0].kind = FieldKind::Colour {
        default: "{color.series-2}".into(),
    };
    app.schema.groups[1].fields[1].kind = FieldKind::LineStyle {
        default: "{dash.series-2}".into(),
    };
    app.settings = app
        .schema
        .defaults()
        .with("colour", "{color.series-2}")
        .with("line", "{dash.series-2}");
    let form = SettingsForm::new_for(&app.schema, &app.settings, None, Some("acme.ma"));
    let drawn = app
        .screen
        .draw(&plain(&form), &app.theme, window(), measure());
    assert!(
        has_fill(&drawn.commands, on_panel(ColorToken::Series2)),
        "swatch renders colour token paint"
    );

    let send = |value: &str| super::Applied {
        messages: vec![super::Owned::Set(
            "colour".into(),
            Setting::Str(value.into()),
        )],
        used: true,
        redraw: true,
        cursor: super::Cursor::Arrow,
    };
    for value in [
        "oklch(0.62 0.15 160)",
        "{color.up}",
        "{plugin/acme.ma/accent}",
    ] {
        let out = app.screen.apply(&form, send(value));
        assert_eq!(
            out.edits,
            [FormEdit::Set {
                field: "colour".into(),
                value: Setting::Str(value.into()),
            }],
            "accepted colour: {value}"
        );
    }
    for refused in [
        "{color.live}",
        "{plugin/other.ma/accent}",
        "{dash.series-1}",
    ] {
        let out = app.screen.apply(&form, send(refused));
        assert_eq!(out.edits, [], "refused colour: {refused}");
    }
}

#[test]
fn response_cursors_map_to_abi_cursors() {
    let cases = [
        (achart_ui::Cursor::Arrow, super::Cursor::Arrow),
        (achart_ui::Cursor::Hand, super::Cursor::Hand),
        (achart_ui::Cursor::Text, super::Cursor::Text),
        (
            achart_ui::Cursor::ResizeLeftRight,
            super::Cursor::ResizeLeftRight,
        ),
    ];
    for (ui_cursor, expected) in cases {
        let applied = super::Applied::new(
            achart_ui::Response {
                messages: Vec::new(),
                used: false,
                redraw: false,
                cursor: ui_cursor,
                copied: None,
            },
            &mut |_| None,
        );
        assert_eq!(applied.cursor, expected, "{ui_cursor:?}");
    }
}
