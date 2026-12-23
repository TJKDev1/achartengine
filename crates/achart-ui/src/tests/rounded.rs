//! Controls with corners rounded by `radius.small`. The other tests run with a radius of 0, so
//! they check that a square theme draws plain rectangles.

use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::Input;
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Paint, Point, Rect};

use crate::testing::{Message, Panel, fixed, moved, press};
use crate::widget::{
    Button, ButtonIcon, ButtonKind, CheckLook, Checkbox, Choices, Handler, List, Menu, MenuItem,
    MenuTrigger, NumberField, Swatch,
};
use crate::{Key, Widget};

/// Builds the tree of a panel without state.
type Build = fn() -> Widget<'static, Message>;

/// A shape's colour and the points of its outline.
type Shape = (Paint, Vec<Point>);

/// What each command of `commands` fills or outlines, in order, leaving out text and clips, and
/// the points where an outline runs past a square corner.
fn shapes(commands: &[Command]) -> Vec<Shape> {
    let corners = |rect: &Rect| {
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        vec![
            Point::new(rect.x, rect.y),
            Point::new(right, rect.y),
            Point::new(right, bottom),
            Point::new(rect.x, bottom),
        ]
    };
    commands
        .iter()
        .filter_map(|command| match command {
            Command::FillRects { color, rects } => {
                Some((*color, rects.iter().flat_map(corners).collect()))
            }
            Command::StrokeRects { stroke, rects } => {
                Some((stroke.color, rects.iter().flat_map(corners).collect()))
            }
            Command::FillTriangles { color, triangles } => {
                let rim = triangles.iter().map(|[_, a, _]| *a);
                Some((*color, rim.collect()))
            }
            Command::Polyline { stroke, points } => Some((stroke.color, without_overshoot(points))),
            Command::Segments { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

/// `points` without those the line turns straight back from.
fn without_overshoot(points: &[Point]) -> Vec<Point> {
    let turns_back = |i: usize| {
        let (Some(before), Some(at), Some(after)) = (
            i.checked_sub(1).and_then(|before| points.get(before)),
            points.get(i),
            points.get(i + 1),
        ) else {
            return false;
        };
        let along = (at.x - before.x) * (after.x - at.x) + (at.y - before.y) * (after.y - at.y);
        let across = (at.x - before.x) * (after.y - at.y) - (at.y - before.y) * (after.x - at.x);
        along < 0.0 && across.abs() < 1e-3
    };
    (0..points.len())
        .filter(|&i| !turns_back(i))
        .filter_map(|i| points.get(i).copied())
        .collect()
}

/// The rectangle `points` reach.
fn bounds(points: &[Point]) -> Rect {
    let low = |of: fn(&Point) -> f32| points.iter().map(of).fold(f32::INFINITY, f32::min);
    let high = |of: fn(&Point) -> f32| points.iter().map(of).fold(f32::NEG_INFINITY, f32::max);
    let (x, y) = (low(|p| p.x), low(|p| p.y));
    Rect {
        x,
        y,
        width: high(|p| p.x) - x,
        height: high(|p| p.y) - y,
    }
}

/// Which corners of its bounds a shape reaches: top left, top right, bottom right, bottom left.
/// A rounded corner isn't one of its points.
fn square_corners(points: &[Point]) -> [bool; 4] {
    let Rect {
        x,
        y,
        width,
        height,
    } = bounds(points);
    [
        (x, y),
        (x + width, y),
        (x + width, y + height),
        (x, y + height),
    ]
    .map(|(x, y)| {
        points
            .iter()
            .any(|p| (p.x - x).abs() < 1e-3 && (p.y - y).abs() < 1e-3)
    })
}

/// The shapes drawn in `color` by a panel of `build` whose `radius.small` is `radius`, after
/// `events`.
fn drawn_in(build: Build, radius: f32, events: &[Input], color: ColorToken) -> Vec<Vec<Point>> {
    let mut panel = rounded(build, radius);
    panel.inputs(events);
    shapes(&panel.view().commands)
        .into_iter()
        .filter(|(paint, _)| *paint == Paint::Token(color))
        .map(|(_, points)| points)
        .collect()
}

fn rounded(build: Build, radius: f32) -> Panel<()> {
    let mut panel = fixed(build);
    panel.lengths.set_length(LengthToken::SmallRadius, radius);
    panel
}

fn button(key: u64, kind: ButtonKind, enabled: bool) -> Widget<'static, Message> {
    Widget::Button(Button {
        key: Key(key),
        label: "Go".into(),
        icon: ButtonIcon::None,
        kind,
        on_press: enabled.then_some(Message::Pressed(1)),
    })
}

fn checkbox(key: u64, look: CheckLook, checked: bool) -> Widget<'static, Message> {
    Widget::Checkbox(Checkbox {
        key: Key(key),
        label: "On".into(),
        checked,
        look,
        on_toggle: Some(Handler::new(Message::Toggled)),
    })
}

fn segmented(options: &'static [&'static str], selected: usize) -> Widget<'static, Message> {
    Widget::Segmented(choices(20, options, selected))
}

fn choices(
    key: u64,
    options: &'static [&'static str],
    selected: usize,
) -> Choices<'static, Message> {
    Choices {
        key: Key(key),
        options: options.iter().map(|&option| option.into()).collect(),
        selected,
        label: "Choice".into(),
        on_select: Some(Handler::new(Message::Chose)),
    }
}

fn number_field() -> Widget<'static, Message> {
    Widget::NumberField(NumberField {
        key: Key(30),
        value: 2.5,
        min: 0.0,
        max: 10.0,
        step: 0.5,
        unit: "".into(),
        label: "N".into(),
        on_change: Some(Handler::new(Message::Number)),
    })
}

/// Each kind of control that is one shape or a mark of one shape, in a column.
fn whole_controls() -> Widget<'static, Message> {
    let kinds = [
        ButtonKind::Primary,
        ButtonKind::Secondary,
        ButtonKind::Destructive,
        ButtonKind::On,
        #[cfg(feature = "decorations")]
        ButtonKind::Danger,
    ];
    let mut controls: Vec<Widget<'static, Message>> = kinds
        .into_iter()
        .zip(1..)
        .map(|(kind, key)| button(key, kind, true))
        .collect();
    controls.extend([
        button(10, ButtonKind::Primary, false),
        checkbox(11, CheckLook::Box, false),
        checkbox(12, CheckLook::Box, true),
        checkbox(13, CheckLook::Switch, false),
        checkbox(14, CheckLook::Switch, true),
        Widget::Swatch(Swatch {
            key: Key(15),
            paint: ColorToken::Series2.into(),
            label: "S".into(),
            on_press: Some(Message::Pressed(1)),
        }),
        Widget::Dropdown(choices(16, &["a", "b"], 0)),
        Widget::text_field(Key(17), "Name", "ab", Message::Typed),
        Widget::Menu(Menu {
            key: Key(18),
            label: "More".into(),
            trigger: MenuTrigger::Button {
                label: "More".into(),
                kind: ButtonKind::Secondary,
            },
            items: vec![MenuItem::Separator],
        }),
    ]);
    #[cfg(feature = "row-parts")]
    controls.push(Widget::KeyHint(crate::KeyHint {
        keys: vec!["K".into()],
        label: "Keep".into(),
    }));
    Widget::column(controls)
}

#[test]
fn a_radius_rounds_every_control_without_moving_it_or_adding_a_command() {
    let mut square = rounded(whole_controls, 0.0);
    let mut round = rounded(whole_controls, 2.0);
    square.area.height = 1000.0;
    round.area.height = 1000.0;
    let (square, round) = (square.view().commands, round.view().commands);
    assert_eq!(square.len(), round.len(), "one command for each");
    let (square, round) = (shapes(&square), shapes(&round));
    let mut rounded_shapes = 0;
    for ((color, before), (same_color, after)) in square.iter().zip(&round) {
        assert_eq!(color, same_color, "in the same order");
        if before == after {
            // A tick or a chevron, which has no corners to round.
            assert!(before.len() == 3, "{color:?} keeps its corners: {before:?}");
            continue;
        }
        rounded_shapes += 1;
        assert_eq!(
            square_corners(after),
            [false; 4],
            "every corner of {color:?} is rounded: {after:?}"
        );
        let (before, after) = (bounds(before), bounds(after));
        // An outline's points lie in the middle of its line, half a pixel in.
        let inside = after.x - before.x;
        assert!(
            (0.0..=0.5).contains(&inside),
            "{color:?} is inset by {inside}"
        );
        assert!(
            (after.y - before.y - inside).abs() < 1e-3,
            "{color:?} is inset equally from the top and left"
        );
        assert!(
            (before.width - after.width - 2.0 * inside).abs() < 1e-3
                && (before.height - after.height - 2.0 * inside).abs() < 1e-3,
            "{color:?} covers {before:?}: {after:?}"
        );
    }
    assert!(rounded_shapes >= 16, "every control: {rounded_shapes}");
}

#[test]
fn a_segmented_control_rounds_only_its_outer_corners() {
    let assert_selected_corners = |build, wanted: [bool; 4], case: &str| {
        let fills = drawn_in(build, 2.0, &[], ColorToken::SelectedOption);
        let edges = drawn_in(build, 2.0, &[], ColorToken::SelectedOptionEdge);
        for shape in [&fills, &edges] {
            let [points] = shape.as_slice() else {
                panic!("{case}: one shape for the chosen option: {shape:?}");
            };
            assert_eq!(square_corners(points), wanted, "{case}: {points:?}");
        }
        let track = drawn_in(build, 2.0, &[], ColorToken::Track);
        assert_eq!(square_corners(&track[0]), [false; 4], "{case}: the track");
    };
    assert_selected_corners(
        || segmented(&["a", "b", "c"], 0),
        [false, true, true, false],
        "the first option",
    );
    assert_selected_corners(
        || segmented(&["a", "b", "c"], 1),
        [true; 4],
        "an option between two others",
    );
    assert_selected_corners(
        || segmented(&["a", "b", "c"], 2),
        [true, false, false, true],
        "the last option",
    );
    assert_selected_corners(|| segmented(&["a"], 0), [false; 4], "the only option");
    let hover = drawn_in(
        || segmented(&["a", "b", "c"], 0),
        2.0,
        &[moved(60.0, 10.0)],
        ColorToken::Hover,
    );
    assert_eq!(
        square_corners(&hover[0]),
        [true, false, false, true],
        "the pointer over the last option"
    );
}

#[test]
fn a_number_field_and_its_ring_are_one_round_shape() {
    let edges: Vec<[bool; 4]> = drawn_in(number_field, 2.0, &[], ColorToken::Border)
        .iter()
        .map(|points| square_corners(points))
        .collect();
    assert_eq!(edges, [[false; 4]], "one outline");
    for (x, corners, button) in [
        (2.0, [false, true, true, false], "minus"),
        (69.0, [true, false, false, true], "plus"),
    ] {
        let fills = drawn_in(number_field, 2.0, &[moved(x, 10.0)], ColorToken::Hover);
        let fills: Vec<[bool; 4]> = fills.iter().map(|fill| square_corners(fill)).collect();
        assert_eq!(fills, [[false; 4], corners], "the field, then {button}");
    }
    let mut panel = rounded(number_field, 2.0);
    panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
    panel.input(&press(6.0, 10.0));
    let ring: Vec<Shape> = shapes(&panel.view().commands)
        .into_iter()
        .filter(|(paint, _)| *paint == Paint::Token(ColorToken::Focus))
        .collect();
    assert_eq!(
        square_corners(&ring[0].1),
        [false; 4],
        "the ring round the field"
    );
}

#[test]
fn a_focus_ring_keeps_its_distance_round_the_corners() {
    let mut panel = rounded(|| button(1, ButtonKind::Secondary, true), 4.0);
    panel.lengths.set_length(LengthToken::FocusWidth, 3.0);
    panel.input(&press(10.0, 10.0));
    let shapes = shapes(&panel.view().commands);
    let of = |color: ColorToken| {
        shapes
            .iter()
            .find(|(paint, _)| *paint == Paint::Token(color))
            .map(|(_, points)| points.clone())
            .unwrap_or_default()
    };
    let (edge, ring) = (of(ColorToken::Border), of(ColorToken::Focus));
    assert_eq!(edge.len(), 22, "a closed line: {edge:?}");
    assert_eq!(edge.first(), edge.last(), "closed");
    assert_eq!(
        edge[0],
        // The panel leaves 3 pixels round the button for the ring.
        Point::new(3.5, 13.0),
        "it starts halfway down the left edge, where the join shows no notch"
    );
    assert_eq!(ring.len(), edge.len(), "as many points in the ring");
    // The edge's line is 1 wide inside the button and the ring's 3 wide outside it, so their
    // middles are 2 apart, along the corners too.
    for (inner, outer) in edge.iter().zip(&ring) {
        let (dx, dy) = (inner.x - outer.x, inner.y - outer.y);
        assert!(
            (dx * dx + dy * dy - 4.0).abs() < 1e-2,
            "{inner:?} to {outer:?}"
        );
    }
}

#[test]
fn a_radius_larger_than_a_control_stops_at_half_its_height() {
    let fills = drawn_in(
        || button(1, ButtonKind::Primary, true),
        100.0,
        &[],
        ColorToken::Accent,
    );
    let shape = bounds(&fills[0]);
    let middle = shape.y + shape.height / 2.0;
    let leftmost: Vec<&Point> = fills[0]
        .iter()
        .filter(|p| (p.x - shape.x).abs() < 1e-3)
        .collect();
    assert!(
        leftmost.iter().all(|p| (p.y - middle).abs() < 1e-3) && !leftmost.is_empty(),
        "the ends are half circles: {leftmost:?}"
    );
    let edges = drawn_in(
        || button(1, ButtonKind::Secondary, true),
        100.0,
        &[],
        ColorToken::Border,
    );
    let edge = bounds(&edges[0]);
    assert!(
        (edge.x - shape.x - 0.5).abs() < 1e-3,
        "the edge covers the same shape"
    );
    assert!(
        (edge.height - shape.height + 1.0).abs() < 1e-3,
        "the edge is as tall as the fill"
    );
}

#[test]
fn a_radius_no_larger_than_half_the_line_leaves_the_outline_square() {
    let edge = |radius| {
        drawn_in(
            || button(1, ButtonKind::Secondary, true),
            radius,
            &[],
            ColorToken::Border,
        )
    };
    assert_eq!(square_corners(&edge(0.5)[0]), [true; 4], "half of 1 pixel");
    assert_eq!(
        edge(0.5)[0].len(),
        6,
        "a point for each corner, and the join"
    );
    assert_eq!(square_corners(&edge(0.6)[0]), [false; 4], "just over it");
}

#[test]
fn rounded_parts_lie_on_whole_pixels_and_meet() {
    let mut panel = rounded(|| segmented(&["a", "b", "c"], 1), 2.0);
    // Characters 6.5 wide, so an option is 22.5 wide.
    panel.lengths.set_length(LengthToken::TextMd, 13.0);
    panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
    panel.input(&moved(5.0, 10.0));
    let of = |panel: &mut Panel<()>, color: ColorToken| -> Rect {
        let shapes = shapes(&panel.view().commands);
        let found = shapes
            .iter()
            .find(|(paint, _)| *paint == Paint::Token(color));
        bounds(&found.expect("a shape in the colour").1)
    };
    let hover = of(&mut panel, ColorToken::Hover);
    let chosen = of(&mut panel, ColorToken::SelectedOption);
    let track = of(&mut panel, ColorToken::Track);
    for (value, edge) in [
        (hover.x, "the first option's left"),
        (chosen.x, "the chosen option's left"),
        (chosen.x + chosen.width, "its right"),
        (track.x + track.width, "the track's right"),
    ] {
        assert!((value % 1.0).abs() < 1e-3, "{edge} is {value}");
    }
    assert!(
        (hover.x + hover.width - chosen.x).abs() < 1e-3,
        "the options meet: {hover:?} {chosen:?}"
    );
    panel.input(&press(30.0, 10.0));
    let ring = of(&mut panel, ColorToken::Focus);
    // The ring's line is 2 wide, so its middle is 1 outside the track.
    assert!(
        (track.x + track.width + 1.0 - ring.x - ring.width).abs() < 1e-3,
        "the ring lies just outside the track"
    );
}

#[test]
fn the_pointer_over_a_control_fills_its_rounded_shape() {
    let cases: [(&str, Build); 6] = [
        ("a button", || button(1, ButtonKind::Secondary, true)),
        ("a quiet button", || button(1, ButtonKind::Quiet, true)),
        ("a checkbox", || checkbox(1, CheckLook::Switch, false)),
        ("a dropdown", || Widget::Dropdown(choices(1, &["a"], 0))),
        ("a text field", || {
            Widget::text_field(Key(1), "Name", "ab", Message::Typed)
        }),
        ("a swatch", || {
            Widget::Swatch(Swatch {
                key: Key(1),
                paint: ColorToken::Series2.into(),
                label: "S".into(),
                on_press: Some(Message::Pressed(1)),
            })
        }),
    ];
    for (case, build) in cases {
        let hover = drawn_in(build, 2.0, &[moved(5.0, 5.0)], ColorToken::Hover);
        let [fill] = hover.as_slice() else {
            panic!("{case}: one hover fill: {hover:?}");
        };
        assert_eq!(square_corners(fill), [false; 4], "{case}");
    }
}

#[test]
fn an_outline_runs_past_a_square_corner_so_that_no_notch_shows() {
    let mut panel = rounded(|| segmented(&["a", "b", "c"], 1), 2.0);
    let commands = panel.view().commands;
    let edge = commands.iter().find_map(|command| match command {
        Command::Polyline { points, .. } => Some(points.as_slice()),
        Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::StrokeRects { .. }
        | Command::Segments { .. }
        | Command::Text { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    });
    // The chosen option is 22 by 20 from x 22. Its line's middle is half a pixel inside, and
    // each run into a corner goes half a pixel past it, then turns.
    let expected = [
        (22.5, 10.0),
        (22.5, 0.0),
        (22.5, 0.5),
        (44.0, 0.5),
        (43.5, 0.5),
        (43.5, 20.0),
        (43.5, 19.5),
        (22.0, 19.5),
        (22.5, 19.5),
        (22.5, 10.0),
    ]
    .map(|(x, y)| Point::new(x, y));
    assert_eq!(edge, Some(&expected[..]));
}

#[test]
fn a_part_takes_the_radius_of_the_whole_control() {
    // The options are 30 wide and 36 tall, so half the height is more than half a part's width.
    let mut panel = rounded(|| segmented(&["a", "b"], 0), 100.0);
    panel.lengths.set_length(LengthToken::SmallSpace, 12.0);
    let shapes = shapes(&panel.view().commands);
    let left_edge = |color: ColorToken| -> Vec<Point> {
        let found = shapes
            .iter()
            .find(|(paint, _)| *paint == Paint::Token(color));
        let mut left: Vec<Point> = found
            .map(|(_, points)| points.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.x < 15.0)
            .collect();
        left.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        left
    };
    let track = left_edge(ColorToken::Track);
    assert!(track.len() > 4, "an arc: {track:?}");
    assert_eq!(left_edge(ColorToken::SelectedOption), track);
}

#[test]
fn a_checkbox_stays_square_wherever_it_lies() {
    let row = || Widget::row(vec![Widget::text("a"), checkbox(1, CheckLook::Box, true)]);
    let mut panel = rounded(row, 2.0);
    // The text before it is 7.2 wide, so the box starts at 15.2. It is 14.4 on each side, which
    // is 14 whole pixels, though its edges alone would round to 15 and 30.
    panel.lengths.set_length(LengthToken::TextMd, 14.4);
    let shapes = shapes(&panel.view().commands);
    let mark = bounds(&shapes[0].1);
    assert!((mark.x - 15.0).abs() < 1e-3, "{mark:?}");
    assert!((mark.width - 14.0).abs() < 1e-3, "{mark:?}");
    assert!((mark.height - 14.0).abs() < 1e-3, "{mark:?}");
}

#[test]
fn a_control_keeps_its_height_while_it_scrolls() {
    let scrolled = || {
        Widget::Scroll(crate::Scroll {
            key: Key(2),
            height: 30.0,
            child: alloc::boxed::Box::new(Widget::column(vec![
                button(1, ButtonKind::Primary, true),
                Widget::text("more"),
                Widget::text("text"),
                Widget::text("below"),
            ])),
        })
    };
    let mut panel = rounded(scrolled, 2.0);
    // A button 20.4 tall: its edges alone would round to 20 or 21 pixels apart.
    panel.lengths.set_length(LengthToken::TextMd, 12.4);
    let mut tops = Vec::new();
    for _ in 0..8 {
        let commands = panel.view().commands;
        let [Command::Clip { commands, .. }, ..] = commands.as_slice() else {
            panic!("the scroll area's clip: {commands:?}");
        };
        let button = bounds(&shapes(commands)[0].1);
        assert!((button.height - 20.0).abs() < 1e-3, "{button:?}");
        tops.push(button.y);
        panel.input(&crate::testing::wheel(5.0, 5.0, -0.13));
    }
    tops.dedup();
    assert!(tops.len() > 3, "it scrolled: {tops:?}");
}

#[test]
fn a_control_with_no_room_draws_no_stray_line() {
    let mut panel = rounded(number_field, 2.0);
    // The two buttons take all the width there is, so the text box has none.
    panel.area.width = 10.0;
    let commands = panel.view().commands;
    let edges = commands
        .iter()
        .filter(|command| {
            matches!(command, Command::Polyline { stroke, .. }
                if stroke.color == Paint::Token(ColorToken::Border))
        })
        .count();
    assert_eq!(edges, 1, "the outline alone: {commands:?}");
    // Each button takes half of it.
    let steps = |panel: &mut Panel<()>, x| panel.inputs(&[press(x, 10.0)]);
    assert_eq!(steps(&mut panel, 4.0), [Message::Number(2.0)]);
    assert_eq!(steps(&mut panel, 6.0), [Message::Number(3.0)]);
}

#[test]
fn a_lists_focus_ring_stays_where_its_rows_are() {
    let list = || {
        Widget::column(vec![
            Widget::text("A"),
            Widget::List(List {
                key: Key(1),
                rows: crate::testing::rows("r", 2),
                selected: None,
                shown: 2,
                label: "Rows".into(),
                on_select: Some(Handler::new(Message::Selected)),
            }),
        ])
    };
    let ring = |radius: f32| {
        let mut panel = rounded(list, radius);
        panel.lengths.set_length(LengthToken::TextMd, 12.5);
        panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
        panel.input(&crate::testing::key(achart_draw::input::NamedKey::Tab));
        let commands = panel.view().commands;
        commands
            .into_iter()
            .find(|c| matches!(c, Command::StrokeRects { stroke, .. } if stroke.color == Paint::Token(ColorToken::Focus)))
    };
    assert!(ring(0.0).is_some(), "the list has focus");
    assert_eq!(ring(2.0), ring(0.0), "the theme's radius doesn't move it");
}
