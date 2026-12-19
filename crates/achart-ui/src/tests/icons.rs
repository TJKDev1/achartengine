//! The icon set: each icon draws inside its square, and no two are alike.

use alloc::vec::Vec;

use crate::Icon;

/// Every icon, in the order `icon.rs` declares them.
const ICONS: [Icon; 10] = [
    Icon::SEARCH,
    Icon::RUN,
    Icon::SYMBOL,
    Icon::FILE,
    Icon::PANE,
    Icon::SETTING,
    Icon::LAYERS,
    Icon::CHAT,
    Icon::SHIELD,
    Icon::WARNING,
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
