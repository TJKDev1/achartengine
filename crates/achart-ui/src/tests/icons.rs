//! The icon set: each icon draws inside its square, and no two are alike.

use alloc::vec::Vec;

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Length, Paint};

use crate::Icon;

/// Every icon.
const ICONS: [Icon; 28] = Icon::ALL;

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
    }
    assert_eq!(alloc::format!("{:?}", Icon::SEARCH), "Icon(search)");
}

#[test]
fn the_gear_has_eight_teeth_pointing_out_from_its_centre_45_degrees_apart() {
    let unit = achart_draw::Rect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    // The hub's circle, then a line for each tooth.
    let teeth: Vec<[(f32, f32); 2]> = Icon::SETTING
        .commands(unit, ColorToken::Text)
        .iter()
        .filter_map(|command| {
            let Command::Polyline { points, .. } = command else {
                return None;
            };
            let [inner, outer] = points.as_slice() else {
                return None;
            };
            Some([
                (inner.x - 0.5, inner.y - 0.5),
                (outer.x - 0.5, outer.y - 0.5),
            ])
        })
        .collect();
    assert_eq!(teeth.len(), 8, "eight teeth");
    // Squared distances, so no square root is needed.
    let squared = |(x, y): (f32, f32)| x * x + y * y;
    for [inner, outer] in &teeth {
        assert!(
            (squared(*inner) - 0.09).abs() < 1e-5,
            "starts 0.3 out: {inner:?}"
        );
        assert!(
            (squared(*outer) - 0.1764).abs() < 1e-5,
            "ends 0.42 out: {outer:?}"
        );
        let along = (
            outer.0 * 0.3 - inner.0 * 0.42,
            outer.1 * 0.3 - inner.1 * 0.42,
        );
        assert!(
            squared(along) < 1e-9,
            "points straight out: {inner:?} {outer:?}"
        );
    }
    // 45 degrees apart round a circle of 0.42: each tip 2 * 0.42 * sin(22.5 degrees), 0.3215,
    // from its nearest neighbours; 0.1033 squared.
    for [_, tip] in &teeth {
        let at_tip = teeth
            .iter()
            .filter(|[_, other]| squared((other.0 - tip.0, other.1 - tip.1)) < 1e-9)
            .count();
        assert_eq!(at_tip, 1, "one tooth points at {tip:?}");
        let nearest = teeth
            .iter()
            .map(|[_, other]| squared((other.0 - tip.0, other.1 - tip.1)))
            .filter(|d| *d > 1e-9)
            .fold(f32::INFINITY, f32::min);
        assert!(
            (nearest - 0.1033).abs() < 1e-3,
            "{tip:?}'s nearest is {nearest} squared"
        );
    }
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
