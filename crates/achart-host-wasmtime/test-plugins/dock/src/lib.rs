//! The minimal shell of T10 (DESIGN §10, ADR 0064), built with `shell_plugin!`: a toolbar
//! along the top of each window, the window's chart layout below it, and the watchlist of T7
//! (`test.watchlist`) docked on the right, behind a divider the user drags to resize the dock.
//!
//! The shell docks only the watchlist; other panels in the window stay hidden. The toolbar's one
//! button, "Watchlist", shows while the watchlist is installed as a panel or open in the window.
//! A press opens the watchlist with the Open panel call if it is closed, shows the dock if it is
//! hidden, and closes the watchlist with Close panel otherwise. The shell's command
//! `toggle-dock`, bound to Primary+Shift+D, hides the dock and shows it again without closing the
//! watchlist, which keeps running.
//!
//! Every window shares one layout, the dock's width and whether the dock shows, which is the
//! shell's state. Save writes the width as a little-endian `f32` followed by one byte, 1 if the
//! dock shows and 0 if not. Start fails on a state that doesn't decode.
//!
//! The command `trap` traps, for host tests of a failed shell.

use std::collections::BTreeMap;

use achart_sdk::Shell;
use achart_sdk::commands::{Chord, Command as Declared, Commands, Key as ChordKey, Keybinding};
use achart_sdk::core::WindowId;
use achart_sdk::draw::input::{Button, Input, Modifiers, PointerAction, PointerEvent};
use achart_sdk::draw::text::{Measure, Run};
use achart_sdk::draw::theme::{ColorToken, FontToken, LengthToken, Lengths, WeightToken};
use achart_sdk::draw::{Command, Font, Length, Point, Rect, Weight};
use achart_sdk::host::shell::call;
use achart_sdk::host::{HostError, LogLevel, log};
use achart_sdk::panel::{Cursor, Event, Handled};
use achart_sdk::shell::{
    Installed, Item, ShellCall, ShellCallAnswer, ShellCommand, ShellInput, ShellViewed, WindowView,
};

/// The watchlist's plugin id, the panel this shell docks.
const WATCHLIST: &str = "test.watchlist";

/// The shell's own commands.
const COMMANDS: Commands = Commands {
    commands: &[
        Declared::new("toggle-dock", "Show or hide the dock"),
        Declared::new("trap", "Trap, for host tests"),
    ],
    keybindings: &[Keybinding {
        chord: Chord {
            modifiers: Modifiers::SHIFT,
            primary: true,
            key: ChordKey::Character("d"),
        },
        command: "toggle-dock",
    }],
    menu: &[],
};

/// The dock's width before the user drags the divider, in pixels. The watchlist's table reads
/// well at this width with the base lengths.
const DOCK_WIDTH: f32 = 240.0;

/// The narrowest the user can drag the dock, in pixels.
const MIN_DOCK: f32 = 120.0;

/// The narrowest the user can drag the charts, in pixels.
const MIN_CHARTS: f32 = 160.0;

/// The width of the divider's region between the charts and the dock, in pixels. It is wider
/// than the line drawn in it, as the host's chart dividers take a press within 4 pixels.
const GRIP: f32 = 8.0;

/// The length of the shell's state.
const STATE_BYTES: usize = 5;

/// The layout every window shows, which Save gives.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    /// The dock's width, in pixels, before it is fitted to a window. Finite and positive.
    dock_width: f32,
    /// Whether the dock shows the watchlist when it is open.
    dock_shown: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            dock_width: DOCK_WIDTH,
            dock_shown: true,
        }
    }
}

impl Layout {
    /// The layout `state` holds, as Save writes it.
    fn decode(state: &[u8]) -> Result<Self, String> {
        let Ok([w0, w1, w2, w3, shown]) = <[u8; STATE_BYTES]>::try_from(state) else {
            return Err(format!(
                "a saved state of {} bytes doesn't decode",
                state.len()
            ));
        };
        let dock_width = f32::from_le_bytes([w0, w1, w2, w3]);
        if !dock_width.is_finite() || dock_width <= 0.0 {
            return Err(format!("a dock {dock_width} wide doesn't decode"));
        }
        let dock_shown = match shown {
            0 => false,
            1 => true,
            other => return Err(format!("the dock-shown byte is {other}, not 0 or 1")),
        };
        Ok(Self {
            dock_width,
            dock_shown,
        })
    }

    fn encode(self) -> Vec<u8> {
        let mut state = self.dock_width.to_le_bytes().to_vec();
        state.push(u8::from(self.dock_shown));
        state
    }
}

/// The shell.
#[derive(Debug, Default)]
struct Dock {
    layout: Layout,
    /// Whether the last Installed lists the watchlist as a panel.
    watchlist_installed: bool,
    /// Where each window's last View put what takes a press.
    windows: BTreeMap<WindowId, Placed>,
    /// The divider being dragged, from its press to its release.
    drag: Option<Drag>,
}

/// Where a window's last View put the toolbar's button and the divider.
#[derive(Clone, Copy, Debug)]
struct Placed {
    /// The Watchlist button, if the toolbar shows it.
    button: Option<Rect>,
    /// The watchlist's node, if it is open in the window.
    watchlist: Option<u64>,
    /// The divider, while the dock shows.
    divider: Option<Rect>,
    /// The part of the content area below the toolbar, which the charts and the dock share.
    room: Rect,
}

/// A drag of the divider.
#[derive(Clone, Copy, Debug)]
struct Drag {
    window: WindowId,
    /// How far right of the divider's left edge the press was.
    grab: f32,
}

impl Shell for Dock {
    fn installed(&mut self, installed: Installed) -> Result<(), String> {
        self.watchlist_installed = installed
            .panels
            .iter()
            .any(|panel| panel.plugin == WATCHLIST);
        Ok(())
    }

    fn view(
        &mut self,
        view: &WindowView,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<ShellViewed, String> {
        let toolbar = Toolbar::of(lengths);
        let (bar, room) = toolbar.cut(view.content);
        let watchlist = view
            .panels
            .iter()
            .find(|panel| panel.plugin == WATCHLIST)
            .map(|panel| panel.node);
        let mut commands = vec![Command::FillRects {
            color: ColorToken::Surface1.into(),
            rects: vec![bar],
        }];
        let button = (self.watchlist_installed || watchlist.is_some()).then(|| {
            let shown = watchlist.is_some() && self.layout.dock_shown;
            toolbar.button(&mut commands, bar, shown, measure)
        });
        let docked = watchlist.filter(|_| self.layout.dock_shown);
        let split = docked.map(|node| Split::of(room, self.layout.dock_width, node));
        let mut regions = vec![bar];
        let charts = split.map_or(room, |split| split.charts);
        if let Some(split) = split {
            commands.push(split.line(lengths));
            regions.push(split.divider);
        }
        let mut items = vec![
            Item::Drawing {
                step: 1,
                commands,
                regions,
            },
            Item::Charts {
                area: charts,
                chart: None,
                legend: None,
                header_width: None,
                by_chart: Vec::new(),
            },
        ];
        items.extend(split.map(|split| Item::Panel {
            node: split.node,
            area: split.dock,
            step: 1,
        }));
        self.windows.insert(
            view.window,
            Placed {
                button,
                watchlist,
                divider: split.map(|split| split.divider),
                room,
            },
        );
        Ok(ShellViewed {
            items,
            text_area: None,
        })
    }

    fn input(
        &mut self,
        input: &ShellInput,
        _lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let Event::Input(Input::Pointer(PointerEvent { action, point, .. })) = input.event else {
            return Ok(Handled::default());
        };
        // The host ends a press's capture on any release and when the pointer leaves, so the
        // drag ends there too: a primary release it sends elsewhere would leave it on.
        Ok(match action {
            PointerAction::Pressed(Button::Primary) => {
                self.drag = None;
                self.press(input.window, point)
            }
            PointerAction::Moved => self.moved(input.window, point),
            PointerAction::Pressed(_) | PointerAction::Released(_) | PointerAction::Left => {
                self.end_drag()
            }
        })
    }

    fn command(&mut self, command: &ShellCommand) -> Result<(), String> {
        match command.command.as_str() {
            "toggle-dock" => self.layout.dock_shown = !self.layout.dock_shown,
            "trap" => trap()?,
            other => return Err(format!("the shell has no command {other}")),
        }
        Ok(())
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.layout.encode())
    }
}

impl Dock {
    /// Handles a primary press at `point` in `window`: on the button it opens, closes or shows
    /// the watchlist, and on the divider it starts a drag.
    fn press(&mut self, window: WindowId, point: Point) -> Handled {
        let Some(placed) = self.windows.get(&window).copied() else {
            return Handled::default();
        };
        if placed.button.is_some_and(|button| contains(button, point)) {
            self.toggle_watchlist(window, placed.watchlist);
            return redrawn(Cursor::Hand);
        }
        match placed.divider.filter(|&divider| contains(divider, point)) {
            Some(divider) => {
                self.drag = Some(Drag {
                    window,
                    grab: point.x - divider.x,
                });
                used(Cursor::ResizeLeftRight)
            }
            None => Handled::default(),
        }
    }

    /// Opens the watchlist if it is closed, shows the dock if it is hidden, and closes the
    /// watchlist otherwise.
    ///
    /// The window keeps the node the host answers with until its next View, so a second press
    /// before the host asks for one closes the watchlist the first opened instead of opening
    /// another.
    fn toggle_watchlist(&mut self, window: WindowId, watchlist: Option<u64>) {
        let opened = match watchlist {
            Some(node) if self.layout.dock_shown => {
                let _closed = act(ShellCall::ClosePanel { node });
                None
            }
            Some(node) => {
                self.layout.dock_shown = true;
                Some(node)
            }
            None => {
                self.layout.dock_shown = true;
                let answer = act(ShellCall::OpenPanel {
                    window,
                    plugin: WATCHLIST,
                });
                match answer {
                    Ok(ShellCallAnswer::Node(node)) => Some(node),
                    Ok(_) | Err(_) => None,
                }
            }
        };
        if let Some(placed) = self.windows.get_mut(&window) {
            placed.watchlist = opened;
        }
    }

    /// Moves the divider under the pointer during a drag, and otherwise gives the cursor for
    /// what is under `point`.
    fn moved(&mut self, window: WindowId, point: Point) -> Handled {
        if let Some(drag) = self.drag.filter(|drag| drag.window == window) {
            if let Some(placed) = self.windows.get(&drag.window) {
                let right = placed.room.x + placed.room.width;
                let left_edge = point.x - drag.grab;
                self.layout.dock_width = fit_dock(right - GRIP - left_edge, placed.room.width);
            }
            return redrawn(Cursor::ResizeLeftRight);
        }
        let placed = self.windows.get(&window);
        let over = |rect: Option<Rect>| rect.is_some_and(|rect| contains(rect, point));
        let cursor = match placed {
            Some(placed) if over(placed.button) => Cursor::Hand,
            Some(placed) if over(placed.divider) => Cursor::ResizeLeftRight,
            Some(_) | None => Cursor::Arrow,
        };
        Handled {
            cursor,
            ..Handled::default()
        }
    }

    /// Ends a drag of the divider, if one is on.
    fn end_drag(&mut self) -> Handled {
        match self.drag.take() {
            Some(_) => used(Cursor::ResizeLeftRight),
            None => Handled::default(),
        }
    }
}

/// The toolbar's sizes, from the theme.
#[derive(Clone, Copy)]
struct Toolbar {
    text_size: f32,
    padding: f32,
    height: f32,
}

impl Toolbar {
    fn of(lengths: &Lengths) -> Self {
        let text_size = lengths.length(LengthToken::TextMd);
        let padding = lengths.length(LengthToken::SmallSpace);
        Self {
            text_size,
            padding,
            height: text_size + 2.0 * padding,
        }
    }

    /// Cuts `content` into the toolbar along its top and the room below it.
    fn cut(self, content: Rect) -> (Rect, Rect) {
        let bar = Rect {
            height: self.height.min(content.height),
            ..content
        };
        let room = Rect {
            y: content.y + bar.height,
            height: content.height - bar.height,
            ..content
        };
        (bar, room)
    }

    /// Draws the Watchlist button at the left of `bar`, lit if the watchlist shows, and returns
    /// where it is.
    fn button(
        self,
        commands: &mut Vec<Command>,
        bar: Rect,
        lit: bool,
        measure: &dyn Measure,
    ) -> Rect {
        let text = "Watchlist";
        let run = Run {
            content: text,
            size: self.text_size,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        let measured = measure.measure(&run);
        let rect = Rect {
            width: measured.advance + 2.0 * self.padding,
            ..bar
        };
        let fill = if lit {
            ColorToken::Accent
        } else {
            ColorToken::Surface2
        };
        commands.push(Command::FillRects {
            color: fill.into(),
            rects: vec![rect],
        });
        commands.push(Command::Text {
            origin: Point::new(
                rect.x + self.padding,
                rect.y + self.padding + measured.ascent,
            ),
            content: text.into(),
            size: Length::Pixels(self.text_size),
            color: ColorToken::Text.into(),
            font: run.font,
            weight: run.weight,
        });
        rect
    }
}

/// How the room below the toolbar splits between the charts, the divider and the dock.
#[derive(Clone, Copy, Debug)]
struct Split {
    charts: Rect,
    divider: Rect,
    /// The dock, where the panel shows.
    dock: Rect,
    node: u64,
}

impl Split {
    /// Splits `room` with a dock `dock_width` wide, fitted to it, that shows the panel `node`.
    fn of(room: Rect, dock_width: f32, node: u64) -> Self {
        let dock = fit_dock(dock_width, room.width);
        let right = room.x + room.width;
        let divider = Rect {
            x: right - dock - GRIP,
            width: GRIP,
            ..room
        };
        Self {
            charts: Rect {
                width: (divider.x - room.x).max(0.0),
                ..room
            },
            divider,
            dock: Rect {
                x: right - dock,
                width: dock,
                ..room
            },
            node,
        }
    }

    /// The line drawn down the middle of the divider.
    fn line(self, lengths: &Lengths) -> Command {
        let width = lengths.length(LengthToken::ThinLineWidth);
        Command::FillRects {
            color: ColorToken::Divider.into(),
            rects: vec![Rect {
                x: self.divider.x + (GRIP - width) / 2.0,
                width,
                ..self.divider
            }],
        }
    }
}

/// `dock_width` kept between [`MIN_DOCK`] and what leaves the charts [`MIN_CHARTS`] of `room`
/// pixels. A room too narrow for both keeps the dock at [`MIN_DOCK`], and the host clips what
/// doesn't fit.
fn fit_dock(dock_width: f32, room: f32) -> f32 {
    let widest = (room - GRIP - MIN_CHARTS).max(MIN_DOCK);
    dock_width.max(MIN_DOCK).min(widest)
}

/// Makes `shell_call`, logs it with the host's answer, and returns the answer.
fn act(shell_call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
    let answer = call(shell_call);
    log(LogLevel::Info, &format!("{shell_call:?}: {answer:?}"));
    answer
}

/// An answer that used the event.
fn used(cursor: Cursor) -> Handled {
    Handled {
        used: true,
        redraw: false,
        wake: false,
        cursor,
    }
}

/// An answer that used the event and asks for a View.
fn redrawn(cursor: Cursor) -> Handled {
    Handled {
        redraw: true,
        ..used(cursor)
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x < rect.x + rect.width
        && point.y >= rect.y
        && point.y < rect.y + rect.height
}

/// Starts the shell with the layout in `state`, or the default one.
fn dock(state: Option<&[u8]>) -> Result<Dock, String> {
    Ok(Dock {
        layout: state.map(Layout::decode).transpose()?.unwrap_or_default(),
        ..Dock::default()
    })
}

#[cfg(target_arch = "wasm32")]
fn trap() -> Result<(), String> {
    core::arch::wasm32::unreachable()
}

#[cfg(not(target_arch = "wasm32"))]
fn trap() -> Result<(), String> {
    Err("trapped on purpose".into())
}

achart_sdk::shell_plugin!(dock, id = "test.dock", commands = COMMANDS);

#[cfg(test)]
mod tests;
