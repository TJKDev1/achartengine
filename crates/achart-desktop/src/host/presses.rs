//! Which presses the user meant for the window they went to (ADR 0105, "Asking").
//!
//! A press that brings a window to the front may be meant for the window alone, so it orders
//! nothing and confirms nothing. The loop notes here which window is active and every input before
//! anything else sees it. The app asks [`Host::press_counts`](Host::press_counts), and a
//! panel's request for an order goes by the same record.

use std::collections::BTreeMap;
use std::rc::Rc;

use achart_core::NodeId;
use achart_draw::input::{Button, Input, Key, KeyState, PointerAction, TouchPhase};

use super::Host;
use crate::WindowKey;

/// How long a window has to be active before a press in it counts, in nanoseconds.
///
/// A press that brings a window to the front reaches the window too, and winit ties nothing between
/// it and the news that the window is active. So only the time tells such a press apart. On macOS
/// it came 0 to 3 ms after that news, tried with the example `press_log`. The other systems weren't
/// tried yet (#1140).
const SETTLED: u64 = 300_000_000;
/// How long before a press the screen it confirms was there in an active window, and no other press
/// came, in nanoseconds.
const APART: u64 = 1_000_000_000;
/// How much of a stretch of work counts as time that went by, in nanoseconds.
///
/// winit gives no time with an event. A press that waited behind a slow redraw would look as late
/// as the redraw took, so work hardly counts. It counts a little, so that a window that draws all
/// the time still settles.
const MOST_WORK: u64 = 50_000_000;

/// When something opened that a press may confirm, from [`Host::press_mark`](Host::press_mark).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PressMark(u64);

/// Whether a press in a window can count at all, from
/// [`Host::presses_in`](Host::presses_in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowPresses {
    /// The system has said that the window is active, so its presses count once it has been for a
    /// moment.
    Count,
    /// The user pressed something in the window, and the system still didn't say that it is active.
    /// It doesn't tell which window is, such as X11 without a window manager and Wayland without a
    /// keyboard, so no press counts there.
    NeverCount,
    /// Neither has happened yet. The window may only be behind another.
    NotKnown,
}

impl Host {
    /// Whether the user meant the input handled now for what opened or changed at `since`. It
    /// answers only while an input is handled, and says `false` afterwards.
    ///
    /// Ask it before something that needs the user's yes, such as confirming an order or
    /// [removing a stop](Self::remove_stop) (ADR 0105). The input has to belong to a press of a
    /// button, a finger or a key for which this holds:
    ///
    /// - It began at least a second after `since`, so the user had time to read. The press that
    ///   opened a dialog never confirms it, even while it is still held.
    /// - It began at least a second after its window became active. The press that brought the
    ///   window to the front may be meant for that alone, and a dialog that opened while the user
    ///   was elsewhere is as new to them as one that opens now.
    /// - It began at least a second after the press before it, in any window. So a double-click
    ///   doesn't open a dialog and confirm it.
    ///
    /// The answer is the same from the event in which the press goes down to the one in which it
    /// comes up. A held key's repeats don't count. It uses nothing up, so ask as often as you like.
    ///
    /// The event loop notes each input before the app gets it. What didn't come from the user, such
    /// as a command, a palette plan or the developer channel, is no press. Outside the loop, as in
    /// an app's tests, [`with_input`](Self::with_input) notes one.
    ///
    /// An app that runs a command of its own while it handles an input, such as the one the user
    /// picked with Enter, runs it in [`without_input`](Self::without_input). Otherwise this takes
    /// the Enter for an answer to what the command asks.
    ///
    /// It doesn't know in which window the dialog is, since one may lie over all of them. If yours
    /// belongs to one window, check that the input is that window's.
    #[must_use]
    pub fn press_counts(&self, since: PressMark) -> bool {
        self.presses.is_apart(since)
    }

    /// Whether the user meant the input handled now for its window, however soon it came after
    /// what opened there or after another press. It answers only while an input is handled, and
    /// says `false` afterwards.
    ///
    /// This checks less than [`press_counts`](Self::press_counts): only that the window was active
    /// for 0.3 seconds when the press began. A panel's request for an order goes by the same. Here
    /// too, run the app's own commands in [`without_input`](Self::without_input).
    #[must_use]
    pub fn press_counts_at_once(&self) -> bool {
        self.presses.is_settled()
    }

    /// The time now, to give to [`press_counts`](Self::press_counts) later. Take one when a dialog
    /// opens, and a new one whenever something in it changes that the user goes by, such as a
    /// price or a size.
    #[must_use]
    pub fn press_mark(&self) -> PressMark {
        self.presses.mark()
    }

    /// Whether presses in the window `key` can count at all, so the app can tell the user why none
    /// does.
    #[must_use]
    pub fn presses_in(&self, key: WindowKey) -> WindowPresses {
        self.presses.in_window(key)
    }

    /// Ends every press in every window: what the user holds down now confirms and orders nothing
    /// until it goes down again. Call it when a dialog opens over the panels. The app and the
    /// panels still get the events.
    pub fn end_presses(&mut self) {
        self.presses.end_all();
        for hosted in self.links.values().filter_map(|link| link.panel.as_ref()) {
            hosted.end_presses();
        }
    }

    /// Runs `handle` for `input` in the window `key`, and notes the input first, so that
    /// [`press_counts`](Self::press_counts) and a panel's request for an order can tell what the
    /// user meant. The event loop does this for each input, so only an app without the loop calls
    /// it, or an app's test. An app must not call it with an input that didn't come from the user.
    ///
    /// The loop also knows how long it worked, and counts little of that as time in which the user
    /// could look. Without it, a slow redraw counts in full, so a click that waited behind one may
    /// count though it brought the window forward.
    pub fn with_input<T>(
        &mut self,
        key: WindowKey,
        input: &Input,
        handle: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.presses.begin(key, input);
        let handled = handle(self);
        self.presses.end();
        handled
    }

    /// Runs `run` as if no input were handled, so no press counts for what it does. A command the
    /// user picked and the steps of a palette plan run this way: the press that picked them is no
    /// answer to what they ask. Afterwards the input goes on as before.
    pub fn without_input<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let input = self.presses.now.take();
        let ran = run(self);
        self.presses.now = input;
        ran
    }

    /// Notes whether a press counts while the shell runs a command, for tests.
    #[cfg(test)]
    pub(crate) fn note_command(&mut self) {
        let counts = self.press_counts_at_once();
        self.presses.in_commands.push(counts);
    }

    /// Notes that the system made the window `key` active, or that it no longer is. The event loop
    /// does this, so only an app without the loop calls it, or an app's test.
    pub fn note_window_active(&mut self, key: WindowKey, is_active: bool) {
        self.presses.set_active(key, is_active);
    }

    /// The host with `clock`, in nanoseconds, to measure the time between presses, so an app's test
    /// needn't wait.
    #[must_use]
    pub fn with_press_clock(mut self, clock: Rc<dyn Fn() -> u64>) -> Self {
        self.hand_orders.set_steady_clock(Rc::clone(&clock));
        self.presses = Presses::new(clock);
        self
    }

    /// Ends what the user holds down in the panel `node`, which left its window or lost the
    /// keyboard: the host may send its release elsewhere, or nowhere.
    pub(crate) fn end_panel_presses(&self, node: NodeId) {
        if let Some(hosted) = self.links.get(&node).and_then(|link| link.panel.as_ref()) {
            hosted.end_presses();
        }
    }
}

/// The record of the windows and what is held down in them.
pub(crate) struct Presses {
    /// A clock in nanoseconds that never goes back.
    clock: Rc<dyn Fn() -> u64>,
    passed: Passed,
    windows: BTreeMap<WindowKey, Window>,
    /// When the latest press began, in any window.
    latest: Option<u64>,
    /// What the input handled now belongs to, and whether it ends with it.
    now: Option<(WindowKey, Source, Ends)>,
    /// Whether a press counted in each command the shell ran.
    #[cfg(test)]
    pub(crate) in_commands: Vec<bool>,
}

/// What the event loop does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Loop {
    /// It handles events and draws.
    Works,
    /// It waits for the next event.
    #[default]
    Waits,
}

/// The time that went by for the user, without most of the time the loop worked.
#[derive(Clone, Copy, Debug, Default)]
struct Passed {
    /// Up to `from`.
    total: u64,
    from: u64,
    now: Loop,
}

#[derive(Debug, Default)]
struct Window {
    /// Since when it is active, while it is.
    active_since: Option<u64>,
    /// Whether the system ever said that it is.
    was_active: bool,
    /// When the first press came before that.
    unnoticed: Option<u64>,
    held: Vec<Press>,
}

#[derive(Debug)]
struct Press {
    source: Source,
    began: u64,
    /// When the press before it began, in any window.
    before: Option<u64>,
    /// Since when its window was active when it began, if it was.
    active_since: Option<u64>,
}

impl Press {
    /// Whether it began at least `time` after its window became active.
    fn is_settled(&self, time: u64) -> bool {
        self.active_since
            .is_some_and(|since| self.began.saturating_sub(since) >= time)
    }
}

/// Something the user can hold down.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Button(Button),
    Finger(u64),
    /// A key, as the layout gives it with no modifier held.
    Key(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ends {
    Yes,
    No,
}

impl Passed {
    /// The time that went by up to `now`.
    fn until(self, now: u64) -> u64 {
        let more = now.saturating_sub(self.from);
        let counted = match self.now {
            Loop::Works => more.min(MOST_WORK),
            Loop::Waits => more,
        };
        self.total.saturating_add(counted)
    }

    /// Goes on from `now` with a stretch of work, or of waiting.
    fn turn(&mut self, now: u64, next: Loop) {
        self.total = self.until(now);
        self.from = now;
        self.now = next;
    }
}

impl Presses {
    pub(super) fn new(clock: Rc<dyn Fn() -> u64>) -> Self {
        Self {
            clock,
            passed: Passed::default(),
            windows: BTreeMap::new(),
            latest: None,
            now: None,
            #[cfg(test)]
            in_commands: Vec::new(),
        }
    }

    fn time(&self) -> u64 {
        self.passed.until((self.clock)())
    }

    /// Notes that the loop starts with `next`.
    pub(crate) fn turn(&mut self, next: Loop) {
        self.passed.turn((self.clock)(), next);
    }

    /// Notes that the window `key` became active, or no longer is.
    pub(super) fn set_active(&mut self, key: WindowKey, is_active: bool) {
        let time = self.time();
        let window = self.windows.entry(key).or_default();
        if is_active {
            window.was_active = true;
            window.active_since.get_or_insert(time);
        } else {
            window.active_since = None;
            // The rest of a press may go to another window.
            window.held.clear();
        }
    }

    /// Forgets the window `key`, which closed.
    pub(crate) fn forget(&mut self, key: WindowKey) {
        self.windows.remove(&key);
    }

    /// Takes in `input` in the window `key`, before anything acts on it. Call [`end`](Self::end)
    /// after that.
    pub(super) fn begin(&mut self, key: WindowKey, input: &Input) {
        self.now = None;
        let time = self.time();
        let window = self.windows.entry(key).or_default();
        let (source, ends) = match input {
            Input::Pointer(event) => match event.action {
                PointerAction::Pressed(button) => {
                    let source = Source::Button(button);
                    window.press(source.clone(), time, &mut self.latest);
                    (source, Ends::No)
                }
                PointerAction::Moved => (Source::Button(Button::Primary), Ends::No),
                PointerAction::Released(button) => (Source::Button(button), Ends::Yes),
                PointerAction::Left => {
                    // The window may never hear the release.
                    window
                        .held
                        .retain(|press| !matches!(press.source, Source::Button(_)));
                    return;
                }
            },
            Input::Touch(event) => {
                let source = Source::Finger(event.finger);
                match event.phase {
                    TouchPhase::Started => {
                        window.press(source.clone(), time, &mut self.latest);
                        (source, Ends::No)
                    }
                    TouchPhase::Moved => (source, Ends::No),
                    TouchPhase::Ended => (source, Ends::Yes),
                    TouchPhase::Cancelled => return window.let_go(&source),
                }
            }
            // The chord is one press, which the other key makes.
            Input::Key(event) if event.unmodified.may_be_modifier() => return,
            Input::Key(event) => {
                let source = Source::Key(event.unmodified.clone());
                match event.state {
                    KeyState::Pressed => {
                        window.press(source.clone(), time, &mut self.latest);
                        (source, Ends::No)
                    }
                    // Nobody presses anything at that moment.
                    KeyState::Repeated => return,
                    KeyState::Released => (source, Ends::Yes),
                }
            }
            Input::Wheel(_) => return,
        };
        self.now = Some((key, source, ends));
    }

    /// Ends the input.
    pub(super) fn end(&mut self) {
        if let Some((key, source, Ends::Yes)) = self.now.take()
            && let Some(window) = self.windows.get_mut(&key)
        {
            window.let_go(&source);
        }
    }

    /// The press the input handled now belongs to.
    fn press(&self) -> Option<&Press> {
        let (key, source, _) = self.now.as_ref()?;
        let held = &self.windows.get(key)?.held;
        held.iter().find(|press| press.source == *source)
    }

    /// Ends every press, so what the user holds down counts for nothing until it goes down again.
    pub(super) fn end_all(&mut self) {
        for window in self.windows.values_mut() {
            window.held.clear();
        }
    }

    /// Whether the input handled now is one of the window `key`, and belongs to a press that
    /// counts for it.
    pub(super) fn counts_in(&self, key: WindowKey) -> bool {
        self.now.as_ref().is_some_and(|now| now.0 == key) && self.is_settled()
    }

    /// Whether the input handled now belongs to a press in a window that had settled.
    pub(super) fn is_settled(&self) -> bool {
        self.press().is_some_and(|press| press.is_settled(SETTLED))
    }

    /// Whether it also came long enough after `since` and after the press before it.
    pub(super) fn is_apart(&self, since: PressMark) -> bool {
        self.press().is_some_and(|press| {
            let is_late = |from: u64| press.began.saturating_sub(from) >= APART;
            press.is_settled(APART) && is_late(since.0) && press.before.is_none_or(is_late)
        })
    }

    pub(super) fn mark(&self) -> PressMark {
        PressMark(self.time())
    }

    pub(super) fn in_window(&self, key: WindowKey) -> WindowPresses {
        let Some(window) = self.windows.get(&key) else {
            return WindowPresses::NotKnown;
        };
        let time = self.time();
        let is_late = |from: u64| time.saturating_sub(from) >= SETTLED;
        if window.was_active {
            WindowPresses::Count
        } else if window.unnoticed.is_some_and(is_late) {
            WindowPresses::NeverCount
        } else {
            WindowPresses::NotKnown
        }
    }
}

impl Window {
    fn press(&mut self, source: Source, time: u64, latest: &mut Option<u64>) {
        // The host may have missed a release, so a second press starts anew.
        self.let_go(&source);
        if !self.was_active {
            self.unnoticed.get_or_insert(time);
        }
        self.held.push(Press {
            source,
            began: time,
            before: latest.replace(time),
            active_since: self.active_since,
        });
    }

    fn let_go(&mut self, source: &Source) {
        self.held.retain(|press| press.source != *source);
    }
}

#[cfg(test)]
mod tests;
