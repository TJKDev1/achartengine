use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::NamedKey;
use achart_draw::semantic::{Node, Role};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint};

use super::{APPLY, BANDS, NAME, PERIOD, SOURCE, TIMEFRAME, filled, flat, form_panel};
use crate::testing::{Message, commit, key, moved, press, release};
use crate::{ButtonKind, Key, Widget};

/// The colours `commands` name.
fn paints(commands: &[Command]) -> Vec<Paint> {
    flat(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::FillRects { color, .. }
            | Command::FillTriangles { color, .. }
            | Command::Text { color, .. }
            | Command::Shadow { color, .. } => Some(*color),
            Command::Segments { stroke, .. }
            | Command::Polyline { stroke, .. }
            | Command::StrokeRects { stroke, .. } => Some(stroke.color),
            Command::Clip { .. } => None,
        })
        .collect()
}

#[test]
fn every_colour_drawn_is_a_theme_token() {
    let mut panel = form_panel();
    panel.inputs(&[key(NamedKey::Tab), moved(5.0, 140.0), press(5.0, 110.0)]);
    panel.text(&commit("x"));
    let frame = panel.view();
    let mut all = paints(&frame.commands);
    all.extend(paints(
        &frame
            .popover
            .map(|popover| popover.commands)
            .unwrap_or_default(),
    ));
    assert!(all.len() > 20, "{} colours", all.len());
    for paint in all {
        assert!(
            matches!(paint, Paint::Token(_) | Paint::Surface(_)),
            "{paint:?} isn't from the theme"
        );
    }
}

#[test]
fn the_same_tree_and_events_draw_the_same_list() {
    let run = || {
        let mut panel = form_panel();
        panel.inputs(&[key(NamedKey::Tab), moved(5.0, 80.0), press(30.0, 80.0)]);
        panel.text(&commit("abc"));
        panel.inputs(&[
            key(NamedKey::Tab),
            key(NamedKey::ArrowUp),
            press(5.0, 110.0),
        ]);
        format!("{:?}", panel.view())
    };
    assert_eq!(run(), run());
}

#[test]
fn a_primary_button_is_filled_with_the_accent_and_darkens_under_the_pointer() {
    let mut panel = crate::testing::fixed(|| {
        let mut buy = Widget::button(Key(1), "Buy", Message::Pressed(1));
        if let Widget::Button(button) = &mut buy {
            button.kind = ButtonKind::Primary;
        }
        let mut quiet = Widget::button(Key(2), "More", Message::Pressed(2));
        if let Widget::Button(button) = &mut quiet {
            button.kind = ButtonKind::Quiet;
        }
        Widget::column(vec![buy, quiet])
    });
    let frame = panel.view();
    assert_eq!(
        filled(&frame.commands, ColorToken::Accent).len(),
        1,
        "the accent"
    );
    assert!(
        super::outlined(&frame.commands, ColorToken::Border).is_empty(),
        "no outlines"
    );
    panel.input(&moved(5.0, 5.0));
    let hovered = panel.view();
    assert_eq!(
        filled(&hovered.commands, ColorToken::AccentHover).len(),
        1,
        "hovered"
    );
    assert!(
        filled(&hovered.commands, ColorToken::Hover).is_empty(),
        "no hover wash"
    );
    panel.input(&moved(5.0, 30.0));
    assert_eq!(
        filled(&panel.view().commands, ColorToken::Hover).len(),
        1,
        "the quiet one"
    );
}

fn find(node: &Node, id: Key) -> Option<&Node> {
    if node.id == id.0 {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, id))
}

#[test]
fn each_widget_describes_itself_in_the_semantic_tree_by_its_key() {
    let mut panel = form_panel();
    panel.state.name = "RSI".into();
    panel.state.bands = true;
    panel.state.timeframe = 2;
    panel.inputs(&[press(5.0, 110.0)]);
    let tree = panel.tree();
    assert_eq!((tree.id, tree.role), (0, Role::Group), "the panel");
    assert_eq!(tree.rect, super::rect(0.0, 0.0, 300.0, 200.0));
    let node =
        |key| find(&tree, key).map(|node| (node.role, node.name.as_str(), node.value.as_str()));
    assert_eq!(node(NAME), Some((Role::TextField, "Name", "RSI")));
    assert_eq!(node(PERIOD), Some((Role::TextField, "Period", "14 bars")));
    assert_eq!(node(BANDS), Some((Role::Checkbox, "Bands", "")));
    assert_eq!(node(TIMEFRAME), Some((Role::RadioGroup, "Timeframe", "")));
    assert_eq!(node(SOURCE), Some((Role::Button, "Source", "close")));
    assert_eq!(node(APPLY), Some((Role::Button, "Apply", "")));
    let states = |key| find(&tree, key).map(|node| node.states);
    assert!(
        states(BANDS).is_some_and(|states| states.checked == Some(true)),
        "ticked"
    );
    let source = states(SOURCE).unwrap_or_default();
    assert!(source.focused && source.expanded, "focused and open");
    let options = find(&tree, TIMEFRAME)
        .map(|node| node.children.clone())
        .unwrap_or_default();
    let chosen: Vec<_> = options
        .iter()
        .map(|radio| (radio.role, radio.states.selected))
        .collect();
    assert_eq!(
        chosen,
        [
            (Role::Radio, false),
            (Role::Radio, false),
            (Role::Radio, true)
        ]
    );
    assert_eq!(
        options.get(2).map(|radio| radio.rect.x),
        Some(56.0),
        "exact widths"
    );
    let column = tree.children.first();
    assert_eq!(
        column.map(|node| (node.role, node.children.len())),
        Some((Role::Group, 6))
    );
}

#[test]
fn a_disabled_control_says_so_and_text_never_does() {
    let mut panel = crate::testing::fixed(crate::testing::three_buttons);
    panel.view();
    let tree = panel.tree();
    let disabled = |id| find(&tree, Key(id)).map(|node| node.states.disabled);
    assert_eq!(
        (disabled(1), disabled(2), disabled(3)),
        (Some(false), Some(true), Some(false))
    );
    let mut text =
        crate::testing::fixed(|| Widget::column(vec![Widget::text("Hi"), Widget::Divider]));
    let tree = text.tree();
    let column = tree
        .children
        .first()
        .cloned()
        .unwrap_or_else(|| tree.clone());
    let roles: Vec<_> = column
        .children
        .iter()
        .map(|node| (node.role, node.states.disabled))
        .collect();
    assert_eq!(roles, [(Role::Text, false)], "a divider has no node");
    let ids: Vec<_> = column.children.iter().map(|node| node.id).collect();
    assert_eq!(
        ids,
        [Key(column.id).child(0).0],
        "derived from the column's"
    );
}

#[test]
fn a_list_reports_the_rows_it_shows_with_the_selected_one() {
    let mut panel = crate::testing::fixed(|| {
        Widget::List(crate::List {
            key: Key(7),
            rows: crate::testing::rows("row ", 10),
            selected: Some(1),
            shown: 2,
            label: "Rows".into(),
            on_select: Some(crate::Handler::new(Message::Selected)),
        })
    });
    let tree = panel.tree();
    let rows: Vec<_> = find(&tree, Key(7))
        .map(|list| {
            list.children
                .iter()
                .map(|row| (row.name.clone(), row.states.selected, row.id))
                .collect()
        })
        .unwrap_or_default();
    let expected: Vec<_> = (0..3)
        .map(|i| (format!("row {i}"), i == 1, Key(7).child(i).0))
        .collect();
    assert_eq!(
        rows, expected,
        "two shown and the next, which may show in part"
    );
    panel.inputs(&[press(5.0, 5.0), release(5.0, 5.0)]);
    assert!(find(&panel.tree(), Key(7)).is_some_and(|list| list.states.focused));
}

/// What a plugin's lists draw, which link `achart-ui` without `row-parts`: each row's text alone,
/// a padding in from the left, and a screen reader hears its name and nothing after it.
#[test]
fn a_list_of_plain_rows_draws_and_describes_only_their_text() {
    let mut panel = crate::testing::fixed(|| {
        let rows = crate::testing::rows("Sym", 2);
        Widget::list(Key(1), "Symbols", rows, Some(0), Message::Selected)
    });
    let frame = panel.view();
    let texts: Vec<(String, achart_draw::Point)> = flat(&frame.commands)
        .into_iter()
        .filter_map(|command| {
            let Command::Text {
                content, origin, ..
            } = command
            else {
                return None;
            };
            Some((content.clone(), *origin))
        })
        .collect();
    assert_eq!(
        texts,
        [
            ("Sym0".into(), achart_draw::Point::new(8.0, 13.0)),
            ("Sym1".into(), achart_draw::Point::new(8.0, 33.0)),
        ],
        "8 in from the left; a row is 20 tall, its line 12 with a baseline 9 down, 4 below its top"
    );
    let tree = panel.tree();
    let rows: Vec<(String, String, Option<bool>)> = tree
        .children
        .iter()
        .flat_map(|list| &list.children)
        .filter(|node| node.role == Role::Row)
        .map(|node| (node.name.clone(), node.value.clone(), node.states.checked))
        .collect();
    assert_eq!(
        rows,
        [
            ("Sym0".into(), String::new(), None),
            ("Sym1".into(), String::new(), None),
        ]
    );
}
