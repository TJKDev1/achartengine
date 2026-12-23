//! A list's rows on the grid `icon · text + hint · end · chevron` (#676).

use alloc::borrow::Cow;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::semantic::Role;
use achart_draw::theme::{LengthToken, WeightToken};

use super::looks::render;
use crate::testing::{Message, Panel};
use crate::{Icon, Key, Roles, RowEnd, RowParts, Rows, Widget};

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
                icon: Some(Icon::RUN),
                hint: "below".into(),
                why: "".into(),
                end: vec![
                    RowEnd::Keys(vec!["⌥".into(), "2".into()]),
                    RowEnd::Selected("Shell".into()),
                ],
                chevron: true,
                muted: false,
            }
        } else {
            RowParts {
                end: vec![RowEnd::Dot(true), RowEnd::Text("On".into())],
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
fn an_icon_larger_than_its_row_shrinks_to_the_rows_height() {
    let mut panel = panel(None);
    panel.lengths.set_length(LengthToken::IconSize, 48.0);
    // Rows are 20 high, and the icon's column is 12 wide from x 8, so it spans 4 to 24.
    // `Icon::RUN`'s first line starts at (12.5, 3) of 16.
    let drawn = render(&panel.view().commands);
    let first = "line TextMuted/IconLineWidth 19.62,3.75 19.62,10.62 7.12,10.62";
    assert!(drawn.contains(first), "{drawn}");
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
  line TextMuted/IconLineWidth 18.5,5 18.5,10.5 8.5,10.5
  line TextMuted/IconLineWidth 11.5,7.5 8.5,10.5 11.5,13.5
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
fn rows_of_names_keep_their_weight_and_their_hints_place_when_selected() {
    let hint = |selected: Option<usize>| {
        let mut panel = panel(selected);
        panel.measure.label_extra.set(1.0);
        panel.measure.selected_extra.set(2.0);
        panel.ui.set_roles(names());
        let drawn = render(&panel.view().commands);
        let name = drawn.lines().find(|line| line.contains("\"Split\""));
        assert!(name.unwrap().ends_with("/Label"), "{drawn}");
        let line = drawn.lines().find(|line| line.contains("\"below\""));
        alloc::string::String::from(line.unwrap().trim_start())
    };
    // The name starts at 28 and is five characters of 7 wide, and the gap is 8.
    assert_eq!(hint(None), "text \"below\" 71,12.75 11px TextMuted/Text");
    assert_eq!(hint(Some(0)), hint(None));
}

/// Roles for lists whose rows are names, as the command palette's are.
fn names() -> Roles {
    Roles {
        row_weight: WeightToken::Label,
        selected_row_weight: WeightToken::Label,
        ..Roles::default()
    }
}

#[test]
fn a_muted_row_isnt_a_name() {
    for selected in [None, Some(0)] {
        let mut panel = Panel::new(
            selected,
            |selected: &Option<usize>| {
                Widget::list(Key(1), "Pages", &Pages, *selected, Message::Selected)
            },
            |_, _| {},
        );
        panel.ui.set_roles(names());
        let drawn = render(&panel.view().commands);
        let line = |text: &str| drawn.lines().find(|line| line.contains(text)).unwrap();
        assert!(line("\"Muted\"").ends_with("/Text"), "{drawn}");
        assert!(line("\"Plain\"").ends_with("/Label"), "{drawn}");
    }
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
            ("Split".into(), "below, ⌥+2, Shell".into(), None),
            ("Grid".into(), "On".into(), Some(true)),
        ]
    );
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
            icon: Some(Icon::RUN),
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
            | Command::Shadow { .. }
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

/// Two setting rows, one on and one off, each with a switch at its end.
struct Switches;

impl Rows for Switches {
    fn len(&self) -> usize {
        2
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        Cow::Borrowed(if index == 0 { "Crosshair" } else { "Grid" })
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        RowParts {
            end: vec![RowEnd::Switch(index == 0)],
            ..RowParts::default()
        }
    }
}

fn switches(selected: Option<usize>) -> Panel<Option<usize>> {
    Panel::new(
        selected,
        |selected: &Option<usize>| {
            Widget::list(Key(1), "Settings", &Switches, *selected, Message::Selected)
        },
        |_, _| {},
    )
}

#[test]
fn a_switch_at_a_rows_end_draws_as_a_checkbox_switch_and_reads_as_checked() {
    let commands = render(&switches(None).view().commands);
    // A switch is twice a line wide at the row's end: 292 - 24 = 268. On fills the track in
    // the accent; off fills it in the track colour and outlines it.
    assert!(
        commands.contains("fill Accent 268,4 24x12")
            && commands.contains("fill Track 268,24 24x12")
            && commands.contains("outline Border/ThinLineWidth 268,24 24x12"),
        "{commands}"
    );
    let selected = render(&switches(Some(1)).view().commands);
    assert!(
        selected.contains("fill Accent 268,4 24x12")
            && selected.contains("fill Track+1 268,24 24x12")
            && selected.contains("outline Border+1/ThinLineWidth 268,24 24x12")
            && selected.contains("text \"Grid\" 8,33 12px SelectedRowText"),
        "on the selected row's fill, a step up: {selected}"
    );
    let tree = switches(None).tree();
    let checked: Vec<(Option<bool>, &str)> = tree
        .children
        .iter()
        .flat_map(|list| list.children.iter())
        .filter(|node| node.role == Role::Row)
        .map(|node| (node.states.checked, node.value.as_str()))
        .collect();
    assert_eq!(checked, [(Some(true), "on"), (Some(false), "off")]);
}

/// Three rows whose ends hold a rise, a fall and no change.
struct Changes;

impl Rows for Changes {
    fn len(&self) -> usize {
        3
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        Cow::Owned(alloc::format!("R{index}"))
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        let (text, rising) = match index {
            0 => ("+1%", Some(true)),
            1 => ("-1%", Some(false)),
            _ => ("0%", None),
        };
        RowParts {
            end: vec![RowEnd::Change {
                text: text.into(),
                rising,
            }],
            ..RowParts::default()
        }
    }
}

#[test]
fn a_change_takes_the_colour_of_its_direction() {
    let draw = |selected: Option<usize>| {
        render(
            &Panel::new(
                selected,
                |selected: &Option<usize>| {
                    Widget::list(Key(1), "Quotes", &Changes, *selected, Message::Selected)
                },
                |_, _| {},
            )
            .view()
            .commands,
        )
    };
    let plain = draw(None);
    let line = |drawn: &str, text: &str| {
        drawn
            .lines()
            .find(|line| line.contains(&alloc::format!("\"{text}\"")))
            .map(alloc::string::String::from)
    };
    assert!(line(&plain, "+1%").is_some_and(|line| line.ends_with("UpText/Text")));
    assert!(line(&plain, "-1%").is_some_and(|line| line.ends_with("DownText/Text")));
    assert!(line(&plain, "0%").is_some_and(|line| line.ends_with("TextMuted/Text")));
    let rise = draw(Some(0));
    assert!(
        line(&rise, "+1%").is_some_and(|line| line.ends_with("SelectedRowUp/Text")),
        "{rise}"
    );
    let fall = draw(Some(1));
    assert!(
        line(&fall, "-1%").is_some_and(|line| line.ends_with("SelectedRowDown/Text")),
        "{fall}"
    );
}

/// Two rows with an on-dot, the first muted.
struct Pages;

impl Rows for Pages {
    fn len(&self) -> usize {
        2
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        Cow::Borrowed(if index == 0 { "Muted" } else { "Plain" })
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        RowParts {
            end: vec![RowEnd::Dot(true)],
            muted: index == 0,
            ..RowParts::default()
        }
    }
}

#[test]
fn a_muted_row_mutes_its_text_alone_unless_it_is_selected() {
    let draw = |selected: Option<usize>, enabled: bool| {
        let mut panel = Panel::new(
            (selected, enabled),
            |&(selected, enabled): &(Option<usize>, bool)| {
                let mut list = Widget::list(Key(1), "Pages", &Pages, selected, Message::Selected);
                if let Widget::List(list) = &mut list
                    && !enabled
                {
                    list.on_select = None;
                }
                list
            },
            |_, _| {},
        );
        render(&panel.view().commands)
    };
    let ink = |drawn: &str, text: &str| {
        let line = drawn.lines().find(|line| line.contains(text));
        line.and_then(|line| line.rsplit(' ').next())
            .map(alloc::string::String::from)
    };
    let plain = draw(None, true);
    assert_eq!(
        ink(&plain, "Muted").as_deref(),
        Some("TextMuted/Text"),
        "muted"
    );
    assert_eq!(ink(&plain, "Plain").as_deref(), Some("Text/Text"), "plain");
    let dots = plain
        .lines()
        .filter(|line| line.contains("triangles Text "))
        .count();
    assert_eq!(dots, 2, "both dots keep the text's colour: {plain}");
    let selected = draw(Some(0), true);
    assert_eq!(
        ink(&selected, "Muted").as_deref(),
        Some("SelectedRowText/Selected"),
        "selected"
    );
    let disabled = draw(None, false);
    assert_eq!(
        ink(&disabled, "Muted").as_deref(),
        Some("TextFaint/Text"),
        "disabled"
    );
}

/// A footer: two key hints at the start and one pushed to the end.
fn footer() -> Panel<()> {
    Panel::new(
        (),
        |()| {
            Widget::row(vec![
                Widget::key_hint(["↵"], "Run"),
                Widget::key_hint(["⌘", "↵"], "Keep open"),
                Widget::Fill,
                Widget::key_hint(["Esc"], "Close"),
            ])
        },
        |(), _| {},
    )
}

#[test]
fn a_key_hint_draws_its_keys_in_boxes_like_a_rows_then_its_label() {
    let commands = render(&footer().view().commands);
    // Each key's box is at least a line square, 4 apart, then 4 to the label; "Esc" is wider
    // than a line, so its box grows.
    let expected = "\
outline Divider/ThinLineWidth 0,0 13x12
text \"↵\" 4,8.5 10px TextMuted/Text
text \"Run\" 17,8.75 11px TextMuted/Text
outline Divider/ThinLineWidth 41.5,0 13x12
text \"⌘\" 45.5,8.5 10px TextMuted/Text
outline Divider/ThinLineWidth 58.5,0 13x12
text \"↵\" 62.5,8.5 10px TextMuted/Text
text \"Keep open\" 75.5,8.75 11px TextMuted/Text
outline Divider/ThinLineWidth 245.5,0 23x12
text \"Esc\" 249.5,8.5 10px TextMuted/Text
text \"Close\" 272.5,8.75 11px TextMuted/Text
";
    assert_eq!(commands, expected);
}

#[test]
fn a_screen_reader_hears_a_key_hint_as_its_keys_and_label() {
    let tree = footer().tree();
    let mut names = Vec::new();
    let mut stack = vec![&tree];
    while let Some(node) = stack.pop() {
        if node.role == Role::Text {
            names.push(node.name.clone());
        }
        stack.extend(node.children.iter().rev());
    }
    assert_eq!(names, ["↵ Run", "⌘ ↵ Keep open", "Esc Close"]);
}

/// One row found by an alias: its why badge sits between its text and its end.
struct Aliased(&'static str);

impl Rows for Aliased {
    fn len(&self) -> usize {
        1
    }

    fn row(&self, _index: usize) -> Cow<'_, str> {
        Cow::Borrowed("Layout: two charts")
    }

    fn parts(&self, _index: usize) -> RowParts<'_> {
        RowParts {
            icon: Some(Icon::RUN),
            why: self.0.into(),
            end: vec![RowEnd::Keys(vec!["⌥".into(), "2".into()])],
            ..RowParts::default()
        }
    }
}

static SPLIT: Aliased = Aliased("split");
static LONG: Aliased = Aliased("an alias far too long to fit in a badge");

fn aliased(rows: &'static Aliased) -> Panel<&'static Aliased> {
    Panel::new(
        rows,
        |rows: &&'static Aliased| Widget::list(Key(1), "Commands", *rows, None, Message::Selected),
        |_, _| {},
    )
}

#[test]
fn a_why_badge_sits_before_the_end_and_a_screen_reader_hears_it() {
    let commands = render(&aliased(&SPLIT).view().commands);
    // The keys end the row at 292; the badge, "split" and a small space each side, ends a
    // medium gap before them, and the text stops a medium gap before the badge.
    let expected = "\
clip 0,0 300x160 by 0,0
  line TextMuted/IconLineWidth 18.5,5 18.5,10.5 8.5,10.5
  line TextMuted/IconLineWidth 11.5,7.5 8.5,10.5 11.5,13.5
  outline Divider/ThinLineWidth 262,4 13x12
  text \"⌥\" 266,12.5 10px TextMuted/Text
  outline Divider/ThinLineWidth 279,4 13x12
  text \"2\" 283,12.5 10px TextMuted/Text
  outline Divider/ThinLineWidth 221,4 33x12
  clip 221,4 33x12 by 0,0
    text \"split\" 225,12.5 10px TextMuted/Text
  clip 28,0 185x20 by 0,0
    text \"Layout: two charts\" 28,13 12px Text/Text
  lines ListRule/ThinLineWidth 0,20-300,20
";
    assert_eq!(commands, expected);
    let tree = aliased(&SPLIT).tree();
    let values: Vec<alloc::string::String> = tree
        .children
        .iter()
        .flat_map(|list| list.children.iter())
        .filter(|node| node.role == Role::Row)
        .map(|node| node.value.clone())
        .collect();
    assert_eq!(values, ["alias split, ⌥+2"]);
}

#[test]
fn a_long_why_badge_yields_to_the_text_and_cuts_its_own() {
    let commands = render(&aliased(&LONG).view().commands);
    // The text has 28 to 254 before the end: the badge takes a third of it, 75.33, and its
    // text is clipped to the badge, so the title keeps two thirds.
    assert!(
        commands
            .contains("outline Divider/ThinLineWidth 178.67,4 75.33x12\n  clip 178.67,4 75.33x12")
            && commands.contains("clip 28,0 142.67x20"),
        "{commands}"
    );
    let mut narrow = aliased(&LONG);
    narrow.area.width = 100.0;
    let commands = render(&narrow.view().commands);
    assert!(
        !commands.contains("an alias") && commands.contains("Layout"),
        "too little room for a badge a line wide: none: {commands}"
    );
}

/// Two toggle rows, on and off, each with a dot at its end.
struct Dots;

impl Rows for Dots {
    fn len(&self) -> usize {
        2
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        Cow::Borrowed(if index == 0 { "Grid" } else { "Crosshair" })
    }

    fn parts(&self, index: usize) -> RowParts<'_> {
        RowParts {
            end: vec![RowEnd::Dot(index == 0), RowEnd::Text("End".into())],
            ..RowParts::default()
        }
    }
}

#[test]
fn a_toggle_row_that_is_off_draws_no_dot_and_reads_as_unchecked() {
    let mut panel = Panel::new(
        (),
        |()| Widget::list(Key(1), "Toggles", &Dots, None, Message::Selected),
        |(), _| {},
    );
    let commands = render(&panel.view().commands);
    // The off row's text gets the room the dot and its gap would take: 16 more.
    assert!(
        commands.contains("clip 8,0 243.5x20") && commands.contains("clip 8,20 259.5x20"),
        "{commands}"
    );
    assert_eq!(
        commands.matches("triangles").count(),
        1,
        "one dot, the on row's: {commands}"
    );
    let tree = panel.tree();
    let checked: Vec<Option<bool>> = tree
        .children
        .iter()
        .flat_map(|list| list.children.iter())
        .filter(|node| node.role == Role::Row)
        .map(|node| node.states.checked)
        .collect();
    assert_eq!(checked, [Some(true), Some(false)]);
}
