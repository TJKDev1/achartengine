//! A list's rows on the grid `icon · text + hint · end · chevron` (#676).

use alloc::borrow::Cow;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::semantic::Role;

use super::looks::render;
use crate::testing::{Message, Panel};
use crate::{Icon, Key, RowEnd, RowParts, Rows, Widget};

/// Two rows: a command with an icon, a hint, keys, its maker shown when selected and a
/// chevron, then a toggle that is on with no icon or chevron.
struct Commands;

impl Rows for Commands {
    fn len(&self) -> usize {
        2
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        Cow::Borrowed(if index == 0 { "Split" } else { "Grid" })
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        if index == 0 {
            RowParts {
                icon: Some(Icon::Run),
                hint: "below".into(),
                end: vec![
                    RowEnd::Keys(vec!["⌥".into(), "2".into()]),
                    RowEnd::Selected("Shell".into()),
                ],
                chevron: true,
            }
        } else {
            RowParts {
                end: vec![RowEnd::Dot, RowEnd::Text("On".into())],
                ..RowParts::default()
            }
        }
    }
}

fn panel(selected: Option<usize>) -> Panel<Option<usize>> {
    Panel::new(
        selected,
        |selected: &Option<usize>| {
            Widget::list(Key(1), "Commands", &Commands, *selected, Message::Selected)
        },
        |_, _| {},
    )
}

#[test]
fn each_row_draws_its_icon_text_hint_end_and_chevron_in_the_list_columns() {
    let commands = panel(Some(0)).view().commands;
    // The icon column is 8 to 20 and the chevron column 280 to 292, with 8-pixel gaps. Row 0's
    // end is 65.5 wide (key boxes 13 and 13 with 4 between, a gap, "Shell" 27.5), so it starts
    // at 206.5 and the text is clipped 8 short of it. Row 1 keeps both columns; its end, a dot 8
    // wide, a gap and "On" 11 wide, starts at 245.
    let expected = "\
clip 0,0 300x160 by 0,0
  fill SelectedRow 0,0 300x20
  fill SelectedRowMark 0,0 2x20
  line TextMuted/ThinLineWidth 18.2,6.4 18.2,11.44 10.16,11.44
  line TextMuted/ThinLineWidth 12.8,8.8 10.16,11.44 12.8,14.08
  line TextMuted/ThinLineWidth 284.5,7 287.5,10 284.5,13
  outline Divider/ThinLineWidth 206.5,4 13x12
  text \"⌥\" 210.5,12.5 10px TextMuted/Text
  outline Divider/ThinLineWidth 223.5,4 13x12
  text \"2\" 227.5,12.5 10px TextMuted/Text
  text \"Shell\" 244.5,12.75 11px TextMuted/Text
  clip 28,0 170.5x20 by 0,0
    text \"Split\" 28,13 12px SelectedRowText/Selected
    text \"below\" 66,12.75 11px TextMuted/Text
  triangles Text 16
  text \"On\" 261,32.75 11px TextMuted/Text
  clip 28,20 209x20 by 0,0
    text \"Grid\" 28,33 12px Text/Text
  lines ListRule/ThinLineWidth 0,20-300,20 0,40-300,40
";
    assert_eq!(render(&commands), expected);
}

#[test]
fn text_shown_only_when_selected_goes_with_the_selection() {
    let unselected = render(&panel(None).view().commands);
    assert!(
        !unselected.contains("\"Shell\""),
        "the maker hides on an unselected row"
    );
    let selected = render(&panel(Some(0)).view().commands);
    assert!(
        selected.contains("\"Shell\""),
        "and shows on the selected one"
    );
}

#[test]
fn a_screen_reader_hears_a_rows_hint_and_end_and_a_dot_as_checked() {
    let tree = panel(Some(0)).tree();
    let rows: Vec<_> = tree
        .children
        .iter()
        .flat_map(|list| list.children.iter())
        .filter(|node| node.role == Role::Row)
        .map(|node| (node.name.clone(), node.value.clone(), node.states.checked))
        .collect();
    assert_eq!(
        rows,
        [
            ("Split".into(), "below, ⌥+2, Shell".into(), false),
            ("Grid".into(), "On".into(), true),
        ]
    );
}

#[test]
fn every_icon_draws_thin_lines_inside_its_square_in_its_colour() {
    use achart_draw::theme::{ColorToken, LengthToken};
    use achart_draw::{Command, Length, Paint, Rect};

    let square = Rect {
        x: 10.0,
        y: 20.0,
        width: 16.0,
        height: 16.0,
    };
    let icons = [
        Icon::Search,
        Icon::Run,
        Icon::Symbol,
        Icon::File,
        Icon::Pane,
        Icon::Setting,
        Icon::Layers,
        Icon::Chat,
        Icon::Plug,
        Icon::Shield,
        Icon::Warning,
    ];
    let mut drawings = Vec::new();
    for icon in icons {
        let commands = icon.commands(square, ColorToken::TextMuted);
        assert!(!commands.is_empty(), "{icon:?} draws");
        for command in &commands {
            let Command::Polyline { stroke, points } = command else {
                panic!("{icon:?} draws lines: {command:?}");
            };
            assert_eq!(stroke.color, Paint::Token(ColorToken::TextMuted));
            assert_eq!(stroke.width, Length::Token(LengthToken::ThinLineWidth));
            assert!(points.len() >= 2, "{icon:?} has a line, not a point");
            let inside = points.iter().all(|p| {
                p.x >= square.x
                    && p.x <= square.x + square.width
                    && p.y >= square.y
                    && p.y <= square.y + square.height
            });
            assert!(inside, "{icon:?} stays in its square: {points:?}");
        }
        drawings.push(commands);
    }
    for (i, drawing) in drawings.iter().enumerate() {
        let twins = drawings.iter().filter(|other| *other == drawing).count();
        assert_eq!(twins, 1, "{:?} looks like no other icon", icons.get(i));
    }
}
