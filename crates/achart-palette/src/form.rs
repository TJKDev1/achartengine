//! Form level of the command palette: editing indicator inputs, command parameters, or a plan's
//! Add step with `achart-ui` widgets (ADR 0075).
//!
//! Contained plugins emit preview updates as their inputs change; non-contained plugins never
//! preview and only add on confirmation.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::SettingsCodec as _;
use achart_abi::palette::{MAX_ARGUMENTS_BYTES, PanePlace};
use achart_abi::settings_schema::{
    Field, FieldKind, GroupRole, LineStyle, Problem, SettingsSchema, line_style_shown,
};
use achart_core::{Setting, Settings};
use achart_draw::Paint;
use achart_draw::theme::{ColorToken, Theme};
use achart_ui::{
    Axis, Button, ButtonIcon, ButtonKind, CheckLook, Checkbox, Choices, FieldLook, Gap, Grid,
    Handler, Key, NumberField, RowHeight, Scroll, Stack, Swatch, TextField, TextStyle, Widget,
};

use crate::query::FieldScope;
use crate::rows::CommandOwner;

#[cfg(test)]
mod tests;

const FORM_SCROLL: Key = Key::named("palette.form.scroll");
const FORM_PLACE: Key = Key::named("palette.form.place");
const FORM_BACK: Key = Key::named("palette.form.back");
pub(crate) const FORM_SUBMIT: Key = Key::named("palette.form.submit");

/// What the palette's form level is editing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormTarget {
    /// Adding an installed plugin with its input values and pane placement.
    AddPlugin {
        /// Plugin id.
        plugin_id: String,
        /// Human-readable plugin name.
        plugin_name: String,
        /// Whether the plugin satisfies [`is_contained`](crate::is_contained) (enables live
        /// preview while editing).
        contained: bool,
        /// Selected pane placement.
        place: PanePlace,
    },
    /// Running a command that declares a parameters schema.
    Command {
        /// Command owner.
        owner: CommandOwner,
        /// Command id.
        command_id: String,
        /// Command display title.
        command_title: String,
    },
    /// Editing the inputs of an `Add` step inside an Ask plan before running it.
    PlanAddStep {
        /// Host-assigned step id in [`CheckedPlan`](crate::CheckedPlan).
        step_id: u32,
        /// Plugin id.
        plugin_id: String,
        /// Human-readable plugin name.
        plugin_name: String,
        /// Selected pane placement.
        place: PanePlace,
    },
}

impl FormTarget {
    /// Owning plugin id for plugin targets, or `None` for commands.
    #[must_use]
    pub fn plugin_id(&self) -> Option<&str> {
        match self {
            Self::AddPlugin { plugin_id, .. } | Self::PlanAddStep { plugin_id, .. } => {
                Some(plugin_id.as_str())
            }
            Self::Command { .. } => None,
        }
    }
}

/// Interactive state of the palette's form level.
#[derive(Clone, Debug, PartialEq)]
pub struct FormState {
    /// What this form submits into.
    pub target: FormTarget,
    /// Schema describing the fields shown in the form.
    pub schema: SettingsSchema,
    /// Current validated field values, pre-filled with schema defaults.
    pub values: Settings,
    /// Uncommitted text drafts for text, colour and column fields.
    pub drafts: BTreeMap<String, String>,
    /// Validation errors for fields whose draft or value failed [`Field::check_for`].
    pub refused: BTreeMap<String, Problem>,
    /// Form-level validation error (such as exceeding the 1 KiB encoded arguments cap).
    pub error: Option<String>,
    /// Whether the host currently holds an active preview for this form.
    pub preview_active: bool,
}

/// Internal `achart-ui` message produced by form widgets.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FormMessage {
    Set(String, Setting),
    Draft(String, String),
    SubmitDraft(String),
    Place(PanePlace),
    Confirm,
    Back,
}

impl FormState {
    /// Creates a new form state for `target`, filling missing fields from `schema`'s defaults.
    #[must_use]
    pub fn new(target: FormTarget, schema: SettingsSchema, initial: &Settings) -> Self {
        let scope = target_field_scope(&target);
        let plugin = target.plugin_id();
        let mut values = Settings::new();
        for field in schema_fields(&schema, scope) {
            let value = initial
                .get(&field.name)
                .filter(|val| field.check_for(Some(val), plugin).is_ok())
                .cloned()
                .unwrap_or_else(|| field.default_value());
            values = values.with(field.name.as_str(), value);
        }
        Self {
            target,
            schema,
            values,
            drafts: BTreeMap::new(),
            refused: BTreeMap::new(),
            error: None,
            preview_active: false,
        }
    }

    /// Heading shown at the top of the form.
    #[must_use]
    pub fn title(&self) -> &str {
        match &self.target {
            FormTarget::AddPlugin { plugin_name, .. }
            | FormTarget::PlanAddStep { plugin_name, .. } => plugin_name,
            FormTarget::Command { command_title, .. } => command_title,
        }
    }

    /// Label of the primary confirmation button.
    #[must_use]
    pub const fn submit_label(&self) -> &'static str {
        match &self.target {
            FormTarget::AddPlugin { .. } => "Add",
            FormTarget::Command { .. } => "Run",
            FormTarget::PlanAddStep { .. } => "Update step",
        }
    }

    /// Whether editing this form should emit live preview updates (contained Add plugins only).
    #[must_use]
    pub const fn previews(&self) -> bool {
        matches!(
            self.target,
            FormTarget::AddPlugin {
                contained: true,
                ..
            }
        )
    }

    /// Returns the pane placement for Add and `PlanAddStep` targets.
    #[must_use]
    pub const fn place(&self) -> Option<PanePlace> {
        match &self.target {
            FormTarget::AddPlugin { place, .. } | FormTarget::PlanAddStep { place, .. } => {
                Some(*place)
            }
            FormTarget::Command { .. } => None,
        }
    }

    /// Sets the target pane placement, returning `true` if it changed.
    pub fn set_place(&mut self, next: PanePlace) -> bool {
        match &mut self.target {
            FormTarget::AddPlugin { place, .. } | FormTarget::PlanAddStep { place, .. } => {
                if *place == next {
                    return false;
                }
                *place = next;
                self.error = None;
                true
            }
            FormTarget::Command { .. } => false,
        }
    }

    /// Validates and stores `value` for `field_name`. Returns `true` if the stored value changed.
    pub fn set_value(&mut self, field_name: &str, value: Setting) -> bool {
        let check_result = {
            let Some(field) = self.find_field(field_name) else {
                return false;
            };
            field.check_for(Some(&value), self.target.plugin_id())
        };
        if let Err(problem) = check_result {
            self.refused.insert(String::from(field_name), problem);
            return false;
        }
        self.drafts.remove(field_name);
        self.refused.remove(field_name);
        self.error = None;
        if self.values.get(field_name) == Some(&value) {
            return false;
        }
        self.values = self.values.clone().with(field_name, value);
        true
    }

    /// Records an in-progress text draft for `field_name`.
    pub fn set_draft(&mut self, field_name: &str, text: String) {
        self.refused.remove(field_name);
        self.error = None;
        self.drafts.insert(String::from(field_name), text);
    }

    /// Validates and commits the draft for `field_name`, returning whether the value changed.
    pub fn commit_draft(&mut self, field_name: &str) -> bool {
        let Some(draft) = self.drafts.get(field_name).cloned() else {
            return false;
        };
        let value = Setting::Str(String::from(draft.trim()));
        self.set_value(field_name, value)
    }

    /// Commits every open text draft and checks that all eligible fields pass validation and fit
    /// within the 1 KiB encoded arguments cap.
    pub fn validate_all(&mut self) -> bool {
        let names: Vec<String> = self.drafts.keys().cloned().collect();
        for name in names {
            let _changed = self.commit_draft(&name);
        }
        if !self.refused.is_empty() {
            return false;
        }
        let plugin = self.target.plugin_id();
        let fields_ok = self.fields().into_iter().all(|field| {
            field
                .check_for(self.values.get(&field.name), plugin)
                .is_ok()
        });
        if !fields_ok {
            return false;
        }
        let fits_cap = self
            .values
            .encode()
            .is_ok_and(|bytes| bytes.len() <= MAX_ARGUMENTS_BYTES);
        if !fits_cap {
            self.error = Some(String::from("Values exceed the 1 KiB size limit."));
            return false;
        }
        self.error = None;
        true
    }

    /// Returns the fields edited by this form in schema order.
    #[must_use]
    pub fn fields(&self) -> Vec<&Field> {
        schema_fields(&self.schema, target_field_scope(&self.target))
    }

    /// Key to focus when the form opens: the first field, or the submit button when there are none.
    pub(crate) fn initial_focus_key(&self) -> Key {
        self.fields()
            .first()
            .map_or(FORM_SUBMIT, |field| field_key(field))
    }

    /// Whether `key` is one of this form's text or number input fields.
    pub(crate) fn is_text_or_number_focus(&self, key: Option<Key>) -> bool {
        let Some(key) = key else {
            return false;
        };
        self.fields().into_iter().any(|field| {
            field_key(field) == key
                && matches!(
                    field.kind,
                    FieldKind::Int { .. }
                        | FieldKind::F64 { .. }
                        | FieldKind::Text { .. }
                        | FieldKind::Colour { .. }
                        | FieldKind::Column { .. }
                )
        })
    }

    fn find_field(&self, name: &str) -> Option<&Field> {
        self.fields().into_iter().find(|field| field.name == name)
    }
}

/// Builds the `achart-ui` widget tree for `form`, wrapping each widget message with `wrap`.
/// `theme` decides which style a line-style token shows as chosen.
pub(crate) fn form_tree<'a, M: Clone + 'static>(
    form: &'a FormState,
    scroll_height: f32,
    theme: &Theme,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let mut top = vec![form_header(form, wrap)];
    let mut cells = Vec::new();
    if let Some(place) = form.place() {
        cells.push(Widget::text("Pane"));
        cells.push(place_control(place, wrap));
    }
    for field in form.fields() {
        cells.push(Widget::text(field.label.as_str()));
        cells.push(field_control(field, form, theme, wrap));
        if let Some(problem) = form.refused.get(&field.name) {
            cells.push(Widget::text(""));
            cells.push(Widget::styled(format!("{problem}"), TextStyle::Warning));
        }
    }
    top.push(Widget::Scroll(Scroll {
        key: FORM_SCROLL,
        height: scroll_height.max(60.0),
        child: Box::new(Widget::Grid(Grid {
            columns: 2,
            widths: Vec::new(),
            rows: RowHeight::Fit,
            gap: Gap::Small,
            children: cells,
        })),
    }));
    if let Some(error) = &form.error {
        top.push(Widget::styled(error.as_str(), TextStyle::Warning));
    }
    top.push(form_footer(form, wrap));
    Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Medium,
        padding: Gap::None,
        children: top,
    })
}

fn form_header<M: Clone + 'static>(form: &FormState, wrap: fn(FormMessage) -> M) -> Widget<'_, M> {
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            Widget::styled(form.title(), TextStyle::Heading),
            Widget::Fill,
            Widget::Button(Button {
                key: FORM_BACK,
                label: Cow::Borrowed("Back"),
                icon: ButtonIcon::None,
                kind: ButtonKind::Quiet,
                on_press: Some(wrap(FormMessage::Back)),
            }),
        ],
    })
}

fn form_footer<M: Clone + 'static>(form: &FormState, wrap: fn(FormMessage) -> M) -> Widget<'_, M> {
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            Widget::Fill,
            Widget::Button(Button {
                key: FORM_SUBMIT,
                label: Cow::Borrowed(form.submit_label()),
                icon: ButtonIcon::None,
                kind: ButtonKind::Primary,
                on_press: Some(wrap(FormMessage::Confirm)),
            }),
        ],
    })
}

fn place_control<M: 'static>(place: PanePlace, wrap: fn(FormMessage) -> M) -> Widget<'static, M> {
    let selected = match place {
        PanePlace::Price => 0,
        PanePlace::New => 1,
    };
    Widget::Segmented(Choices {
        key: FORM_PLACE,
        options: vec![Cow::Borrowed("Price pane"), Cow::Borrowed("New pane")],
        selected,
        sends_shown: false,
        label: Cow::Borrowed("Pane"),
        on_select: Some(Handler::new(move |index| {
            let next = if index == 1 {
                PanePlace::New
            } else {
                PanePlace::Price
            };
            wrap(FormMessage::Place(next))
        })),
    })
}

fn field_control<'a, M: 'static>(
    field: &'a Field,
    form: &'a FormState,
    theme: &Theme,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let value = form
        .values
        .get(&field.name)
        .cloned()
        .unwrap_or_else(|| field.default_value());
    let key = field_key(field);
    match &field.kind {
        FieldKind::Int {
            min,
            max,
            step,
            unit,
            ..
        } => int_widget(field, (key, &value), (*min, *max, *step), unit, wrap),
        FieldKind::F64 {
            min,
            max,
            step,
            unit,
            ..
        } => f64_widget(field, (key, &value), (*min, *max, *step), unit, wrap),
        FieldKind::Bool { .. } => bool_widget(field, key, &value, wrap),
        FieldKind::Choice { options, .. } => choice_widget(field, key, &value, options, wrap),
        FieldKind::LineStyle { .. } => line_style_widget(field, (key, &value), theme, wrap),
        FieldKind::Colour { .. } => colour_widget(field, (key, &value), form, wrap),
        FieldKind::Text { .. } | FieldKind::Column { .. } => {
            text_widget(field, (key, &value), form, wrap)
        }
    }
}

fn int_widget<'a, M: 'static>(
    field: &'a Field,
    (key, value): (Key, &Setting),
    (min, max, step): (i64, i64, u64),
    unit: &'a str,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let current = match value {
        Setting::Int(n) => *n,
        Setting::Bool(_) | Setting::F64(_) | Setting::Str(_) => min,
    };
    let name = field.name.clone();
    Widget::NumberField(NumberField {
        key,
        value: i64_to_f64(current),
        sends_shown: false,
        min: i64_to_f64(min),
        max: i64_to_f64(max),
        step: u64_to_f64(step),
        unit: Cow::Borrowed(unit),
        label: Cow::Borrowed(field.label.as_str()),
        on_change: Some(Handler::new(move |val: f64| {
            wrap(FormMessage::Set(
                name.clone(),
                Setting::Int(f64_to_i64(val, min, max)),
            ))
        })),
    })
}

fn f64_widget<'a, M: 'static>(
    field: &'a Field,
    (key, value): (Key, &Setting),
    (min, max, step): (f64, f64, f64),
    unit: &'a str,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let current = match value {
        Setting::F64(x) => *x,
        Setting::Bool(_) | Setting::Int(_) | Setting::Str(_) => min,
    };
    let name = field.name.clone();
    Widget::NumberField(NumberField {
        key,
        value: current,
        sends_shown: false,
        min,
        max,
        step,
        unit: Cow::Borrowed(unit),
        label: Cow::Borrowed(field.label.as_str()),
        on_change: Some(Handler::new(move |val| {
            wrap(FormMessage::Set(name.clone(), Setting::F64(val)))
        })),
    })
}

fn bool_widget<'a, M: 'static>(
    field: &'a Field,
    key: Key,
    value: &Setting,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let checked = matches!(value, Setting::Bool(true));
    let name = field.name.clone();
    Widget::Checkbox(Checkbox {
        key,
        label: Cow::Borrowed(""),
        checked,
        look: CheckLook::Switch,
        on_toggle: Some(Handler::new(move |on| {
            wrap(FormMessage::Set(name.clone(), Setting::Bool(on)))
        })),
    })
}

fn choice_widget<'a, M: 'static>(
    field: &'a Field,
    key: Key,
    value: &Setting,
    options: &'a [achart_abi::settings_schema::Choice],
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let selected = options
        .iter()
        .position(|opt| matches!(value, Setting::Str(cur) if cur == &opt.value))
        .unwrap_or(options.len());
    let name = field.name.clone();
    let values: Vec<String> = options.iter().map(|opt| opt.value.clone()).collect();
    Widget::Dropdown(Choices {
        key,
        options: options
            .iter()
            .map(|opt| Cow::Borrowed(opt.label.as_str()))
            .collect(),
        selected,
        sends_shown: false,
        label: Cow::Borrowed(field.label.as_str()),
        on_select: Some(Handler::new(move |index: usize| {
            let chosen = values.get(index).cloned().unwrap_or_default();
            wrap(FormMessage::Set(name.clone(), Setting::Str(chosen)))
        })),
    })
}

/// A segmented control of the line styles. `theme` decides which one a line-style token shows as
/// chosen, if any.
fn line_style_widget<'a, M: 'static>(
    field: &'a Field,
    (key, value): (Key, &Setting),
    theme: &Theme,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let value = match value {
        Setting::Str(value) => value.as_str(),
        Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => "",
    };
    let shown = line_style_shown(value, theme);
    let selected = LineStyle::ALL
        .iter()
        .position(|&style| Some(style) == shown)
        .unwrap_or(LineStyle::ALL.len());
    let name = field.name.clone();
    Widget::Segmented(Choices {
        key,
        options: LineStyle::ALL
            .iter()
            .map(|&style| Cow::Borrowed(line_style_label(style)))
            .collect(),
        selected,
        // A token's style is shown as chosen but isn't the stored value, so picking it must still
        // send it. That replaces the token, and the line stops following the theme.
        sends_shown: LineStyle::from_name(value).is_none(),
        label: Cow::Borrowed(field.label.as_str()),
        on_select: Some(Handler::new(move |index: usize| {
            let chosen = LineStyle::ALL
                .get(index)
                .copied()
                .unwrap_or(LineStyle::Solid);
            wrap(FormMessage::Set(
                name.clone(),
                Setting::Str(String::from(chosen.name())),
            ))
        })),
    })
}

/// What the form calls `style`, as the settings form does.
const fn line_style_label(style: LineStyle) -> &'static str {
    match style {
        LineStyle::Solid => "Solid",
        LineStyle::Dashed => "Dashed",
        LineStyle::Dotted => "Dotted",
    }
}

fn colour_widget<'a, M: 'static>(
    field: &'a Field,
    (key, value): (Key, &Setting),
    form: &'a FormState,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let paint = match value {
        Setting::Str(text) => {
            Paint::from_setting(text).unwrap_or(Paint::Token(ColorToken::TextFaint))
        }
        Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => Paint::Token(ColorToken::TextFaint),
    };
    let swatch = Widget::Swatch(Swatch {
        key: Key::named(&field.name).child(2),
        paint,
        label: Cow::Borrowed(""),
        on_press: None,
    });
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![swatch, text_widget(field, (key, value), form, wrap)],
    })
}

fn text_widget<'a, M: 'static>(
    field: &'a Field,
    (key, value): (Key, &Setting),
    form: &'a FormState,
    wrap: fn(FormMessage) -> M,
) -> Widget<'a, M> {
    let shown = match (form.drafts.get(&field.name), value) {
        (Some(draft), _) => Cow::Borrowed(draft.as_str()),
        (None, Setting::Str(text)) => Cow::Owned(text.clone()),
        (None, Setting::Bool(_) | Setting::Int(_) | Setting::F64(_)) => Cow::Borrowed(""),
    };
    let name_change = field.name.clone();
    let name_submit = field.name.clone();
    Widget::TextField(TextField {
        key,
        text: shown,
        label: Cow::Borrowed(field.label.as_str()),
        placeholder: Cow::Borrowed(""),
        look: FieldLook::Box,
        on_change: Some(Handler::new(move |text| {
            wrap(FormMessage::Draft(name_change.clone(), text))
        })),
        on_submit: Some(wrap(FormMessage::SubmitDraft(name_submit))),
    })
}

fn field_key(field: &Field) -> Key {
    Key::named(&field.name).child(1)
}

const fn target_field_scope(target: &FormTarget) -> FieldScope {
    match target {
        FormTarget::AddPlugin { .. } | FormTarget::PlanAddStep { .. } => FieldScope::InputsOnly,
        FormTarget::Command { .. } => FieldScope::All,
    }
}

fn schema_fields(schema: &SettingsSchema, scope: FieldScope) -> Vec<&Field> {
    schema
        .groups
        .iter()
        .filter(|group| match scope {
            FieldScope::InputsOnly => group.role == GroupRole::Inputs,
            FieldScope::All => true,
        })
        .flat_map(|group| &group.fields)
        .collect()
}

#[expect(
    clippy::cast_precision_loss,
    reason = "settings number widget displays integers as f64 within widget bounds"
)]
const fn i64_to_f64(value: i64) -> f64 {
    value as f64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "settings step values fit comfortably in f64"
)]
const fn u64_to_f64(value: u64) -> f64 {
    value as f64
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped to [min, max] before casting to i64"
)]
fn f64_to_i64(value: f64, min: i64, max: i64) -> i64 {
    if !value.is_finite() {
        return min;
    }
    let rounded = if value >= 0.0 {
        value + 0.5
    } else {
        value - 0.5
    };
    let clamped = rounded.max(i64_to_f64(min)).min(i64_to_f64(max));
    (clamped as i64).clamp(min, max)
}
