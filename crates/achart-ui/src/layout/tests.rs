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
use achart_draw::theme::{LengthToken, Lengths};

use super::{Ctx, Laid, Part, lay_out, wants, wrap};
use crate::measures::Measures;
use crate::state::State;
use crate::testing::lengths;
use crate::testing::{HalfEm, Message};
use crate::widget::{Choices, Grid, Handler, NumberField, Scroll, Stack, Widget};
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
        gap: Gap::Medium,
        children: vec![
            Widget::text("Period"),
            number(1, ""),
            Widget::text("Source"),
            Widget::Dropdown(choices(2, &["close", "open"])),
            Widget::text("Odd"),
        ],
    });
    // The labels are 36 wide. The number field asks for 5 text sizes and two square buttons,
    // 60 + 40, and the last column stretches to 256, though the field keeps its width.
    assert_eq!(
        children(&tree),
        [
            rect(0.0, 4.0, 36.0, 12.0),
            rect(44.0, 0.0, 100.0, 20.0),
            rect(0.0, 32.0, 36.0, 12.0),
            // The widest option, "close", and 8 + 8 + 4 + 8 for the padding and the arrow.
            rect(44.0, 28.0, 58.0, 20.0),
            rect(0.0, 56.0, 36.0, 12.0),
        ]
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
    assert_eq!(ctx_width(&number(1, "bars")), 100.0 + 4.0 + 24.0, "a unit");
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
        paint: achart_draw::theme::ColorToken::Series2.into(),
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
