//! Tests of the keyboard in the list, on a page and in a question about a removal.

use std::time::Duration;

use achart_chart::testing::leaves;
use achart_draw::input::{Button, Input, KeyEvent, PointerAction, PointerEvent, TextEvent};
use achart_draw::theme::{ColorToken, Layer, LengthToken, Theme, Token, Value};
use achart_draw::{Command, Length, Point, Rect};
use achart_view::{Shape, Target};

use super::super::super::layout::Screen;
use super::super::super::layout::tests::{bounds, center_of, measure, on_panel};
use super::super::bundled::{RESTORE_DEFAULTS, row_control};
use super::super::page::{ACT, BACK};
use super::super::tests::{bundled, dependent, later, listed};
use super::super::{
    BundledRow, BundledState, CLOSE, ConfirmLevel, KEEP, ManagerRequest, REMOVE_ANYWAY,
};
use super::*;
use crate::LogicalSize;
use crate::install::Listed;
use crate::install::fixtures::{FEED_1, PLAIN, TRADER, encoded};

mod place;
mod view;

const TALL: LogicalSize<u32> = LogicalSize {
    width: 800,
    height: 900,
};
/// A window too low for all of the list.
const LOW: LogicalSize<u32> = LogicalSize {
    width: 800,
    height: 190,
};

/// One bundled plugin whose removal its row confirms, then `test.plain`, the feed and the trader.
fn manager() -> PluginManager {
    let candles = BundledRow {
        confirm: ConfirmLevel::Ask,
        ..bundled("app.candles", &[], false)
    };
    PluginManager::new(&installed()).with_bundled(vec![candles])
}

fn installed() -> Vec<Listed> {
    [
        encoded!(PLAIN).as_slice(),
        &encoded!(FEED_1),
        &encoded!(TRADER),
    ]
    .map(|manifest| listed(manifest, Some(Vec::new()), None))
    .into()
}

fn draw(manager: &PluginManager, size: LogicalSize<u32>) -> Screen {
    manager.draw(&Theme::default(), size, measure())
}

fn event(named: NamedKey) -> KeyEvent {
    KeyEvent {
        key: Key::Named(named),
        unmodified: Key::Named(named),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    }
}

fn send_at(manager: &mut PluginManager, event: KeyEvent, now: Duration) -> ManagerResponse {
    let input = Input::Key(event);
    manager.input(&input, now, &Theme::default(), TALL, measure())
}

fn press(manager: &mut PluginManager, named: NamedKey) -> ManagerResponse {
    send_at(manager, event(named), later())
}

/// The plugins' rows that are marked, by their buttons: those with a bar in the accent colour.
fn marked(manager: &PluginManager) -> Vec<ControlId> {
    marked_on(&draw(manager, TALL))
}

fn marked_on(screen: &Screen) -> Vec<ControlId> {
    let bars: Vec<Rect> = leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::FillRects { color, rects } if *color == on_panel(ColorToken::Accent) => {
                rects.first().copied()
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    let is_marked = |place: &Rect| {
        let middle = place.y + place.height / 2.0;
        let is_beside = |bar: &Rect| bar.y < middle && middle < bar.y + bar.height;
        bars.iter().any(|bar| bar.width > 1.0 && is_beside(bar))
    };
    let items = screen.items.iter();
    items
        .filter(|(_, place)| is_marked(place))
        .map(|&(id, _)| id)
        .collect()
}

/// What the rings on `screen` are around: their bounds.
fn rings(screen: &Screen) -> Vec<Rect> {
    let drawn = leaves(&screen.commands).into_iter();
    drawn
        .filter_map(|command| match command {
            Command::Polyline { stroke, points }
                if stroke.color == on_panel(ColorToken::Focus)
                    && stroke.width == Length::Token(LengthToken::FocusWidth) =>
            {
                Some(bounds(points.iter().copied()))
            }
            Command::Polyline { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

fn rect_of(screen: &Screen, id: ControlId) -> Option<Rect> {
    let shape = screen
        .controls
        .iter()
        .find(|shape| shape.target == Target::Control(id))?;
    let Shape::Rect(rect) = shape.shape else {
        return None;
    };
    Some(rect)
}

/// The buttons of the four rows, from the top.
fn buttons() -> [ControlId; 4] {
    [row_control(0), row_ids(0).1, row_ids(1).1, row_ids(2).1]
}

#[test]
fn the_arrows_mark_one_plugin_after_the_other() {
    let mut manager = manager();
    assert_eq!(marked(&manager), []);
    for button in buttons() {
        assert!(press(&mut manager, NamedKey::ArrowDown).redraw);
        assert_eq!(marked(&manager), [button]);
        assert_eq!(rings(&draw(&manager, TALL)), [], "the mark says it");
    }
    assert!(!press(&mut manager, NamedKey::ArrowDown).redraw, "the last");
    assert_eq!(marked(&manager), [buttons()[3]]);
    assert!(press(&mut manager, NamedKey::ArrowUp).redraw);
    assert_eq!(marked(&manager), [buttons()[2]]);
    assert!(press(&mut manager, NamedKey::Home).redraw);
    assert_eq!(marked(&manager), [buttons()[0]]);
    assert!(!press(&mut manager, NamedKey::ArrowUp).redraw, "the first");
    assert!(press(&mut manager, NamedKey::End).redraw);
    assert_eq!(marked(&manager), [buttons()[3]]);

    let held = KeyEvent {
        state: KeyState::Repeated,
        ..event(NamedKey::ArrowUp)
    };
    assert!(send_at(&mut manager, held, later()).redraw);
    assert_eq!(marked(&manager), [buttons()[2]], "a held key goes on");
    let ignored = [
        KeyEvent {
            state: KeyState::Released,
            ..event(NamedKey::ArrowUp)
        },
        KeyEvent {
            modifiers: Modifiers::CONTROL,
            ..event(NamedKey::ArrowUp)
        },
    ];
    for event in ignored {
        assert_eq!(
            send_at(&mut manager, event, later()),
            ManagerResponse::default()
        );
    }
}

/// Adds the bounds of each outline in `commands`, moved by `by`, to `found`.
fn outlines_in(commands: &[Command], by: Point, found: &mut Vec<Rect>) {
    for command in commands {
        if let Command::Clip {
            offset, commands, ..
        } = command
        {
            let by = Point::new(by.x + offset.x, by.y + offset.y);
            outlines_in(commands, by, found);
        } else if let Command::Polyline { stroke, points } = command
            && stroke.color == on_panel(ColorToken::Border)
        {
            let moved = |point: &Point| Point::new(point.x + by.x, point.y + by.y);
            found.push(bounds(points.iter().map(moved)));
        }
    }
}

#[test]
fn a_marked_rows_remove_has_its_outline() {
    let mut manager = manager();
    let outlined = |manager: &PluginManager| {
        let screen = draw(manager, TALL);
        let mut outlines = Vec::new();
        outlines_in(&screen.commands, Point::new(0.0, 0.0), &mut outlines);
        buttons().map(|button| {
            let centre = center_of(&screen, button);
            outlines.iter().any(|outline| {
                outline.width < 100.0
                    && (outline.x..outline.x + outline.width).contains(&centre.x)
                    && (outline.y..outline.y + outline.height).contains(&centre.y)
            })
        })
    };
    assert_eq!(outlined(&manager), [false; 4]);
    let _first = press(&mut manager, NamedKey::ArrowDown);
    assert_eq!(outlined(&manager), [true, false, false, false]);
    let _second = press(&mut manager, NamedKey::ArrowDown);
    assert_eq!(outlined(&manager), [false, true, false, false]);
}

#[test]
fn a_theme_without_marks_or_rings_marks_the_keyboards_row() {
    let mut layer = Layer::new("no marks");
    for width in [LengthToken::SelectedRowMarkWidth, LengthToken::FocusWidth] {
        let width = Token::Length(width);
        layer.set(width, Value::parse_for(width.kind(), "0").unwrap());
    }
    let theme = Theme::default().with(layer);
    let mut manager = manager();
    let _marked = press(&mut manager, NamedKey::ArrowDown);
    let screen = manager.draw(&theme, TALL, measure());
    assert_eq!(marked_on(&screen), [buttons()[0]]);
}

#[test]
fn enter_opens_the_marked_plugin_and_back_marks_it_again() {
    let ways = [
        (NamedKey::Enter, NamedKey::Escape),
        (NamedKey::Space, NamedKey::ArrowLeft),
        (NamedKey::ArrowRight, NamedKey::Escape),
    ];
    for (open, back) in ways {
        let mut manager = manager();
        let nothing = press(&mut manager, open);
        assert_eq!(nothing, ManagerResponse::default(), "nothing is marked");
        for _ in 0..3 {
            let _marked = press(&mut manager, NamedKey::ArrowDown);
        }
        assert!(press(&mut manager, open).redraw);
        let plugin = manager.rows()[1].id.clone();
        assert_eq!(manager.shown_plugin(), Some(plugin.as_str()));
        assert!(press(&mut manager, back).redraw);
        assert_eq!(manager.shown_plugin(), None);
        assert_eq!(marked(&manager), [buttons()[2]], "{open:?} {back:?}");
    }
}

#[test]
fn tab_goes_through_every_button_and_keeps_it_in_view() {
    let mut manager = manager();
    let input = |manager: &mut PluginManager, modifiers| {
        let event = Input::Key(KeyEvent {
            modifiers,
            ..event(NamedKey::Tab)
        });
        manager.input(&event, later(), &Theme::default(), LOW, measure())
    };
    assert!(draw(&manager, LOW).max_scroll > 0.0);
    let ring = Theme::default().length(LengthToken::FocusWidth);
    let mut order = Vec::new();
    loop {
        assert!(input(&mut manager, Modifiers::NONE).redraw);
        let control = manager.focus.unwrap();
        if order.first() == Some(&control) {
            break;
        }
        order.push(control);
        assert!(order.len() < 100, "Tab comes round: {order:?}");
        let screen = draw(&manager, LOW);
        let rect = rect_of(&screen, control).unwrap_or_else(|| panic!("{control:?} is in view"));
        match rings(&screen).as_slice() {
            [] => assert!(is_name(control), "{control:?}"),
            [around] => {
                assert!(!is_name(control), "{control:?}");
                let gaps = [
                    rect.x - around.x,
                    rect.y - around.y,
                    around.x + around.width - rect.x - rect.width,
                    around.y + around.height - rect.y - rect.height,
                ];
                assert!(gaps.iter().all(|gap| (gap - ring).abs() < 0.01), "{gaps:?}");
            }
            more => panic!("{more:?}"),
        }
    }
    for control in buttons() {
        let at = order.iter().position(|&each| each == control).unwrap();
        assert_eq!(Some(order[at - 1]), name_beside(control), "after its name");
    }
    assert_eq!(order.last(), Some(&RESTORE_DEFAULTS));
    assert_eq!(order.len(), 2 + 2 * 4 + 1);

    // At the first control again, and Shift goes the other way.
    for &control in order.iter().rev() {
        assert!(input(&mut manager, Modifiers::SHIFT).redraw);
        assert_eq!(manager.focus, Some(control));
    }
}

#[test]
fn the_list_scrolls_no_further_than_the_marked_row_needs() {
    let mut manager = manager();
    let send = |manager: &mut PluginManager, named| {
        let input = Input::Key(event(named));
        manager.input(&input, later(), &Theme::default(), LOW, measure())
    };
    let _last = send(&mut manager, NamedKey::End);
    let screen = draw(&manager, LOW);
    assert!((manager.scroll - screen.max_scroll).abs() < 0.01, "the end");
    let at_end = manager.scroll;
    let _up = send(&mut manager, NamedKey::ArrowUp);
    assert!((manager.scroll - at_end).abs() < 0.01, "still in view");
    let _first = send(&mut manager, NamedKey::Home);
    assert!(manager.scroll < 0.01, "the section's title is there too");
}

#[test]
fn only_the_right_arrow_on_a_name_opens_a_page_besides_enter_and_space() {
    let mut manager = manager();
    let _name = press(&mut manager, NamedKey::ArrowDown);
    let letter = Key::Character("x".into());
    let typed = KeyEvent {
        key: letter.clone(),
        unmodified: letter,
        ..event(NamedKey::Enter)
    };
    let response = send_at(&mut manager, typed, later());
    assert_eq!(response, ManagerResponse::default(), "a letter");
    assert!(manager.page.is_none());

    let _remove = press(&mut manager, NamedKey::Tab);
    let response = press(&mut manager, NamedKey::ArrowRight);
    assert_eq!(response, ManagerResponse::default(), "on Remove");
    assert_eq!(manager.confirming, None);
}

#[test]
fn a_second_quick_enter_answers_no_question() {
    let mut manager = manager();
    let _name = press(&mut manager, NamedKey::ArrowDown);
    let _remove = press(&mut manager, NamedKey::Tab);
    let start = later() + Duration::from_secs(1_000_000);
    let enter = event(NamedKey::Enter);
    assert!(send_at(&mut manager, enter.clone(), start).redraw);
    assert!(manager.confirming.is_some(), "it asks");
    let held = KeyEvent {
        state: KeyState::Repeated,
        ..enter.clone()
    };
    let first = start + DOUBLE_CLICK / 2;
    assert_eq!(send_at(&mut manager, held, first).request, None);
    assert_eq!(send_at(&mut manager, enter.clone(), first).request, None);
    let second = first + DOUBLE_CLICK * 3 / 4;
    assert_eq!(send_at(&mut manager, enter.clone(), second).request, None);
    assert!(manager.confirming.is_some(), "each waits again");
    let response = send_at(&mut manager, enter, second + DOUBLE_CLICK);
    let removed = ManagerRequest::RemoveBundled("app.candles".into());
    assert_eq!(response.request, Some(removed));
    check_quick_enter_after_removal(&mut manager, second + DOUBLE_CLICK);
}

#[test]
fn a_second_quick_enter_does_nothing_after_a_typed_name() {
    let candles = BundledRow {
        confirm: ConfirmLevel::TypeName,
        ..bundled("app.candles", &[], false)
    };
    let name = candles.name.clone();
    let mut manager = PluginManager::new(&[]).with_bundled(vec![candles]);
    let _name = press(&mut manager, NamedKey::ArrowDown);
    let _remove = press(&mut manager, NamedKey::Tab);
    let start = later() + Duration::from_secs(1_000_000);
    let enter = event(NamedKey::Enter);
    assert!(send_at(&mut manager, enter.clone(), start).redraw);
    let typed = TextEvent::Commit(name);
    assert!(
        manager
            .text(&typed, &Theme::default(), TALL, measure())
            .redraw
    );
    let sent = start + DOUBLE_CLICK * 5;
    let response = send_at(&mut manager, enter, sent);
    let removed = ManagerRequest::RemoveBundled("app.candles".into());
    assert_eq!(response.request, Some(removed));
    check_quick_enter_after_removal(&mut manager, sent);
}

/// Checks that Enter does nothing soon after the one at `sent`, which removed `app.candles`, both
/// before and after the app hands over the new rows, and that a later one restores the plugin.
fn check_quick_enter_after_removal(manager: &mut PluginManager, sent: Duration) {
    let enter = event(NamedKey::Enter);
    let before = sent + DOUBLE_CLICK / 2;
    let quick = send_at(manager, enter.clone(), before);
    assert_eq!(quick, ManagerResponse::default(), "before the new rows");
    assert_eq!(manager.confirming, None);
    manager.set_bundled(vec![BundledRow {
        state: BundledState::Removed,
        ..bundled("app.candles", &[], false)
    }]);
    let after = before + DOUBLE_CLICK / 2;
    let quick = send_at(manager, enter.clone(), after);
    assert_eq!(quick, ManagerResponse::default(), "after the new rows");
    let restore = ManagerRequest::RestoreBundled("app.candles".into());
    let response = send_at(manager, enter, after + DOUBLE_CLICK);
    assert_eq!(response.request, Some(restore));
}

#[test]
fn after_a_removal_the_name_in_its_place_is_marked() {
    let all = installed();
    let without = |id: &str| {
        let mut left = installed();
        left.retain(|listed| listed.id != id);
        left
    };
    let ids: Vec<String> = all.iter().map(|listed| listed.id.clone()).collect();
    for (index, next) in [(1, 1), (2, 1)] {
        let mut manager = PluginManager::new(&all);
        manager.focus = Some(row_ids(index).1);
        let response = press(&mut manager, NamedKey::Enter);
        let remove = ManagerRequest::Remove(ids[index].clone());
        assert_eq!(response.request, Some(remove));
        manager.set_installed(&without(&ids[index]));
        assert_eq!(manager.focus, Some(row_ids(next).0), "{index}");
    }

    // A plugin that comes before the others leaves the keyboard on the one it was on.
    let mut manager = PluginManager::new(&without(&ids[0]));
    manager.focus = Some(row_ids(0).1);
    manager.set_installed(&all);
    assert_eq!(manager.focus, Some(row_ids(1).1));
    manager.focus = Some(row_ids(2).0);
    manager.set_installed(&without(&ids[0]));
    assert_eq!(manager.focus, Some(row_ids(1).0));
    manager.set_installed(&[]);
    assert_eq!(manager.focus, None);
}

#[test]
fn removing_a_plugin_from_its_page_marks_the_next_one() {
    let mut all = installed();
    let mut manager = PluginManager::new(&all);
    let _marked = press(&mut manager, NamedKey::ArrowDown);
    let _open = press(&mut manager, NamedKey::Enter);
    for control in [BACK, CLOSE, ACT] {
        assert!(press(&mut manager, NamedKey::Tab).redraw);
        assert_eq!(manager.focus, Some(control));
    }
    let response = press(&mut manager, NamedKey::Enter);
    let gone = all.remove(0).id;
    assert_eq!(response.request, Some(ManagerRequest::Remove(gone)));
    manager.set_installed(&all);
    assert_eq!(manager.shown_plugin(), None);
    assert_eq!(manager.focus, Some(row_ids(0).0));
}

#[test]
fn the_question_about_dependents_is_answered_by_keyboard() {
    let asking = || {
        let mut manager = PluginManager::new(&installed());
        manager.focus = Some(row_ids(1).1);
        let id = manager.rows()[1].id.clone();
        manager.confirm_removal(&id, &[dependent("test.other")]);
        (manager, id)
    };
    let (mut manager, id) = asking();
    let nothing = press(&mut manager, NamedKey::Enter);
    assert_eq!(nothing, ManagerResponse::default(), "neither has it yet");
    assert_eq!(
        press(&mut manager, NamedKey::ArrowDown),
        ManagerResponse::default()
    );
    for control in [KEEP, REMOVE_ANYWAY] {
        assert!(press(&mut manager, NamedKey::Tab).redraw);
        assert_eq!(manager.focus, Some(control));
    }
    let response = press(&mut manager, NamedKey::Enter);
    assert_eq!(response.request, Some(ManagerRequest::RemoveAnyway(id)));

    let (mut manager, _) = asking();
    let _keep = press(&mut manager, NamedKey::Tab);
    assert_eq!(press(&mut manager, NamedKey::Enter).request, None);
    assert_eq!(manager.stage(), &ManagerStage::List);
    assert_eq!(manager.focus, Some(row_ids(1).1), "back where it was");

    // The list changes under the question.
    let (mut manager, _) = asking();
    manager.set_installed(&installed()[1..]);
    assert_eq!(press(&mut manager, NamedKey::Escape).request, None);
    assert_eq!(manager.focus, Some(row_ids(0).1));
}

#[test]
fn up_and_down_scroll_a_page() {
    let mut manager = manager();
    assert!(manager.show_plugin("test.feed"));
    let send = |manager: &mut PluginManager, named| {
        let input = Input::Key(event(named));
        manager.input(&input, later(), &Theme::default(), LOW, measure())
    };
    let scroll = |manager: &PluginManager| manager.page.as_ref().unwrap().scroll;
    assert!(!send(&mut manager, NamedKey::ArrowUp).redraw, "at its top");
    assert!(send(&mut manager, NamedKey::ArrowDown).redraw);
    assert!(scroll(&manager) > 0.0);
    assert!(send(&mut manager, NamedKey::ArrowUp).redraw);
    assert!(scroll(&manager) < 0.01);
    assert_eq!(
        send(&mut manager, NamedKey::End),
        ManagerResponse::default()
    );
}

#[test]
fn a_click_takes_the_keyboard_away() {
    let mut manager = manager();
    let _marked = press(&mut manager, NamedKey::ArrowDown);
    let click = |manager: &mut PluginManager, now| {
        let event = Input::Pointer(PointerEvent {
            action: PointerAction::Pressed(Button::Primary),
            point: Point::new(1.0, 1.0),
            modifiers: Modifiers::NONE,
        });
        manager.input(&event, now, &Theme::default(), TALL, measure())
    };
    assert!(click(&mut manager, later()).redraw);
    assert_eq!(marked(&manager), []);
    assert_eq!(manager.acted, None, "it did nothing else");
    assert!(!click(&mut manager, later()).redraw);
}
