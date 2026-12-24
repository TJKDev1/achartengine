//! Edges: exact boundaries of hit-testing and scrolling, widths a row shares, and state that
//! goes with its widget.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::NamedKey;
use achart_draw::semantic::Node;
use achart_draw::{Command, Rect};

use super::{NAME, PERIOD, TIMEFRAME, flat, form_panel, rect};
use crate::testing::{Message, Panel, commit, fixed, key, moved, press, wheel};
use crate::widget::{Grid, Handler, List, RowHeight, Scroll, Stack};
use crate::{Axis, Cursor, Gap, Key, Widget};

fn rects_of<S: 'static>(panel: &mut Panel<S>) -> Vec<Rect> {
    let tree = panel.tree();
    let mut rects = Vec::new();
    collect(&tree, &mut rects);
    rects
}

fn collect(node: &Node, rects: &mut Vec<Rect>) {
    rects.push(node.rect);
    for child in &node.children {
        collect(child, rects);
    }
}

#[test]
fn a_handler_prints_as_its_name() {
    let handler: Handler<'_, bool, Message> = Handler::new(Message::Toggled);
    assert_eq!(format!("{handler:?}"), "Handler");
    assert_eq!(handler.message(true), Message::Toggled(true));
}

#[test]
fn child_keys_of_another_parent_are_pinned_too() {
    assert_eq!(Key(7).child(1), Key(0x804e_7f68_db6a_802a), "seven, one");
}

#[test]
fn growing_widgets_split_the_spare_width_and_nothing_shrinks() {
    let two = || {
        Widget::row(vec![
            Widget::text_field(Key(1), "A", "", Message::Typed),
            Widget::text_field(Key(2), "B", "", Message::Typed),
        ])
    };
    let mut panel = fixed(two);
    let rects = rects_of(&mut panel);
    // 300 less a gap of 8, half each.
    assert_eq!(
        rects.get(2),
        Some(&rect(0.0, 0.0, 146.0, 20.0)),
        "the first"
    );
    assert_eq!(
        rects.get(3),
        Some(&rect(154.0, 0.0, 146.0, 20.0)),
        "the second"
    );
    panel.area.width = 100.0;
    let rects = rects_of(&mut panel);
    // Each asks for 12 text sizes, 144, which don't fit; they keep it and overflow.
    assert_eq!(
        rects.get(3),
        Some(&rect(152.0, 0.0, 144.0, 20.0)),
        "too narrow"
    );
}

#[test]
fn a_row_too_narrow_wraps_its_widest_text_first() {
    let row = || {
        Widget::row(vec![
            Widget::checkbox(Key(1), "aaaa aaaa aaaa", false, Message::Toggled),
            Widget::text("bb"),
            Widget::button(Key(2), "Go", Message::Pressed(2)),
        ])
    };
    let mut panel = fixed(row);
    // The checkbox asks 16 + 84, the text 12 and the button 12 + 16, with 8 between each: 156.
    panel.area.width = 156.0;
    let widths = |panel: &mut Panel<()>| -> Vec<f32> {
        rects_of(panel).iter().skip(2).map(|r| r.width).collect()
    };
    assert_eq!(widths(&mut panel), [100.0, 12.0, 28.0], "it fits");
    panel.area.width = 156.0 - 30.0;
    assert_eq!(
        widths(&mut panel),
        [70.0, 12.0, 28.0],
        "the checkbox gives up the 30 pixels"
    );
    let rects = rects_of(&mut panel);
    assert_eq!(
        rects.get(2).map(|r| r.height),
        Some(24.0),
        "its label wraps to two lines"
    );
    panel.area.width = 30.0;
    assert_eq!(
        widths(&mut panel),
        [0.0, 0.0, 28.0],
        "texts give up all they have, and the button overflows"
    );
}

#[test]
fn a_grid_too_narrow_wraps_the_columns_of_text() {
    let grid = || {
        Widget::Grid(Grid {
            columns: 3,
            widths: Vec::new(),
            rows: RowHeight::Fit,
            gap: Gap::Small,
            children: vec![
                Widget::text("aaaa aaaa"),
                Widget::text("bb"),
                Widget::button(Key(1), "Go", Message::Pressed(1)),
                Widget::text("cc"),
                Widget::text_field(Key(2), "F", "", Message::Typed),
                Widget::button(Key(3), "Go", Message::Pressed(3)),
            ],
        })
    };
    let mut panel = fixed(grid);
    // The first column holds only texts and asks 54; the second has a field, 144; the third
    // a button, 28; with 4 between each: 234.
    panel.area.width = 234.0 - 18.0;
    let rects = rects_of(&mut panel);
    let widths: Vec<f32> = rects.iter().skip(2).take(3).map(|r| r.width).collect();
    assert_eq!(widths, [36.0, 144.0, 28.0], "{rects:?}");
    assert_eq!(
        rects.get(2).map(|r| r.height),
        Some(24.0),
        "the label wraps"
    );
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "the widths are whole pixels and the caps come out exact"
)]
fn shrinking_takes_from_the_widest_first() {
    let cases = [
        (vec![50.0, 10.0], 0.0, f32::INFINITY, "nothing lacks"),
        (vec![50.0, 10.0], -5.0, f32::INFINITY, "room to spare"),
        (vec![50.0, 10.0], 20.0, 30.0, "the widest alone"),
        (vec![50.0, 10.0], 40.0, 10.0, "down to the next"),
        (vec![50.0, 10.0], 44.0, 8.0, "then both"),
        (
            vec![10.0, 50.0, 30.0],
            30.0,
            25.0,
            "the two widest, in any order",
        ),
        (vec![50.0, 10.0], 60.0, 0.0, "everything"),
        (vec![50.0, 10.0], 90.0, 0.0, "more than there is"),
        (Vec::new(), 10.0, 0.0, "nothing to take from"),
    ];
    for (widths, lack, cap, case) in cases {
        assert_eq!(crate::layout::shrink_to(&widths, lack), cap, "{case}");
    }
}

#[test]
fn a_padded_row_asks_for_its_padding_too() {
    let row = || {
        Widget::column(vec![Widget::row(vec![Widget::Stack(Stack {
            axis: Axis::Row,
            gap: Gap::Small,
            padding: Gap::Small,
            children: vec![Widget::text("ab"), Widget::text("cd")],
        })])])
    };
    let rects = rects_of(&mut fixed(row));
    // 12 + 4 + 12 and 4 on each side.
    assert_eq!(rects.get(3).map(|r| r.width), Some(36.0), "the padded row");
    assert_eq!(
        rects.get(4),
        Some(&rect(4.0, 4.0, 12.0, 12.0)),
        "inside its padding"
    );
}

#[test]
fn natural_widths_of_fields_lists_dropdowns_and_checkboxes() {
    let row = || {
        Widget::row(vec![
            Widget::text_field(Key(1), "A", "", Message::Typed),
            Widget::Fill,
            Widget::checkbox(Key(2), "On", false, Message::Toggled),
            Widget::dropdown(Key(3), "D", vec!["close".into()], 0, Message::Chose),
        ])
    };
    let mut panel = fixed(row);
    panel.area.width = 0.0;
    let widths: Vec<f32> = rects_of(&mut panel).iter().map(|r| r.width).collect();
    // A field 144 and a dropdown 30 + 16 + 4 + 8. The checkbox gives the row the width it
    // lacks, since its label wraps.
    assert_eq!(widths.get(2..), Some(&[144.0, 0.0, 58.0][..]));
    panel.area.width = 300.0;
    let rects = rects_of(&mut panel);
    // A checkbox 12 + 4 + 12, the field taking what is left.
    assert_eq!(rects.get(3).map(|r| r.width), Some(28.0), "{rects:?}");
}

#[test]
fn a_grid_stretches_its_last_column_for_a_field_and_is_as_tall_as_its_rows() {
    let grid = || {
        Widget::Grid(Grid {
            columns: 2,
            widths: Vec::new(),
            rows: RowHeight::Fit,
            gap: Gap::Medium,
            children: vec![
                Widget::text("Name"),
                Widget::text_field(Key(1), "Name", "", Message::Typed),
                Widget::text("Bands"),
                Widget::checkbox(Key(2), "On", false, Message::Toggled),
            ],
        })
    };
    // "Bands" is 30 wide, so the second column starts at 38.
    let rects = rects_of(&mut fixed(grid));
    assert_eq!(
        rects.get(1),
        Some(&rect(0.0, 0.0, 300.0, 40.0)),
        "two rows and a gap"
    );
    assert_eq!(
        rects.get(3),
        Some(&rect(38.0, 0.0, 262.0, 20.0)),
        "the field"
    );
    assert_eq!(
        rects.get(5),
        Some(&rect(38.0, 28.0, 28.0, 12.0)),
        "the checkbox"
    );
}

fn origin(panel: &mut Panel<super::Form>) -> Option<f32> {
    flat(&panel.view().commands)
        .into_iter()
        .find_map(|command| {
            if let Command::Text {
                origin, content, ..
            } = command
                && content.starts_with('x')
            {
                Some(origin.x)
            } else {
                None
            }
        })
}

#[test]
fn a_scrolled_field_scrolls_back_as_little_as_it_can_and_takes_clicks_where_they_show() {
    let mut panel = form_panel();
    panel.state.name = "x".repeat(20);
    panel.area.width = 60.0;
    panel.input(&key(NamedKey::Tab));
    panel.input(&key(NamedKey::End));
    for _ in 0..5 {
        panel.input(&key(NamedKey::Backspace));
    }
    // 90 pixels of text in 44 of room: the caret at the end, scrolled 46.
    assert_eq!(
        origin(&mut panel),
        Some(8.0 - 46.0),
        "the end still at the right"
    );
    let caret = panel.view().text_area.map(|area| area.caret.x);
    assert_eq!(caret, Some(8.0 - 46.0 + 90.0), "the text area follows");
    for _ in 0..10 {
        panel.input(&key(NamedKey::ArrowLeft));
    }
    assert_eq!(
        origin(&mut panel),
        Some(8.0 - 30.0),
        "the caret at the left edge"
    );
    panel.input(&press(8.0 + 12.0, 10.0));
    panel.text(&commit("y"));
    assert_eq!(
        panel.state.name,
        format!("{}y{}", "x".repeat(7), "x".repeat(8))
    );
}

#[test]
fn composed_text_after_the_caret_is_underlined_where_it_shows() {
    let mut panel = form_panel();
    panel.state.name = "abc".into();
    panel.input(&key(NamedKey::Tab));
    panel.input(&key(NamedKey::End));
    panel.text(&achart_draw::input::TextEvent::Preedit {
        text: "ka".into(),
        cursor: None,
    });
    let underline = flat(&panel.view().commands)
        .into_iter()
        .find_map(|command| {
            if let Command::Segments { segments, .. } = command {
                segments.first().copied()
            } else {
                None
            }
        });
    let xs = underline.map(|[from, to]| (from.x, to.x));
    assert_eq!(xs, Some((26.0, 38.0)), "under ka, after abc");
}

fn short_list() -> Widget<'static, Message> {
    Widget::column(vec![
        Widget::text("Symbols"),
        Widget::List(List {
            key: Key(1),
            rows: crate::testing::rows("r", 2),
            selected: Some(1),
            shown: 4,
            label: "L".into(),
            on_select: Some(Handler::new(Message::Selected)),
        }),
    ])
}

#[test]
fn a_list_below_other_widgets_takes_presses_on_its_rows_only() {
    let mut panel = fixed(short_list);
    // The list starts at 20, so row 0 is 20 to 40 and row 1 40 to 60.
    assert_eq!(panel.inputs(&[press(5.0, 25.0)]), [Message::Selected(0)]);
    assert!(
        panel.inputs(&[press(5.0, 65.0)]).is_empty(),
        "past the last row"
    );
    let over = panel.input(&moved(5.0, 65.0));
    assert_eq!(over.cursor, Cursor::Arrow, "nothing to press there");
    assert_eq!(
        panel.inputs(&[key(NamedKey::ArrowUp)]),
        [Message::Selected(0)]
    );
    assert!(
        panel.inputs(&[key(NamedKey::Enter)]).is_empty(),
        "not a list key"
    );
    let rows = panel.tree();
    let list = rows
        .children
        .first()
        .and_then(|column| column.children.get(1));
    let row_rects: Vec<Rect> = list
        .map(|list| list.children.iter().map(|row| row.rect).collect())
        .unwrap_or_default();
    assert_eq!(
        row_rects,
        [rect(0.0, 20.0, 300.0, 20.0), rect(0.0, 40.0, 300.0, 20.0)]
    );
}

#[test]
fn a_scrolled_lists_rows_report_where_they_show() {
    let mut panel = fixed(short_list);
    panel.input(&wheel(5.0, 25.0, -0.5));
    let tree = panel.tree();
    let list = tree
        .children
        .first()
        .and_then(|column| column.children.get(1));
    let ys: Vec<f32> = list
        .map(|list| list.children.iter().map(|row| row.rect.y).collect())
        .unwrap_or_default();
    assert_eq!(
        ys,
        [20.0, 40.0],
        "two rows in four fit, so it doesn't scroll"
    );
    let mut long = fixed(|| {
        Widget::column(vec![
            Widget::text("Symbols"),
            Widget::List(List {
                key: Key(1),
                rows: crate::testing::rows("r", 9),
                selected: None,
                shown: 2,
                label: "L".into(),
                on_select: Some(Handler::new(Message::Selected)),
            }),
        ])
    });
    long.input(&wheel(5.0, 25.0, -0.5));
    let tree = long.tree();
    let list = tree
        .children
        .first()
        .and_then(|column| column.children.get(1));
    let ys: Vec<f32> = list
        .map(|list| list.children.iter().map(|row| row.rect.y).collect())
        .unwrap_or_default();
    // The list starts at 20, scrolled 10: rows at 10, 30 and 50.
    assert_eq!(ys, [10.0, 30.0, 50.0]);
}

#[test]
fn a_grid_in_a_row_asks_for_its_columns_and_gaps() {
    let row = || {
        Widget::row(vec![
            Widget::Grid(Grid {
                columns: 2,
                widths: Vec::new(),
                rows: RowHeight::Fit,
                gap: Gap::Small,
                children: vec![Widget::text("ab"), Widget::text("cde")],
            }),
            Widget::text("x"),
        ])
    };
    let rects = rects_of(&mut fixed(row));
    // The grid asks for 12 + 4 + 18, so "x" starts a gap of 8 after it.
    assert_eq!(rects.get(5).map(|r| r.x), Some(34.0 + 8.0));
}

#[test]
fn a_number_field_scrolls_a_long_number_to_show_the_caret() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(PERIOD));
    panel.text(&commit("123456789012"));
    // The digits go in before 14, so the caret is 72 pixels in, in a box of 39 less 12 of padding:
    // scrolled 45 to show it. The box starts after the button, 16 in.
    let shown = flat(&panel.view().commands)
        .into_iter()
        .find_map(|command| {
            if let Command::Text {
                origin, content, ..
            } = command
                && content.starts_with("1234")
            {
                Some(origin.x)
            } else {
                None
            }
        });
    assert_eq!(shown, Some(16.0 + 8.0 - 45.0));
}

#[test]
fn one_composed_character_inside_the_text_is_underlined_alone() {
    let mut panel = form_panel();
    panel.state.name = "ab".into();
    panel.ui.set_focus(Some(NAME));
    panel.text(&achart_draw::input::TextEvent::Preedit {
        text: "k".into(),
        cursor: None,
    });
    panel.input(&key(NamedKey::Home));
    let shown = super::texts(&panel.view().commands);
    assert!(
        shown.contains(&String::from("kab")),
        "at the caret: {shown:?}"
    );
    panel.text(&achart_draw::input::TextEvent::Preedit {
        text: String::new(),
        cursor: None,
    });
    panel.input(&key(NamedKey::ArrowRight));
    panel.text(&achart_draw::input::TextEvent::Preedit {
        text: "k".into(),
        cursor: None,
    });
    let underline = flat(&panel.view().commands)
        .into_iter()
        .find_map(|command| {
            if let Command::Segments { segments, .. } = command {
                segments.first().copied()
            } else {
                None
            }
        });
    assert_eq!(
        underline.map(|[from, to]| (from.x, to.x)),
        Some((14.0, 20.0)),
        "under k"
    );
}

#[test]
fn a_grid_lower_in_a_column_is_as_tall_as_its_rows() {
    let column = || {
        Widget::column(vec![
            Widget::text("Settings"),
            Widget::Grid(Grid {
                columns: 2,
                widths: Vec::new(),
                rows: RowHeight::Fit,
                gap: Gap::Medium,
                children: vec![Widget::text("a"), Widget::text("b"), Widget::text("c")],
            }),
        ])
    };
    let rects = rects_of(&mut fixed(column));
    assert_eq!(
        rects.get(3),
        Some(&rect(0.0, 20.0, 300.0, 32.0)),
        "two rows of 12 and a gap"
    );
}

#[test]
fn a_list_that_lost_rows_scrolls_back_within_them() {
    fn list(rows: &Vec<String>) -> Widget<'_, Message> {
        Widget::List(List {
            key: Key(1),
            rows,
            selected: None,
            shown: 2,
            label: "L".into(),
            on_select: Some(Handler::new(Message::Selected)),
        })
    }
    let rows: Vec<String> = (0..20).map(|i| format!("r{i}")).collect();
    let mut panel = Panel::new(rows, list, |rows, _| rows.truncate(3));
    panel.input(&key(NamedKey::Tab));
    panel.input(&key(NamedKey::End));
    // Selecting the last row left 3 rows, scrolled as far as they go: one row.
    let first = super::texts(&panel.view().commands).first().cloned();
    assert_eq!(first, Some(String::from("r1")));
}

#[test]
fn hits_stop_just_short_of_a_widgets_far_edges() {
    let mut panel = fixed(crate::testing::three_buttons);
    let cases = [
        (33.9, 5.0, Cursor::Hand, "inside the right edge"),
        (34.0, 5.0, Cursor::Arrow, "on the right edge"),
        (5.0, 19.9, Cursor::Hand, "inside the bottom edge"),
        (5.0, 20.0, Cursor::Arrow, "on the bottom edge"),
        (0.0, 0.0, Cursor::Hand, "the top left corner"),
    ];
    for (x, y, cursor, case) in cases {
        assert_eq!(panel.input(&moved(x, y)).cursor, cursor, "{case}");
    }
}

#[test]
fn a_number_fields_parts_meet_at_exact_edges() {
    let mut panel = form_panel();
    // The down button runs to 16, the text to 55, its unit to 85 and the up button to 101.
    let cases = [
        (15.9, Cursor::Hand, "the down button"),
        (16.0, Cursor::Text, "the text"),
        (84.9, Cursor::Text, "the unit"),
        (85.0, Cursor::Hand, "the up button"),
        (101.0, Cursor::Arrow, "past it"),
    ];
    for (x, cursor, case) in cases {
        assert_eq!(panel.input(&moved(x, 38.0)).cursor, cursor, "{case}");
    }
    assert_eq!(
        panel.inputs(&[press(15.9, 38.0)]),
        [Message::Number(13.0)],
        "down"
    );
    assert_eq!(
        panel.inputs(&[press(85.0, 38.0)]),
        [Message::Number(14.0)],
        "up"
    );
    assert!(panel.inputs(&[press(70.0, 38.0)]).is_empty(), "the unit");
    assert_eq!(panel.ui.focus(), Some(PERIOD));
}

#[test]
fn segmented_options_meet_at_exact_edges() {
    let mut panel = form_panel();
    // Each option is 28 wide.
    assert!(
        panel.inputs(&[press(27.9, 80.0)]).is_empty(),
        "the chosen first"
    );
    assert_eq!(
        panel.inputs(&[press(28.0, 80.0)]),
        [Message::Chose(1)],
        "the second"
    );
    assert_eq!(
        panel.inputs(&[press(83.9, 80.0)]),
        [Message::Chose(2)],
        "the third"
    );
    assert_eq!(panel.ui.focus(), Some(TIMEFRAME));
    let tree = panel.tree();
    let radios = tree
        .children
        .first()
        .and_then(|column| column.children.get(3))
        .map(|group| {
            group
                .children
                .iter()
                .map(|radio| radio.rect.width)
                .collect::<Vec<_>>()
        });
    assert_eq!(radios, Some(vec![28.0, 28.0, 28.0]), "each option's width");
}

#[test]
fn a_scroll_area_stops_at_the_end_of_its_content() {
    let mut panel = fixed(|| {
        Widget::Scroll(Scroll {
            key: Key(9),
            height: 40.0,
            child: Box::new(Widget::column(
                (1..=3)
                    .map(|n| Widget::button(Key(n), "b", Message::Pressed(1)))
                    .collect(),
            )),
        })
    });
    // 76 of content in 40: it scrolls 36 at most.
    assert!(panel.input(&wheel(5.0, 5.0, -10.0)).used, "to the end");
    assert!(!panel.input(&wheel(5.0, 5.0, -1.0)).used, "no further");
    assert!(panel.input(&wheel(5.0, 5.0, 1.0)).used, "back up");
}

#[test]
fn a_field_that_leaves_and_comes_back_starts_afresh() {
    let mut panel = Panel::new(
        true,
        |shown: &bool| {
            let mut children = vec![Widget::button(Key(2), "Hide", Message::Pressed(2))];
            if *shown {
                children.push(Widget::text_field(NAME, "Name", "abc", Message::Typed));
            }
            Widget::column(children)
        },
        |shown, _| *shown = !*shown,
    );
    panel.ui.set_focus(Some(NAME));
    panel.input(&key(NamedKey::End));
    panel.ui.set_focus(Some(Key(2)));
    panel.inputs(&[key(NamedKey::Space)]);
    panel.view();
    panel.inputs(&[key(NamedKey::Space)]);
    panel.ui.set_focus(Some(NAME));
    let caret = panel.view().text_area.map(|area| area.caret.x);
    assert_eq!(caret, Some(8.0), "at the start, not after abc");
}

/// A watchlist's symbols, keyed by name so a row keeps its hover as rows move.
#[derive(Debug)]
struct Symbols(Vec<&'static str>);

impl crate::Rows for Symbols {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn row(&self, index: usize) -> alloc::borrow::Cow<'_, str> {
        alloc::borrow::Cow::Borrowed(self.0.get(index).copied().unwrap_or_default())
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.0.get(index).map(|symbol| Key::named(symbol))
    }
}

fn watchlist(symbols: &Symbols) -> Widget<'_, Message> {
    Widget::List(List {
        key: Key(1),
        rows: symbols,
        selected: None,
        shown: 4,
        label: "Watchlist".into(),
        on_select: Some(Handler::new(Message::Selected)),
    })
}

#[test]
fn hover_and_the_semantic_tree_follow_a_rows_key_when_rows_above_it_change() {
    let mut panel = Panel::new(Symbols(vec!["BTC", "ETH"]), watchlist, |_, _| {});
    panel.input(&moved(5.0, 25.0));
    let hovered = |panel: &mut Panel<Symbols>| {
        super::filled(
            &panel.view().commands,
            achart_draw::theme::ColorToken::Hover,
        )
    };
    assert_eq!(
        hovered(&mut panel),
        [rect(0.0, 20.0, 300.0, 20.0)],
        "ETH, the second row"
    );
    panel.state.0.insert(0, "SOL");
    assert_eq!(
        hovered(&mut panel),
        [rect(0.0, 40.0, 300.0, 20.0)],
        "ETH, now third"
    );
    let ids: Vec<u64> = panel
        .tree()
        .children
        .first()
        .map(|list| list.children.iter().map(|row| row.id).collect())
        .unwrap_or_default();
    let named: Vec<u64> = ["SOL", "BTC", "ETH"]
        .iter()
        .map(|s| Key::named(s).0)
        .collect();
    assert_eq!(ids, named, "rows by their keys");
}

#[test]
fn named_keys_are_fixed_and_tell_names_apart() {
    assert_eq!(Key::named("period"), Key::named("period"));
    assert_ne!(Key::named("period"), Key::named("Period"));
    assert_ne!(Key::named(""), Key(0), "not the panel's own id");
    assert_eq!(Key::named("period"), Key(0xc96c_c506_5773_6261), "pinned");
}

#[test]
fn set_focus_drops_a_typed_number_and_ends_composing() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(PERIOD));
    panel.text(&commit("99"));
    panel.ui.set_focus(Some(NAME));
    assert!(
        panel.inputs(&[key(NamedKey::Tab)]).is_empty(),
        "nothing to send"
    );
    assert!(
        super::texts(&panel.view().commands).contains(&String::from("14")),
        "the value"
    );
    panel.ui.set_focus(Some(NAME));
    panel.text(&achart_draw::input::TextEvent::Preedit {
        text: "ka".into(),
        cursor: None,
    });
    panel.ui.set_focus(Some(PERIOD));
    let shown = super::texts(&panel.view().commands);
    assert!(
        !shown.iter().any(|text| text.contains("ka")),
        "ended: {shown:?}"
    );
    panel.ui.set_focus(Some(PERIOD));
    assert_eq!(
        panel.ui.focus(),
        Some(PERIOD),
        "setting the same focus keeps it"
    );
}

#[test]
fn a_press_ends_composing() {
    let mut panel = form_panel();
    panel.ui.set_focus(Some(NAME));
    panel.text(&achart_draw::input::TextEvent::Preedit {
        text: "ka".into(),
        cursor: None,
    });
    let pressed = panel.input(&press(5.0, 10.0));
    assert!(pressed.redraw, "the composed text goes");
    let shown = super::texts(&panel.view().commands);
    assert!(!shown.iter().any(|text| text.contains("ka")), "{shown:?}");
}

#[test]
fn an_open_dropdown_describes_its_options_as_a_menu_and_the_tree_is_opt_in() {
    let mut panel = form_panel();
    panel.area.height = 260.0;
    panel.input(&press(5.0, 110.0));
    let tree = panel.tree();
    let dropdown = tree
        .children
        .first()
        .and_then(|column| column.children.get(4))
        .cloned();
    let menu = dropdown.and_then(|node| node.children.first().cloned());
    let menu = menu.map(|menu| {
        let items: Vec<_> = menu
            .children
            .iter()
            .map(|item| {
                (
                    item.role,
                    item.name.clone(),
                    item.states.selected,
                    item.rect,
                )
            })
            .collect();
        (menu.role, menu.rect, items)
    });
    let item = |name: &str, selected, y| {
        (
            achart_draw::semantic::Role::MenuItem,
            String::from(name),
            selected,
            rect(4.0, y, 70.0, 20.0),
        )
    };
    assert_eq!(
        menu,
        Some((
            achart_draw::semantic::Role::Menu,
            rect(0.0, 130.0, 78.0, 88.0),
            vec![
                item("close", true, 134.0),
                item("open", false, 154.0),
                item("high", false, 174.0),
                item("low", false, 194.0),
            ]
        ))
    );
    panel.ui.set_semantic_tree(false);
    assert_eq!(panel.view().semantic, None, "not built unless asked for");
}

#[test]
fn an_array_is_rows_as_it_is() {
    let mut panel = fixed(|| {
        Widget::List(List {
            key: Key(1),
            rows: &["BTC", "ETH"],
            selected: Some(1),
            shown: 2,
            label: "L".into(),
            on_select: Some(Handler::new(Message::Selected)),
        })
    });
    let shown = super::texts(&panel.view().commands);
    assert_eq!(shown, [String::from("BTC"), String::from("ETH")]);
    assert_eq!(panel.inputs(&[key(NamedKey::Tab), key(NamedKey::End)]), []);
    assert_eq!(panel.inputs(&[key(NamedKey::Home)]), [Message::Selected(0)]);
}

#[test]
fn a_scroll_area_with_room_for_the_ring_asks_for_it_and_scrolls_past_it() {
    fn area() -> Widget<'static, Message> {
        Widget::row(vec![
            Widget::Scroll(Scroll {
                key: Key(9),
                height: 20.0,
                child: Box::new(Widget::column(vec![Widget::text("abc"), Widget::text("d")])),
            }),
            Widget::text("x"),
        ])
    }
    let mut panel = fixed(area);
    panel
        .lengths
        .set_length(achart_draw::theme::LengthToken::FocusWidth, 2.0);
    // The area grows in a row, so only a row too narrow for it shows the width it asks for:
    // "abc" and 2 on each side. The panel keeps 2 round the row, so "x" comes after 2 + 22 + 8.
    panel.area.width = 30.0;
    let origin = flat(&panel.view().commands)
        .into_iter()
        .find_map(|command| {
            if let Command::Text {
                origin, content, ..
            } = command
                && content == "x"
            {
                Some(origin.x)
            } else {
                None
            }
        });
    assert_eq!(origin, Some(32.0), "after the area and its ring");
    // Its content is 12 + 8 + 12 and 2 above and below: 36 in 20, so it scrolls 16.
    panel.input(&wheel(5.0, 5.0, -5.0));
    let d = flat(&panel.view().commands)
        .into_iter()
        .find_map(|command| {
            if let Command::Text {
                origin, content, ..
            } = command
                && content == "d"
            {
                Some(origin.y)
            } else {
                None
            }
        });
    assert_eq!(
        d,
        Some(2.0 + 2.0 + 20.0 - 16.0 + 9.0),
        "the last line's baseline"
    );
}

#[test]
fn a_list_with_no_rows_takes_no_focus() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::List(List {
                key: Key(1),
                rows: crate::testing::rows("r", 0),
                selected: None,
                shown: 2,
                label: "L".into(),
                on_select: Some(Handler::new(Message::Selected)),
            }),
            Widget::button(Key(2), "Add", Message::Pressed(2)),
        ])
    });
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(Key(2)), "Tab skips the empty list");
}

#[test]
fn the_number_field_and_swatch_constructors_fill_in_the_common_case() {
    let Widget::NumberField(number) =
        Widget::number_field(Key(1), "Period", 14.0, (1.0, 500.0, 1.0), Message::Number)
    else {
        panic!("a number field");
    };
    let fields = (number.key, number.label.as_ref(), number.unit.as_ref());
    assert_eq!(fields, (Key(1), "Period", ""));
    let numbers = [number.value, number.min, number.max, number.step];
    let expected: [f64; 4] = [14.0, 1.0, 500.0, 1.0];
    assert_eq!(
        numbers.map(f64::to_bits),
        expected.map(f64::to_bits),
        "value and limits"
    );
    let sent = number.on_change.as_ref().map(|h| h.message(2.0));
    assert_eq!(sent, Some(Message::Number(2.0)));
    let series = achart_draw::theme::ColorToken::Series2.into();
    let Widget::Swatch(swatch) = Widget::swatch(Key(3), "Series 2", series, Message::Pressed(3))
    else {
        panic!("a swatch");
    };
    let fields = (
        swatch.key,
        swatch.label.as_ref(),
        swatch.paint,
        swatch.on_press,
    );
    assert_eq!(
        fields,
        (Key(3), "Series 2", series, Some(Message::Pressed(3)))
    );
}

#[test]
fn the_list_scroll_and_grid_constructors_fill_in_the_common_case() {
    let rows = crate::testing::rows("r", 3);
    let Widget::List(list) = Widget::list(Key(2), "Symbols", rows, Some(1), Message::Selected)
    else {
        panic!("a list");
    };
    let fields = (
        list.key,
        list.label.as_ref(),
        list.selected,
        list.shown,
        list.rows.len(),
    );
    assert_eq!(fields, (Key(2), "Symbols", Some(1), 8, 3), "eight shown");
    let sent = list.on_select.as_ref().map(|h| h.message(2));
    assert_eq!(sent, Some(Message::Selected(2)));
    let debug = format!("{list:?}");
    assert!(
        debug.contains("rows: 3"),
        "a list prints how many rows it has: {debug}"
    );
    let Widget::Scroll(scroll) = Widget::scroll(Key(4), 30.0, Widget::<Message>::text("a")) else {
        panic!("a scroll area");
    };
    assert_eq!((scroll.key, scroll.height), (Key(4), 30.0));
    let Widget::Grid(grid) = Widget::<Message>::grid(2, vec![Widget::text("b"), Widget::text("c")])
    else {
        panic!("a grid");
    };
    assert_eq!(
        (grid.columns, grid.gap, grid.children.len()),
        (2, Gap::Medium, 2)
    );
}
