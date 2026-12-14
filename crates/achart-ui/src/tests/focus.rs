use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_draw::theme::ColorToken;

use super::{filled, outlined, rect};
use crate::testing::{
    Message, fixed, key, key_with, moved, pointer, press, release, three_buttons,
};
use crate::{Cursor, Key, Widget};

#[test]
fn tab_moves_through_enabled_widgets_in_tree_order_and_wraps() {
    let mut panel = fixed(three_buttons);
    let mut order = Vec::new();
    for _ in 0..3 {
        let response = panel.input(&key(NamedKey::Tab));
        assert!(response.used && response.redraw, "Tab is used and redraws");
        order.push(panel.ui.focus());
    }
    assert_eq!(
        order,
        [Some(Key(1)), Some(Key(3)), Some(Key(1))],
        "skips the disabled one"
    );
    let back = key_with(NamedKey::Tab, Modifiers::SHIFT);
    panel.input(&back);
    assert_eq!(panel.ui.focus(), Some(Key(3)), "Shift+Tab wraps back");
    panel.input(&back);
    assert_eq!(panel.ui.focus(), Some(Key(1)), "and goes back");
    panel.ui.set_focus(None);
    panel.input(&back);
    assert_eq!(panel.ui.focus(), Some(Key(3)), "from nothing, the last");
}

#[test]
fn tab_with_nothing_to_focus_is_not_used() {
    let mut panel = fixed(|| Widget::text("Nothing to press"));
    let response = panel.input(&key(NamedKey::Tab));
    assert!(!response.used, "goes on to the keymap");
    assert_eq!(panel.ui.focus(), None);
}

#[test]
fn the_focus_ring_shows_only_while_the_panel_has_focus() {
    let mut panel = fixed(three_buttons);
    panel
        .lengths
        .set_length(achart_draw::theme::LengthToken::FocusWidth, 2.0);
    panel.input(&key(NamedKey::Tab));
    // "One" is 18 wide with 8 on each side, 2 in from the panel's corner so its ring, 2
    // outside it, starts at the corner.
    let ring = outlined(&panel.view().commands, ColorToken::Focus);
    assert_eq!(ring, [rect(0.0, 0.0, 38.0, 24.0)], "around the button");
    panel.area.focused = false;
    assert!(
        outlined(&panel.view().commands, ColorToken::Focus).is_empty(),
        "no ring"
    );
    assert_eq!(
        panel.ui.focus(),
        Some(Key(1)),
        "focus stays for when it comes back"
    );
}

#[test]
fn a_press_focuses_what_it_lands_on_and_a_press_on_nothing_clears_focus() {
    let mut panel = fixed(three_buttons);
    let response = panel.input(&press(5.0, 60.0));
    assert_eq!(panel.ui.focus(), Some(Key(3)), "the third button");
    assert_eq!((response.used, response.cursor), (true, Cursor::Hand));
    assert!(response.messages.is_empty(), "a button acts on the release");
    let nothing = panel.input(&press(200.0, 190.0));
    assert_eq!(panel.ui.focus(), None, "nothing there");
    assert!(
        !nothing.used && nothing.redraw,
        "not used, but the ring goes"
    );
    let disabled = panel.input(&press(5.0, 30.0));
    assert_eq!(panel.ui.focus(), None, "a disabled button takes no focus");
    assert!(!disabled.used, "nor the press");
}

#[test]
fn a_button_acts_on_a_release_over_it_and_on_enter_or_space() {
    let mut panel = fixed(three_buttons);
    assert_eq!(
        panel.inputs(&[press(5.0, 5.0), release(6.0, 6.0)]),
        [Message::Pressed(1)]
    );
    assert!(
        panel
            .inputs(&[press(5.0, 5.0), release(200.0, 5.0)])
            .is_empty(),
        "released off it"
    );
    assert!(
        panel.inputs(&[release(5.0, 5.0)]).is_empty(),
        "a release without a press"
    );
    assert!(
        panel
            .inputs(&[press(5.0, 30.0), release(5.0, 30.0)])
            .is_empty(),
        "disabled"
    );
    panel.ui.set_focus(Some(Key(3)));
    let keys = [
        key(NamedKey::Enter),
        key(NamedKey::Space),
        key(NamedKey::Escape),
    ];
    assert_eq!(
        panel.inputs(&keys),
        [Message::Pressed(3), Message::Pressed(3)]
    );
    let released = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Released,
        modifiers: Modifiers::NONE,
    });
    let response = panel.input(&released);
    assert!(
        response.messages.is_empty() && !response.used,
        "a key coming up"
    );
}

#[test]
fn the_pointer_over_a_button_fills_it_with_the_hover_colour_and_shows_a_hand() {
    let mut panel = fixed(three_buttons);
    let over = panel.input(&moved(5.0, 5.0));
    assert_eq!(
        (over.cursor, over.redraw, over.used),
        (Cursor::Hand, true, true)
    );
    assert_eq!(
        filled(&panel.view().commands, ColorToken::Hover),
        [rect(0.0, 0.0, 34.0, 20.0)]
    );
    let still = panel.input(&moved(6.0, 5.0));
    assert!(!still.redraw, "the same button");
    let disabled = panel.input(&moved(5.0, 30.0));
    assert_eq!(disabled.cursor, Cursor::Arrow, "a disabled button");
    assert!(
        filled(&panel.view().commands, ColorToken::Hover).is_empty(),
        "no fill on it"
    );
    panel.input(&moved(5.0, 5.0));
    let left = panel.input(&pointer(achart_draw::input::PointerAction::Left, 5.0, 5.0));
    assert_eq!((left.cursor, left.redraw), (Cursor::Arrow, true));
    assert!(
        filled(&panel.view().commands, ColorToken::Hover).is_empty(),
        "gone"
    );
    let key_event = panel.input(&key(NamedKey::Escape));
    assert_eq!(
        key_event.cursor,
        Cursor::Arrow,
        "a key keeps the last cursor"
    );
}

#[test]
fn a_widget_that_leaves_the_tree_takes_its_focus_and_hover_with_it() {
    let mut panel = crate::testing::Panel::new(
        true,
        |shown: &bool| {
            let mut children = vec![Widget::button(Key(1), "Stay", Message::Pressed(1))];
            if *shown {
                children.push(Widget::button(Key(2), "Go", Message::Pressed(2)));
            }
            Widget::column(children)
        },
        |shown, _| *shown = false,
    );
    panel.inputs(&[moved(5.0, 30.0), press(5.0, 30.0), release(5.0, 30.0)]);
    assert!(!panel.state, "the button removed itself");
    panel.view();
    assert_eq!(panel.ui.focus(), None, "its focus went with it");
    assert_eq!(panel.ui.hover, None, "and its hover");
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(Key(1)), "Tab goes on from the start");
}

#[test]
fn a_touch_acts_as_a_press_and_a_release() {
    use achart_draw::Point;
    use achart_draw::input::{TouchEvent, TouchPhase};
    let touch = |phase| {
        Input::Touch(TouchEvent {
            phase,
            finger: 1,
            point: Point::new(5.0, 5.0),
        })
    };
    let mut panel = fixed(three_buttons);
    let tapped = [
        touch(TouchPhase::Started),
        touch(TouchPhase::Moved),
        touch(TouchPhase::Ended),
    ];
    assert_eq!(panel.inputs(&tapped), [Message::Pressed(1)]);
    let cancelled = [
        touch(TouchPhase::Started),
        touch(TouchPhase::Cancelled),
        touch(TouchPhase::Ended),
    ];
    assert!(
        panel.inputs(&cancelled).is_empty(),
        "the platform took the touch"
    );
}

#[test]
fn other_mouse_buttons_do_nothing() {
    use achart_draw::input::{Button, PointerAction};
    let mut panel = fixed(three_buttons);
    let secondary = pointer(PointerAction::Pressed(Button::Secondary), 5.0, 5.0);
    let response = panel.input(&secondary);
    assert!(
        !response.used && panel.ui.focus().is_none(),
        "a right click"
    );
}
