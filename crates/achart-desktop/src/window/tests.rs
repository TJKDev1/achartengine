use std::fs;

use achart_core::Timestamp;
use achart_draw::Command;
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_draw::theme::{ColorToken, LengthToken, Palette, Theme};
use achart_draw::{Length, Paint, Point};
use winit::dpi::PhysicalSize;

use super::{MultiWindowApp, ONLY, OneWindow, windows_to_change};
use crate::tests::empty_folder;
use crate::{App, DesktopError, FileStorage, Host, WindowKey};

/// An app that records what it was given, and answers with what the test set.
#[derive(Default)]
struct Recorder {
    steps: Vec<Timestamp>,
    inputs: Vec<PhysicalSize<u32>>,
    changed: bool,
    failed: usize,
    theme: Option<Theme>,
}

const DRAWN: Command = Command::Text {
    origin: Point::new(1.0, 2.0),
    content: String::new(),
    size: Length::Token(LengthToken::SmallTextSize),
    color: Paint::Token(ColorToken::Text),
};

impl App for Recorder {
    fn before_step(&mut self, _: &mut Host, now: Timestamp) -> Result<(), DesktopError> {
        self.steps.push(now);
        Ok(())
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: &Input,
        size: PhysicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        self.inputs.push(size);
        Ok(self.changed)
    }

    fn draw(&mut self, _: &Host, size: PhysicalSize<u32>) -> Result<Vec<Command>, DesktopError> {
        Ok(vec![DRAWN; size.width as usize])
    }

    fn step_failed(&mut self, _: DesktopError) -> Result<(), DesktopError> {
        self.failed += 1;
        Ok(())
    }

    fn theme(&self) -> Option<&Theme> {
        self.theme.as_ref()
    }
}

#[test]
fn the_windows_to_open_and_close_are_the_difference() {
    let [a, b, c] = [WindowKey(1), WindowKey(2), WindowKey(3)];
    let cases = [
        ("nothing open", vec![], vec![a, b], vec![a, b], vec![]),
        ("as wanted", vec![a, b], vec![a, b], vec![], vec![]),
        ("one more", vec![a], vec![a, c], vec![c], vec![]),
        ("one fewer", vec![a, b], vec![b], vec![], vec![a]),
        ("all closed", vec![a, b], vec![], vec![], vec![a, b]),
    ];
    for (case, shown, wanted, open, close) in cases {
        assert_eq!(windows_to_change(&shown, &wanted), (open, close), "{case}");
    }
}

#[test]
fn one_window_passes_everything_to_its_app_until_closed() {
    let folder = empty_folder("one-window");
    let mut host = Host::new(1, FileStorage::new(&folder, 1000)).unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder::default(),
        open: true,
    };
    assert_eq!(one.windows(), vec![(ONLY, "chart".to_owned())]);

    one.before_step(&mut host, Timestamp(5)).unwrap();
    assert_eq!(one.app.steps, vec![Timestamp(5)], "the step");
    let home = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Home),
        unmodified: Key::Named(NamedKey::Home),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let size = PhysicalSize::new(3, 4);
    for changed in [false, true] {
        one.app.changed = changed;
        assert_eq!(one.input(&mut host, ONLY, &home, size).unwrap(), changed);
    }
    assert_eq!(one.app.inputs, vec![size, size], "the input and its size");
    assert_eq!(
        one.draw(&host, ONLY, size).unwrap().len(),
        3,
        "the app's draw list"
    );
    assert!(
        !one.delivered(&mut host).unwrap(),
        "nothing to read on the bus"
    );
    one.step_failed(DesktopError::Step(Vec::new())).unwrap();
    assert_eq!(one.app.failed, 1, "the app decides about a failed step");
    one.focused(ONLY, true);
    assert_eq!(one.theme(), None, "the window's theme");
    let light = Theme::new(Palette::Light);
    one.app.theme = Some(light.clone());
    assert_eq!(one.theme(), Some(&light), "the app's theme");

    one.close_requested(ONLY);
    assert!(one.windows().is_empty(), "closed");
    let _cleanup = fs::remove_dir_all(&folder);
}
