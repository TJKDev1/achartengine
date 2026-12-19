//! The plugin manager's "Built in" rows: removing and restoring the plugins an app bundles, with
//! the confirmation the app asks for on each (#693, achart-app #73).
//!
//! A row the app gives [`ConfirmLevel::None`] asks the app to remove the plugin at once, and the
//! manager shows a "Removed X" toast with Undo. [`ConfirmLevel::Ask`] turns the row into a
//! one-line confirmation with the first effect line. [`ConfirmLevel::TypeName`] opens a warning
//! under the row with every effect line and a text field: Remove takes a click only once the
//! field holds the plugin's name exactly.

use achart_draw::theme::{ColorToken, Lengths};
use achart_host::manifest::Permission;
use achart_ui::{
    Axis, Button, ButtonIcon, ButtonKind, FieldLook, Gap, Handler, Response, Stack, TextField,
    TextStyle, Ui, Widget,
};
use achart_view::ControlId;

use super::super::layout::{Panel, Tree, key_of};
use super::{BundledRow, BundledState, ConfirmLevel, Window};

pub(super) const RESTORE_DEFAULTS: ControlId = ControlId(3);
pub(super) const UNDO: ControlId = ControlId(4);
pub(super) const CANCEL: ControlId = ControlId(5);
pub(super) const CONFIRM: ControlId = ControlId(6);
pub(super) const INSTALL: ControlId = ControlId(8);
/// The typed confirmation's field. It is no button, so a click never reports it; it only keeps
/// the confirmation row's keys in step with its ids.
const FIELD: ControlId = ControlId(7);
/// The key of the typed confirmation's field among its line's widgets, which has the keyboard
/// from the start.
const FIELD_KEY: u64 = 1;
/// The id of the first bundled row's Remove, Restore or Undo button; the others follow one by
/// one, after the installed rows' ids.
const FIRST_BUNDLED: u64 = 1 << 32;
/// The tags a row may have: the app marks the plugin required, and it may reach the network.
const REQUIRED: &str = "Required";
const NETWORK: &str = "Network";
/// The id of the first bundled row's name, which shows or hides what the plugin may do.
const FIRST_DETAILS: u64 = 1 << 33;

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

/// The bundled row whose Remove, Restore or Undo button `control` is, if it is one.
pub(super) fn row_of(control: ControlId) -> Option<usize> {
    let ControlId(id) = control;
    if id >= FIRST_DETAILS {
        return None;
    }
    usize::try_from(id.checked_sub(FIRST_BUNDLED)?).ok()
}

/// The control of bundled row `index`'s name.
pub(super) fn details_control(index: usize) -> ControlId {
    let offset = u64::try_from(index).unwrap_or(u64::MAX);
    ControlId(FIRST_DETAILS.saturating_add(offset))
}

/// The bundled row whose name `control` is, if it is one.
pub(super) fn details_of(control: ControlId) -> Option<usize> {
    let ControlId(id) = control;
    usize::try_from(id.checked_sub(FIRST_DETAILS)?).ok()
}

/// What the "Built in" rows show besides the rows themselves.
#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    /// The row whose removal the user is confirming.
    pub(super) confirming: Option<&'a Confirming>,
    /// The plugin the user removed last, while Undo can still bring it back.
    pub(super) toast: Option<&'a str>,
    /// The row whose permissions are listed under it.
    pub(super) expanded: Option<&'a str>,
}

/// Draws the "Built in" rows as `shown` says: the confirmation of one, the permissions of one,
/// and the toast for the plugin removed last.
pub(super) fn draw_rows(panel: &mut Panel<'_>, rows: &[BundledRow], shown: Shown<'_>) {
    section(panel, "Built in", None);
    for (index, row) in rows.iter().enumerate() {
        panel.gap();
        let confirming = shown
            .confirming
            .filter(|confirming| confirming.id == row.id);
        match (confirming, row.confirm) {
            (Some(_), ConfirmLevel::Ask) => {
                let start = panel.row_count();
                let (tree, ids) = ask_tree(row);
                panel.custom_row(&tree, &ids);
                highlight(panel, start);
            }
            (Some(confirming), ConfirmLevel::TypeName) => {
                let start = panel.row_count();
                let (tree, ids) = row_tree(row, index, None);
                panel.custom_row(&tree, &ids);
                panel.align_first_label();
                panel.tag_texts(&tag_words(row));
                highlight(panel, start);
                draw_typed(panel, row, confirming);
            }
            // Not confirming, or confirming a row that removes at once.
            (Some(_) | None, _) => {
                let undo =
                    shown.toast == Some(row.id.as_str()) && row.state == BundledState::Removed;
                let (tree, ids) = row_tree(row, index, Some(undo));
                panel.custom_row(&tree, &ids);
                panel.align_first_label();
                panel.tag_texts(&tag_words(row));
            }
        }
        if shown.expanded == Some(row.id.as_str()) {
            let granted: Vec<_> = row.granted.iter().map(super::describe).collect();
            super::draw_granted(panel, &granted);
        }
    }
    draw_toast(panel, rows, shown.toast);
}

/// Draws the "Removed X · Undo" toast for `toast`, the plugin removed last, once the app has
/// removed it, so a refused removal shows none.
fn draw_toast(panel: &mut Panel<'_>, rows: &[BundledRow], toast: Option<&str>) {
    let toasted = toast.and_then(|id| {
        rows.iter()
            .find(|row| row.id == id && row.state == BundledState::Removed)
    });
    let Some(row) = toasted else {
        return;
    };
    panel.gap();
    let start = panel.row_count();
    let tree = line(vec![
        Widget::text(format!("Removed {}", row.name)),
        button(1, UNDO, "Undo", ButtonKind::Quiet),
    ]);
    panel.custom_row(&tree, &[UNDO]);
    panel.strong_text("Undo");
    panel.ink_texts(ColorToken::Background);
    panel.toast_band(start, ColorToken::Text);
}

/// Draws the rows added since the column had `start` of them as the row being confirmed.
fn highlight(panel: &mut Panel<'_>, start: usize) {
    panel.band(start, Some(ColorToken::Hover), ColorToken::Accent);
}

/// A section's title in bold, and `count` at the right if given, as "Installed  1".
pub(super) fn section(panel: &mut Panel<'_>, title: &str, count: Option<usize>) {
    let mut children = vec![Widget::text(title.to_owned())];
    if let Some(count) = count {
        children.push(Widget::Fill);
        children.push(Widget::styled(count.to_string(), TextStyle::Muted));
    }
    panel.custom_row(&line(children), &[]);
    panel.strong_text(title);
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
    let lengths = Lengths::from_theme(theme);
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

/// A loaded or removed row: its name, which shows what it may do, its kind and use, its tags,
/// and its button. `undo` is `None` while its typed confirmation is open, which leaves the
/// button out; otherwise a removed row offers Undo while `undo` holds and Restore after.
fn row_tree(row: &BundledRow, index: usize, undo: Option<bool>) -> (Tree, Vec<ControlId>) {
    let name = details_control(index);
    let (subtitle, label) = match (row.state, undo) {
        (BundledState::Loaded, _) => (subtitle(row), "Remove"),
        (BundledState::Removed, Some(true)) => (removed_subtitle(row), "Undo"),
        (BundledState::Removed, Some(false) | None) => (removed_subtitle(row), "Restore"),
    };
    let mut children = vec![
        button(1, name, &row.name, ButtonKind::Quiet),
        Widget::styled(subtitle, TextStyle::Muted),
        Widget::Fill,
    ];
    children.extend(tags(row));
    let mut ids = vec![name];
    if undo.is_some() {
        let control = row_control(index);
        children.push(button(2, control, label, ButtonKind::Secondary));
        ids.push(control);
    }
    (line(children), ids)
}

/// The words of the row's tags: Required if the app marks it so, and Network if it may reach
/// the network. A removed row has none.
fn tag_words(row: &BundledRow) -> Vec<&'static str> {
    if row.state == BundledState::Removed {
        return Vec::new();
    }
    let network = row
        .granted
        .iter()
        .any(|permission| matches!(permission, Permission::Net(_) | Permission::UserHosts));
    [(row.required, REQUIRED), (network, NETWORK)]
        .into_iter()
        .filter_map(|(has, word)| has.then_some(word))
        .collect()
}

/// The row's tags as widgets, with an empty group between two tags and after the last, which
/// keeps their outlines apart.
fn tags(row: &BundledRow) -> Vec<Tree> {
    let mut tags = Vec::new();
    for word in tag_words(row) {
        tags.push(Widget::styled(word, TextStyle::Muted));
        tags.push(line(Vec::new()));
    }
    tags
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

/// The warning under a row whose removal needs its name typed: its question, its effects as a
/// list, and the field, on a band with a bar in `color.danger`.
fn draw_typed(panel: &mut Panel<'_>, row: &BundledRow, confirming: &Confirming) {
    let start = panel.row_count();
    let question = format!("Remove {}?", row.name);
    panel.text(&question, super::Tone::Normal);
    panel.strong_text(&question);
    for effect in &row.effects {
        panel.bullet(effect, ColorToken::Danger);
    }
    let messages = FieldMessages {
        edit: Box::new(|_| FIELD),
        submit: CONFIRM,
        cancel: CANCEL,
    };
    let tree = typed_tree(row, &confirming.typed, messages);
    panel.focused_row(confirming.field.clone(), &tree, &[FIELD, CANCEL, CONFIRM]);
    panel.strong_text(&row.name);
    panel.fill_button(CONFIRM, ColorToken::Danger, ColorToken::OnAccent);
    panel.band(start, None, ColorToken::Danger);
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
        Widget::styled("Type", TextStyle::Muted),
        Widget::text(row.name.clone()),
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
            icon: ButtonIcon::None,
            on_press: Some(cancel),
        }),
        Widget::Button(Button {
            key: key_of(3),
            label: "Remove".into(),
            kind: ButtonKind::Destructive,
            icon: ButtonIcon::None,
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

/// What a removed row says after its name: "Removed", and the app's usage line if it gave one,
/// such as "Removed · was not used".
fn removed_subtitle(row: &BundledRow) -> String {
    if row.usage.is_empty() {
        "Removed".to_owned()
    } else {
        format!("Removed · {}", row.usage)
    }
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
        icon: ButtonIcon::None,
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
mod layout_tests;
#[cfg(test)]
mod tests;
