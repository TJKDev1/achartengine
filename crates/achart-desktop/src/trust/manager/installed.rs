//! The plugin manager's "Installed" rows.

use achart_host::StopReason;
use achart_ui::{ButtonKind, Icon, TextStyle, Widget};
use achart_view::ControlId;

use super::super::layout::{Panel, RowLines, Tree, key_of};
use super::bundled::{self, INSTALL_FIRST, STOPPED, button, line, two_lines};
use super::page::stop_words;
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

/// An installed plugin's row in the list.
#[derive(Clone, Copy)]
pub(super) struct Listing<'a> {
    pub(super) row: &'a ManagerRow,
    /// Why the host stopped the plugin, if it did.
    pub(super) stopped: Option<StopReason>,
    /// Its name, which opens its page.
    pub(super) open: ControlId,
    /// Its Remove, which has no outline if `quiet`.
    pub(super) remove: ControlId,
    pub(super) quiet: bool,
}

/// Draws `listing` on a line: its name, why it stopped, its id if the name differs, its tags and
/// its Remove. A stopped plugin keeps its id, or one that calls itself "Candles" could stop on
/// purpose to hide it.
pub(super) fn draw_row(panel: &mut Panel<'_>, listing: Listing<'_>) {
    let row = listing.row;
    let name = match &row.state {
        RowState::Ready { name, .. } => name,
        RowState::Unreadable(_) => &row.id,
    };
    let detail = match listing.stopped {
        Some(reason) if *name == row.id => stop_words(reason).to_owned(),
        Some(reason) => format!("{} · {}", stop_words(reason), row.id),
        None => row.id.clone(),
    };
    let ids = [listing.open, listing.remove, listing.open];
    let one_line = panel.row_lines() == RowLines::One;
    // A detail too wide for its line would break in the middle of an id.
    let mut fits = |lines, name: &str, detail: &str| {
        let tree = listing.tree(lines, name, detail);
        let height = panel.height_if_it_fits(&tree, &ids);
        height.is_some() && height <= panel.height_if_it_fits(&listing.tree(lines, name, ""), &ids)
    };
    let tree = if one_line && fits(RowLines::One, name, &detail) {
        listing.tree(RowLines::One, name, &detail)
    } else {
        // A plugin picks its own name and id, so a long one must not make the card too small to
        // show. Its page has them whole.
        let lines = RowLines::Wrapped;
        let name = cut_to_fit(name, |name| fits(lines, name, ""));
        let detail = cut_to_fit(&detail, |detail| fits(lines, &name, detail));
        listing.tree(lines, &name, &detail)
    };
    panel.clipped_card_row(&tree, &ids);
}

/// `name` if it `fits`, or else as much of its start as fits with "…" after it.
fn cut_to_fit(name: &str, mut fits: impl FnMut(&str) -> bool) -> String {
    if fits(name) {
        return name.to_owned();
    }
    let ends: Vec<usize> = name.char_indices().map(|(at, _)| at).collect();
    let cut = |end: usize| format!("{}…", name.get(..end).unwrap_or_default().trim_end());
    let fitting = ends.partition_point(|&end| fits(&cut(end)));
    let last = fitting.checked_sub(1).and_then(|index| ends.get(index));
    cut(last.copied().unwrap_or(0))
}

impl Listing<'_> {
    /// The row with its name written as `name` and `detail` after it, unless that says the same.
    fn tree(&self, lines: RowLines, name: &str, detail: &str) -> Tree {
        let mut details = Vec::new();
        if name != detail {
            details.push(Widget::styled(detail.to_owned(), TextStyle::Small));
        }
        details.push(Widget::Fill);
        if self.stopped.is_some() {
            details.push(Widget::styled(STOPPED, TextStyle::DangerTag));
        }
        let tags = tag_words(&self.row.state).into_iter();
        details.extend(tags.map(|(word, style)| Widget::styled(word, style)));
        let name = button(1, self.open, name, ButtonKind::Name);
        let actions = [
            button(2, self.remove, "Remove", remove_kind(self.quiet)),
            chevron(self.open),
        ];
        if lines == RowLines::Wrapped {
            let mut first = vec![name, Widget::Fill];
            first.extend(actions);
            two_lines(first, details)
        } else {
            let mut children = vec![name];
            children.extend(details);
            children.extend(actions);
            line(children)
        }
    }
}

/// The words of an installed row's tags: what the user has to look at, or that the plugin may
/// reach the network.
fn tag_words(state: &RowState) -> Vec<(&'static str, TextStyle)> {
    let RowState::Ready {
        newly_asked,
        decided,
        paper_only,
        network,
        ..
    } = state
    else {
        return vec![("Doesn't load", TextStyle::StrongTag)];
    };
    let asks = !newly_asked.is_empty();
    [
        (asks && *decided, "Asks for more", TextStyle::StrongTag),
        (asks && !*decided, "Not reviewed", TextStyle::StrongTag),
        (*paper_only, "Paper only", TextStyle::Tag),
        (*network, bundled::NETWORK, TextStyle::Tag),
    ]
    .into_iter()
    .filter_map(|(has, word, style)| has.then_some((word, style)))
    .collect()
}

/// The arrow at a row's end, which opens the plugin's page as its name, `open`, does.
pub(super) fn chevron(open: ControlId) -> Tree {
    Widget::icon_button(key_of(3), Icon::CHEVRON_RIGHT, "Details", open)
}

/// How a row's Remove looks: with its outline, or its label alone if `quiet`.
pub(super) fn remove_kind(quiet: bool) -> ButtonKind {
    if quiet {
        ButtonKind::Quiet
    } else {
        ButtonKind::Secondary
    }
}
