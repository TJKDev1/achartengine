//! What the tests share: a measurer with round numbers, events, and a panel that applies its
//! messages as a real one would.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use achart_draw::input::{
    Button, Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction,
    PointerEvent, TextEvent, TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{Lengths, WeightToken};
use achart_draw::{Point, Weight};

use crate::{Area, Frame, Key, Response, Ui, Widget};

/// Measures every character as half the size wide, with the ascent three quarters of the size
/// and the descent a quarter, and counts the runs it measured. A run that starts with a Hebrew
/// letter runs from right to left, as all of it does in the renderers' font shaper.
///
/// With the base lengths, a control's text is 12 pixels, so a character is 6 wide, a line 12
/// tall and a control 20 tall with 4 pixels above and below its label and 8 beside it.
#[derive(Debug, Default)]
pub(crate) struct HalfEm {
    pub(crate) runs: Cell<usize>,
    /// What [`Measure::generation`] gives, which a test moves on as a font change would.
    pub(crate) generation: Cell<u64>,
    /// How much wider a character is in `weight.selected`, in pixels.
    pub(crate) selected_extra: Cell<f32>,
    /// The same in `weight.label`.
    pub(crate) label_extra: Cell<f32>,
}

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        self.runs.set(self.runs.get() + 1);
        let mut width = run.size / 2.0;
        if run.weight == Weight::Token(WeightToken::Selected) {
            width += self.selected_extra.get();
        }
        if run.weight == Weight::Token(WeightToken::Label) {
            width += self.label_extra.get();
        }
        let mut boundaries = Vec::new();
        let mut x = 0.0;
        for (offset, _) in run.content.char_indices() {
            boundaries.push(Boundary { offset, x });
            x += width;
        }
        boundaries.push(Boundary {
            offset: run.content.len(),
            x,
        });
        if run.content.trim_start().starts_with('א') {
            for boundary in &mut boundaries {
                boundary.x = x - boundary.x;
            }
        }
        Metrics {
            advance: x,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries,
        }
    }

    fn generation(&self) -> u64 {
        self.generation.get()
    }
}

pub(crate) fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::NONE,
    })
}

pub(crate) fn press(x: f32, y: f32) -> Input {
    pointer(PointerAction::Pressed(Button::Primary), x, y)
}

pub(crate) fn right_press(x: f32, y: f32) -> Input {
    pointer(PointerAction::Pressed(Button::Secondary), x, y)
}

pub(crate) fn release(x: f32, y: f32) -> Input {
    pointer(PointerAction::Released(Button::Primary), x, y)
}

pub(crate) fn moved(x: f32, y: f32) -> Input {
    pointer(PointerAction::Moved, x, y)
}

pub(crate) fn wheel(x: f32, y: f32, lines: f32) -> Input {
    Input::Wheel(WheelEvent {
        point: Point::new(x, y),
        delta: WheelDelta::Lines { x: 0.0, y: lines },
        modifiers: Modifiers::NONE,
    })
}

pub(crate) fn touch(phase: TouchPhase, finger: u64, x: f32, y: f32) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger,
        point: Point::new(x, y),
    })
}

pub(crate) fn key(named: NamedKey) -> Input {
    key_with(named, Modifiers::NONE)
}

pub(crate) fn key_with(named: NamedKey, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: KeyName::Named(named),
        unmodified: KeyName::Named(named),
        state: KeyState::Pressed,
        modifiers,
    })
}

pub(crate) fn command(letter: &str) -> Input {
    Input::Key(KeyEvent {
        key: KeyName::Character(letter.into()),
        unmodified: KeyName::Character(letter.into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::CONTROL,
    })
}

pub(crate) fn commit(text: &str) -> TextEvent {
    TextEvent::Commit(text.into())
}

/// What the test panels' widgets send.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Message {
    Pressed(u32),
    Toggled(bool),
    Typed(String),
    Submitted,
    Number(f64),
    Chose(usize),
    Selected(usize),
    Sorted(usize),
    Resized(usize, f32),
}

/// How a test panel builds its tree from its state.
type Build<S> = Box<dyn for<'s> Fn(&'s S) -> Widget<'s, Message>>;

/// A panel for the tests: it builds its tree with `build` from its state, and applies each
/// message with `apply`, between events, as a panel plugin does.
pub(crate) struct Panel<S> {
    pub(crate) state: S,
    pub(crate) ui: Ui,
    pub(crate) measure: HalfEm,
    pub(crate) lengths: Lengths,
    pub(crate) area: Area,
    build: Build<S>,
    apply: fn(&mut S, Message),
    /// Every message sent so far, in order.
    pub(crate) sent: Vec<Message>,
}

impl<S: 'static> Panel<S> {
    pub(crate) fn new(
        state: S,
        build: impl for<'s> Fn(&'s S) -> Widget<'s, Message> + 'static,
        apply: fn(&mut S, Message),
    ) -> Self {
        let mut ui = Ui::new();
        ui.set_semantic_tree(true);
        Self {
            state,
            ui,
            measure: HalfEm::default(),
            lengths: lengths(),
            area: Area {
                width: 300.0,
                height: 200.0,
                focused: true,
            },
            build: Box::new(build),
            apply,
            sent: Vec::new(),
        }
    }

    /// The semantic tree of a View, which the test panels ask for.
    pub(crate) fn tree(&mut self) -> achart_draw::semantic::Node {
        self.view()
            .semantic
            .expect("the test panels ask for the semantic tree")
    }

    pub(crate) fn view(&mut self) -> Frame {
        let tree = (self.build)(&self.state);
        self.ui.view(&tree, self.area, &self.lengths, &self.measure)
    }

    /// Sends `event` as the host would after a View of the panel's area.
    pub(crate) fn input(&mut self, event: &Input) -> Response<Message> {
        self.ui.area = self.area;
        let tree = (self.build)(&self.state);
        let response = self.ui.input(&tree, event, &self.lengths, &self.measure);
        drop(tree);
        self.take(&response);
        response
    }

    pub(crate) fn text(&mut self, event: &TextEvent) -> Response<Message> {
        self.ui.area = self.area;
        let tree = (self.build)(&self.state);
        let response = self.ui.text(&tree, event, &self.lengths, &self.measure);
        drop(tree);
        self.take(&response);
        response
    }

    /// Sends each event in turn, and returns every message they sent.
    pub(crate) fn inputs(&mut self, events: &[Input]) -> Vec<Message> {
        let before = self.sent.len();
        for event in events {
            self.input(event);
        }
        self.sent
            .get(before..)
            .map(<[Message]>::to_vec)
            .unwrap_or_default()
    }

    fn take(&mut self, response: &Response<Message>) {
        for message in &response.messages {
            (self.apply)(&mut self.state, message.clone());
            self.sent.push(message.clone());
        }
    }
}

/// `count` rows called `prefix` and their number, kept for the rest of the test run so a
/// tree built without state can borrow them.
pub(crate) fn rows(prefix: &str, count: usize) -> &'static Vec<String> {
    Box::leak(Box::new(
        (0..count).map(|i| alloc::format!("{prefix}{i}")).collect(),
    ))
}

/// The base lengths with no room for the focus ring, so a tree starts at the panel's corner,
/// and with controls only as tall as a line and its padding, so the coordinates in the tests
/// stay round. Corners are square, so controls draw plain rectangles. The tests of the ring, of
/// `size.control` and of rounded corners set them.
pub(crate) fn lengths() -> Lengths {
    let mut lengths = Lengths::base();
    lengths.set_length(achart_draw::theme::LengthToken::FocusWidth, 0.0);
    lengths.set_length(achart_draw::theme::LengthToken::ControlHeight, 0.0);
    lengths.set_length(achart_draw::theme::LengthToken::SmallRadius, 0.0);
    lengths
}

/// A panel whose tree doesn't depend on its state, and which keeps nothing.
pub(crate) fn fixed(build: fn() -> Widget<'static, Message>) -> Panel<()> {
    Panel::new((), move |()| build(), |(), _| {})
}

/// Three buttons in a column, the middle one disabled, at y 0, 28 and 56.
pub(crate) fn three_buttons() -> Widget<'static, Message> {
    let mut disabled = Widget::button(Key(2), "Two", Message::Pressed(2));
    if let Widget::Button(button) = &mut disabled {
        button.on_press = None;
    }
    Widget::column(vec![
        Widget::button(Key(1), "One", Message::Pressed(1)),
        disabled,
        Widget::button(Key(3), "Three", Message::Pressed(3)),
    ])
}
