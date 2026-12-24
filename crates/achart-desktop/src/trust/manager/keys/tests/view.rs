//! Tests that Enter does only what the screen shows it will: the control it presses is in view,
//! and a question's answers have a ring.

use achart_draw::input::WheelEvent;

use super::super::super::bundled::{CANCEL, CONFIRM};
use super::*;

/// A manager's keys in one window, each pressed long after the one before.
struct Keys {
    manager: PluginManager,
    size: LogicalSize<u32>,
    now: Duration,
}

impl Keys {
    fn new(manager: PluginManager, size: LogicalSize<u32>) -> Self {
        let now = later();
        Self { manager, size, now }
    }

    fn send(&mut self, input: &Input) -> ManagerResponse {
        let theme = Theme::default();
        self.manager
            .input(input, self.now, &theme, self.size, measure())
    }

    fn press(&mut self, named: NamedKey) -> ManagerResponse {
        self.now += DOUBLE_CLICK * 2;
        self.press_quickly(named)
    }

    /// Presses `named` at the time of the key before.
    fn press_quickly(&mut self, named: NamedKey) -> ManagerResponse {
        self.send(&Input::Key(event(named)))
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
fn candles(confirm: ConfirmLevel, effects: usize) -> BundledRow {
    BundledRow {
        confirm,
        effects: (0..effects).map(|n| format!("Effect {n}")).collect(),
        ..bundled("app.candles", &[], false)
    }
}

fn removal() -> Option<ManagerRequest> {
    Some(ManagerRequest::RemoveBundled("app.candles".into()))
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
        assert_eq!(keys.press(NamedKey::Enter).request, removal());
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
