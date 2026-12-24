//! The plugin manager's "Installed" rows.

use achart_ui::{ButtonKind, TextStyle, Widget};
use achart_view::ControlId;

use super::super::describe::PermissionText;
use super::super::layout::{Panel, RowLines, Tone};
use super::bundled::{INSTALL_FIRST, button, line, two_lines};
use super::{ManagerRow, RowState};

/// Says that no plugin is installed, with a button to install one.
pub(super) fn draw_none(panel: &mut Panel<'_>) {
    let tree = line(vec![
        Widget::styled("No plugins installed", TextStyle::Small),
        Widget::Fill,
        button(1, INSTALL_FIRST, "Install…", ButtonKind::Secondary),
    ]);
    panel.custom_row(&tree, &[INSTALL_FIRST]);
}

/// Draws an installed plugin: its name, version and buttons on a line, and under it its id, what
/// it may do or why it doesn't load. `review` and `remove` are its buttons, and Remove has no
/// outline if `quiet`.
pub(super) fn draw_row(
    panel: &mut Panel<'_>,
    row: &ManagerRow,
    (review, remove): (ControlId, ControlId),
    quiet: bool,
) {
    let remove = (remove, "Remove", remove_kind(quiet));
    match &row.state {
        RowState::Ready {
            name,
            version,
            granted,
            newly_asked,
            decided,
            paper_only,
        } => {
            let detail = if *paper_only {
                format!("{version} · paper only")
            } else {
                version.clone()
            };
            let review = (review, "Review permissions", ButtonKind::Secondary);
            let buttons = [review, remove];
            draw_line(panel, (name, &detail), &buttons);
            if *name != row.id {
                panel.detail(&row.id);
            }
            draw_granted(panel, granted);
            if !newly_asked.is_empty() {
                let note = if *decided {
                    "Asks for more since you approved it. Review it to decide:"
                } else {
                    "You haven't decided what it may do. Review it to decide:"
                };
                panel.text(note, Tone::Warning);
                for text in newly_asked {
                    panel.detail(&text.summary);
                }
            }
        }
        RowState::Unreadable(reason) => {
            draw_line(panel, (&row.id, ""), &[remove]);
            panel.text(&format!("Doesn't load: {reason}"), Tone::Warning);
        }
    }
    panel.small_gap();
}

/// How a row's Remove looks: with its outline, or its label alone if `quiet`.
pub(super) fn remove_kind(quiet: bool) -> ButtonKind {
    if quiet {
        ButtonKind::Quiet
    } else {
        ButtonKind::Secondary
    }
}

/// Lists what a plugin may do, a line for each permission.
pub(super) fn draw_granted(panel: &mut Panel<'_>, granted: &[PermissionText]) {
    if granted.is_empty() {
        panel.detail("No permissions");
    }
    for text in granted {
        panel.detail(&text.summary);
    }
}

/// An installed plugin's line: its `name`, `detail` after it, and `buttons` at the right.
fn draw_line(
    panel: &mut Panel<'_>,
    (name, detail): (&str, &str),
    buttons: &[(ControlId, &str, ButtonKind)],
) {
    let mut children = vec![
        Widget::styled(name.to_owned(), TextStyle::Label),
        Widget::styled(detail.to_owned(), TextStyle::Small),
    ];
    let mut actions = vec![Widget::Fill];
    let mut ids = Vec::new();
    for (n, &(control, label, kind)) in (1..).zip(buttons) {
        actions.push(button(n, control, label, kind));
        ids.push(control);
    }
    let tree = if panel.row_lines() == RowLines::Wrapped {
        two_lines(children, actions)
    } else {
        children.extend(actions);
        line(children)
    };
    panel.custom_row(&tree, &ids);
}
