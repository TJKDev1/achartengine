#![expect(
    clippy::float_cmp,
    reason = "the lengths are whole pixels, exact in f32"
)]

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::Rect;
use achart_draw::text::Metrics;
use achart_draw::theme::{ColorToken, LengthToken, Lengths};

use super::{Ctx, Laid, Part, lay_out, wants, wrap};
use crate::measures::Measures;
use crate::state::State;
use crate::testing::lengths;
use crate::testing::{HalfEm, Message};
use crate::widget::{Choices, Grid, Handler, NumberField, RowHeight, Scroll, Stack, Track, Widget};
use crate::{Axis, Gap, Key, TextStyle};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Lays `tree` out 300 pixels wide with the base lengths, and returns the rectangles of the
/// root's children.
fn children(tree: &Widget<'static, Message>) -> Vec<Rect> {
    with(&lengths(), &State::default(), tree, |laid| {
        laid.children.iter().map(|child| child.rect).collect()
    })
}

fn with<T>(
    lengths: &Lengths,
    state: &State,
    tree: &Widget<'_, Message>,
    read: impl FnOnce(&Laid<'_, Message>) -> T,
) -> T {
    let measure = HalfEm::default();
    let measures = Measures::default();
    let laid = lay_out(Ctx::new(lengths, &measure, &measures), state, tree, 300.0);
    read(&laid)
}

fn field(key: u64) -> Widget<'static, Message> {
    Widget::text_field(Key(key), "Name", "", Message::Typed)
}

fn number(key: u64, unit: &'static str) -> Widget<'static, Message> {
    Widget::NumberField(NumberField {
        key: Key(key),
        value: 14.0,
        sends_shown: false,
        min: 1.0,
        max: 500.0,
        step: 1.0,
        unit: unit.into(),
        label: "Period".into(),
        on_change: Some(Handler::new(Message::Number)),
    })
}

fn choices(key: u64, options: &[&'static str]) -> Choices<'static, Message> {
    Choices {
        key: Key(key),
        options: options
            .iter()
            .map(|&option| Cow::Borrowed(option))
            .collect(),
        selected: 0,
        sends_shown: false,
        label: "Source".into(),
        on_select: Some(Handler::new(Message::Chose)),
    }
}

#[test]
fn a_column_stacks_its_widgets_a_medium_space_apart() {
    let tree = Widget::column(vec![
        Widget::text("Hello"),
        Widget::button(Key(1), "Buy", Message::Pressed(1)),
        field(2),
        Widget::Divider,
    ]);
    assert_eq!(
        children(&tree),
        [
            rect(0.0, 0.0, 300.0, 12.0),
            // "Buy" and 8 pixels on each side; a button is only as wide as its label.
            rect(0.0, 20.0, 34.0, 20.0),
            rect(0.0, 48.0, 300.0, 20.0),
            rect(0.0, 76.0, 300.0, 1.0),
        ]
    );
}

#[test]
fn a_row_gives_its_spare_width_to_fields_and_centres_its_widgets() {
    let tree = Widget::row(vec![
        Widget::checkbox(Key(1), "On", true, Message::Toggled),
        field(2),
        Widget::button(Key(3), "Go", Message::Pressed(3)),
    ]);
    // The checkbox's box and label are 12 + 4 + 12 wide, the field asks for 144 and the button
    // 28; with two gaps of 8 that leaves 84 for the field.
    assert_eq!(
        children(&tree),
        [
            rect(0.0, 4.0, 28.0, 12.0),
            rect(36.0, 0.0, 228.0, 20.0),
            rect(272.0, 0.0, 28.0, 20.0),
        ]
    );
}

#[test]
fn a_fill_pushes_what_follows_it_to_the_right() {
    let tree = Widget::row(vec![
        Widget::text("Watchlist"),
        Widget::Fill,
        Widget::button(Key(1), "Add", Message::Pressed(1)),
        Widget::button(Key(2), "Sort", Message::Pressed(2)),
    ]);
    let rects = children(&tree);
    assert_eq!(
        rects.get(2).map(|r| r.x),
        Some(300.0 - 40.0 - 8.0 - 34.0),
        "Add"
    );
    assert_eq!(
        rects.get(3).map(|r| r.x),
        Some(260.0),
        "Sort ends at the right edge"
    );
}

#[test]
fn padding_and_gaps_come_from_the_theme() {
    let tree = Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Small,
        padding: Gap::Large,
        children: vec![Widget::text("a"), Widget::text("b")],
    });
    let mut lengths = lengths();
    lengths.set_length(LengthToken::SmallSpace, 3.0);
    lengths.set_length(LengthToken::LargeSpace, 10.0);
    let (rects, height) = with(&lengths, &State::default(), &tree, |laid| {
        let rects: Vec<Rect> = laid.children.iter().map(|child| child.rect).collect();
        (rects, laid.rect.height)
    });
    assert_eq!(
        rects,
        [rect(10.0, 10.0, 280.0, 12.0), rect(10.0, 25.0, 280.0, 12.0)]
    );
    assert_eq!(
        height,
        10.0 + 12.0 + 3.0 + 12.0 + 10.0,
        "padding on both ends"
    );
}

#[test]
fn a_grid_sizes_columns_to_their_widest_and_the_last_takes_the_rest() {
    let tree = Widget::Grid(Grid {
        columns: 2,
        widths: Vec::new(),
        rows: RowHeight::Fit,
        gap: Gap::Medium,
        children: vec![
            Widget::text("Period"),
            number(1, ""),
            Widget::text("Source"),
            Widget::Dropdown(choices(2, &["close", "open"])),
            Widget::text("Odd"),
        ],
    });
    // The labels are 36 wide. The number field asks for 3.25 text sizes and two buttons of 16,
    // 39 + 32, and the last column stretches to 256, though the field keeps its width.
    assert_eq!(
        children(&tree),
        [
            rect(0.0, 4.0, 36.0, 12.0),
            rect(44.0, 0.0, 71.0, 20.0),
            rect(0.0, 32.0, 36.0, 12.0),
            // The widest option, "close", and 8 + 8 + 4 + 8 for the padding and the arrow.
            rect(44.0, 28.0, 58.0, 20.0),
            rect(0.0, 56.0, 36.0, 12.0),
        ]
    );
}

/// The places of a label and a number field 71 wide in a grid of `widths` and
/// `rows`.
fn tracks(label: &'static str, widths: Vec<Track>, rows: RowHeight) -> Vec<Rect> {
    children(&Widget::Grid(Grid {
        columns: 2,
        widths,
        rows,
        gap: Gap::Medium,
        children: vec![Widget::text(label), number(1, "")],
    }))
}

#[test]
fn a_grids_columns_take_the_widths_they_are_set() {
    // A label 12 wide, then a number field 71 wide.
    let control_x = |widths: &[Track]| {
        let rects = tracks("ab", widths.to_vec(), RowHeight::Fit);
        rects.get(1).map(|control| control.x)
    };
    let cases: [(&[Track], f32, &str); 6] = [
        (&[], 12.0, "fit without a width"),
        (&[Track::Fit], 12.0, "fit"),
        (
            &[Track::Length(LengthToken::LargeSpace)],
            lengths().length(LengthToken::LargeSpace),
            "a theme length",
        ),
        (&[Track::Ems(4.05)], 49.0, "48.6 to the nearest pixel"),
        (
            &[Track::Fill, Track::Fit],
            300.0 - 8.0 - 71.0,
            "all that is left",
        ),
        (
            &[Track::Fill, Track::Fill],
            12.0 + (300.0 - 8.0 - 83.0) / 2.0,
            "half of what is left",
        ),
    ];
    for (widths, width, case) in cases {
        assert_eq!(control_x(widths), Some(width + 8.0), "{case}");
    }
    for odd in [f32::NAN, f32::INFINITY, -1.0] {
        assert_eq!(control_x(&[Track::Ems(odd)]), Some(8.0), "{odd} ems");
    }
}

#[test]
fn a_set_width_wraps_texts_and_shows_controls_whole() {
    // "abcd abcd" is 54 wide and wraps in 30.
    let label = tracks("abcd abcd", vec![Track::Ems(2.5)], RowHeight::Fit);
    assert_eq!(label.first().map(|label| label.width), Some(30.0));
    assert_eq!(label.first().map(|label| label.height), Some(24.0));
    let narrow = tracks("ab", vec![Track::Fit, Track::Ems(2.0)], RowHeight::Fit);
    assert_eq!(narrow.get(1).map(|control| control.width), Some(71.0));
}

#[test]
fn a_narrow_grid_takes_spare_control_width_before_it_wraps_a_label() {
    // Set widths of 120 and 180 with a gap of 8 lack 8 in 300. The number field needs only 71.
    let slack = tracks(
        "ab",
        vec![Track::Ems(10.0), Track::Ems(15.0)],
        RowHeight::Fit,
    );
    assert_eq!(slack.get(1).map(|control| control.x), Some(128.0));
    // 240 and 180 lack 128: 109 comes from the controls and 19 from the label.
    let short = tracks(
        "ab",
        vec![Track::Ems(20.0), Track::Ems(15.0)],
        RowHeight::Fit,
    );
    assert_eq!(short.first().map(|label| label.width), Some(221.0));
    assert_eq!(
        short.get(1).map(|control| (control.x, control.width)),
        Some((229.0, 71.0))
    );
}

#[test]
fn a_grid_as_wide_as_it_asks_wraps_nothing() {
    // A row gives the grid exactly the width it asked for. Many sizes, since only some of the
    // sums round.
    for tenths in 100..200_u8 {
        let mut lengths = lengths();
        let size = f32::from(tenths) / 10.0;
        lengths.set_length(LengthToken::TextMd, size);
        lengths.set_length(LengthToken::MediumSpace, size * 0.3);
        let texts = ["ab cd ef gh ijk", "ab"].map(Widget::text);
        let tree = Widget::row(vec![Widget::grid(2, Vec::from(texts))]);
        let lines = with(&lengths, &State::default(), &tree, |laid| {
            let label = laid.children.first().and_then(|grid| grid.children.first());
            match label.map(|label| &label.part) {
                Some(Part::Lines { lines, .. }) => lines.len(),
                other => panic!("a label: {other:?}"),
            }
        });
        assert_eq!(lines, 1, "text of {size} pixels");
    }
}

#[test]
fn a_switch_keeps_its_column_only_where_the_width_is_set() {
    let switch = || {
        Widget::Checkbox(crate::Checkbox {
            key: Key(1),
            label: "".into(),
            checked: false,
            look: crate::CheckLook::Switch,
            on_toggle: None,
        })
    };
    // Texts of 54 characters are 324 wide, more than the 300 there are.
    let long = "abcdefgh ".repeat(6);
    let grid = |widths: Vec<Track>| {
        children(&Widget::Grid(Grid {
            columns: 2,
            widths,
            rows: RowHeight::Fit,
            gap: Gap::Medium,
            children: vec![Widget::text(long.clone()), switch()],
        }))
    };
    // The switch's column gives up the 92 it doesn't need, and the label the rest.
    let set = grid(vec![Track::Fit, Track::Ems(10.0)]);
    assert_eq!(set.get(1).map(|switch| switch.x), Some(300.0 - 28.0));
    // Without a width, a column of texts and a switch still narrows until its texts wrap.
    let mixed = children(&Widget::Grid(Grid {
        columns: 1,
        widths: Vec::new(),
        rows: RowHeight::Fit,
        gap: Gap::Medium,
        children: vec![Widget::text(long.clone()), switch()],
    }));
    assert_eq!(mixed.first().map(|text| text.width), Some(300.0));
}

#[test]
fn a_narrow_grid_moves_what_follows_a_control_column_in() {
    let rects = children(&Widget::Grid(Grid {
        columns: 3,
        widths: vec![Track::Ems(5.0), Track::Ems(17.0)],
        rows: RowHeight::Fit,
        gap: Gap::Medium,
        children: vec![
            Widget::text("ab"),
            number(1, ""),
            Widget::button(Key(2), "Go", Message::Pressed(2)),
        ],
    }));
    // 60, 204 and 28 with two gaps of 8 lack 8 in 300, so the controls get 196.
    let button = rects.get(2).map(|button| (button.x, button.width));
    assert_eq!(button, Some((60.0 + 8.0 + 196.0 + 8.0, 28.0)));
}

#[test]
fn a_grids_rows_are_as_tall_as_a_control_with_room() {
    let grid = |rows| {
        children(&Widget::Grid(Grid {
            columns: 1,
            widths: Vec::new(),
            rows,
            gap: Gap::Small,
            children: vec![
                Widget::swatch(Key(1), "", ColorToken::Up.into(), Message::Pressed(1)),
                Widget::text("a note"),
                number(2, ""),
            ],
        }))
        .iter()
        .map(|child| child.y)
        .collect::<Vec<f32>>()
    };
    // A swatch and a text are 12 tall and a number field 20, 4 apart.
    assert_eq!(grid(RowHeight::Fit), [0.0, 16.0, 32.0]);
    // A row with a control is 20 + 4 + 4 tall, with its widget centred. The note's row stays 12.
    assert_eq!(
        grid(RowHeight::Control(Gap::Small)),
        [8.0, 28.0 + 4.0, 48.0 + 4.0]
    );
}

#[test]
fn natural_widths_add_up_a_widgets_parts() {
    let ctx_width = |tree: &Widget<'static, Message>| {
        let measure = HalfEm::default();
        let lengths = lengths();
        let measures = Measures::default();
        wants(Ctx::new(&lengths, &measure, &measures), tree).width
    };
    let segmented = Widget::Segmented(choices(1, &["1m", "1h", "1D"]));
    assert_eq!(ctx_width(&segmented), 3.0 * (12.0 + 16.0), "segmented");
    assert_eq!(ctx_width(&number(1, "bars")), 71.0 + 22.0 + 8.0, "a unit");
    let limits = |max| {
        let mut field = number(1, "");
        if let Widget::NumberField(field) = &mut field {
            field.max = max;
        }
        ctx_width(&field) - 2.0 * 16.0
    };
    assert_eq!(limits(1e6), 7.0 * 6.0 + 8.0 + 4.0, "room for the limit");
    assert_eq!(limits(1e30), 8.0 * 12.0, "up to 8 text sizes");
    assert_eq!(limits(f64::INFINITY), 8.0 * 12.0, "no limit");
    let switch = Widget::Checkbox(crate::Checkbox {
        key: Key(1),
        label: "On".into(),
        checked: false,
        look: crate::CheckLook::Switch,
        on_toggle: None,
    });
    assert_eq!(
        ctx_width(&switch),
        24.0 + 4.0 + 12.0,
        "a switch is two boxes wide"
    );
    let square = Widget::Swatch(crate::Swatch {
        key: Key(1),
        paint: ColorToken::Series2.into(),
        label: "Series 2".into(),
        on_press: None,
    });
    assert_eq!(ctx_width(&square), 12.0 + 4.0 + 48.0, "swatch");
    let row = Widget::row(vec![Widget::text("ab"), Widget::text("cd")]);
    assert_eq!(ctx_width(&row), 12.0 + 8.0 + 12.0, "a row");
    let column = Widget::column(vec![Widget::text("ab"), Widget::text("abcd")]);
    assert_eq!(ctx_width(&column), 24.0, "a column");
    let scroll = Widget::Scroll(Scroll {
        key: Key(1),
        height: 10.0,
        child: Box::new(Widget::text("abc")),
    });
    assert_eq!(ctx_width(&scroll), 18.0, "a scroll area");
    assert_eq!(ctx_width(&Widget::<Message>::Fill), 0.0, "a fill");
}

/// `content`'s lines at `chars` characters of 6 pixels.
fn lines(content: &str, chars: f32) -> Vec<(String, f32)> {
    let measure = HalfEm::default();
    let lengths = lengths();
    let measures = Measures::default();
    let metrics = Ctx::new(&lengths, &measure, &measures).measure(content, TextStyle::Body);
    wrap(content, &metrics, 6.0 * chars)
}

fn line(content: &str) -> (String, f32) {
    (
        content.into(),
        6.0 * crate::layout::float(content.chars().count()),
    )
}

#[test]
fn text_wraps_at_spaces_to_its_width() {
    let cases = [
        (
            "buy ten btc now",
            7.0,
            vec![line("buy ten"), line("btc now")],
            "two lines",
        ),
        (
            "buy ten btc now",
            6.9,
            vec![line("buy"), line("ten"), line("btc"), line("now")],
            "one word each",
        ),
        (
            "buy ten btc now",
            100.0,
            vec![line("buy ten btc now")],
            "one line",
        ),
        (
            "abcdefghij  x",
            3.0,
            vec![line("abc"), line("def"), line("ghi"), line("j"), line("x")],
            "a long word breaks inside",
        ),
        (
            "ab abcdef",
            4.0,
            vec![line("ab"), line("abcd"), line("ef")],
            "a long word after a short one starts a line",
        ),
        (
            "abc",
            0.5,
            vec![line("a"), line("b"), line("c")],
            "a character a line at least",
        ),
        (
            "é é é",
            3.0,
            vec![line("é é"), line("é")],
            "characters, not bytes",
        ),
        (
            "  lead  trail  ",
            20.0,
            vec![line("lead  trail")],
            "spaces at the ends",
        ),
        ("", 5.0, vec![line("")], "empty"),
        ("   ", 5.0, vec![line("")], "only spaces"),
    ];
    for (content, chars, expected, case) in cases {
        assert_eq!(lines(content, chars), expected, "{case}");
    }
}

#[test]
fn right_to_left_text_wraps_to_its_width() {
    for (content, chars, expected) in [
        ("איב גד", 4.0, vec![line("איב"), line("גד")]),
        ("איב גד", 6.0, vec![line("איב גד")]),
        // A long word whose Latin letters run from right to left with its first.
        ("אWWWWW", 3.0, vec![line("אWW"), line("WWW")]),
    ] {
        assert_eq!(lines(content, chars), expected, "{content} in {chars}");
    }
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test bounds the time wrapping takes; the layout itself reads no clock"
)]
fn a_long_label_wraps_in_time_in_proportion_to_its_length() {
    extern crate std;
    // 64k characters, as one word, as words of one character and as words of seven. Wrapping
    // that read the boundaries again for each word or piece took minutes on these in a debug
    // build; a single pass takes milliseconds, so the limit is generous for a loaded machine.
    let long = 1 << 16;
    let contents = [
        "a".repeat(long),
        "a ".repeat(long / 2),
        "abcdefg ".repeat(long / 8),
    ];
    let started = std::time::Instant::now();
    for content in &contents {
        let wrapped = lines(content, 40.0);
        let shown: usize = wrapped.iter().map(|(line, _)| line.len()).sum();
        let words: usize = content.split_whitespace().map(str::len).sum();
        assert!(shown >= words, "every character is on a line");
        assert!(
            wrapped.iter().all(|&(_, width)| width <= 6.0 * 40.0),
            "every line fits"
        );
    }
    let took = started.elapsed();
    assert!(
        took < core::time::Duration::from_secs(3),
        "wrapping 3 labels of {long} characters took {took:?}"
    );
}

#[test]
fn wrapped_text_is_as_tall_as_its_lines_and_a_heading_rule() {
    let height = |lengths: &Lengths, style: TextStyle| {
        let tree = Widget::styled("one two three", style);
        with(lengths, &State::default(), &tree, |laid| laid.rect.height)
    };
    assert_eq!(height(&lengths(), TextStyle::Body), 12.0, "one line");
    assert_eq!(height(&lengths(), TextStyle::Heading), 14.0, "no rule");
    let mut ruled = lengths();
    ruled.set_length(LengthToken::HeadingRuleWidth, 2.0);
    assert_eq!(
        height(&ruled, TextStyle::Heading),
        14.0 + 4.0 + 2.0,
        "a rule"
    );
    assert_eq!(
        height(&ruled, TextStyle::Muted),
        12.0,
        "only under headings"
    );
    let tall = with(
        &lengths(),
        &State::default(),
        &Widget::text("word ".repeat(30)),
        |laid| laid.rect.height,
    );
    // 30 words of 4 letters and a space fill 300 pixels 10 words to a line.
    assert_eq!(tall, 3.0 * 12.0, "three lines");
}

#[test]
fn a_list_measures_only_the_rows_it_shows() {
    let rows: Vec<String> = (0..10_000).map(|i| alloc::format!("row {i}")).collect();
    let tree = Widget::List(crate::List {
        key: Key(1),
        rows: &rows,
        selected: None,
        shown: 5,
        label: "Symbols".into(),
        on_select: Some(Handler::new(Message::Selected)),
    });
    let panel = crate::testing::fixed(|| Widget::text(""));
    let mut ui = crate::Ui::new();
    let frame = ui.view(&tree, panel.area, &panel.lengths, &panel.measure);
    // The empty run for the line's height, and the six rows that show in part or whole.
    assert_eq!(panel.measure.runs.get(), 7, "the rows shown");
    let again = ui.view(&tree, panel.area, &panel.lengths, &panel.measure);
    assert_eq!(frame, again, "the same tree draws the same");
    assert_eq!(panel.measure.runs.get(), 7, "measured once");
    let height = with(&lengths(), &State::default(), &tree, |laid| {
        laid.rect.height
    });
    assert_eq!(height, 5.0 * 20.0, "five rows");
}

#[test]
fn a_scroll_area_moves_its_content_up_by_its_offset_within_limits() {
    let tree = Widget::Scroll(Scroll {
        key: Key(9),
        height: 40.0,
        child: Box::new(Widget::column(
            (1..=5)
                .map(|n| Widget::button(Key(n), "b", Message::Pressed(1)))
                .collect(),
        )),
    });
    // Five buttons of 20 with gaps of 8 are 132 tall, so it scrolls at most 92.
    let cases = [(0.0, 0.0), (50.0, 50.0), (1000.0, 92.0), (-5.0, 0.0)];
    for (asked, offset) in cases {
        let mut state = State::default();
        state.set_scroll(Key(9), asked);
        let (part, first) = with(&lengths(), &state, &tree, |laid| {
            let part = if let Part::Scroll { offset, content } = laid.part {
                Some((offset, content))
            } else {
                None
            };
            let first = laid
                .children
                .first()
                .and_then(|column| column.children.first());
            (part, first.map(|button| button.rect.y))
        });
        assert_eq!(part, Some((offset, 132.0)), "asked for {asked}");
        assert_eq!(first, Some(-offset), "the first button, asked for {asked}");
    }
}

#[test]
fn layout_reads_the_measurer_for_heights() {
    let measure = HalfEm::default();
    let lengths = lengths();
    let measures = Measures::default();
    let ctx = Ctx::new(&lengths, &measure, &measures);
    assert_eq!(ctx.line_height(), 12.0, "a line");
    assert_eq!(ctx.control_height(), 20.0, "a control");
    assert_eq!(Metrics::default().height(), 0.0, "nothing measured");
}
