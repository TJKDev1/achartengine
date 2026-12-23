use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;

use achart_draw::input::{NamedKey, TextEvent, TouchPhase};

use super::{APPLY, BANDS, Form, NAME, PERIOD, SOURCE, TIMEFRAME, form, rect, strings, texts};
use crate::testing::{
    Message, Panel, command, fixed, key, moved, press, release, rows, touch, wheel,
};
use crate::widget::{Handler, List, Scroll};
use crate::{Cursor, Key, Widget};

const LIST: Key = Key(40);
const SCROLL: Key = Key(50);
const INNER_LIST: Key = Key(60);
const INNER_SCROLL: Key = Key(61);
const OUTSIDE: Key = Key(100);

struct ListState {
    selected: Option<usize>,
}

fn overflowing_list(state: &ListState) -> Widget<'_, Message> {
    Widget::List(List {
        key: LIST,
        rows: rows("sym ", 20),
        selected: state.selected,
        shown: 4,
        label: "Symbols".into(),
        on_select: Some(Handler::new(Message::Selected)),
    })
}

fn list_panel() -> Panel<ListState> {
    Panel::new(
        ListState { selected: None },
        overflowing_list,
        |state, message| {
            if let Message::Selected(row) = message {
                state.selected = Some(row);
            }
        },
    )
}

fn scroll_buttons() -> Widget<'static, Message> {
    Widget::Scroll(Scroll {
        key: SCROLL,
        height: 40.0,
        child: Box::new(Widget::column(
            (1..=5_u32)
                .map(|n| Widget::button(Key(u64::from(n)), "Button", Message::Pressed(n)))
                .collect(),
        )),
    })
}

fn scroll_form(state: &Form) -> Widget<'_, Message> {
    Widget::Scroll(Scroll {
        key: SCROLL,
        height: 80.0,
        child: Box::new(form(state)),
    })
}

fn scroll_form_panel() -> Panel<Form> {
    let state = Form {
        name: "abcdef".into(),
        period: 14.0,
        ..Form::default()
    };
    Panel::new(state, scroll_form, super::apply)
}

fn first_row(panel: &mut Panel<ListState>) -> Option<String> {
    texts(&panel.view().commands).into_iter().next()
}

fn assert_scroll<S>(panel: &Panel<S>, key: Key, expected: f32, case: &str) {
    let actual = panel.ui.state.scroll(key);
    assert!(
        actual.total_cmp(&expected).is_eq(),
        "{case}: expected scroll {expected}, got {actual}"
    );
}

#[test]
fn short_tap_on_button_checkbox_and_list_row_still_acts() {
    let mut form_panel = scroll_form_panel();
    // Checkbox BANDS sits at y = 56..68 inside the 80px overflowing scroll area.
    let started = form_panel.input(&touch(TouchPhase::Started, 1, 5.0, 60.0));
    assert!(started.used && !started.redraw && started.messages.is_empty());
    // Move under the 8px threshold (dx = 5, dy = 5 => dist^2 = 50 < 64).
    let nudged = form_panel.input(&touch(TouchPhase::Moved, 1, 10.0, 65.0));
    assert!(nudged.used && !nudged.redraw && nudged.messages.is_empty());
    let ended = form_panel.input(&touch(TouchPhase::Ended, 1, 10.0, 65.0));
    assert_eq!(ended.messages, [Message::Toggled(true)]);
    assert_eq!(form_panel.ui.focus(), Some(BANDS));
    assert_scroll(&form_panel, SCROLL, 0.0, "checkbox tap does not scroll");

    // Short vertical move of 7px on a button inside an overflowing scroll still clicks.
    let mut buttons = fixed(scroll_buttons);
    let sent = buttons.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 5.0),
        touch(TouchPhase::Moved, 1, 10.0, 12.0),
        touch(TouchPhase::Ended, 1, 10.0, 12.0),
    ]);
    assert_eq!(sent, [Message::Pressed(1)]);
    assert_scroll(&buttons, SCROLL, 0.0, "button tap does not scroll");

    // Short upward move of 7px on an overflowing list still selects the tapped row.
    let mut list = list_panel();
    let sent = list.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 48.0),
        touch(TouchPhase::Moved, 1, 10.0, 41.0),
        touch(TouchPhase::Ended, 1, 10.0, 41.0),
    ]);
    assert_eq!(sent, [Message::Selected(2)]);
    assert_eq!(list.ui.focus(), Some(LIST));
    assert_scroll(&list, LIST, 0.0, "list tap does not scroll");
}

#[test]
fn dragging_a_list_past_threshold_cancels_press_scrolls_naturally_and_clamps() {
    let mut panel = list_panel();
    panel.input(&moved(5.0, 5.0));
    assert!(panel.ui.hover.is_some());
    assert_eq!(panel.ui.cursor, Cursor::Hand);

    let started = panel.input(&touch(TouchPhase::Started, 1, 10.0, 45.0));
    assert!(started.used && !started.redraw && started.messages.is_empty());

    // Dragging up by 8px crosses the threshold, clears hover, resets cursor, and scrolls +8px.
    let crossed = panel.input(&touch(TouchPhase::Moved, 1, 10.0, 37.0));
    assert!(crossed.used && crossed.redraw && crossed.messages.is_empty());
    assert_eq!(panel.ui.hover, None, "hover cleared on touch-scroll");
    assert_eq!(
        crossed.cursor,
        Cursor::Arrow,
        "cursor reset on touch-scroll"
    );
    assert_eq!(panel.ui.cursor, Cursor::Arrow);
    assert_scroll(&panel, LIST, 8.0, "crossed threshold");

    // Continue dragging up 32px more (total 40px = 2 rows).
    let dragged = panel.input(&touch(TouchPhase::Moved, 1, 10.0, 5.0));
    assert!(dragged.used && dragged.redraw && dragged.messages.is_empty());
    assert_scroll(&panel, LIST, 40.0, "dragged two rows");
    assert_eq!(first_row(&mut panel).as_deref(), Some("sym 2"));

    // Drag past the bottom edge (and outside the list rect): clamps at most = 320px.
    let bottom = panel.input(&touch(TouchPhase::Moved, 1, 10.0, -400.0));
    assert!(bottom.used && bottom.redraw);
    assert_scroll(&panel, LIST, 320.0, "clamped at bottom");
    assert_eq!(first_row(&mut panel).as_deref(), Some("sym 16"));

    // Further upward drag while clamped is used, does not redraw, and stays at 320.
    let stuck = panel.input(&touch(TouchPhase::Moved, 1, 10.0, -430.0));
    assert!(stuck.used && !stuck.redraw);
    assert_scroll(&panel, LIST, 320.0, "stays at bottom");

    // Dragging down decreases offset with no dead zone, and past top clamps at 0.
    let back = panel.input(&touch(TouchPhase::Moved, 1, 10.0, -410.0));
    assert!(back.used && back.redraw);
    assert_scroll(&panel, LIST, 300.0, "dragged down one row");
    assert_eq!(first_row(&mut panel).as_deref(), Some("sym 15"));
    assert!(panel.input(&touch(TouchPhase::Moved, 1, 10.0, 0.0)).redraw);
    assert_scroll(&panel, LIST, 0.0, "clamped at top");

    // Scroll to 40px and release: no message, no momentum, focus untouched.
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, -40.0));
    let ended = panel.input(&touch(TouchPhase::Ended, 1, 10.0, -40.0));
    assert!(ended.used && !ended.redraw && ended.messages.is_empty());
    assert_eq!(panel.ui.focus(), None);
    assert_scroll(&panel, LIST, 40.0, "no momentum after lift");
    assert_eq!(first_row(&mut panel).as_deref(), Some("sym 2"));

    // A fresh tap after scrolling selects the row now visible at that y.
    let tapped = panel.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 25.0),
        touch(TouchPhase::Ended, 2, 10.0, 25.0),
    ]);
    assert_eq!(tapped, [Message::Selected(3)]);
}

#[test]
fn dragging_a_scroll_area_and_readonly_list_cancels_child_press_and_scrolls() {
    let mut buttons = fixed(scroll_buttons);
    // Diagonal drag past threshold (6^2 + 6^2 = 72 >= 64) starting on Button 1.
    let sent = buttons.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 10.0),
        touch(TouchPhase::Moved, 1, 16.0, 4.0),
        touch(TouchPhase::Moved, 1, 16.0, -18.0),
        touch(TouchPhase::Ended, 1, 16.0, -18.0),
    ]);
    assert!(sent.is_empty(), "drag on button sends no press");
    assert_eq!(buttons.ui.focus(), None);
    assert_eq!(buttons.ui.pressed, None);
    assert_scroll(&buttons, SCROLL, 28.0, "scrolled from button drag");

    // Horizontal drag past threshold (-8px) on a button inside overflowing scroll cancels press.
    let mut horiz = fixed(scroll_buttons);
    let sent = horiz.inputs(&[
        touch(TouchPhase::Started, 1, 20.0, 10.0),
        touch(TouchPhase::Moved, 1, 12.0, 10.0),
        touch(TouchPhase::Ended, 1, 20.0, 10.0),
    ]);
    assert!(
        sent.is_empty(),
        "horizontal drag past threshold cancels tap"
    );
    assert_scroll(&horiz, SCROLL, 0.0, "horizontal drag leaves offset");

    // Read-only overflowing list still scrolls by touch.
    let mut readonly = fixed(|| {
        Widget::List(List {
            key: LIST,
            rows: rows("ro ", 10),
            selected: None,
            shown: 3,
            label: "Read only".into(),
            on_select: None,
        })
    });
    let sent = readonly.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 40.0),
        touch(TouchPhase::Moved, 1, 10.0, 20.0),
        touch(TouchPhase::Ended, 1, 10.0, 20.0),
    ]);
    assert!(sent.is_empty());
    assert_scroll(&readonly, LIST, 20.0, "read-only list scrolls");
}

#[test]
fn dragging_starting_on_steppers_or_segmented_controls_scrolls_without_firing() {
    let mut form_panel = scroll_form_panel();
    // Period Up stepper is at x = 80..100, y = 28..48.
    let sent = form_panel.inputs(&[
        touch(TouchPhase::Started, 1, 90.0, 38.0),
        touch(TouchPhase::Moved, 1, 90.0, 18.0),
        touch(TouchPhase::Ended, 1, 90.0, 18.0),
    ]);
    assert!(sent.is_empty(), "drag on stepper does not step number");
    assert_scroll(&form_panel, SCROLL, 20.0, "scrolled from stepper");
    // Segmented TIMEFRAME was at y = 76..96, now at y = 56..76; option 1 is at x = 28..56.
    let sent = form_panel.inputs(&[
        touch(TouchPhase::Started, 2, 35.0, 65.0),
        touch(TouchPhase::Moved, 2, 35.0, 45.0),
        touch(TouchPhase::Ended, 2, 35.0, 45.0),
    ]);
    assert!(sent.is_empty(), "drag on segmented control does not choose");
    assert_scroll(&form_panel, SCROLL, 40.0, "scrolled from segmented");
    assert_eq!(form_panel.ui.focus(), None);
}

#[test]
fn dragging_past_threshold_and_back_to_start_stays_in_scroll_mode() {
    let mut list = list_panel();
    let sent = list.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 50.0),
        touch(TouchPhase::Moved, 1, 10.0, 30.0),
        touch(TouchPhase::Moved, 1, 10.0, 50.0),
        touch(TouchPhase::Ended, 1, 10.0, 50.0),
    ]);
    assert!(sent.is_empty(), "returning to start does not select row");
    assert_scroll(&list, LIST, 0.0, "list returned to top");

    let mut buttons = fixed(scroll_buttons);
    let sent = buttons.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 10.0),
        touch(TouchPhase::Moved, 1, 10.0, -5.0),
        touch(TouchPhase::Moved, 1, 10.0, 10.0),
        touch(TouchPhase::Ended, 1, 10.0, 10.0),
    ]);
    assert!(sent.is_empty(), "returning to start does not click button");
    assert_scroll(&buttons, SCROLL, 0.0, "scroll returned to top");
    assert_eq!(buttons.ui.focus(), None);
}

#[test]
fn non_overflowing_scroll_and_list_do_not_hijack_drags() {
    let mut panel = Panel::new(
        Form {
            name: "abcdef".into(),
            period: 14.0,
            ..Form::default()
        },
        |state: &Form| {
            Widget::Scroll(Scroll {
                key: SCROLL,
                height: 200.0,
                child: Box::new(form(state)),
            })
        },
        super::apply,
    );
    // "abcdef" starts at x = 8, 6px/char: drag 6px right (under 8px threshold) selects "b".
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 8.0 + 6.0, 10.0),
        touch(TouchPhase::Moved, 1, 8.0 + 12.0, 10.0),
        touch(TouchPhase::Ended, 1, 8.0 + 12.0, 10.0),
    ]);
    assert_eq!(panel.input(&command("c")).copied.as_deref(), Some("b"));
    assert_scroll(&panel, SCROLL, 0.0, "non-overflowing scroll stays at 0");

    // Non-overflowing list (2 rows in 4 shown): selects on Started directly.
    let mut short = fixed(|| {
        Widget::List(List {
            key: LIST,
            rows: rows("r", 2),
            selected: None,
            shown: 4,
            label: "Short".into(),
            on_select: Some(Handler::new(Message::Selected)),
        })
    });
    let started = short.input(&touch(TouchPhase::Started, 1, 10.0, 25.0));
    assert_eq!(started.messages, [Message::Selected(1)]);
    let ended = short.input(&touch(TouchPhase::Ended, 1, 10.0, 25.0));
    assert!(ended.messages.is_empty());
}

#[test]
fn text_field_inside_overflowing_scroll_selects_horizontally_and_scrolls_vertically() {
    let mut panel = scroll_form_panel();
    // Horizontal drag (+18px right, +2px down) on NAME selects "cde" without scrolling.
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 8.0 + 12.0, 10.0),
        touch(TouchPhase::Moved, 1, 8.0 + 30.0, 12.0),
        // Once locked into text selection, a later vertical drift still selects rather than scrolls.
        touch(TouchPhase::Moved, 1, 8.0 + 36.0, 40.0),
        touch(TouchPhase::Ended, 1, 8.0 + 36.0, 40.0),
    ]);
    assert_eq!(panel.input(&command("c")).copied.as_deref(), Some("cdef"));
    assert_eq!(panel.ui.focus(), Some(NAME));
    assert_scroll(&panel, SCROLL, 0.0, "horizontal drag did not scroll");

    // Negative horizontal drag (-12px left) selects backwards without scrolling.
    panel.inputs(&[
        touch(TouchPhase::Started, 2, 8.0 + 24.0, 10.0),
        touch(TouchPhase::Moved, 2, 8.0 + 12.0, 10.0),
        touch(TouchPhase::Ended, 2, 8.0 + 12.0, 10.0),
    ]);
    assert_eq!(panel.input(&command("c")).copied.as_deref(), Some("cd"));
    assert_scroll(&panel, SCROLL, 0.0, "left drag did not scroll");

    // Exact 45-degree diagonal (|dx| == |dy| == 8) prefers scrolling.
    panel.inputs(&[
        touch(TouchPhase::Started, 3, 20.0, 10.0),
        touch(TouchPhase::Moved, 3, 28.0, 2.0),
        touch(TouchPhase::Ended, 3, 28.0, 2.0),
    ]);
    assert_scroll(&panel, SCROLL, 8.0, "45-degree diagonal scrolls");
    assert_eq!(
        panel.input(&command("c")).copied.as_deref(),
        Some("cd"),
        "selection untouched by scroll"
    );
}

#[test]
fn number_field_and_disabled_field_inside_overflowing_scroll() {
    let mut panel = scroll_form_panel();
    // Vertical drag on NumberField text box (PERIOD, at y = 28..48) scrolls without focusing it.
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 25.0, 38.0),
        touch(TouchPhase::Moved, 1, 27.0, 10.0),
        touch(TouchPhase::Ended, 1, 27.0, 10.0),
    ]);
    assert_scroll(
        &panel,
        SCROLL,
        28.0,
        "vertical drag on number field scrolls",
    );
    assert_eq!(panel.ui.focus(), None, "PERIOD was not focused");

    // Horizontal drag on NumberField text box (now at y = 0..20) selects "14".
    panel.inputs(&[
        touch(TouchPhase::Started, 2, 39.0, 10.0),
        touch(TouchPhase::Moved, 2, 51.0, 10.0),
        touch(TouchPhase::Ended, 2, 51.0, 10.0),
    ]);
    assert_eq!(panel.ui.focus(), Some(PERIOD));
    assert_eq!(panel.input(&command("c")).copied.as_deref(), Some("14"));
    assert_scroll(
        &panel,
        SCROLL,
        28.0,
        "horizontal drag on number did not scroll",
    );

    // Disabled TextField inside an overflowing Scroll does not enter text selection.
    let mut disabled = fixed(|| {
        let mut field = Widget::text_field(Key(1), "Name", "abcdef", Message::Typed);
        if let Widget::TextField(field) = &mut field {
            field.on_change = None;
        }
        Widget::Scroll(Scroll {
            key: SCROLL,
            height: 40.0,
            child: Box::new(Widget::column(vec![
                field,
                Widget::button(Key(2), "Below", Message::Pressed(2)),
                Widget::button(Key(3), "More", Message::Pressed(3)),
            ])),
        })
    });
    disabled.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 10.0),
        touch(TouchPhase::Moved, 1, 30.0, 10.0),
        touch(TouchPhase::Moved, 1, 30.0, -10.0),
        touch(TouchPhase::Ended, 1, 30.0, -10.0),
    ]);
    assert_eq!(disabled.ui.focus(), None);
    assert_scroll(
        &disabled,
        SCROLL,
        20.0,
        "disabled field falls back to scroll",
    );
}

#[test]
fn touch_cancelled_and_focus_lost_clear_state_cleanly() {
    // Cancel while Pending: no message and no scroll on subsequent events.
    let mut list = list_panel();
    let sent = list.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 45.0),
        touch(TouchPhase::Cancelled, 1, 10.0, 45.0),
        touch(TouchPhase::Moved, 1, 10.0, 5.0),
        touch(TouchPhase::Ended, 1, 10.0, 5.0),
    ]);
    assert!(sent.is_empty());
    assert_scroll(&list, LIST, 0.0, "cancelled before threshold");

    // Cancel while Scrolling: offset stays put, further moves ignored, new finger works.
    list.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 50.0),
        touch(TouchPhase::Moved, 2, 10.0, 30.0),
        touch(TouchPhase::Cancelled, 2, 10.0, 30.0),
    ]);
    assert_scroll(&list, LIST, 20.0, "offset kept on cancel");
    let after = list.input(&touch(TouchPhase::Moved, 2, 10.0, 0.0));
    assert!(!after.used && !after.redraw);
    assert_scroll(&list, LIST, 20.0, "post-cancel move ignored");
    let ended = list.input(&touch(TouchPhase::Ended, 2, 10.0, 0.0));
    assert!(!ended.used && ended.messages.is_empty());

    list.inputs(&[
        touch(TouchPhase::Started, 3, 10.0, 50.0),
        touch(TouchPhase::Moved, 3, 10.0, 30.0),
        touch(TouchPhase::Ended, 3, 10.0, 30.0),
    ]);
    assert_scroll(&list, LIST, 40.0, "fresh finger after cancel");

    // Stray TouchPhase::Cancelled does not clear an active mouse press.
    let mut buttons = fixed(crate::testing::three_buttons);
    buttons.input(&press(5.0, 5.0));
    buttons.input(&touch(TouchPhase::Cancelled, 9, 5.0, 5.0));
    assert_eq!(
        buttons.inputs(&[release(5.0, 5.0)]),
        [Message::Pressed(1)],
        "stray touch cancel left mouse press intact"
    );

    // FocusLost clears an active touch so later moves are ignored and new touches work.
    let mut scroll = fixed(scroll_buttons);
    scroll.input(&touch(TouchPhase::Started, 1, 10.0, 10.0));
    scroll.text(&TextEvent::FocusLost);
    let after_lost = scroll.inputs(&[
        touch(TouchPhase::Moved, 1, 10.0, -20.0),
        touch(TouchPhase::Ended, 1, 10.0, -20.0),
    ]);
    assert!(after_lost.is_empty());
    assert_scroll(&scroll, SCROLL, 0.0, "focus lost cleared pending touch");
    assert_eq!(
        scroll.inputs(&[
            touch(TouchPhase::Started, 2, 10.0, 10.0),
            touch(TouchPhase::Ended, 2, 10.0, 10.0),
        ]),
        [Message::Pressed(1)]
    );
}

#[test]
fn second_finger_is_ignored_while_first_finger_is_active() {
    let mut list = list_panel();
    list.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 60.0),
        touch(TouchPhase::Moved, 1, 10.0, 40.0),
    ]);
    assert_scroll(&list, LIST, 20.0, "first finger scrolled");

    // Finger 2 starts, moves wildly, cancels, and ends: all ignored, no jump.
    for event in [
        touch(TouchPhase::Started, 2, 10.0, 10.0),
        touch(TouchPhase::Moved, 2, 10.0, 200.0),
        touch(TouchPhase::Cancelled, 2, 10.0, 200.0),
        touch(TouchPhase::Ended, 2, 10.0, 200.0),
    ] {
        let resp = list.input(&event);
        assert!(
            !resp.used && !resp.redraw && resp.messages.is_empty(),
            "second finger ignored: {event:?}"
        );
        assert_scroll(&list, LIST, 20.0, "second finger did not move scroll");
    }

    // Finger 1 continues from y = 40 without jumping.
    list.input(&touch(TouchPhase::Moved, 1, 10.0, 30.0));
    assert_scroll(&list, LIST, 30.0, "first finger kept dragging");
    list.input(&touch(TouchPhase::Ended, 1, 10.0, 30.0));

    // After finger 1 ends, finger 2 can drag normally.
    list.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 50.0),
        touch(TouchPhase::Moved, 2, 10.0, 30.0),
        touch(TouchPhase::Ended, 2, 10.0, 30.0),
    ]);
    assert_scroll(&list, LIST, 50.0, "second finger works after first lifts");

    // Second finger also ignored during a non-scrollable button Press.
    let mut buttons = fixed(crate::testing::three_buttons);
    buttons.input(&touch(TouchPhase::Started, 1, 5.0, 5.0));
    buttons.inputs(&[
        touch(TouchPhase::Started, 2, 5.0, 60.0),
        touch(TouchPhase::Cancelled, 2, 5.0, 60.0),
        touch(TouchPhase::Ended, 2, 5.0, 60.0),
    ]);
    assert_eq!(
        buttons.inputs(&[touch(TouchPhase::Ended, 1, 5.0, 5.0)]),
        [Message::Pressed(1)]
    );
}

#[test]
fn nested_scrollables_scroll_inner_first_then_outer() {
    // Inner list: 4 rows of 20px = 80px content, 2 shown = 40px viewport (most = 40).
    // Outer scroll: height = 60px, child = inner list + 4 buttons (overflows).
    let mut panel = fixed(|| {
        Widget::Scroll(Scroll {
            key: SCROLL,
            height: 60.0,
            child: Box::new(Widget::column(vec![
                Widget::List(List {
                    key: INNER_LIST,
                    rows: rows("in ", 4),
                    selected: None,
                    shown: 2,
                    label: "Inner".into(),
                    on_select: Some(Handler::new(Message::Selected)),
                }),
                Widget::button(Key(1), "One", Message::Pressed(1)),
                Widget::button(Key(2), "Two", Message::Pressed(2)),
                Widget::button(Key(3), "Three", Message::Pressed(3)),
                Widget::button(Key(4), "Four", Message::Pressed(4)),
            ])),
        })
    });

    // Touch inside inner list and drag up 20px: inner moves, outer stays 0.
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 30.0),
        touch(TouchPhase::Moved, 1, 10.0, 10.0),
    ]);
    assert_scroll(&panel, INNER_LIST, 20.0, "inner scrolls first");
    assert_scroll(&panel, SCROLL, 0.0, "outer waits");

    // Drag up 20px more: inner hits its bottom (40px), outer still 0.
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, -10.0));
    assert_scroll(&panel, INNER_LIST, 40.0, "inner reaches bottom");
    assert_scroll(&panel, SCROLL, 0.0, "outer still at top");

    // Drag up 25px more: inner is at its boundary, so outer scrolls 25px.
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, -35.0));
    assert_scroll(&panel, INNER_LIST, 40.0, "inner stays at bottom");
    assert_scroll(&panel, SCROLL, 25.0, "outer takes over");

    // Drag down 40px: inner scrolls back to top (0px) first, then next down scrolls outer.
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, 5.0));
    assert_scroll(&panel, INNER_LIST, 0.0, "inner back to top");
    assert_scroll(&panel, SCROLL, 25.0, "outer stays at 25");
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, 20.0));
    assert_scroll(&panel, INNER_LIST, 0.0, "inner stays at top");
    assert_scroll(&panel, SCROLL, 10.0, "outer scrolls back");

    let ended = panel.input(&touch(TouchPhase::Ended, 1, 10.0, 20.0));
    assert!(ended.messages.is_empty());
}

#[test]
fn non_overflowing_list_inside_overflowing_scroll_drags_outer() {
    let mut flat_inner = fixed(|| {
        Widget::Scroll(Scroll {
            key: SCROLL,
            height: 60.0,
            child: Box::new(Widget::column(vec![
                Widget::List(List {
                    key: INNER_LIST,
                    rows: rows("fit ", 2),
                    selected: None,
                    shown: 2,
                    label: "Fits".into(),
                    on_select: Some(Handler::new(Message::Selected)),
                }),
                Widget::button(Key(1), "One", Message::Pressed(1)),
                Widget::button(Key(2), "Two", Message::Pressed(2)),
                Widget::button(Key(3), "Three", Message::Pressed(3)),
            ])),
        })
    });
    let sent = flat_inner.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 30.0),
        touch(TouchPhase::Moved, 1, 10.0, 10.0),
        touch(TouchPhase::Ended, 1, 10.0, 10.0),
    ]);
    assert!(sent.is_empty());
    assert_scroll(&flat_inner, INNER_LIST, 0.0, "flat inner cannot scroll");
    assert_scroll(&flat_inner, SCROLL, 20.0, "outer scroll moves");
}

#[test]
fn dropdown_popover_picks_on_touch_and_closes_when_scroll_drags() {
    let mut panel = scroll_form_panel();
    panel.area.height = 260.0;
    // Scroll down so dropdown SOURCE (y = 104..124) is visible at y = 32..52.
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 70.0),
        touch(TouchPhase::Moved, 1, 10.0, -10.0),
        touch(TouchPhase::Ended, 1, 10.0, -10.0),
    ]);
    assert_scroll(&panel, SCROLL, 72.0, "clamped to max scroll");
    let sent = panel.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 40.0),
        touch(TouchPhase::Ended, 2, 10.0, 40.0),
    ]);
    assert!(sent.is_empty());
    assert_eq!(panel.ui.focus(), Some(SOURCE));
    assert_eq!(
        panel.view().popover.map(|p| p.rect),
        Some(rect(0.0, 52.0, 58.0, 88.0))
    );

    // Touching an option inside the popover (which overlaps the scroll area) picks it directly.
    let picked = panel.inputs(&[
        touch(TouchPhase::Started, 3, 10.0, 80.0),
        touch(TouchPhase::Ended, 3, 10.0, 80.0),
    ]);
    assert_eq!(picked, [Message::Selected(1)]);
    assert_eq!(panel.view().popover, None);

    // Reopen dropdown, then touch-drag inside the scroll area outside the popover: closes it.
    panel.inputs(&[
        touch(TouchPhase::Started, 4, 10.0, 40.0),
        touch(TouchPhase::Ended, 4, 10.0, 40.0),
    ]);
    assert!(panel.view().popover.is_some());
    let started = panel.input(&touch(TouchPhase::Started, 5, 150.0, 30.0));
    assert!(started.used);
    let moved_resp = panel.input(&touch(TouchPhase::Moved, 5, 150.0, 42.0));
    assert!(moved_resp.used && moved_resp.redraw && moved_resp.messages.is_empty());
    assert_eq!(panel.view().popover, None, "popover closed on touch-scroll");
    assert_scroll(&panel, SCROLL, 60.0, "scrolled back 12px");
    panel.input(&touch(TouchPhase::Ended, 5, 150.0, 42.0));
    assert_eq!(panel.state.source, 1);
    assert_ne!(panel.ui.focus(), Some(APPLY));
    assert_ne!(panel.ui.focus(), Some(TIMEFRAME));
}

#[test]
fn non_finite_touch_moves_are_ignored_without_corrupting_scroll() {
    let bad_points = [
        (f32::NAN, 30.0),
        (10.0, f32::NAN),
        (f32::INFINITY, 30.0),
        (10.0, f32::NEG_INFINITY),
    ];

    // Non-finite moves while Pending leave Pending intact.
    let mut panel = list_panel();
    panel.input(&touch(TouchPhase::Started, 1, 10.0, 50.0));
    for (x, y) in bad_points {
        let resp = panel.input(&touch(TouchPhase::Moved, 1, x, y));
        assert!(!resp.used && !resp.redraw, "ignored bad point ({x}, {y})");
        assert_scroll(&panel, LIST, 0.0, "bad pending move");
    }
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, 30.0));
    assert_scroll(&panel, LIST, 20.0, "valid move after bad pending moves");

    // Non-finite moves while Scrolling keep last_y and offset intact.
    for (x, y) in bad_points {
        let resp = panel.input(&touch(TouchPhase::Moved, 1, x, y));
        assert!(!resp.used && !resp.redraw, "ignored bad point ({x}, {y})");
        assert_scroll(&panel, LIST, 20.0, "bad scrolling move");
    }
    panel.input(&touch(TouchPhase::Moved, 1, 10.0, 20.0));
    assert_scroll(&panel, LIST, 30.0, "valid move relative to last finite y");
    panel.input(&touch(TouchPhase::Ended, 1, 10.0, 20.0));
}

#[test]
fn removing_a_scrollable_mid_touch_drops_its_target() {
    let mut panel = Panel::new(
        true,
        |with_scroll: &bool| {
            if *with_scroll {
                scroll_buttons()
            } else {
                Widget::button(Key(99), "Replacement", Message::Pressed(99))
            }
        },
        |_, _| {},
    );

    // Pending touch: scroll disappears before Ended -> replacement button is NOT clicked,
    // intermediate moves are consumed, and a second finger cannot take over until lift.
    panel.input(&touch(TouchPhase::Started, 1, 10.0, 10.0));
    panel.state = false;
    panel.view();
    let moved_ignored = panel.input(&touch(TouchPhase::Moved, 1, 10.0, 5.0));
    assert!(moved_ignored.used && !moved_ignored.redraw && moved_ignored.messages.is_empty());
    let second = panel.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 10.0),
        touch(TouchPhase::Ended, 2, 10.0, 10.0),
    ]);
    assert!(second.is_empty(), "second finger ignored while held");
    let ended = panel.input(&touch(TouchPhase::Ended, 1, 10.0, 10.0));
    assert!(
        ended.used && ended.messages.is_empty(),
        "gone scroll must not click replacement"
    );
    assert_eq!(
        panel.inputs(&[
            touch(TouchPhase::Started, 3, 10.0, 10.0),
            touch(TouchPhase::Ended, 3, 10.0, 10.0),
        ]),
        [Message::Pressed(99)],
        "fresh touch clicks replacement after ignored finger lifts"
    );

    // Scrolling touch: scroll disappears and reappears mid-drag -> stale target was dropped.
    panel.state = true;
    panel.view();
    panel.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 20.0),
        touch(TouchPhase::Moved, 2, 10.0, 5.0),
    ]);
    assert_scroll(&panel, SCROLL, 15.0, "scrolled before removal");
    panel.state = false;
    panel.view();
    panel.state = true;
    panel.view();
    panel.input(&touch(TouchPhase::Moved, 2, 10.0, -10.0));
    assert_scroll(
        &panel,
        SCROLL,
        0.0,
        "reappeared scroll is not dragged by old touch",
    );
    panel.input(&touch(TouchPhase::Ended, 2, 10.0, -10.0));
}

#[test]
fn mouse_pointer_and_wheel_stay_independent_of_touch_scroll() {
    let mut panel = scroll_form_panel();
    // Mouse drag vertically/diagonally on NAME selects immediately without scrolling.
    panel.inputs(&[
        press(8.0 + 6.0, 10.0),
        moved(8.0 + 18.0, 40.0),
        release(8.0 + 18.0, 40.0),
    ]);
    assert_eq!(panel.input(&command("c")).copied.as_deref(), Some("bc"));
    assert_scroll(&panel, SCROLL, 0.0, "mouse drag does not touch-scroll");

    // Wheel and touch share the same scroll offset cleanly.
    assert!(panel.input(&wheel(10.0, 10.0, -1.0)).used);
    assert_scroll(&panel, SCROLL, 20.0, "wheel scrolled");
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 50.0),
        touch(TouchPhase::Moved, 1, 10.0, 35.0),
        touch(TouchPhase::Ended, 1, 10.0, 35.0),
    ]);
    assert_scroll(&panel, SCROLL, 35.0, "touch added to wheel offset");
    assert!(panel.input(&wheel(10.0, 10.0, 1.0)).used);
    assert_scroll(&panel, SCROLL, 15.0, "wheel backed off touch offset");
}

#[test]
fn drag_scroll_into_bound_with_open_dropdown_still_requests_redraw() {
    let mut panel = Panel::new(
        0_usize,
        |&selected: &usize| {
            Widget::Scroll(Scroll {
                key: SCROLL,
                height: 40.0,
                child: Box::new(Widget::column(vec![
                    Widget::dropdown(
                        SOURCE,
                        "Source",
                        strings(&["close", "open", "high", "low"]),
                        selected,
                        Message::Selected,
                    ),
                    Widget::button(Key(1), "One", Message::Pressed(1)),
                    Widget::button(Key(2), "Two", Message::Pressed(2)),
                    Widget::button(Key(3), "Three", Message::Pressed(3)),
                ])),
            })
        },
        |state, message| {
            if let Message::Selected(i) = message {
                *state = i;
            }
        },
    );
    panel.area.height = 200.0;
    // Open dropdown while scroll offset is 0 and hover is None.
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 10.0),
        touch(TouchPhase::Ended, 1, 10.0, 10.0),
    ]);
    assert!(panel.view().popover.is_some());
    assert_eq!(panel.ui.hover, None);
    assert_scroll(&panel, SCROLL, 0.0, "at top bound");

    // Drag DOWN (past 0.0 bound) outside the popover: offset stays 0, hover was already None,
    // so closing the dropdown is the sole reason `redraw` must be true.
    panel.input(&touch(TouchPhase::Started, 2, 150.0, 10.0));
    let dragged = panel.input(&touch(TouchPhase::Moved, 2, 150.0, 30.0));
    assert!(dragged.used && dragged.redraw && dragged.messages.is_empty());
    assert_eq!(panel.view().popover, None, "dropdown closed at bound");
    assert_scroll(&panel, SCROLL, 0.0, "still clamped at 0");
    panel.input(&touch(TouchPhase::Ended, 2, 150.0, 30.0));

    // Reopen and verify the same redraw on a fast swipe (`Started` -> `Ended` without `Moved`).
    panel.inputs(&[
        touch(TouchPhase::Started, 3, 10.0, 10.0),
        touch(TouchPhase::Ended, 3, 10.0, 10.0),
    ]);
    assert!(panel.view().popover.is_some());
    panel.input(&touch(TouchPhase::Started, 4, 150.0, 10.0));
    let swiped = panel.input(&touch(TouchPhase::Ended, 4, 150.0, 30.0));
    assert!(swiped.used && swiped.redraw && swiped.messages.is_empty());
    assert_eq!(panel.view().popover, None, "fast swipe closed dropdown");
}

#[test]
fn fast_swipe_on_list_button_segmented_and_dropdown_scrolls_without_firing() {
    // Fast vertical swipe on overflowing List: scrolls, clears hover & cursor, emits no select.
    let mut list = list_panel();
    list.input(&moved(5.0, 5.0));
    assert!(list.ui.hover.is_some());
    assert_eq!(list.ui.cursor, Cursor::Hand);
    list.input(&touch(TouchPhase::Started, 1, 10.0, 50.0));
    let ended = list.input(&touch(TouchPhase::Ended, 1, 10.0, 30.0));
    assert!(ended.used && ended.redraw && ended.messages.is_empty());
    assert_eq!(list.ui.hover, None);
    assert_eq!(ended.cursor, Cursor::Arrow);
    assert_eq!(list.ui.cursor, Cursor::Arrow);
    assert_eq!(list.ui.focus(), None);
    assert_scroll(&list, LIST, 20.0, "fast swipe scrolled list");

    // Fast vertical and horizontal swipes on Button inside overflowing Scroll do not click.
    let mut buttons = fixed(scroll_buttons);
    let sent = buttons.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 10.0),
        touch(TouchPhase::Ended, 1, 10.0, -10.0),
    ]);
    assert!(sent.is_empty(), "fast swipe on button emits no click");
    assert_eq!(buttons.ui.focus(), None);
    assert_scroll(&buttons, SCROLL, 20.0, "fast swipe scrolled buttons");

    let mut horiz = fixed(scroll_buttons);
    horiz.input(&touch(TouchPhase::Started, 1, 20.0, 10.0));
    let ended = horiz.input(&touch(TouchPhase::Ended, 1, 12.0, 10.0));
    assert!(ended.used && ended.messages.is_empty());
    assert_eq!(horiz.ui.focus(), None);
    assert_scroll(&horiz, SCROLL, 0.0, "horizontal fast swipe does not scroll");

    // Fast vertical swipe on Segmented and Dropdown scrolls without choosing or opening popover.
    let mut form_panel = scroll_form_panel();
    let sent = form_panel.inputs(&[
        touch(TouchPhase::Started, 1, 35.0, 78.0),
        touch(TouchPhase::Ended, 1, 35.0, 58.0),
    ]);
    assert!(sent.is_empty(), "fast swipe on segmented emits no choice");
    assert_eq!(form_panel.ui.focus(), None);
    assert_scroll(&form_panel, SCROLL, 20.0, "fast swipe from segmented");

    form_panel.area.height = 260.0;
    form_panel.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 70.0),
        touch(TouchPhase::Ended, 2, 10.0, 0.0),
    ]);
    assert_scroll(&form_panel, SCROLL, 72.0, "clamped at bottom");
    let sent = form_panel.inputs(&[
        touch(TouchPhase::Started, 3, 10.0, 40.0),
        touch(TouchPhase::Ended, 3, 10.0, 60.0),
    ]);
    assert!(sent.is_empty());
    assert_eq!(form_panel.view().popover, None, "dropdown stayed closed");
    assert_eq!(form_panel.ui.focus(), None);
    assert_scroll(&form_panel, SCROLL, 52.0, "fast swipe from dropdown");
}

#[test]
fn fast_swipe_on_text_field_selects_horizontally_and_scrolls_diagonally() {
    let mut field_panel = scroll_form_panel();
    field_panel.inputs(&[
        touch(TouchPhase::Started, 1, 8.0 + 12.0, 10.0),
        touch(TouchPhase::Ended, 1, 8.0 + 30.0, 12.0),
    ]);
    assert_eq!(field_panel.ui.focus(), Some(NAME));
    assert_eq!(
        field_panel.input(&command("c")).copied.as_deref(),
        Some("cde")
    );
    assert_scroll(&field_panel, SCROLL, 0.0, "fast horizontal swipe selected");

    // Exact 45-degree fast swipe on TextField prefers scrolling over text selection.
    field_panel.inputs(&[
        touch(TouchPhase::Started, 2, 20.0, 10.0),
        touch(TouchPhase::Ended, 2, 28.0, 2.0),
    ]);
    assert_scroll(&field_panel, SCROLL, 8.0, "45-degree fast swipe scrolled");
    assert_eq!(
        field_panel.input(&command("c")).copied.as_deref(),
        Some("cde"),
        "45-degree fast swipe kept prior selection"
    );
}

#[test]
fn non_finite_touch_ended_in_pending_does_not_press() {
    let bad_points = [
        (f32::NAN, f32::NAN),
        (f32::NAN, 30.0),
        (10.0, f32::NAN),
        (f32::INFINITY, 30.0),
        (10.0, f32::NEG_INFINITY),
    ];
    let mut panel = list_panel();
    for (i, (x, y)) in bad_points.into_iter().enumerate() {
        let finger = u64::try_from(i + 1).expect("small index");
        panel.input(&touch(TouchPhase::Started, finger, 10.0, 45.0));
        let ended = panel.input(&touch(TouchPhase::Ended, finger, x, y));
        assert!(
            !ended.used && !ended.redraw && ended.messages.is_empty(),
            "non-finite Ended ({x}, {y}) ignored"
        );
        assert_eq!(panel.ui.focus(), None);
        assert_scroll(&panel, LIST, 0.0, "non-finite Ended left scroll at 0");
    }
    // A valid tap afterwards works because the bad Ended still released the active touch slot.
    let tapped = panel.inputs(&[
        touch(TouchPhase::Started, 99, 10.0, 45.0),
        touch(TouchPhase::Ended, 99, 10.0, 45.0),
    ]);
    assert_eq!(tapped, [Message::Selected(2)]);
}

#[test]
fn repeated_started_for_same_finger_resets_cleanly() {
    // Missed Ended while Scrolling: same finger starts again and completes a tap cleanly.
    let mut list = list_panel();
    list.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 50.0),
        touch(TouchPhase::Moved, 1, 10.0, 30.0),
    ]);
    assert_scroll(&list, LIST, 20.0, "first gesture scrolled");
    let tapped = list.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 25.0),
        touch(TouchPhase::Ended, 1, 10.0, 25.0),
    ]);
    assert_eq!(tapped, [Message::Selected(2)], "same finger reset to tap");
    assert_scroll(&list, LIST, 20.0, "reset tap did not jump scroll");

    // Missed Ended while in TouchMode::Press on Button 1: duplicate Started on empty space clears
    // `pressed` so lifting over Button 1 does not click it.
    let mut buttons = fixed(crate::testing::three_buttons);
    buttons.input(&touch(TouchPhase::Started, 1, 5.0, 5.0));
    assert_eq!(buttons.ui.pressed, Some(Key(1)));
    buttons.input(&touch(TouchPhase::Started, 1, 190.0, 190.0));
    assert_eq!(
        buttons.ui.pressed, None,
        "duplicate Started from Press cleared stale pressed"
    );
    assert!(
        buttons
            .inputs(&[touch(TouchPhase::Ended, 1, 5.0, 5.0)])
            .is_empty(),
        "lift after reset on empty space does not click old button"
    );

    // Duplicate Started from Pending does NOT clobber an unrelated held mouse press.
    let mut mixed = fixed(|| {
        Widget::column(vec![
            Widget::button(OUTSIDE, "Outside", Message::Pressed(100)),
            scroll_buttons(),
        ])
    });
    mixed.input(&press(10.0, 10.0));
    assert_eq!(mixed.ui.pressed, Some(OUTSIDE));
    mixed.input(&touch(TouchPhase::Started, 1, 10.0, 40.0));
    mixed.input(&touch(TouchPhase::Started, 1, 10.0, 45.0));
    assert_eq!(
        mixed.ui.pressed,
        Some(OUTSIDE),
        "duplicate Pending Started kept mouse press"
    );
    assert_eq!(
        mixed.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );
}

#[test]
fn nested_scroll_inside_scroll_hands_off_at_bounds() {
    let mut panel = fixed(|| {
        Widget::Scroll(Scroll {
            key: SCROLL,
            height: 80.0,
            child: Box::new(Widget::column(vec![
                Widget::Scroll(Scroll {
                    key: INNER_SCROLL,
                    height: 40.0,
                    child: Box::new(Widget::column(
                        (1..=4_u32)
                            .map(|n| Widget::button(Key(u64::from(n)), "In", Message::Pressed(n)))
                            .collect(),
                    )),
                }),
                Widget::button(Key(10), "Out 1", Message::Pressed(10)),
                Widget::button(Key(11), "Out 2", Message::Pressed(11)),
                Widget::button(Key(12), "Out 3", Message::Pressed(12)),
                Widget::button(Key(13), "Out 4", Message::Pressed(13)),
            ])),
        })
    });

    // Touch inside INNER_SCROLL (y = 0..40) and drag up 20px: inner moves, outer stays 0.
    let mut sent = panel.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 30.0),
        touch(TouchPhase::Moved, 1, 10.0, 10.0),
    ]);
    assert_scroll(&panel, INNER_SCROLL, 20.0, "inner scroll moves first");
    assert_scroll(&panel, SCROLL, 0.0, "outer scroll waits");

    // Drag up to inner max (4 buttons * 20px + 3 * 8px gaps = 104px, viewport 40px => most = 64).
    sent.extend(panel.inputs(&[touch(TouchPhase::Moved, 1, 10.0, -34.0)]));
    assert_scroll(&panel, INNER_SCROLL, 64.0, "inner reaches bottom");
    assert_scroll(&panel, SCROLL, 0.0, "outer still at top");

    // Drag up 24px more: inner is clamped, so outer takes over.
    sent.extend(panel.inputs(&[touch(TouchPhase::Moved, 1, 10.0, -58.0)]));
    assert_scroll(&panel, INNER_SCROLL, 64.0, "inner stays at bottom");
    assert_scroll(&panel, SCROLL, 24.0, "outer takes over");

    // Drag back down 64px: inner returns to 0 first, then next 14px scrolls outer.
    sent.extend(panel.inputs(&[touch(TouchPhase::Moved, 1, 10.0, 6.0)]));
    assert_scroll(&panel, INNER_SCROLL, 0.0, "inner back to top");
    assert_scroll(&panel, SCROLL, 24.0, "outer stays at 24");
    sent.extend(panel.inputs(&[
        touch(TouchPhase::Moved, 1, 10.0, 20.0),
        touch(TouchPhase::Ended, 1, 10.0, 20.0),
    ]));
    assert_scroll(&panel, INNER_SCROLL, 0.0, "inner stays at top");
    assert_scroll(&panel, SCROLL, 10.0, "outer backed off");
    assert!(sent.is_empty(), "nested scroll drag fires no child buttons");
}

#[test]
fn short_taps_on_text_field_stepper_and_segmented_inside_overflowing_scroll() {
    let mut panel = scroll_form_panel();

    // Short tap on TextField NAME ("abcdef" at x = 8, 6px/char): start at char 2 (x = 20), nudge
    // 4px right (under threshold) -> caret lands at `start` (index 2), not `end` (index 3).
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 8.0 + 12.0, 10.0),
        touch(TouchPhase::Moved, 1, 8.0 + 16.0, 10.0),
        touch(TouchPhase::Ended, 1, 8.0 + 16.0, 10.0),
    ]);
    assert_eq!(panel.ui.focus(), Some(NAME));
    assert_scroll(&panel, SCROLL, 0.0, "field tap does not scroll");
    assert_eq!(
        panel.text(&TextEvent::Commit("X".into())).messages,
        [Message::Typed("abXcdef".into())],
        "caret placed at tap start point"
    );

    // Short tap on NumberField Up stepper (x = 85..101, y = 28..48) steps PERIOD from 14 to 15.
    let stepped = panel.inputs(&[
        touch(TouchPhase::Started, 2, 90.0, 38.0),
        touch(TouchPhase::Ended, 2, 90.0, 38.0),
    ]);
    assert_eq!(stepped, [Message::Number(15.0)]);
    assert_eq!(panel.ui.focus(), Some(PERIOD));
    assert_scroll(&panel, SCROLL, 0.0, "stepper tap does not scroll");

    // Short tap on Segmented TIMEFRAME option 1 (x = 28..56, y = 76..80 visible) chooses 1.
    let chose = panel.inputs(&[
        touch(TouchPhase::Started, 3, 35.0, 78.0),
        touch(TouchPhase::Ended, 3, 35.0, 78.0),
    ]);
    assert_eq!(chose, [Message::Chose(1)]);
    assert_eq!(panel.ui.focus(), Some(TIMEFRAME));
    assert_scroll(&panel, SCROLL, 0.0, "segmented tap does not scroll");
}

fn mixed_mouse_and_scroll_panel() -> Panel<Form> {
    Panel::new(
        Form {
            name: "abcdef".into(),
            period: 14.0,
            ..Form::default()
        },
        |state: &Form| {
            Widget::column(vec![
                Widget::button(OUTSIDE, "Outside", Message::Pressed(100)),
                Widget::Scroll(Scroll {
                    key: SCROLL,
                    height: 80.0,
                    child: Box::new(Widget::column(vec![
                        Widget::text_field(NAME, "Name", state.name.clone(), Message::Typed),
                        Widget::button(Key(2), "Inside", Message::Pressed(2)),
                        Widget::button(Key(3), "Three", Message::Pressed(3)),
                        Widget::button(Key(4), "Four", Message::Pressed(4)),
                        Widget::button(Key(5), "Five", Message::Pressed(5)),
                    ])),
                }),
            ])
        },
        super::apply,
    )
}

#[test]
fn held_mouse_press_survives_touch_cancel_and_scroll() {
    let mut panel = mixed_mouse_and_scroll_panel();
    // OUTSIDE sits at y = 0..20, SCROLL starts at y = 24..104.
    panel.input(&press(10.0, 10.0));
    panel.inputs(&[
        touch(TouchPhase::Started, 1, 10.0, 60.0),
        touch(TouchPhase::Cancelled, 1, 10.0, 60.0),
    ]);
    assert_eq!(
        panel.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );

    panel.input(&press(10.0, 10.0));
    panel.inputs(&[
        touch(TouchPhase::Started, 2, 10.0, 70.0),
        touch(TouchPhase::Moved, 2, 10.0, 50.0),
        touch(TouchPhase::Cancelled, 2, 10.0, 50.0),
    ]);
    assert_scroll(&panel, SCROLL, 20.0, "touch scrolled while mouse held");
    assert_eq!(
        panel.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );

    panel.input(&press(10.0, 10.0));
    panel.inputs(&[
        touch(TouchPhase::Started, 3, 10.0, 50.0),
        touch(TouchPhase::Moved, 3, 10.0, 70.0),
        touch(TouchPhase::Ended, 3, 10.0, 70.0),
    ]);
    assert_scroll(&panel, SCROLL, 0.0, "touch scrolled back while mouse held");
    assert_eq!(
        panel.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );

    // Cancelling a TouchMode::Press touch DOES clear its own `pressed`.
    panel.input(&touch(TouchPhase::Started, 7, 10.0, 10.0));
    assert_eq!(panel.ui.pressed, Some(OUTSIDE));
    panel.input(&touch(TouchPhase::Cancelled, 7, 10.0, 10.0));
    assert_eq!(panel.ui.pressed, None, "Press cancel cleared touch pressed");
    assert!(panel.inputs(&[release(10.0, 10.0)]).is_empty());
}

#[test]
fn held_mouse_press_survives_pending_touch_taps_and_field_swipe() {
    let mut panel = mixed_mouse_and_scroll_panel();
    // Touch short-taps empty space inside Scroll (right of Inside button): mouse press intact.
    panel.input(&press(10.0, 10.0));
    panel.inputs(&[
        touch(TouchPhase::Started, 4, 180.0, 60.0),
        touch(TouchPhase::Ended, 4, 180.0, 60.0),
    ]);
    assert_eq!(
        panel.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );

    // Touch short-taps Inside button (y = 52..72) while mouse holds OUTSIDE: both fire.
    panel.input(&press(10.0, 10.0));
    let inside = panel.inputs(&[
        touch(TouchPhase::Started, 5, 10.0, 60.0),
        touch(TouchPhase::Ended, 5, 10.0, 60.0),
    ]);
    assert_eq!(inside, [Message::Pressed(2)]);
    assert_eq!(
        panel.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );

    // Touch fast horizontal swipe on TextField inside Scroll (y = 26..46) keeps mouse press.
    panel.input(&press(10.0, 10.0));
    panel.inputs(&[
        touch(TouchPhase::Started, 6, 10.0 + 12.0, 36.0),
        touch(TouchPhase::Ended, 6, 10.0 + 30.0, 36.0),
    ]);
    assert_eq!(
        panel.inputs(&[release(10.0, 10.0)]),
        [Message::Pressed(100)]
    );
}

#[test]
fn touch_started_inside_overflowing_scroll_ends_ime_composing() {
    let mut panel = scroll_form_panel();
    panel.inputs(&[press(8.0 + 36.0, 10.0), release(8.0 + 36.0, 10.0)]);
    assert_eq!(panel.ui.focus(), Some(NAME));
    panel.text(&TextEvent::Preedit {
        text: "zz".into(),
        cursor: Some((2, 2)),
    });
    assert!(
        texts(&panel.view().commands)
            .iter()
            .any(|t| t == "abcdefzz")
    );

    // Touch starting inside the overflowing scroll clears preedit immediately and asks for redraw.
    let started = panel.input(&touch(TouchPhase::Started, 1, 10.0, 60.0));
    assert!(started.used && started.redraw, "preedit cleared on Started");
    assert!(texts(&panel.view().commands).iter().any(|t| t == "abcdef"));

    // Drag to scroll and lift; Backspace works immediately rather than being swallowed as IME.
    panel.inputs(&[
        touch(TouchPhase::Moved, 1, 10.0, 30.0),
        touch(TouchPhase::Ended, 1, 10.0, 30.0),
    ]);
    assert_scroll(&panel, SCROLL, 30.0, "scrolled after ending preedit");
    assert_eq!(
        panel.input(&key(NamedKey::Backspace)).messages,
        [Message::Typed("abcde".into())]
    );
}
