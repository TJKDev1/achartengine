//! The plugin manager's "Built in" rows: removing and restoring the plugins an app bundles, with
//! the confirmation the app asks for on each (#693, achart-app #73).
//!
//! A row the app gives [`ConfirmLevel::None`] asks the app to remove the plugin at once, and the
//! manager shows a "Removed X" toast with Undo. [`ConfirmLevel::Ask`] turns the row into a
//! one-line confirmation with the first effect line. [`ConfirmLevel::TypeName`] opens a warning
//! under the row with every effect line and a text field: Remove takes a click only once the
//! field holds the plugin's name exactly.

use achart_draw::theme::Lengths;
use achart_ui::{
    Axis, Button, ButtonKind, FieldLook, Gap, Handler, Response, Stack, TextField, TextStyle, Ui,
    Widget,
};
use achart_view::ControlId;

use super::super::layout::{Panel, Tree, key_of};
use super::{BundledRow, BundledState, ConfirmLevel, Window};

pub(super) const RESTORE_DEFAULTS: ControlId = ControlId(3);
pub(super) const UNDO: ControlId = ControlId(4);
pub(super) const CANCEL: ControlId = ControlId(5);
pub(super) const CONFIRM: ControlId = ControlId(6);
/// The typed confirmation's field. It is no button, so a click never reports it; it only keeps
/// the confirmation row's keys in step with its ids.
const FIELD: ControlId = ControlId(7);
/// The key of the typed confirmation's field among its line's widgets, which has the keyboard
/// from the start.
const FIELD_KEY: u64 = 1;
/// The id of the first bundled row's Remove or Restore button; the others follow one by one,
/// after the installed rows' ids.
const FIRST_BUNDLED: u64 = 1 << 32;

/// A bundled row the user is confirming the removal of.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Confirming {
    /// The plugin's id.
    pub(super) id: String,
    /// What the user typed, for [`ConfirmLevel::TypeName`].
    pub(super) typed: String,
    /// The typed confirmation's own `achart-ui` state: its focus, caret and composed text.
    pub(super) field: Ui,
}

impl Confirming {
    /// Starts confirming the removal of `id`, with the field holding the keyboard.
    pub(super) fn new(id: &str) -> Self {
        let mut field = Ui::new();
        // The panel finds a row's buttons in the semantic tree, so this `Ui` builds one too.
        field.set_semantic_tree(true);
        field.set_focus(Some(key_of(FIELD_KEY)));
        Self {
            id: id.to_owned(),
            typed: String::new(),
            field,
        }
    }
}

/// What the typed confirmation's widgets send while the user types in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FieldMessage {
    /// The field holds this text now.
    Edit(String),
    /// Enter in the field.
    Submit,
    /// Cancel.
    Cancel,
}

/// The control of bundled row `index`'s Remove or Restore button.
pub(super) fn row_control(index: usize) -> ControlId {
    let offset = u64::try_from(index).unwrap_or(u64::MAX);
    ControlId(FIRST_BUNDLED.saturating_add(offset))
}

/// The bundled row whose Remove or Restore button `control` is, if it is one.
pub(super) fn row_of(control: ControlId) -> Option<usize> {
    let ControlId(id) = control;
    usize::try_from(id.checked_sub(FIRST_BUNDLED)?).ok()
}

/// Draws the "Built in" rows, the confirmation of the one in `confirming`, and the toast for the
/// row `toast` names.
pub(super) fn draw_rows(
    panel: &mut Panel<'_>,
    rows: &[BundledRow],
    confirming: Option<&Confirming>,
    toast: Option<&str>,
) {
    panel.heading("Built in");
    for (index, row) in rows.iter().enumerate() {
        panel.gap();
        let this = confirming.filter(|confirming| confirming.id == row.id);
        match (this, row.confirm) {
            (Some(_), ConfirmLevel::Ask) => {
                let (tree, ids) = ask_tree(row);
                panel.custom_row(&tree, &ids);
            }
            (Some(confirming), ConfirmLevel::TypeName) => {
                let (tree, ids) = row_tree(row, None);
                panel.custom_row(&tree, &ids);
                draw_typed(panel, row, confirming);
            }
            // Not confirming, or confirming a row that removes at once.
            (Some(_) | None, _) => {
                let (tree, ids) = row_tree(row, Some(row_control(index)));
                panel.custom_row(&tree, &ids);
            }
        }
    }
    // The toast waits for the app to have removed the plugin, so a refused removal shows none.
    let toasted = toast.and_then(|id| {
        rows.iter()
            .find(|row| row.id == id && row.state == BundledState::Removed)
    });
    if let Some(row) = toasted {
        panel.gap();
        let tree = line(vec![
            Widget::text(format!("Removed {}", row.name)),
            button(1, UNDO, "Undo", ButtonKind::Secondary),
        ]);
        panel.custom_row(&tree, &[UNDO]);
    }
}

/// Feeds one event to `row`'s typed confirmation through `dispatch`, laying the field out as
/// [`draw_rows`] does in the manager's window.
pub(super) fn field_input(
    confirming: &mut Confirming,
    row: &BundledRow,
    (theme, size, measure): Window<'_>,
    dispatch: impl FnOnce(&mut Ui, &Widget<'static, FieldMessage>, &Lengths) -> Response<FieldMessage>,
) -> Response<FieldMessage> {
    let panel = Panel::new(theme, measure, size, 0.0, None);
    let lengths = panel.lengths().clone();
    let messages = FieldMessages {
        edit: Box::new(FieldMessage::Edit),
        submit: FieldMessage::Submit,
        cancel: FieldMessage::Cancel,
    };
    let tree = typed_tree(row, &confirming.typed, messages);
    let _frame = confirming
        .field
        .view(&tree, panel.focused_row_area(), &lengths, measure);
    dispatch(&mut confirming.field, &tree, &lengths)
}

/// Whether `typed` names `row` exactly, so its typed confirmation may remove it.
pub(super) fn names(row: &BundledRow, typed: &str) -> bool {
    typed == row.name
}

/// A loaded or removed row: its name, its kind and use, whether the app needs it, and its
/// Remove or Restore button as `button`, or none while its typed confirmation is open.
fn row_tree(row: &BundledRow, button_id: Option<ControlId>) -> (Tree, Vec<ControlId>) {
    let mut children = Vec::new();
    let mut ids = Vec::new();
    match row.state {
        BundledState::Loaded => {
            children.push(Widget::text(row.name.clone()));
            children.push(Widget::styled(subtitle(row), TextStyle::Muted));
            children.push(Widget::Fill);
            if row.required {
                children.push(Widget::styled("Required", TextStyle::Muted));
            }
            if let Some(control) = button_id {
                children.push(button(1, control, "Remove", ButtonKind::Secondary));
                ids.push(control);
            }
        }
        BundledState::Removed => {
            children.push(Widget::styled(row.name.clone(), TextStyle::Muted));
            children.push(Widget::styled("Removed", TextStyle::Muted));
            children.push(Widget::Fill);
            if let Some(control) = button_id {
                children.push(button(1, control, "Restore", ButtonKind::Secondary));
                ids.push(control);
            }
        }
    }
    (line(children), ids)
}

/// A row asking in one line: its name, its first effect line, Cancel and Remove.
fn ask_tree(row: &BundledRow) -> (Tree, Vec<ControlId>) {
    let mut children = vec![
        Widget::text(row.name.clone()),
        Widget::styled(subtitle(row), TextStyle::Muted),
        Widget::Fill,
    ];
    if let Some(effect) = row.effects.first() {
        children.push(Widget::styled(effect.clone(), TextStyle::Muted));
    }
    children.push(button(1, CANCEL, "Cancel", ButtonKind::Quiet));
    children.push(button(2, CONFIRM, "Remove", ButtonKind::Primary));
    (line(children), vec![CANCEL, CONFIRM])
}

/// The warning under a row whose removal needs its name typed, and the field.
fn draw_typed(panel: &mut Panel<'_>, row: &BundledRow, confirming: &Confirming) {
    panel.text(&format!("Remove {}?", row.name), super::Tone::Normal);
    for effect in &row.effects {
        panel.text(effect, super::Tone::Warning);
    }
    let messages = FieldMessages {
        edit: Box::new(|_| FIELD),
        submit: CONFIRM,
        cancel: CANCEL,
    };
    let tree = typed_tree(row, &confirming.typed, messages);
    panel.focused_row(confirming.field.clone(), &tree, &[FIELD, CANCEL, CONFIRM]);
}

/// The typed confirmation's line: "Type X", the field, Cancel and Remove, sending `messages`'
/// edit, submit and cancel. Remove sends the submit message, and only once `typed` names
/// `row`.
fn typed_tree<M: Clone + 'static>(
    row: &BundledRow,
    typed: &str,
    messages: FieldMessages<M>,
) -> Widget<'static, M> {
    let FieldMessages {
        edit,
        submit,
        cancel,
    } = messages;
    let named = names(row, typed);
    line(vec![
        Widget::styled(format!("Type {}", row.name), TextStyle::Muted),
        Widget::TextField(TextField {
            key: key_of(FIELD_KEY),
            text: typed.to_owned().into(),
            label: format!("Type {} to remove it", row.name).into(),
            placeholder: "".into(),
            look: FieldLook::Box,
            on_change: Some(Handler::new(edit)),
            on_submit: Some(submit.clone()),
        }),
        Widget::Button(Button {
            key: key_of(2),
            label: "Cancel".into(),
            kind: ButtonKind::Quiet,
            on_press: Some(cancel),
        }),
        Widget::Button(Button {
            key: key_of(3),
            label: "Remove".into(),
            kind: ButtonKind::Primary,
            on_press: named.then_some(submit),
        }),
    ])
}

/// The messages of [`typed_tree`]'s widgets. The panel's rows send `ControlId`s, but the field
/// needs its text in its messages, so the same line is built with either: `ControlId`s to draw,
/// [`FieldMessage`]s to take input.
struct FieldMessages<M> {
    edit: Box<dyn Fn(String) -> M>,
    submit: M,
    cancel: M,
}

/// The row's kind and, when the app gave one, how much it is used: "Series · 4 charts".
fn subtitle(row: &BundledRow) -> String {
    if row.usage.is_empty() {
        row.kind.clone()
    } else {
        format!("{} · {}", row.kind, row.usage)
    }
}

/// The `n`th control of a row: a button labelled `label` that stands for `id`.
fn button(n: u64, id: ControlId, label: &str, kind: ButtonKind) -> Tree {
    Widget::Button(Button {
        key: key_of(n),
        label: label.to_owned().into(),
        kind,
        on_press: Some(id),
    })
}

/// `children` side by side with the medium gap.
fn line<M>(children: Vec<Widget<'static, M>>) -> Widget<'static, M> {
    Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Medium,
        padding: Gap::None,
        children,
    })
}

#[cfg(test)]
mod tests;
