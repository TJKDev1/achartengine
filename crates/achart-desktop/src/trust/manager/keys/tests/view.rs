//! Tests that Enter does only what the screen shows it will: the control it presses is in view,
//! and a question's answers have a ring.

use achart_draw::input::WheelEvent;
use achart_host::manifest::Permission;

use super::super::super::super::layout::tests::texts;
use super::super::super::bundled::{CANCEL, CONFIRM};
use super::*;

/// A manager's keys in one window, each pressed long after the one before.
pub(super) struct Keys {
    pub(super) manager: PluginManager,
    pub(super) size: LogicalSize<u32>,
    now: Duration,
}

impl Keys {
    pub(super) fn new(manager: PluginManager, size: LogicalSize<u32>) -> Self {
        let now = later();
        Self { manager, size, now }
    }

    pub(super) fn send(&mut self, input: &Input) -> ManagerResponse {
        let theme = Theme::default();
        self.manager
            .input(input, self.now, &theme, self.size, measure())
    }

    pub(super) fn press(&mut self, named: NamedKey) -> ManagerResponse {
        self.now += DOUBLE_CLICK * 2;
        self.press_quickly(named)
    }

    /// Presses Tab until `control` has the keyboard.
    #[track_caller]
    pub(super) fn tab_to(&mut self, control: ControlId) {
        let reached = (0..50).any(|_| {
            let _next = self.press(NamedKey::Tab);
            self.manager.focus == Some(control)
        });
        assert!(reached, "Tab gets to {control:?}");
    }

    /// Presses `named` at the time of the key before.
    pub(super) fn press_quickly(&mut self, named: NamedKey) -> ManagerResponse {
        self.send(&Input::Key(event(named)))
    }

    /// Clicks `control`, long after the key before.
    fn click(&mut self, control: ControlId) -> ManagerResponse {
        self.now += DOUBLE_CLICK * 2;
        let point = center_of(&self.screen(), control);
        self.send(&Input::Pointer(PointerEvent {
            action: PointerAction::Pressed(Button::Primary),
            point,
            modifiers: Modifiers::NONE,
        }))
    }

    /// Turns the wheel by `lines` over the list or the page.
    fn wheel(&mut self, lines: f32) {
        let event = WheelEvent {
            point: Point::new(400.0, 1.0),
            delta: WheelDelta::Lines { x: 0.0, y: lines },
            modifiers: Modifiers::NONE,
        };
        assert!(self.send(&Input::Wheel(event)).redraw);
    }

    fn screen(&self) -> Screen {
        draw(&self.manager, self.size)
    }

    fn shows(&self, control: ControlId) -> bool {
        rect_of(&self.screen(), control).is_some()
    }

    /// Checks that a ring is around `control` alone.
    #[track_caller]
    fn assert_ring_around(&self, control: ControlId) {
        let screen = self.screen();
        let rect = rect_of(&screen, control).expect("it is in view");
        let rings = rings(&screen);
        let [around] = rings.as_slice() else {
            panic!("one ring: {rings:?}");
        };
        let ring = Theme::default().length(LengthToken::FocusWidth);
        assert!((rect.x - around.x - ring).abs() < 0.01, "{around:?}");
        assert!((rect.y - around.y - ring).abs() < 0.01, "{around:?}");
    }
}

/// The bundled plugin whose removal asks as `confirm` says, with `effects` lines of effects.
pub(super) fn candles(confirm: ConfirmLevel, effects: usize) -> BundledRow {
    BundledRow {
        confirm,
        effects: (0..effects).map(|n| format!("Effect {n}")).collect(),
        ..bundled("app.candles", &[], false)
    }
}

pub(super) fn removal() -> ManagerRequest {
    ManagerRequest::RemoveBundled("app.candles".into())
}

#[test]
fn enter_shows_a_pages_button_that_is_out_of_view_before_it_presses_it() {
    let mut keys = Keys::new(manager(), LOW);
    assert!(keys.manager.show_plugin("test.feed"));
    for control in [BACK, CLOSE, ACT] {
        let _next = keys.press(NamedKey::Tab);
        assert_eq!(keys.manager.focus, Some(control));
    }
    let _down = keys.press(NamedKey::ArrowDown);
    assert!(!keys.shows(ACT));
    let shown = keys.press(NamedKey::Enter);
    assert_eq!(shown.request, None);
    assert!(shown.redraw);
    keys.assert_ring_around(ACT);
    let quick = keys.press_quickly(NamedKey::Enter);
    assert_eq!(
        quick,
        ManagerResponse::default(),
        "too soon to have read it"
    );
    let remove = Some(ManagerRequest::Remove("test.feed".into()));
    assert_eq!(keys.press(NamedKey::Enter).request, remove);
}

#[test]
fn enter_shows_a_row_that_the_wheel_scrolled_away_before_it_presses_it() {
    let list = || {
        let rows = ["app.a", "app.b", "app.c", "app.d", "app.e", "app.f"];
        let rows = rows.map(|id| bundled(id, &[], false)).into();
        Keys::new(PluginManager::new(&[]).with_bundled(rows), LOW)
    };
    for named in [NamedKey::Enter, NamedKey::Space] {
        let mut keys = list();
        let _name = keys.press(NamedKey::ArrowDown);
        let _remove = keys.press(NamedKey::Tab);
        keys.wheel(-100.0);
        assert!(!keys.shows(row_control(0)));
        let shown = keys.press(named);
        assert_eq!(shown.request, None);
        assert!(shown.redraw);
        keys.assert_ring_around(row_control(0));
        let remove = Some(ManagerRequest::RemoveBundled("app.a".into()));
        assert_eq!(keys.press(named).request, remove);
    }

    let mut keys = list();
    let _name = keys.press(NamedKey::ArrowDown);
    keys.wheel(-100.0);
    assert!(keys.press(NamedKey::Enter).redraw);
    assert_eq!(keys.manager.shown_plugin(), None, "its row comes first");
    assert!(keys.press(NamedKey::Enter).redraw);
    assert_eq!(keys.manager.shown_plugin(), Some("app.a"));
}

#[test]
fn tab_goes_between_a_questions_answers_and_enter_presses_the_ringed_one() {
    for on_page in [false, true] {
        let asking = || {
            let asks = candles(ConfirmLevel::Ask, 2);
            let manager = PluginManager::new(&installed()).with_bundled(vec![asks]);
            let mut keys = Keys::new(manager, TALL);
            if on_page {
                assert!(keys.manager.show_plugin("app.candles"));
                keys.manager.focus = Some(ACT);
            } else {
                keys.manager.focus = Some(row_control(0));
            }
            assert!(keys.press(NamedKey::Enter).redraw);
            keys.assert_ring_around(CONFIRM);
            keys
        };
        let button = if on_page { ACT } else { row_control(0) };

        let mut keys = asking();
        assert_eq!(keys.press(NamedKey::Enter).request, Some(removal()));
        assert_eq!(keys.manager.focus, Some(button));

        for shift in [Modifiers::NONE, Modifiers::SHIFT] {
            let mut keys = asking();
            let tab = Input::Key(KeyEvent {
                modifiers: shift,
                ..event(NamedKey::Tab)
            });
            assert!(keys.send(&tab).redraw);
            keys.assert_ring_around(CANCEL);
            assert!(keys.send(&tab).redraw);
            keys.assert_ring_around(CONFIRM);
            assert!(keys.send(&tab).redraw);
            let cancelled = keys.press(NamedKey::Enter);
            assert_eq!(cancelled.request, None);
            assert_eq!(keys.manager.confirming, None);
            keys.assert_ring_around(button);
        }

        let mut keys = asking();
        assert!(keys.press(NamedKey::Escape).redraw);
        keys.assert_ring_around(button);
    }
}

#[test]
fn a_question_opened_by_key_is_in_view() {
    for (on_page, width) in [(false, 800), (false, 360), (true, 800), (true, 360)] {
        let size = LogicalSize::new(width, 260);
        let asks = candles(ConfirmLevel::Ask, 1);
        let others = ["app.a", "app.b", "app.c", "app.d"].map(|id| bundled(id, &[], false));
        let rows = others.into_iter().chain([asks]).collect();
        let mut keys = Keys::new(PluginManager::new(&[]).with_bundled(rows), size);
        if on_page {
            assert!(keys.manager.show_plugin("app.candles"));
        }
        let button = if on_page { ACT } else { row_control(4) };
        keys.tab_to(button);
        let _asked = keys.press(NamedKey::Enter);
        assert!(keys.manager.confirming.is_some());
        assert!(
            keys.shows(CONFIRM) && keys.shows(CANCEL),
            "{on_page} {width}"
        );
        assert_eq!(keys.press(NamedKey::Enter).request, Some(removal()));
    }
}

#[test]
fn a_question_taller_than_the_window_starts_at_its_top_and_shows_its_answers_first() {
    let asks = candles(ConfirmLevel::Ask, 12);
    let mut keys = Keys::new(PluginManager::new(&[]).with_bundled(vec![asks]), LOW);
    assert!(keys.manager.show_plugin("app.candles"));
    keys.manager.focus = Some(ACT);
    assert!(keys.press(NamedKey::Enter).redraw);
    let texts = |keys: &Keys| texts(&keys.screen()).concat();
    assert!(texts(&keys).contains("Remove candles?"), "{}", texts(&keys));
    assert!(!keys.shows(CONFIRM));
    let shown = keys.press(NamedKey::Enter);
    assert_eq!(shown.request, None);
    assert!(shown.redraw);
    keys.assert_ring_around(CONFIRM);
    assert_eq!(keys.press(NamedKey::Enter).request, Some(removal()));
}

#[test]
fn a_typed_question_opens_in_view_and_enter_removes_only_what_it_shows() {
    for on_page in [false, true] {
        let asks = BundledRow {
            // Enough under the page's question to scroll it away.
            granted: vec![Permission::Storage; 8],
            ..candles(ConfirmLevel::TypeName, 2)
        };
        let others = ["app.a", "app.b", "app.c"].map(|id| bundled(id, &[], false));
        let rows = others.into_iter().chain([asks]).collect();
        let size = LogicalSize::new(800, 260);
        let mut keys = Keys::new(PluginManager::new(&installed()).with_bundled(rows), size);
        if on_page {
            assert!(keys.manager.show_plugin("app.candles"));
        }
        keys.manager.focus = Some(if on_page { ACT } else { row_control(3) });
        if !keys.press(NamedKey::Enter).redraw || keys.manager.confirming.is_none() {
            // The first press showed the button.
            let _asked = keys.press(NamedKey::Enter);
        }
        assert!(keys.screen().field.is_some(), "{on_page}: it is in view");
        let name = TextEvent::Commit("candles".into());
        let typed = keys.manager.text(&name, &Theme::default(), size, measure());
        assert!(typed.redraw);

        // The page's question is at its top, and the list's is below other rows.
        keys.wheel(if on_page { -100.0 } else { 100.0 });
        assert!(keys.screen().field.is_none(), "{on_page}: scrolled away");
        let shown = keys.press(NamedKey::Enter);
        assert_eq!(shown.request, None);
        assert!(shown.redraw);
        assert!(keys.screen().field.is_some());
        let quick = keys.press_quickly(NamedKey::Enter);
        assert_eq!(quick, ManagerResponse::default());

        // Tab shows where the keyboard goes, and its release scrolls nothing.
        let away = if on_page { -100.0 } else { 100.0 };
        keys.wheel(away);
        let _released = keys.send(&Input::Key(KeyEvent {
            state: KeyState::Released,
            ..event(NamedKey::Tab)
        }));
        assert!(keys.screen().field.is_none());
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
            let tab = KeyEvent {
                modifiers,
                ..event(NamedKey::Tab)
            };
            assert!(keys.send(&Input::Key(tab)).redraw);
            assert!(keys.screen().field.is_some(), "{on_page}: Tab shows it");
            keys.wheel(away);
        }

        // Space presses Remove once Tab reached it, and the same goes for it.
        for _cancel_then_remove in 0..2 {
            assert!(keys.press(NamedKey::Tab).redraw);
        }
        keys.wheel(if on_page { -100.0 } else { 100.0 });
        assert_eq!(keys.press(NamedKey::Space).request, None);
        assert!(keys.screen().field.is_some());
        assert_eq!(keys.press(NamedKey::Space).request, Some(removal()));
    }
}

#[test]
fn a_quick_enter_after_a_click_answers_no_question() {
    let mut keys = Keys::new(manager(), TALL);
    assert!(keys.click(row_control(0)).redraw);
    assert!(keys.manager.confirming.is_some());
    assert_eq!(rings(&keys.screen()), [], "none until Tab");
    let quick = keys.press_quickly(NamedKey::Enter);
    assert_eq!(
        quick,
        ManagerResponse::default(),
        "too soon to have read it"
    );
    assert_eq!(keys.press(NamedKey::Enter).request, Some(removal()));

    // A click that asks nothing makes no key wait.
    let mut keys = Keys::new(manager(), TALL);
    let _remove = keys.click(row_ids(0).1);
    assert_eq!(keys.manager.entered, None);
}
