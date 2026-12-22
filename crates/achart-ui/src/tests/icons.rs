//! The icon set: each icon draws inside its square, and no two are alike.

use alloc::string::String;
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

#[test]
fn the_cog_is_a_toothed_outline_round_a_hollow_hub() {
    let unit = achart_draw::Rect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    let commands = Icon::SETTING.commands(unit, ColorToken::Text);
    let outlines: Vec<Vec<(f32, f32)>> = commands
        .iter()
        .filter_map(|command| {
            let Command::Polyline { points, .. } = command else {
                return None;
            };
            Some(points.iter().map(|p| (p.x - 0.5, p.y - 0.5)).collect())
        })
        .collect();
    // Squared distances from the centre, so no square root is needed.
    let squared = |(x, y): &(f32, f32)| x * x + y * y;
    let [hub, outline] = outlines.as_slice() else {
        panic!("a hub and an outline: {outlines:?}");
    };
    assert!(
        hub.iter().all(|p| (squared(p) - 0.0225).abs() < 1e-5),
        "the hub is a circle 0.15 out: {hub:?}"
    );
    // Root, tip, tip, root for each of the eight teeth, then back to the start.
    let radii: Vec<char> = outline
        .iter()
        .map(|p| match squared(p) {
            r if (r - 0.1089).abs() < 1e-5 => 'r',
            r if (r - 0.2025).abs() < 1e-5 => 't',
            _ => '?',
        })
        .collect();
    let mut expected = "rttr".repeat(8);
    expected.push('r');
    assert_eq!(radii.iter().collect::<String>(), expected, "{outline:?}");
    assert_eq!(outline.first(), outline.last(), "closed");
    // Round once, clockwise on the screen: each step turns the same way or runs straight out.
    let turns: Vec<f32> = outline
        .windows(2)
        .filter_map(|pair| match pair {
            [(x1, y1), (x2, y2)] => Some(x1 * y2 - y1 * x2),
            _ => None,
        })
        .collect();
    assert!(
        turns.iter().all(|turn| *turn > -1e-6),
        "one way round: {turns:?}"
    );
    let swept: f32 = turns.iter().sum();
    assert!(swept > 0.5, "all the way round: {swept}");
}

#[test]
fn the_magnet_bends_round_the_bottom_from_its_left_arm_to_its_right() {
    let unit = achart_draw::Rect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 16.0,
    };
    // On the mock's 16-unit grid: the arms from (4, 2.5) and (12, 2.5), joined by a half circle
    // of radius 4 about (8, 7.5).
    let commands = Icon::MAGNET.commands(unit, ColorToken::Text);
    let Some(Command::Polyline { points, .. }) = commands.first() else {
        panic!("the arms and bend come first: {commands:?}");
    };
    let (first, last) = (points.first(), points.last());
    assert_eq!(
        first.map(|p| (p.x, p.y)),
        Some((4.0, 2.5)),
        "the left arm's top"
    );
    assert_eq!(
        last.map(|p| (p.x, p.y)),
        Some((12.0, 2.5)),
        "the right arm's top"
    );
    let bend: Vec<_> = points.iter().skip(1).take(points.len() - 2).collect();
    assert_eq!(bend.len(), 9, "nine points round the bend");
    for point in &bend {
        let (dx, dy) = (point.x - 8.0, point.y - 7.5);
        assert!(
            (dx * dx + dy * dy - 16.0).abs() < 1e-3,
            "4 from the centre: {point:?}"
        );
        assert!(dy >= -1e-4, "on the bottom half: {point:?}");
    }
    assert!(
        bend.windows(2).all(|pair| match pair {
            [a, b] => a.x < b.x,
            _ => false,
        }),
        "left to right: {bend:?}"
    );
}

#[test]
fn the_pin_is_a_closed_head_over_a_needle_down_its_middle() {
    let grid = achart_draw::Rect {
        x: 0.0,
        y: 0.0,
        width: 16.0,
        height: 16.0,
    };
    let lines: Vec<Vec<(f32, f32)>> = Icon::PIN
        .commands(grid, ColorToken::Text)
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
        .collect();
    let [head, needle] = lines.as_slice() else {
        panic!("a head and a needle: {lines:?}");
    };
    // The mock's path on its 16-unit grid: a cap 4 wide on top, a collar out to 4 and 12 at
    // 8.5, closed back to the start.
    assert_eq!(
        head.as_slice(),
        [
            (6.0, 2.0),
            (10.0, 2.0),
            (9.5, 6.0),
            (12.0, 8.5),
            (4.0, 8.5),
            (6.5, 6.0),
            (6.0, 2.0)
        ]
    );
    assert!(
        head.iter().all(|(x, y)| head.contains(&(16.0 - x, *y))),
        "the head mirrors about the middle"
    );
    assert_eq!(
        needle.as_slice(),
        [(8.0, 8.5), (8.0, 14.0)],
        "the needle runs from the collar's middle down"
    );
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
