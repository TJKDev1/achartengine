//! Tests of where the keyboard is after what had it went away, and of keys that end up in the
//! typed confirmation.

use super::super::super::bundled::{CANCEL, CONFIRM, UNDO};
use super::view::{Keys, candles, removal};
use super::*;

fn say(keys: &mut Keys, text: &str) -> ManagerResponse {
    let event = TextEvent::Commit(text.into());
    keys.manager
        .text(&event, &Theme::default(), keys.size, measure())
}

fn typed(keys: &Keys) -> &str {
    &keys.manager.confirming.as_ref().expect("it asks").typed
}

/// A list with the typed confirmation of `app.candles`, which `named` on its Remove opened.
fn asking_for_the_name(named: NamedKey) -> Keys {
    let rows = vec![candles(ConfirmLevel::TypeName, 1)];
    let mut keys = Keys::new(PluginManager::new(&[]).with_bundled(rows), TALL);
    keys.manager.focus = Some(row_control(0));
    assert!(keys.press(named).redraw);
    assert_eq!(typed(&keys), "");
    keys
}

#[test]
fn the_space_that_opened_a_typed_question_isnt_typed_into_it() {
    let space = |state| {
        Input::Key(KeyEvent {
            state,
            ..event(NamedKey::Space)
        })
    };
    let mut keys = asking_for_the_name(NamedKey::Space);
    assert_eq!(say(&mut keys, " "), ManagerResponse::default());
    let _held = keys.send(&space(KeyState::Repeated));
    let _text = say(&mut keys, " ");
    assert_eq!(typed(&keys), "");
    let _released = keys.send(&space(KeyState::Released));
    let _next = keys.press(NamedKey::Space);
    let _text = say(&mut keys, " ");
    assert_eq!(typed(&keys), " ", "a Space of its own");

    let mut keys = asking_for_the_name(NamedKey::Space);
    let _text = say(&mut keys, "c");
    assert_eq!(typed(&keys), "c", "only its space");
    let _other = keys.press(NamedKey::End);
    let _text = say(&mut keys, " ");
    assert_eq!(typed(&keys), "c ", "another key came between");

    let mut keys = asking_for_the_name(NamedKey::Enter);
    let _text = say(&mut keys, " ");
    assert_eq!(typed(&keys), " ");
}

#[test]
fn enter_does_nothing_with_the_keyboard_on_a_button_that_is_gone() {
    let mut keys = Keys::new(manager(), TALL);
    keys.manager.focus = Some(UNDO);
    assert_eq!(keys.press(NamedKey::Enter), ManagerResponse::default());
}

#[test]
fn a_quick_enter_after_cancel_doesnt_ask_for_the_name_again() {
    let mut keys = asking_for_the_name(NamedKey::Enter);
    let _cancel = keys.press(NamedKey::Tab);
    assert!(keys.press(NamedKey::Enter).redraw);
    assert_eq!(keys.manager.confirming, None);
    let quick = keys.press_quickly(NamedKey::Enter);
    assert_eq!(quick, ManagerResponse::default());
    assert_eq!(keys.manager.confirming, None);
    let _again = keys.press(NamedKey::Enter);
    assert!(keys.manager.confirming.is_some());
}

#[test]
fn a_second_question_or_another_page_has_no_answer_marked() {
    let ask = |manager: &mut PluginManager| {
        manager.confirm_removal("test.feed", &[dependent("test.other")]);
    };
    let mut keys = Keys::new(manager(), TALL);
    let button = row_ids(1).1;
    keys.manager.focus = Some(button);
    ask(&mut keys.manager);
    for control in [KEEP, REMOVE_ANYWAY] {
        let _next = keys.press(NamedKey::Tab);
        assert_eq!(keys.manager.focus, Some(control));
    }
    ask(&mut keys.manager);
    let nothing = keys.press(NamedKey::Enter);
    assert_eq!(nothing, ManagerResponse::default());
    let _back = keys.press(NamedKey::Escape);
    assert_eq!(keys.manager.focus, Some(button), "from before both");

    ask(&mut keys.manager);
    assert!(keys.manager.show_plugin("test.plain"));
    let _back = keys.press(NamedKey::Escape);
    assert_eq!(keys.manager.shown_plugin(), Some("test.plain"));
    assert_eq!(keys.manager.focus, None, "the list's button isn't on it");
}

#[test]
fn a_question_about_dependents_goes_back_to_the_button_that_asked() {
    let rows = vec![candles(ConfirmLevel::Ask, 1)];
    let mut keys = Keys::new(PluginManager::new(&installed()).with_bundled(rows), TALL);
    keys.manager.focus = Some(row_control(0));
    let _asked = keys.press(NamedKey::Enter);
    assert_eq!(keys.manager.focus, Some(CONFIRM));
    let other = dependent("test.other");
    keys.manager.confirm_removal("test.feed", &[other]);
    let _back = keys.press(NamedKey::Escape);
    assert_eq!(keys.manager.focus, Some(row_control(0)));
}

#[test]
fn the_keyboard_stays_with_a_question_while_the_list_changes() {
    let list = |state| {
        let asks = BundledRow {
            state,
            ..candles(ConfirmLevel::Ask, 1)
        };
        vec![bundled("app.a", &[], false), asks]
    };
    let asks = list(BundledState::Loaded).pop().into_iter().collect();
    let mut keys = Keys::new(PluginManager::new(&[]).with_bundled(asks), TALL);
    keys.manager.focus = Some(row_control(0));
    let _asked = keys.press(NamedKey::Enter);
    let _cancel = keys.press(NamedKey::Tab);
    keys.manager.set_bundled(list(BundledState::Loaded));
    assert_eq!(keys.manager.focus, Some(CANCEL));
    keys.manager.set_bundled(list(BundledState::Removed));
    assert_eq!(keys.manager.confirming, None);
    assert_eq!(keys.manager.focus, Some(row_control(1)), "its new row");
}

#[test]
fn the_toasts_undo_gives_the_keyboard_to_the_plugins_row() {
    let list = |state| {
        let candles = BundledRow {
            state,
            ..bundled("app.candles", &[], false)
        };
        vec![bundled("app.a", &[], false), candles]
    };
    let undo = || {
        let rows = list(BundledState::Loaded);
        let mut keys = Keys::new(PluginManager::new(&[]).with_bundled(rows), TALL);
        keys.manager.focus = Some(row_control(1));
        assert_eq!(keys.press(NamedKey::Enter).request, Some(removal()));
        keys.manager.set_bundled(list(BundledState::Removed));
        keys.tab_to(UNDO);
        keys
    };
    let mut keys = undo();
    let restore = ManagerRequest::RestoreBundled("app.candles".into());
    assert_eq!(keys.press(NamedKey::Enter).request, Some(restore));
    assert_eq!(keys.manager.focus, Some(row_control(1)));

    // The app loaded it again by itself, which ends the toast too.
    let mut keys = undo();
    keys.manager.set_bundled(list(BundledState::Loaded));
    assert_eq!(keys.manager.focus, Some(row_control(1)));
}

#[test]
fn a_plugin_that_goes_while_its_page_is_open_leaves_the_keyboard_on_the_next() {
    let left = || installed().split_off(1);
    let open = |keys: &mut Keys| {
        let _name = keys.press(NamedKey::ArrowDown);
        let _open = keys.press(NamedKey::Enter);
        assert_eq!(keys.manager.shown_plugin(), Some("test.plain"));
    };
    let mut keys = Keys::new(PluginManager::new(&installed()), TALL);
    open(&mut keys);
    keys.manager.set_installed(&left());
    assert_eq!(keys.manager.shown_plugin(), None);
    assert_eq!(keys.manager.focus, Some(row_ids(0).0));

    let mut keys = Keys::new(PluginManager::new(&installed()), TALL);
    open(&mut keys);
    let click = Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point: Point::new(1.0, 1.0),
        modifiers: Modifiers::NONE,
    });
    let _clicked = keys.send(&click);
    keys.manager.set_installed(&left());
    assert_eq!(keys.manager.focus, None, "a click took it away");

    let mut keys = Keys::new(PluginManager::new(&installed()), TALL);
    assert!(keys.manager.show_plugin("test.plain"));
    keys.manager.set_installed(&left());
    assert_eq!(keys.manager.focus, None, "no key was used");
}
