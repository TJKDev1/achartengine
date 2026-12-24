//! A card beside what the user pressed: where it goes, and what closes it.

use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{Button as MouseButton, Input, NamedKey, PointerAction, TouchPhase};
use achart_draw::theme::{LengthToken, Lengths};
use achart_draw::{Command, Paint, Rect};

use super::looks::render;
use super::{flat, rect};
use crate::draw::shapes::inset;
use crate::testing::{
    HalfEm, Message, commit, key, lengths, moved, pointer, press, release, right_press, touch,
    wheel,
};
use crate::{
    Area, Axis, Card, CardClosed, CardFrame, CardPlace, CardResponse, Gap, Key, MenuItem, Stack,
    Ui, Widget,
};

const ROOM: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 300.0,
    height: 200.0,
};

/// A button 28 wide and a dropdown 58 wide, both 20 tall and 8 apart. A card is 12 larger on each
/// side: 82 by 72.
fn content() -> Widget<'static, Message> {
    let options = vec!["close".into(), "open".into(), "high".into()];
    Widget::column(vec![
        Widget::button(Key(1), "Go", Message::Pressed(1)),
        Widget::dropdown(Key(2), "Source", options, 0, Message::Chose),
    ])
}

fn view(card: &mut Card, anchor: Rect, room: Rect) -> CardFrame {
    let place = CardPlace { anchor, room };
    card.view(&content(), place, &lengths(), &HalfEm::default())
}

fn input(card: &mut Card, event: &Input) -> CardResponse<Message> {
    card.input(&content(), event, &lengths(), &HalfEm::default())
}

/// A card below an anchor at 100, 50.
fn opened() -> Card {
    let mut card = Card::new();
    let frame = view(&mut card, rect(100.0, 50.0, 40.0, 20.0), ROOM);
    assert_eq!(frame.rect, rect(100.0, 76.0, 82.0, 72.0));
    card
}

#[test]
fn a_card_opens_below_or_above_and_stays_in_its_room() {
    for (case, anchor, room, x, y) in [
        ("below", rect(10.0, 10.0, 40.0, 20.0), ROOM, 10.0, 36.0),
        ("above", rect(10.0, 150.0, 40.0, 20.0), ROOM, 10.0, 72.0),
        (
            "from the right edge",
            rect(240.0, 10.0, 40.0, 20.0),
            ROOM,
            198.0,
            36.0,
        ),
        (
            "neither fits",
            rect(10.0, 30.0, 40.0, 20.0),
            rect(0.0, 0.0, 300.0, 100.0),
            10.0,
            28.0,
        ),
    ] {
        let frame = view(&mut Card::new(), anchor, room);
        assert_eq!(frame.rect, rect(x, y, 82.0, 72.0), "{case}");
    }
    let narrow = rect(5.0, 0.0, 60.0, 200.0);
    let frame = view(&mut Card::new(), rect(10.0, 10.0, 40.0, 20.0), narrow);
    let height = frame.rect.height;
    assert_eq!(frame.rect, rect(5.0, 36.0, 60.0, height), "a narrow room");
}

#[test]
fn a_cards_focus_ring_lies_in_its_padding() {
    let mut lengths = lengths();
    lengths.set_length(LengthToken::FocusWidth, 2.0);
    let anchor = rect(100.0, 50.0, 40.0, 20.0);
    let frame = Card::new().view(
        &content(),
        CardPlace { anchor, room: ROOM },
        &lengths,
        &HalfEm::default(),
    );
    assert_eq!(frame.rect, rect(100.0, 76.0, 82.0, 72.0), "as without one");
    let Some(Command::Clip { offset, rect, .. }) = frame.commands.last() else {
        panic!("the widgets: {:?}", frame.commands);
    };
    assert_eq!((offset.x, offset.y), (110.0, 86.0));
    assert_eq!((rect.x, rect.width, rect.height), (0.0, 62.0, 52.0));
}

/// The left and right edge of a card of `content` at 100, 76 as painted, and those of each line across
/// it, top to bottom.
fn dividers(content: &Widget<'_, Message>, lengths: &Lengths) -> ((f32, f32), Vec<(f32, f32)>) {
    let place = CardPlace {
        anchor: rect(100.0, 50.0, 40.0, 20.0),
        room: ROOM,
    };
    let frame = Card::new().view(content, place, lengths, &HalfEm::default());
    let mut painted = (f32::INFINITY, f32::NEG_INFINITY);
    let mut lines = Vec::new();
    let mut read = |command: &Command, left: f32| match command {
        Command::FillTriangles { triangles, .. } => {
            for point in triangles.iter().flatten() {
                painted = (painted.0.min(point.x), painted.1.max(point.x));
            }
        }
        Command::Segments { segments, .. } => {
            let across = segments
                .iter()
                .filter(|[from, to]| from.y.to_bits() == to.y.to_bits());
            lines.extend(across.map(|[from, to]| (from.x + left, to.x + left)));
        }
        Command::FillRects { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Text { .. }
        | Command::Clip { .. }
        | Command::Shadow { .. } => {}
    };
    for command in &frame.commands {
        read(command, 0.0);
    }
    let Some(Command::Clip {
        offset, commands, ..
    }) = frame.commands.last()
    else {
        panic!("the widgets: {:?}", frame.commands);
    };
    for command in commands {
        read(command, offset.x);
    }
    (painted, lines)
}

/// The lengths of a theme that rounds a card's corners.
fn rounded() -> Lengths {
    let mut lengths = lengths();
    lengths.set_length(LengthToken::LargeRadius, 8.0);
    lengths
}

#[test]
fn a_divider_in_a_cards_outer_column_reaches_the_cards_edges() {
    let text = || Widget::text("Overlays");
    let outer = Widget::column(vec![text(), Widget::Divider, text(), Widget::Divider]);
    let mut lengths = rounded();
    for focus_width in [0.0, 2.0] {
        lengths.set_length(LengthToken::FocusWidth, focus_width);
        let (edges, lines) = dividers(&outer, &lengths);
        assert_eq!(edges, (100.0, 172.0));
        assert_eq!(lines, [edges, edges], "a focus ring of {focus_width}");
    }
    let padded = Widget::Stack(Stack {
        axis: Axis::Column,
        gap: Gap::Small,
        padding: Gap::Medium,
        children: vec![text(), Widget::Divider],
    });
    let (edges, lines) = dividers(&padded, &lengths);
    assert_eq!(lines, [edges], "a padded column");
}

#[test]
fn a_cards_divider_ends_at_the_edge_as_painted() {
    // Padding of 12.15 makes the card 72.3 wide, which round corners put on 72.
    let mut lengths = rounded();
    lengths.set_length(LengthToken::MediumSpace, 8.1);
    let (edges, lines) = dividers(
        &Widget::column(vec![Widget::text("Overlays"), Widget::Divider]),
        &lengths,
    );
    assert_eq!(edges, (100.0, 172.0));
    assert_eq!(lines, [edges]);
}

#[test]
fn a_cards_divider_is_as_far_down_as_a_panels() {
    let (lengths, measure) = (rounded(), HalfEm::default());
    let content: Widget<'_, Message> = Widget::column(vec![
        Widget::text("Overlays"),
        Widget::Divider,
        Widget::text("Panes"),
    ]);
    let across = |commands: &[Command]| -> Vec<f32> {
        let segments = commands.iter().filter_map(|command| match command {
            Command::Segments { segments, .. } => Some(segments[0][0].y),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Clip { .. }
            | Command::Shadow { .. } => None,
        });
        segments.collect()
    };
    let area = Area {
        width: 200.0,
        height: 200.0,
        focused: true,
    };
    let panel = Ui::new().view(&content, area, &lengths, &measure);
    let [in_panel] = across(&panel.commands)[..] else {
        panic!("one line: {:?}", panel.commands);
    };
    let place = CardPlace {
        anchor: rect(100.0, 50.0, 40.0, 20.0),
        room: ROOM,
    };
    let card = Card::new().view(&content, place, &lengths, &measure);
    // The card starts at 76, and its widgets 12 further down.
    assert_eq!(across(&card.commands), [76.0 + 12.0 + in_panel]);
}

#[test]
fn a_divider_further_inside_a_card_keeps_its_place() {
    let text = || Widget::text("Overlays");
    let nested = Widget::column(vec![text(), Widget::column(vec![Widget::Divider])]);
    let ((left, right), lines) = dividers(&nested, &rounded());
    assert_eq!(lines, [(left + 12.0, right - 12.0)]);
    let row = Widget::row(vec![text(), Widget::Divider]);
    let (_, lines) = dividers(&row, &rounded());
    assert_eq!(lines, [], "one in a row stands upright");
}

#[test]
fn what_doesnt_fit_a_card_ends_at_its_padding() {
    let narrow = rect(5.0, 0.0, 60.0, 200.0);
    let frame = view(&mut Card::new(), rect(10.0, 10.0, 40.0, 20.0), narrow);
    let Some(Command::Clip { offset, rect, .. }) = frame.commands.last() else {
        panic!("the widgets: {:?}", frame.commands);
    };
    assert_eq!((offset.x + rect.x, rect.width), (17.0, 36.0));
}

#[test]
fn a_card_and_its_dropdowns_list_are_on_the_step_of_popovers() {
    let mut card = opened();
    let down = input(&mut card, &press(120.0, 125.0));
    let up = input(&mut card, &release(120.0, 125.0));
    assert!(down.closed.is_none() && up.closed.is_none());
    let frame = view(&mut card, rect(100.0, 50.0, 40.0, 20.0), ROOM);
    let looks = render(&frame.commands);
    assert_eq!(
        looks.matches(" surface+2 ").count(),
        2,
        "the card and the list: {looks}"
    );
    assert_eq!(
        looks.matches("outline Border+2/").count(),
        2,
        "the button and the dropdown: {looks}"
    );
    assert_eq!(
        looks.matches("line Divider+2/").count(),
        2,
        "the card's edge and the list's: {looks}"
    );
    assert!(!looks.contains("outline Border/"), "{looks}");
}

#[test]
fn a_press_outside_closes_a_card_and_does_nothing_else() {
    let outside = [
        press(99.0, 80.0),
        press(120.0, 148.5),
        right_press(5.0, 5.0),
        touch(TouchPhase::Started, 1, 5.0, 5.0),
    ];
    for event in outside {
        let did = input(&mut opened(), &event);
        assert_eq!(did.closed, Some(CardClosed::Outside), "{event:?}");
        assert!(did.response.used && did.response.redraw);
        assert_eq!(did.response.messages, []);
    }
    let stays = [
        press(101.0, 77.0),
        moved(5.0, 5.0),
        release(5.0, 5.0),
        pointer(PointerAction::Pressed(MouseButton::Middle), 5.0, 5.0),
        touch(TouchPhase::Ended, 1, 5.0, 5.0),
        wheel(5.0, 5.0, 1.0),
        key(NamedKey::Tab),
    ];
    for event in stays {
        let did = input(&mut opened(), &event);
        assert_eq!(did.closed, None, "{event:?}");
        assert!(did.response.used, "the card takes {event:?}");
    }
}

#[test]
fn a_card_not_drawn_yet_ignores_the_pointer() {
    let mut card = Card::new();
    // Over the button, if the card were at the corner of the view.
    for event in [
        press(5.0, 5.0),
        release(5.0, 5.0),
        moved(5.0, 5.0),
        press(250.0, 150.0),
        touch(TouchPhase::Started, 1, 5.0, 5.0),
    ] {
        let did = input(&mut card, &event);
        assert_eq!(did.closed, None, "{event:?}");
        assert!(did.response.used && did.response.messages.is_empty());
    }
    assert_eq!((card.ui().focus(), card.ui().hovered()), (None, None));
    let did = input(&mut card, &key(NamedKey::Escape));
    assert_eq!(did.closed, Some(CardClosed::Escape), "keys need no place");
}

#[test]
fn a_card_acts_on_events_where_it_is_drawn() {
    let mut card = opened();
    // The button is 12 into the card.
    assert_eq!(input(&mut card, &press(113.0, 89.0)).response.messages, []);
    let did = input(&mut card, &release(113.0, 89.0));
    assert_eq!(did.response.messages, [Message::Pressed(1)]);
    assert_eq!(card.ui().focus(), Some(Key(1)));
    input(&mut card, &moved(113.0, 89.0));
    assert_eq!(card.ui().hovered(), Some(Key(1)));
    input(&mut card, &moved(113.0, 120.0));
    assert_eq!(card.ui().hovered(), Some(Key(2)), "28 further down");
    for (x, y) in [(110.0, 89.0), (113.0, 86.0)] {
        input(&mut card, &moved(x, y));
        assert_eq!(card.ui().hovered(), None, "the card's padding at {x}, {y}");
    }
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        let did = input(&mut card, &touch(phase, 1, 113.0, 89.0));
        let sent = usize::from(phase == TouchPhase::Ended);
        assert_eq!(did.response.messages.len(), sent);
    }
    // Focus goes round inside the card.
    card.ui_mut().set_focus(Some(Key(2)));
    input(&mut card, &key(NamedKey::Tab));
    assert_eq!(card.ui().focus(), Some(Key(1)));
}

/// Where the open list that `commands`, a card's, draw last is, in the view's pixels. Its shadow
/// says so, and the clip around it has room for the whole shadow.
fn list_rect(commands: &[Command]) -> Rect {
    let Some(Command::Clip {
        offset,
        rect: clip,
        commands,
    }) = commands.last()
    else {
        panic!("the list: {commands:?}");
    };
    let shadow = flat(commands).into_iter().find_map(|command| {
        let Command::Shadow { rect, .. } = command else {
            return None;
        };
        Some(rect)
    });
    let rect = shadow.expect("its shadow");
    let lengths = lengths();
    let down = lengths.length(LengthToken::ShadowOffset);
    let reach = down + lengths.length(LengthToken::ShadowBlur) + 1.0;
    assert!(down > 0.0 && reach > down + 1.0, "a shadow to cut");
    let room = inset(*rect, -reach);
    assert_eq!(*clip, room, "the clip has room for the shadow, and no more");
    Rect {
        x: offset.x + rect.x,
        y: offset.y + rect.y,
        ..*rect
    }
}

#[test]
fn escape_closes_a_list_in_a_card_before_the_card() {
    let mut card = opened();
    input(&mut card, &press(113.0, 117.0));
    // The dropdown ends at 136, so the list of 68 fits 6 below it.
    let room = rect(0.0, 0.0, 300.0, 210.0);
    let frame = view(&mut card, rect(100.0, 50.0, 40.0, 20.0), room);
    // The list reaches past the card, and a press there picks from it.
    let list = list_rect(&frame.commands);
    let bottom = list.y + list.height;
    assert!(bottom > frame.rect.y + frame.rect.height, "{bottom}");
    let mut other = card.clone();
    let did = input(&mut other, &press(118.0, bottom - 6.0));
    assert_eq!((did.closed, did.response.messages.len()), (None, 1));

    assert_eq!(input(&mut card, &key(NamedKey::Escape)).closed, None);
    let did = input(&mut card, &key(NamedKey::Escape));
    assert_eq!(did.closed, Some(CardClosed::Escape));
    assert!(did.response.redraw);
}

#[test]
fn a_list_in_a_low_card_opens_upwards() {
    let mut card = Card::new();
    let anchor = rect(100.0, 100.0, 40.0, 20.0);
    view(&mut card, anchor, ROOM);
    // The card ends 2 above the room's bottom, so the list of 68 fits only above its field.
    input(&mut card, &press(113.0, 167.0));
    let frame = view(&mut card, anchor, ROOM);
    let list = list_rect(&frame.commands);
    assert_eq!((list.y, list.height), (92.0, 68.0));
    let did = input(&mut card, &press(118.0, 135.0));
    assert_eq!(
        did.response.messages,
        [Message::Chose(1)],
        "where it is drawn"
    );
}

#[test]
fn a_menu_in_a_card_stays_in_the_room() {
    let build = || {
        let action = MenuItem::action("A long name for this", Message::Pressed(1));
        Widget::menu_button(Key(1), "Go", vec![action])
    };
    let (lengths, measure) = (lengths(), HalfEm::default());
    // Near the right edge, where the menu is wider than what is left.
    let place = CardPlace {
        anchor: rect(250.0, 50.0, 40.0, 20.0),
        room: ROOM,
    };
    let mut card = Card::new();
    let frame = card.view(&build(), place, &lengths, &measure);
    let at = (frame.rect.x + 14.0, frame.rect.y + 14.0);
    card.input(&build(), &press(at.0, at.1), &lengths, &measure);
    let frame = card.view(&build(), place, &lengths, &measure);
    let menu = list_rect(&frame.commands);
    let right = frame.rect.x + frame.rect.width - 12.0;
    let menu_right = menu.x + menu.width;
    assert!(
        (menu_right - right).abs() < 0.01,
        "{menu_right} is from its button's right, {right}"
    );
}

#[test]
fn the_wheel_scrolls_what_is_under_it_in_a_card() {
    let build = || {
        let buttons = vec![
            Widget::button(Key(1), "Go", Message::Pressed(1)),
            Widget::button(Key(2), "Go", Message::Pressed(2)),
        ];
        Widget::scroll(Key(9), 20.0, Widget::column(buttons))
    };
    let (lengths, measure) = (lengths(), HalfEm::default());
    let place = CardPlace {
        anchor: rect(100.0, 50.0, 40.0, 20.0),
        room: ROOM,
    };
    let mut card = Card::new();
    let before = card.view(&build(), place, &lengths, &measure);
    card.input(&build(), &wheel(115.0, 90.0, -1.0), &lengths, &measure);
    let after = card.view(&build(), place, &lengths, &measure);
    assert_ne!(before.commands, after.commands);
}

#[test]
fn a_field_in_a_card_takes_text_and_says_where_its_caret_is() {
    let field = || Widget::text_field(Key(1), "Hex", "ab", Message::Typed);
    let (lengths, measure) = (lengths(), HalfEm::default());
    let place = CardPlace {
        anchor: rect(100.0, 50.0, 40.0, 20.0),
        room: ROOM,
    };
    let mut card = Card::new();
    card.ui_mut().set_focus(Some(Key(1)));
    let frame = card.view(&field(), place, &lengths, &measure);
    let area = frame.text_area.expect("the field has focus");
    assert_eq!(area.field, rect(112.0, 88.0, 144.0, 20.0));
    assert_eq!((area.caret.x, area.caret.y), (120.0, 92.0));
    let did = card.text(&field(), &commit("c"), &lengths, &measure);
    assert_eq!(did.messages, [Message::Typed("cab".into())]);
}

#[test]
fn a_card_draws_its_shadow_then_its_surface_then_its_widgets() {
    let anchor = rect(100.0, 50.0, 40.0, 20.0);
    let frame = view(&mut Card::new(), anchor, ROOM);
    let kinds: Vec<&str> = frame
        .commands
        .iter()
        .map(|command| match command {
            Command::Clip { rect, commands, .. }
                if matches!(commands[..], [Command::Shadow { .. }]) =>
            {
                let beside = rect.x + rect.width <= anchor.x
                    || rect.x >= anchor.x + anchor.width
                    || rect.y + rect.height <= anchor.y
                    || rect.y >= anchor.y + anchor.height;
                assert!(beside, "the shadow leaves out the anchor: {rect:?}");
                "shadow"
            }
            Command::FillTriangles { .. } => "surface",
            Command::Polyline { .. } => "edge",
            Command::Clip { .. } => "widgets",
            Command::Shadow { .. }
            | Command::FillRects { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. } => "other",
        })
        .collect();
    let first = kinds.iter().take_while(|kind| **kind == "shadow").count();
    assert!(first > 0);
    assert_eq!(kinds[first..], ["surface", "edge", "widgets"]);
}

#[test]
fn a_card_is_on_the_floating_surface_whatever_its_view_is_on() {
    for (step, raised_by) in [(0, 2), (1, 1), (2, 0), (3, 0)] {
        let mut card = Card::new();
        card.set_view_step(step);
        let frame = view(&mut card, rect(100.0, 50.0, 40.0, 20.0), ROOM);
        let surface = frame.commands.iter().find_map(|command| {
            let Command::FillTriangles { color, .. } = command else {
                return None;
            };
            Some(*color)
        });
        assert_eq!(surface, Some(Paint::Surface(raised_by)), "from step {step}");
    }
}
