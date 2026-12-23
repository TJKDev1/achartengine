use alloc::string::String;

use achart_abi::palette::PanePlace;
use achart_core::{Setting, Settings};
use achart_draw::Point;
use achart_draw::input::{Button as MouseButton, Input, Modifiers, PointerAction, PointerEvent};
use achart_draw::semantic::Node;
use achart_draw::theme::{DashToken, Layer, Lengths, Token, Value};
use achart_ui::{Area, Ui};

use super::*;
use crate::rows::CommandOwner;
use crate::test_support::{HalfEm, all_kinds_schema, dark_theme, indicator_schema};

#[test]
fn add_form_initializes_defaults_and_validates_updates() {
    let initial = Settings::new()
        .with("period", Setting::Int(21))
        .with("smooth", Setting::Int(99));
    let mut form = FormState::new(
        FormTarget::AddPlugin {
            plugin_id: String::from("achart.rsi"),
            plugin_name: String::from("RSI"),
            contained: true,
            place: PanePlace::New,
        },
        indicator_schema(),
        &initial,
    );
    assert_eq!(form.title(), "RSI", "Add form title");
    assert_eq!(form.submit_label(), "Add", "Add submit label");
    assert!(form.previews(), "contained Add plugin previews");
    assert_eq!(form.place(), Some(PanePlace::New), "initial place");
    assert_eq!(
        form.fields().len(),
        2,
        "Inputs fields only, no Style fields"
    );
    assert_eq!(
        form.values.get("period"),
        Some(&Setting::Int(21)),
        "initial period"
    );
    assert_eq!(
        form.values.get("smooth"),
        Some(&Setting::Bool(false)),
        "bad initial uses default"
    );

    assert!(!form.set_place(PanePlace::New), "same place returns false");
    assert!(
        form.set_place(PanePlace::Price),
        "changing place returns true"
    );
    assert_eq!(form.place(), Some(PanePlace::Price), "place updated");

    assert!(
        form.set_value("period", Setting::Int(30)),
        "valid update returns true"
    );
    assert!(
        !form.set_value("period", Setting::Int(30)),
        "identical update returns false"
    );
}

#[test]
fn add_form_tracks_refused_values_until_cleared() {
    let mut form = FormState::new(
        FormTarget::AddPlugin {
            plugin_id: String::from("achart.rsi"),
            plugin_name: String::from("RSI"),
            contained: true,
            place: PanePlace::New,
        },
        indicator_schema(),
        &Settings::new(),
    );
    assert!(
        !form.set_value("period", Setting::Int(9999)),
        "out-of-range rejected"
    );
    assert!(
        form.refused.contains_key("period"),
        "rejected value records problem"
    );
    assert!(
        !form.validate_all(),
        "validate_all fails while refused errors exist"
    );
    assert!(
        form.set_value("period", Setting::Int(20)),
        "valid updated value clears error"
    );
    assert!(
        !form.refused.contains_key("period"),
        "refused entry removed on valid value"
    );
    assert!(
        form.validate_all(),
        "validate_all succeeds after error cleared"
    );
}

#[test]
fn non_contained_command_and_plan_step_forms_never_preview() {
    let schema = indicator_schema();
    let add_uncontained = FormState::new(
        FormTarget::AddPlugin {
            plugin_id: String::from("net.feed"),
            plugin_name: String::from("Feed"),
            contained: false,
            place: PanePlace::Price,
        },
        schema.clone(),
        &Settings::new(),
    );
    assert!(
        !add_uncontained.previews(),
        "non-contained Add plugin never previews"
    );

    let mut cmd_form = FormState::new(
        FormTarget::Command {
            owner: CommandOwner::App,
            command_id: String::from("cmd.test"),
            command_title: String::from("Test Cmd"),
        },
        schema,
        &Settings::new(),
    );
    assert_eq!(cmd_form.title(), "Test Cmd", "Command form title");
    assert_eq!(cmd_form.submit_label(), "Run", "Command submit label");
    assert!(!cmd_form.previews(), "Command form never previews");
    assert_eq!(cmd_form.place(), None, "Command form has no pane place");
    assert!(
        !cmd_form.set_place(PanePlace::New),
        "set_place on Command form is false"
    );

    let plan_form = FormState::new(
        FormTarget::PlanAddStep {
            step_id: 1,
            plugin_id: String::from("achart.rsi"),
            plugin_name: String::from("RSI"),
            place: PanePlace::New,
        },
        all_kinds_schema(),
        &Settings::new(),
    );
    assert_eq!(plan_form.submit_label(), "Update step", "PlanAddStep label");
    assert!(!plan_form.previews(), "PlanAddStep does not live preview");
}

#[test]
fn form_drafts_and_widget_tree_render_all_field_kinds() {
    let mut form = FormState::new(
        FormTarget::AddPlugin {
            plugin_id: String::from("achart.all"),
            plugin_name: String::from("All Fields"),
            contained: true,
            place: PanePlace::Price,
        },
        all_kinds_schema(),
        &Settings::new(),
    );
    form.set_draft("label", String::from("  fast  "));
    assert!(
        form.commit_draft("label"),
        "valid text draft commits trimmed value"
    );
    assert_eq!(
        form.values.get("label"),
        Some(&Setting::Str(String::from("fast"))),
        "trimmed text stored"
    );
    assert!(!form.commit_draft("missing"), "absent draft returns false");

    form.set_draft("colour", String::from("not-a-colour"));
    assert!(
        !form.validate_all(),
        "invalid colour draft fails validate_all"
    );
    assert!(
        form.refused.contains_key("colour"),
        "colour failure recorded"
    );
    assert_eq!(
        form.drafts.get("colour").map(String::as_str),
        Some("not-a-colour"),
        "rejected draft stays visible in text box until fixed"
    );

    let theme = dark_theme();
    let lengths = Lengths::from_theme(&theme);
    let mut ui = Ui::new();
    ui.set_semantic_tree(true);
    let area = Area {
        width: 520.0,
        height: 360.0,
        focused: true,
    };
    let draw = {
        let widget = form_tree(&form, 260.0, &theme, |m| m);
        ui.view(&widget, area, &lengths, &HalfEm)
    };
    assert!(
        !draw.commands.is_empty(),
        "form_tree draws widgets for all 8 FieldKinds"
    );
    assert!(draw.semantic.is_some(), "form_tree produces semantic tree");

    form.set_draft("colour", String::from("#224466"));
    assert!(form.commit_draft("colour"), "valid colour draft commits");
    assert!(
        !form.drafts.contains_key("colour"),
        "committed draft is cleared once accepted"
    );
}

#[test]
fn form_validate_all_enforces_1_kib_cap_and_renders_error() {
    let mut form = FormState::new(
        FormTarget::PlanAddStep {
            step_id: 0,
            plugin_id: String::from("achart.note"),
            plugin_name: String::from("Note"),
            place: PanePlace::New,
        },
        crate::test_support::note_schema(),
        &Settings::new(),
    );
    assert!(
        form.set_value("note", Setting::Str("x".repeat(1015))),
        "1024-byte value stores"
    );
    assert!(form.validate_all(), "exact 1024-byte encoded form passes");
    assert!(form.error.is_none(), "valid form clears error");

    assert!(
        form.set_value("note", Setting::Str("x".repeat(1016))),
        "1025-byte value stores before form-level cap check"
    );
    assert!(
        !form.validate_all(),
        "form exceeding 1 KiB encoded arguments cap fails validate_all"
    );
    assert!(form.error.is_some(), "oversized form records error message");

    let theme = dark_theme();
    let lengths = Lengths::from_theme(&theme);
    let mut ui = Ui::new();
    ui.set_semantic_tree(true);
    let draw = {
        let widget = form_tree(&form, 260.0, &theme, |m| m);
        let area = Area {
            width: 520.0,
            height: 360.0,
            focused: true,
        };
        ui.view(&widget, area, &lengths, &HalfEm)
    };
    let sem = draw.semantic.expect("semantic tree present");
    let has_error = sem
        .children
        .iter()
        .any(|c| c.name.contains("1 KiB") || c.children.iter().any(|g| g.name.contains("1 KiB")));
    assert!(has_error, "form error is rendered in widget tree");
    assert!(
        form.set_place(PanePlace::Price) && form.error.is_none(),
        "changing place clears form error"
    );
}

#[test]
fn form_focus_helpers_handle_populated_and_empty_forms() {
    let populated = FormState::new(
        FormTarget::PlanAddStep {
            step_id: 0,
            plugin_id: String::from("achart.note"),
            plugin_name: String::from("Note"),
            place: PanePlace::New,
        },
        crate::test_support::note_schema(),
        &Settings::new(),
    );
    let first = populated.initial_focus_key();
    assert_eq!(
        first,
        Key::named("note").child(1),
        "first field key focused"
    );
    assert!(
        populated.is_text_or_number_focus(Some(first)),
        "text field recognized as text/number focus"
    );
    assert!(
        !populated.is_text_or_number_focus(None),
        "None is not text/number focus"
    );
    assert!(
        !populated.is_text_or_number_focus(Some(FORM_SUBMIT)),
        "submit button is not text/number focus"
    );

    let empty_schema = SettingsSchema {
        version: 1,
        groups: Vec::new(),
        presets: Vec::new(),
        steps: Vec::new(),
    };
    let empty_form = FormState::new(
        FormTarget::Command {
            owner: CommandOwner::App,
            command_id: String::from("cmd.empty"),
            command_title: String::from("Empty"),
        },
        empty_schema,
        &Settings::new(),
    );
    assert_eq!(
        empty_form.initial_focus_key(),
        FORM_SUBMIT,
        "empty form focuses submit button"
    );
}

#[test]
fn form_helpers_convert_numbers_and_place_control_maps_indices() {
    assert_eq!(f64_to_i64(f64::NAN, 1, 10), 1, "NaN clamps to min");
    assert_eq!(
        f64_to_i64(-2.6, -10, 10),
        -3,
        "negative rounds away from zero"
    );
    assert_eq!(
        f64_to_i64(2.6, -10, 10),
        3,
        "positive rounds away from zero"
    );
    assert!(
        (u64_to_f64(5) - 5.0).abs() < 1e-6,
        "u64_to_f64 converts step"
    );
    let Widget::Segmented(choices) = place_control(PanePlace::Price, |m| m) else {
        panic!("place_control returns Segmented widget");
    };
    let on_select = choices.on_select.expect("place on_select handler");
    assert_eq!(
        on_select.message(0),
        FormMessage::Place(PanePlace::Price),
        "0 -> Price"
    );
    assert_eq!(
        on_select.message(1),
        FormMessage::Place(PanePlace::New),
        "1 -> New"
    );
}

#[test]
fn form_accepts_own_plugin_tokens_on_plugin_targets() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let add_own = FormTarget::AddPlugin {
        plugin_id: String::from("acme.plug"),
        plugin_name: String::from("Acme"),
        contained: true,
        place: PanePlace::Price,
    };
    let plan_own = FormTarget::PlanAddStep {
        step_id: 1,
        plugin_id: String::from("acme.plug"),
        plugin_name: String::from("Acme"),
        place: PanePlace::New,
    };
    assert_eq!(add_own.plugin_id(), Some("acme.plug"), "AddPlugin id");
    assert_eq!(plan_own.plugin_id(), Some("acme.plug"), "PlanAddStep id");

    let initial_own = Settings::new()
        .with("colour", "{plugin/acme.plug/alt}")
        .with("dash", "{plugin/acme.plug/dash2}");
    for target in [add_own.clone(), plan_own] {
        let mut form = FormState::new(target, schema.clone(), &initial_own);
        assert_eq!(
            form.values.get("colour"),
            Some(&Setting::from("{plugin/acme.plug/alt}")),
            "initial own colour token kept"
        );
        assert_eq!(
            form.values.get("dash"),
            Some(&Setting::from("{plugin/acme.plug/dash2}")),
            "initial own dash token kept"
        );
        assert!(form.validate_all(), "own tokens pass validate_all");
        assert!(
            form.set_value("colour", Setting::from("{plugin/acme.plug/third}")),
            "own colour token edit accepted"
        );
        assert!(
            !form.set_value("colour", Setting::from("{plugin/other.plug/bad}")),
            "foreign colour token edit refused"
        );
        assert!(form.refused.contains_key("colour"), "foreign edit recorded");
        assert!(!form.validate_all(), "refused edit blocks validate_all");
    }

    let mut default_own = FormState::new(add_own.clone(), schema.clone(), &Settings::new());
    assert!(
        default_own.validate_all(),
        "own-plugin defaults pass validate_all"
    );

    let foreign_init = Settings::new().with("colour", "{plugin/other.plug/bad}");
    let form_drop = FormState::new(add_own, schema, &foreign_init);
    assert_eq!(
        form_drop.values.get("colour"),
        Some(&Setting::from("{plugin/acme.plug/accent}")),
        "foreign initial token falls back to default"
    );
}

#[test]
fn form_refuses_plugin_tokens_for_other_plugins_and_commands() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let add_other = FormTarget::AddPlugin {
        plugin_id: String::from("other.plug"),
        plugin_name: String::from("Other"),
        contained: true,
        place: PanePlace::Price,
    };
    let cmd = FormTarget::Command {
        owner: CommandOwner::Plugin(String::from("acme.plug")),
        command_id: String::from("acme.run"),
        command_title: String::from("Run"),
    };
    assert_eq!(cmd.plugin_id(), None, "Command has no plugin token scope");

    let initial_own = Settings::new()
        .with("colour", "{plugin/acme.plug/alt}")
        .with("dash", "{plugin/acme.plug/dash2}");
    for target in [add_other, cmd] {
        let mut form = FormState::new(target, schema.clone(), &initial_own);
        assert_eq!(
            form.values.get("colour"),
            Some(&Setting::from("{plugin/acme.plug/accent}")),
            "acme initial token rejected for non-owning target"
        );
        assert!(
            !form.validate_all(),
            "acme default tokens fail validate_all on non-owning target"
        );
        assert!(
            !form.set_value("colour", Setting::from("{plugin/acme.plug/edit}")),
            "acme colour token edit refused on non-owning target"
        );
        assert!(
            !form.set_value("dash", Setting::from("{plugin/acme.plug/dash2}")),
            "acme dash token edit refused on non-owning target"
        );
    }
}

/// A form drawn in a theme, for pressing its line style options.
struct DrawnForm {
    form: FormState,
    theme: Theme,
    ui: Ui,
}

impl DrawnForm {
    const AREA: Area = Area {
        width: 520.0,
        height: 360.0,
        focused: true,
    };

    /// A form of a plugin whose `dash` field holds `value`, in a theme that draws the token
    /// `dash.series-2` with `pattern`.
    fn new(value: &str, pattern: &str) -> Self {
        let target = FormTarget::AddPlugin {
            plugin_id: String::from("acme.plug"),
            plugin_name: String::from("Acme"),
            contained: true,
            place: PanePlace::Price,
        };
        let schema = crate::test_support::plugin_token_schema("acme.plug");
        let form = FormState::new(target, schema, &Settings::new().with("dash", value));
        assert_eq!(
            form.values.get("dash"),
            Some(&Setting::from(value)),
            "the form kept the value instead of its default"
        );
        let token = Token::Dash(DashToken::Series2);
        let mut layer = Layer::new("dash");
        layer.set(token, Value::parse_for(token.kind(), pattern).unwrap());
        let mut ui = Ui::new();
        ui.set_semantic_tree(true);
        Self {
            form,
            theme: dark_theme().with(layer),
            ui,
        }
    }

    /// The options of the line style field, as a screen reader gets them.
    fn styles(&mut self) -> Vec<Node> {
        let lengths = Lengths::from_theme(&self.theme);
        let tree = form_tree(&self.form, 260.0, &self.theme, |message| message);
        let frame = self.ui.view(&tree, Self::AREA, &lengths, &HalfEm);
        let root = frame.semantic.unwrap();
        labelled(&root, "Dash").unwrap().children.clone()
    }

    /// The name of the option shown as chosen.
    fn chosen(&mut self) -> Option<String> {
        let mut styles = self.styles().into_iter();
        let chosen = styles.find(|option| option.states.selected);
        assert!(styles.all(|option| !option.states.selected), "one at most");
        chosen.map(|option| option.name)
    }

    /// The messages of a press on the option called `name`.
    fn press(&mut self, name: &str) -> Vec<FormMessage> {
        let styles = self.styles();
        let option = styles.iter().find(|option| option.name == name).unwrap();
        let point = Point::new(
            option.rect.x + option.rect.width / 2.0,
            option.rect.y + option.rect.height / 2.0,
        );
        let press = Input::Pointer(PointerEvent {
            action: PointerAction::Pressed(MouseButton::Primary),
            point,
            modifiers: Modifiers::default(),
        });
        let lengths = Lengths::from_theme(&self.theme);
        let tree = form_tree(&self.form, 260.0, &self.theme, |message| message);
        self.ui.input(&tree, &press, &lengths, &HalfEm).messages
    }
}

/// The control named `name` under `node`. The text beside a control has the same name, but only the
/// control has children, its options.
fn labelled<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    if node.name == name && !node.children.is_empty() {
        return Some(node);
    }
    node.children.iter().find_map(|child| labelled(child, name))
}

#[test]
fn a_line_style_from_the_theme_shows_the_one_it_resolves_to() {
    for (value, pattern, chosen) in [
        ("{dash.series-2}", "none", Some("Solid")),
        ("{dash.series-2}", "4 2", Some("Dashed")),
        ("{dash.series-2}", "0 2", Some("Dotted")),
        ("{dash.series-2}", "6 2 0 2", None),
        ("{plugin/acme.plug/dash}", "4 2", None),
        ("dotted", "4 2", Some("Dotted")),
    ] {
        let mut drawn = DrawnForm::new(value, pattern);
        assert_eq!(
            drawn.chosen().as_deref(),
            chosen,
            "{value} where the theme's pattern is {pattern}"
        );
    }
}

#[test]
fn picking_the_style_a_token_resolves_to_replaces_the_token() {
    let set = |style: &str| [FormMessage::Set(String::from("dash"), Setting::from(style))];
    let mut drawn = DrawnForm::new("{dash.series-2}", "4 2");
    assert_eq!(drawn.press("Dashed"), set("dashed"), "the one shown");
    assert_eq!(drawn.press("Dotted"), set("dotted"), "another one");

    let mut drawn = DrawnForm::new("dashed", "4 2");
    assert_eq!(drawn.press("Dashed"), [], "the style it already has");
}
