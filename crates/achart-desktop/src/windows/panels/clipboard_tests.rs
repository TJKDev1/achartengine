//! A panel's copy and paste through the host's clipboard (ADR 0009, #461).

use std::cell::RefCell;
use std::rc::Rc;

use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent};
use achart_host::{Clipboard, MemoryClipboard};

use super::MAX_PASTE_BYTES;
use super::tests::{App, key_named, texts};
use crate::WindowKey;
use crate::keymap::PrimaryModifier;

/// This platform's primary modifier with `letter`, as a copy, a cut or a paste.
fn primary_chord(letter: &str) -> Input {
    let modifiers = match PrimaryModifier::of_this_platform() {
        PrimaryModifier::Control => Modifiers {
            control: true,
            ..Modifiers::NONE
        },
        PrimaryModifier::Meta => Modifiers {
            meta: true,
            ..Modifiers::NONE
        },
    };
    Input::Key(KeyEvent {
        key: Key::Character(letter.into()),
        unmodified: Key::Character(letter.into()),
        state: KeyState::Pressed,
        modifiers,
    })
}

/// An app whose host's clipboard holds `text`, and that clipboard.
fn with_clipboard(name: &str, text: Option<&str>) -> (App, Rc<RefCell<MemoryClipboard>>) {
    let mut app = App::new(name);
    let clipboard = Rc::new(RefCell::new(MemoryClipboard {
        text: text.map(String::from),
    }));
    app.host
        .set_clipboard(Rc::<RefCell<MemoryClipboard>>::clone(&clipboard));
    (app, clipboard)
}

/// Opens the form panel in a new window and gives it the keyboard, with no field focused.
fn focused_form(app: &mut App) -> WindowKey {
    let key = app.chart_window();
    let node = app.panel(key, "test.form");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    key
}

#[test]
fn the_paste_chord_sends_the_clipboard_to_a_panels_text_field_as_typed_text() {
    let (mut app, _clipboard) = with_clipboard("panels-paste", Some("xy"));
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    assert!(
        app.host.panel_viewed(node).unwrap().text_area.is_some(),
        "the panel reported its field"
    );
    let routed = app.input(key, &primary_chord("v"));
    assert!(routed.used && routed.redraw, "{routed:?}");
    assert_eq!(texts(&app.draw(key)), ["Clicksxy 0"]);
}

#[test]
fn without_a_text_area_the_paste_chord_reaches_the_panel_as_a_key() {
    let (mut app, _clipboard) = with_clipboard("panels-paste-no-field", Some("xy"));
    let key = focused_form(&mut app);
    assert_eq!(app.windows.text_area(&app.host, key), None);
    let node = app.windows.window(key).unwrap().panel_focus().unwrap();
    // Reset the panel's count of Inputs.
    let _counted = app.inputs(node);
    let _routed = app.input(key, &primary_chord("v"));
    assert_eq!(app.inputs(node), 1, "the panel got the key");
    let drawn = texts(&app.draw(key));
    assert!(!drawn.contains(&"xy".to_owned()), "{drawn:?}");
    assert!(app.input(key, &key_named(NamedKey::Tab)).used);
    app.draw(key);
    let _routed = app.input(key, &primary_chord("v"));
    let drawn = texts(&app.draw(key));
    assert!(
        drawn.contains(&"xy".to_owned()),
        "once the field has focus: {drawn:?}"
    );
}

#[test]
fn an_empty_clipboard_pastes_nothing_and_the_key_goes_to_the_panel() {
    for text in [None, Some("")] {
        let (mut app, _clipboard) = with_clipboard("panels-paste-empty", text);
        let key = focused_form(&mut app);
        assert!(app.input(key, &key_named(NamedKey::Tab)).used);
        app.draw(key);
        let node = app.windows.window(key).unwrap().panel_focus().unwrap();
        // Reset the panel's count of Inputs.
        let _counted = app.inputs(node);
        let routed = app.input(key, &primary_chord("v"));
        assert_eq!(app.inputs(node), 1, "{text:?}: the key, and no commit");
        assert!(!routed.redraw, "{text:?}: nothing changed");
    }
}

#[test]
fn a_copy_in_a_panels_field_reaches_the_hosts_clipboard() {
    let (mut app, clipboard) = with_clipboard("panels-copy", None);
    let key = focused_form(&mut app);
    assert!(app.input(key, &key_named(NamedKey::Tab)).used);
    let _typed = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("btc".into()));
    let _all = app.input(key, &primary_chord("a"));
    assert_eq!(clipboard.borrow().text, None, "selecting copies nothing");
    let _copied = app.input(key, &primary_chord("c"));
    assert_eq!(clipboard.borrow().text.as_deref(), Some("btc"));
}

#[test]
fn a_paste_past_the_limit_goes_on_as_the_key() {
    assert_eq!(MAX_PASTE_BYTES, 65_536, "64 KiB");
    for (len, pastes) in [(65_536, true), (65_537, false)] {
        let long = "a".repeat(len);
        let (mut app, _clipboard) = with_clipboard("panels-paste-long", Some(&long));
        let key = app.chart_window();
        let node = app.panel(key, "test.panel");
        app.windows
            .focus_panel(&mut app.host, key, Some(node))
            .unwrap();
        app.draw(key);
        // The click panel redraws for committed text and ignores the chord as a key.
        let routed = app.input(key, &primary_chord("v"));
        assert_eq!(routed.redraw, pastes, "{len} bytes");
    }
}

#[test]
fn another_key_in_a_panels_text_field_doesnt_paste() {
    let (mut app, _clipboard) = with_clipboard("panels-no-paste-key", Some("xy"));
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    assert!(app.host.panel_viewed(node).unwrap().text_area.is_some());
    for chord in [primary_chord("c"), primary_chord("x")] {
        let _routed = app.input(key, &chord);
    }
    assert_eq!(texts(&app.draw(key)), ["Clicks 0"], "nothing pasted");
}

#[test]
fn the_paste_chord_pastes_what_the_app_copied() {
    let (mut app, _clipboard) = with_clipboard("panels-app-copy", Some("before"));
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    app.host.copy_text("xy").unwrap();
    let _pasted = app.input(key, &primary_chord("v"));
    assert_eq!(texts(&app.draw(key)), ["Clicksxy 0"]);
}

#[test]
fn the_app_copies_a_text_as_it_is_and_an_empty_one_not_at_all() {
    let (app, clipboard) = with_clipboard("panels-app-copy-text", Some("before"));
    app.host.copy_text("").unwrap();
    assert_eq!(clipboard.borrow().text.as_deref(), Some("before"));
    app.host.copy_text("two\nlines\n").unwrap();
    assert_eq!(clipboard.borrow().text.as_deref(), Some("two\nlines\n"));
}

/// A clipboard that can't be written, as without a display server.
struct Unreachable;

impl Clipboard for Unreachable {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        Err("no display server".into())
    }

    fn write_text(&mut self, _text: &str) -> Result<(), String> {
        Err("no display server".into())
    }
}

#[test]
fn a_copy_the_clipboard_refuses_says_why() {
    let mut app = App::new("panels-app-copy-refused");
    app.host.set_clipboard(Rc::new(RefCell::new(Unreachable)));
    let refused = app.host.copy_text("private");
    assert_eq!(refused, Err("no display server".to_owned()));
    assert_eq!(app.host.copy_text(""), Ok(()), "nothing to copy");
    assert!(app.host.logs().take().is_empty(), "nothing is logged");
}
