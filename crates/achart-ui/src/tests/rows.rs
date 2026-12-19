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
fn a_row_with_every_part_draws_on_the_grid() {
    let commands = panel(Some(0)).view().commands;
    // Row 0 has every part; row 1 has no icon or chevron but keeps their columns, so its text
    // and end line up with row 0's.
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

/// Every icon, in the order the enum lists them.
const ICONS: [Icon; 10] = [
    Icon::Search,
    Icon::Run,
    Icon::Symbol,
    Icon::File,
    Icon::Pane,
    Icon::Setting,
    Icon::Layers,
    Icon::Chat,
    Icon::Shield,
    Icon::Warning,
];

/// Every icon's drawing in a 16-pixel square at (10, 20), checking each is thin lines in its
/// colour inside the square.
fn icon_drawings() -> Vec<Vec<achart_draw::Command>> {
    use achart_draw::theme::{ColorToken, LengthToken};
    use achart_draw::{Command, Length, Paint, Rect};

    let square = Rect {
        x: 10.0,
        y: 20.0,
        width: 16.0,
        height: 16.0,
    };
    let mut drawings = Vec::new();
    for icon in ICONS {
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
    drawings
}

#[test]
fn every_icon_draws_thin_lines_inside_its_square_in_its_colour() {
    assert_eq!(icon_drawings().len(), 10);
}

#[test]
fn no_two_icons_look_alike() {
    let drawings = icon_drawings();
    for drawing in &drawings {
        let twins = drawings.iter().filter(|other| *other == drawing).count();
        assert_eq!(twins, 1, "one icon's drawing is another's: {drawing:?}");
    }
}

/// One row, `Split`, with keys, an empty key list and text at its end.
struct Crowded;

impl Rows for Crowded {
    fn len(&self) -> usize {
        1
    }

    fn row(&self, _: usize) -> Cow<'_, str> {
        Cow::Borrowed("Split")
    }

    fn parts(&self, _: usize) -> RowParts<'_> {
        RowParts {
            icon: Some(Icon::Run),
            end: vec![
                RowEnd::Keys(vec!["Ctrl".into(), "Shift".into(), "D".into()]),
                RowEnd::Keys(Vec::new()),
                RowEnd::Text("Workstation".into()),
            ],
            ..RowParts::default()
        }
    }
}

/// A panel `width` wide holding a list of [`Crowded`].
fn crowded(width: f32) -> Panel<()> {
    let mut panel = Panel::new(
        (),
        |()| Widget::list(Key(1), "Commands", &Crowded, None, Message::Selected),
        |(), _| {},
    );
    panel.area.width = width;
    panel
}

#[test]
fn a_row_too_narrow_for_its_end_starts_the_end_after_the_icon() {
    let commands = render(&crowded(80.0).view().commands);
    assert!(
        commands.contains("outline Divider/ThinLineWidth 28,4 "),
        "the end starts at the text's edge, 28, not over the icon: {commands}"
    );
    assert!(
        commands.contains("clip 28,0 0x20 by 0,0"),
        "and the text gets no room: {commands}"
    );
}

#[test]
fn an_empty_key_list_adds_no_gap_to_the_end() {
    let commands = render(&crowded(300.0).view().commands);
    // The key boxes are 28, 33 and 13 wide with 4 between, then one 8 gap and "Workstation",
    // 60.5: 150.5 in all, so the end starts at 292 - 150.5 = 141.5.
    assert!(
        commands.contains("outline Divider/ThinLineWidth 141.5,4 28x12"),
        "the end is its parts and one gap: {commands}"
    );
}

#[test]
fn an_on_dot_is_a_fan_of_triangles_round_the_middle_of_its_slot() {
    use achart_draw::{Command, Point};

    let commands = panel(None).view().commands;
    let mut fans = Vec::new();
    let mut stack: Vec<&Command> = commands.iter().collect();
    while let Some(command) = stack.pop() {
        match command {
            Command::FillTriangles { triangles, .. } => fans.push(triangles.clone()),
            Command::Clip { commands, .. } => stack.extend(commands),
            Command::FillRects { .. }
            | Command::StrokeRects { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::Text { .. } => {}
        }
    }
    let [fan] = fans.as_slice() else {
        panic!("one dot: {fans:?}");
    };
    // Row 1's dot slot is 8 wide from 245, in a row from 20 to 40: its centre is (249, 30), and
    // the dot fills three quarters of the slot, a radius of 3.
    let centre = Point::new(249.0, 30.0);
    assert!(
        fan.iter().all(|[middle, ..]| *middle == centre),
        "every triangle starts at the centre: {fan:?}"
    );
    let far = fan
        .iter()
        .flat_map(|[_, a, b]| [*a, *b])
        .map(|p| {
            let (dx, dy) = (p.x - centre.x, p.y - centre.y);
            dx * dx + dy * dy
        })
        .fold(0.0_f32, f32::max);
    assert!((far - 9.0).abs() < 0.01, "a radius of 3, squared: {far}");
    let first = fan.first().map(|[_, a, b]| (*a, b.y > a.y));
    assert_eq!(
        first,
        Some((Point::new(252.0, 30.0), true)),
        "the fan starts due east and turns down the screen first"
    );
}
