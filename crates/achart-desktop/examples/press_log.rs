//! Logs when each window becomes active and when a press reaches it, with what the host makes of
//! the press (ADR 0105), to try the rule by hand on a system.
//!
//! Usage: `cargo run -p achart-desktop --example press_log [busy]`. With `busy`, each redraw takes
//! half a second, so a press may wait behind one.
//!
//! It opens two windows. Bring one forward from another app in each way the system has: a click in
//! it, on its title bar and in the task bar, the keyboard's window switcher followed by Enter or
//! Space, and a click from one of the two into the other. A line shows the milliseconds since the
//! start and since the window became active. Each press that only brought a window forward has to
//! say `no`, and one made a moment later `yes`.
//!
//! Hold a key while you switch away, and one while you switch to a window. The release that the
//! system makes up on the way out has to say `no`. A key that was held on the way in has to show as
//! `Repeated` until it comes up. A `Pressed` for it means that its first repeat has no mark of one,
//! which is open for Windows (#1140).

#![expect(clippy::print_stdout, reason = "the log is what it is for")]

use std::collections::BTreeMap;
use std::time::Duration;

use achart_core::Timestamp;
use achart_desktop::{
    DesktopError, FileStorage, Host, LogicalSize, MultiWindowApp, WindowKey, WindowOptions,
    monotonic_clock, run_windows,
};
use achart_draw::input::{Input, KeyState, PointerAction, TouchPhase};
use achart_draw::theme::{ColorToken, FontToken, Mode, Theme, WeightToken};
use achart_draw::{Command, Font, Length, Point, Weight};

/// How many lines a window shows.
const LINES: usize = 24;
/// How long a redraw takes with `busy`, in nanoseconds.
const BUSY: u64 = 500_000_000;

struct PressLog {
    clock: achart_chart::Clock,
    open: Vec<WindowKey>,
    /// When each window became active, while it is.
    active: BTreeMap<WindowKey, u64>,
    lines: Vec<String>,
    is_busy: bool,
    /// Whether the last line of a window's press was a move, since one is enough.
    moved: bool,
}

impl PressLog {
    fn log(&mut self, window: WindowKey, what: &str) {
        let now = (self.clock)();
        let since = self.active.get(&window).map_or_else(
            || "not active".into(),
            |from| format!("active for {} ms", milliseconds(now.saturating_sub(*from))),
        );
        let line = format!(
            "{:>8} ms  window {}  {what} ({since})",
            milliseconds(now),
            window.0
        );
        println!("{line}");
        self.lines.push(line);
    }
}

fn milliseconds(nanoseconds: u64) -> u64 {
    nanoseconds / 1_000_000
}

/// What the user did, if `input` may be part of a press.
fn part_of_a_press(input: &Input) -> Option<String> {
    match input {
        Input::Pointer(pointer) => match pointer.action {
            PointerAction::Pressed(button) => Some(format!("{button:?} button down")),
            PointerAction::Released(button) => Some(format!("{button:?} button up")),
            PointerAction::Left => Some("pointer left".into()),
            PointerAction::Moved => Some("moved".into()),
        },
        Input::Touch(touch) => match touch.phase {
            TouchPhase::Started | TouchPhase::Ended | TouchPhase::Cancelled => {
                Some(format!("finger {} {:?}", touch.finger, touch.phase))
            }
            TouchPhase::Moved => Some("moved".into()),
        },
        Input::Key(key) => match key.state {
            KeyState::Pressed | KeyState::Released | KeyState::Repeated => {
                Some(format!("key {:?} {:?}", key.unmodified, key.state))
            }
        },
        Input::Wheel(_) => None,
    }
}

impl MultiWindowApp for PressLog {
    fn before_step(&mut self, _host: &mut Host, _now: Timestamp) -> Result<(), DesktopError> {
        Ok(())
    }

    fn windows(&self) -> Vec<(WindowKey, String)> {
        let title = |key: &WindowKey| (*key, format!("Presses, window {}", key.0));
        self.open.iter().map(title).collect()
    }

    fn input(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        input: &Input,
        _size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        let Some(what) = part_of_a_press(input) else {
            return Ok(false);
        };
        let counts = host.press_counts_at_once();
        // Only a move in a press that counts, and the first one alone.
        let is_move = what == "moved";
        if is_move && (self.moved || !counts) {
            return Ok(false);
        }
        self.moved = is_move;
        let counts = if counts { "yes" } else { "no" };
        let can = host.presses_in(window);
        self.log(window, &format!("{what}: counts {counts}, {can:?}"));
        Ok(true)
    }

    fn delivered(&mut self, _host: &mut Host) -> Result<bool, DesktopError> {
        Ok(false)
    }

    fn draw(
        &mut self,
        _host: &mut Host,
        _window: WindowKey,
        _size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        if self.is_busy {
            let until = (self.clock)().saturating_add(BUSY);
            while (self.clock)() < until {
                std::hint::spin_loop();
            }
        }
        let last = self.lines.len().saturating_sub(LINES);
        let mut y = 8.0;
        let texts = self.lines.iter().skip(last).map(|line| {
            y += 18.0;
            Command::Text {
                origin: Point::new(12.0, y),
                content: line.clone(),
                size: Length::Pixels(13.0),
                color: ColorToken::Text.into(),
                font: Font::Token(FontToken::Ui),
                weight: Weight::Token(WeightToken::Text),
            }
        });
        Ok(texts.collect())
    }

    fn close_requested(&mut self, _host: &mut Host, window: WindowKey) -> Result<(), DesktopError> {
        self.open.retain(|key| *key != window);
        Ok(())
    }

    fn focused(&mut self, _host: &mut Host, window: WindowKey, focused: bool) -> bool {
        if focused {
            self.active.insert(window, (self.clock)());
            self.log(window, "became active");
        } else {
            self.log(window, "no longer active");
            self.active.remove(&window);
        }
        true
    }
}

/// The version of winit in the workspace's lock file, since what it reports may change with it.
fn winit_version() -> String {
    let lock = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock");
    let lock = std::fs::read_to_string(lock).unwrap_or_default();
    let mut lines = lock.lines().skip_while(|line| *line != r#"name = "winit""#);
    lines.nth(1).unwrap_or("version unknown").to_owned()
}

fn main() -> Result<(), DesktopError> {
    // Nothing is stored: no plugin runs.
    let store = |name: &str| {
        let folder = std::env::temp_dir().join("achart-press-log").join(name);
        FileStorage::new(folder, 0)
    };
    let host = Host::new(1, store("plugins"), store("catalogs"))?;
    let app = PressLog {
        clock: monotonic_clock(),
        open: vec![WindowKey(1), WindowKey(2)],
        active: BTreeMap::new(),
        lines: Vec::new(),
        is_busy: std::env::args().any(|argument| argument == "busy"),
        moved: false,
    };
    println!(
        "{} {}, winit {}, busy: {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        winit_version(),
        app.is_busy
    );
    let options = WindowOptions {
        title: "Presses".into(),
        // Each step draws both windows, and nothing here needs one.
        step_every: Duration::from_mins(1),
        theme: Theme::new(Mode::Dark),
        icon: None,
    };
    run_windows(host, app, options)
}
