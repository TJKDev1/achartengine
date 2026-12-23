//! The icon set: each icon draws inside its square, and no two are alike.

use alloc::vec::Vec;

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Length, Paint};

use crate::Icon;

/// Every icon.
const ICONS: [Icon; 31] = Icon::ALL;

/// Each icon's drawing in a 16-pixel square at (10, 20).
fn icon_drawings() -> Vec<Vec<Command>> {
    let square = achart_draw::Rect {
        x: 10.0,
        y: 20.0,
        width: 16.0,
        height: 16.0,
    };
    ICONS
        .iter()
        .map(|icon| icon.commands(square, ColorToken::TextMuted))
        .collect()
}

#[test]
fn every_icon_draws_thin_lines_inside_its_square_in_its_colour() {
    for (icon, commands) in ICONS.iter().zip(icon_drawings()) {
        assert!(!commands.is_empty(), "{icon:?} draws");
        for command in &commands {
            let Command::Polyline { stroke, points } = command else {
                panic!("{icon:?} draws lines: {command:?}");
            };
            assert_eq!(stroke.color, Paint::Token(ColorToken::TextMuted));
            assert_eq!(stroke.width, Length::Token(LengthToken::IconLineWidth));
            assert!(points.len() >= 2, "{icon:?} has a line, not a point");
            // The square of `icon_drawings`, from (10, 20) to (26, 36).
            let inside = points
                .iter()
                .all(|p| (10.0..=26.0).contains(&p.x) && (20.0..=36.0).contains(&p.y));
            assert!(inside, "{icon:?} stays in its square: {points:?}");
        }
    }
}

#[test]
fn no_two_icons_look_alike() {
    let drawings = icon_drawings();
    for drawing in &drawings {
        let twins = drawings.iter().filter(|other| *other == drawing).count();
        assert_eq!(twins, 1, "one icon's drawing is another's: {drawing:?}");
    }
}

#[test]
fn every_icon_has_its_own_name_and_equals_only_itself() {
    for icon in ICONS {
        let named = ICONS
            .iter()
            .filter(|other| other.name() == icon.name())
            .count();
        assert_eq!(named, 1, "{icon:?}'s name is unique");
        let equal = ICONS.iter().filter(|other| **other == icon).count();
        assert_eq!(equal, 1, "{icon:?} equals only itself");
        assert_eq!(
            Icon::from_name(icon.name()),
            Some(icon),
            "{icon:?} is found by its name"
        );
    }
    assert_eq!(alloc::format!("{:?}", Icon::SEARCH), "Icon(search)");
}

/// The points of each line of `icon` on the 16-unit grid it is drawn on.
fn lines_on_grid(icon: Icon) -> Vec<Vec<(f32, f32)>> {
    let grid = achart_draw::Rect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 16.0,
    };
    icon.commands(grid, ColorToken::Text)
        .iter()
        .filter_map(|command| match command {
            Command::Polyline { points, .. } => Some(points.iter().map(|p| (p.x, p.y)).collect()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::StrokeRects { .. }
            | Command::Segments { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn level_and_upright_lines_run_along_the_middles_of_pixels() {
    let lines = ICONS.into_iter().flat_map(|icon| {
        lines_on_grid(icon)
            .into_iter()
            .map(move |line| (icon, line))
    });
    let mut checked = 0;
    for (icon, line) in lines {
        let steps = line.iter().zip(line.iter().skip(1));
        // Where each upright piece lies across, and each level piece down.
        let places = steps
            .flat_map(|(from, to)| [(from.0, to.0), (from.1, to.1)])
            .filter(|(from, to)| close(*from, *to));
        for (place, _) in places {
            assert!(close(place % 1.0, 0.5), "{icon:?} at {place}: {line:?}");
            checked += 1;
        }
    }
    assert!(checked > 50, "most icons have such lines: {checked}");
}

#[test]
fn icons_that_look_the_same_from_both_sides_match_to_the_pixel() {
    let even = [
        Icon::PANE,
        Icon::LAYERS,
        Icon::SHIELD,
        Icon::WARNING,
        Icon::PLUS,
        Icon::CLOSE,
        Icon::SUN,
        Icon::CHEVRON_DOWN,
        Icon::MORE,
        Icon::EYE,
        Icon::STAR,
        Icon::PIN,
        Icon::HORIZONTAL_LINE,
        Icon::FIBONACCI,
        Icon::RECTANGLE,
        Icon::TEXT,
        Icon::RULER,
        Icon::MAGNET,
    ];
    for icon in even {
        let points: Vec<_> = lines_on_grid(icon).into_iter().flatten().collect();
        for (x, y) in &points {
            // The middle is 7.5, so a point and its mirror image add up to 15.
            assert!(
                points
                    .iter()
                    .any(|(other_x, other_y)| close(x + other_x, 15.0) && close(*y, *other_y)),
                "{icon:?} has no point across from ({x}, {y})"
            );
        }
    }
}

#[test]
fn an_icon_between_pixels_moves_onto_whole_ones() {
    let drawn_in = |x, y, side| {
        Icon::SETTING.commands(
            achart_draw::Rect {
                x,
                y,
                width: side,
                height: side,
            },
            ColorToken::Text,
        )
    };
    assert_eq!(drawn_in(10.4, 19.7, 16.0), drawn_in(10.0, 20.0, 16.0));
    // A side of 15.6 rounds to 16 about the same middle, so the corner moves back by 0.2 before it
    // rounds: from 10.3 to 10.1, and from 10.8 to 10.6.
    assert_eq!(drawn_in(10.3, 20.3, 15.6), drawn_in(10.0, 20.0, 16.0));
    assert_eq!(drawn_in(10.8, 20.8, 15.6), drawn_in(11.0, 21.0, 16.0));
}

#[test]
fn a_name_the_set_lacks_finds_no_icon() {
    for name in ["", "Candles", "candles ", "candles.svg", "from-a-newer-set"] {
        assert_eq!(Icon::from_name(name), None, "{name:?}");
    }
}

#[test]
fn the_chart_type_icons_have_fixed_names() {
    assert_eq!(Icon::CANDLES.name(), "candles");
    assert_eq!(Icon::LINE.name(), "line");
}
