//! A shell plugin for `achart-host-wasmtime`'s tests and the desktop's: a bar of tabs above each
//! window's charts, with the window's panels docked on the right, built with `shell_plugin!`
//! (ADR 0064).
//!
//! The bar holds an "All" tab, which shows the window's whole chart layout, a tab for each chart,
//! which shows that chart alone, a "+" button, which opens the first installed panel plugin in
//! the window, and a "Split" button, which splits the chart shown. Pressing the tab of the chart
//! already shown alone types a new symbol for it: the shell takes the window's keyboard, text
//! the input method commits goes into the tab, Backspace takes a character back, Enter sets
//! the symbol and Escape gives up, and both give the keyboard back to the chart. Each panel
//! has a header with its title and a "×" button that closes it. A secondary-button press on a
//! chart opens a menu of the installed commands in the chart's menu, and pressing one runs it.
//! The pointer leaving the shell asks for a redraw, as a shell that lights what is under the
//! pointer would.
//!
//! Its commands are `new-window`, which opens a window, `split`, which splits the chart the
//! window shows, and fault-injection commands for host tests:
//!
//! - `break`, after which every View fails, which fails the shell;
//! - `spin`, after which every View measures text until the host stops it;
//! - `fail-save`, after which every Save fails;
//! - `bloat`, after which Save gives one byte more than `MAX_SHELL_STATE_BYTES`;
//! - `call-on-move`, after which every pointer move tries to open a window (refused by the host);
//! - `call-on-wheel`, after which every wheel event tries to open a window (refused by the host);
//! - `trap-after-open`, after which the next primary press opens a window and traps mid-Input;
//! - `hide-panels`, after which every View leaves the window's panels out of its items;
//! - `show-panels`, after which Views dock the window's panels again;
//! - `run-self-on-press`, after which the next primary press calls `RunCommand` for `new-window`;
//! - `run-two-self-on-press`, after which the next primary press calls `RunCommand` for `new-window` twice;
//! - `run-self-then-close`, after which the next primary press queues `new-window` then closes the window;
//! - `run-self-in-cmd`, which calls `RunCommand` for `new-window` from inside Command;
//! - `act-then-err`, which opens a window and then returns an error from Command;
//! - `trap-save`, after which Save traps;
//! - `fail-input`, after which every Input returns an error (without failing the shell);
//! - `alternate`, after which every View shows another chart alone than the active one;
//! - `cover-all`, after which every View covers the whole window and Input swallows every event;
//! - `burn-fuel`, after which every View burns fuel until the host stops it;
//! - `open-palette`, which opens the command palette unscoped and unanchored in the window;
//! - `open-palette-scoped`, which opens the Symbols palette anchored to a fixed rect in the window;
//! - `open-palette-on-press`, after which the next primary press opens the Commands palette anchored
//!   at the press point;
//! - `open-palette-on-move`, after which every pointer move tries to open the palette (denied);
//! - `open-palette-in-view`, after which every View tries to open the palette (denied);
//! - `report`, which logs what reached the shell, so a host test can check it. From the last
//!   Installed: each tool plugin's id and name, the active tool and each command's shortcut.
//!   From the last View of the window it runs in: the time zone, and each chart's readout and
//!   source.
//!
//! An Installed that lists a command with the id `refuse-shell` fails too, which fails the
//! shell. The chart each window shows alone is its state, which Save gives as 16 bytes a
//! window, its id and the chart's, little-endian. Save keeps only the windows a View has shown
//! since Start, so a window closed before the shell last started drops out, and all of them
//! until the first View. It logs each call it makes with the host's answer.

use std::collections::BTreeMap;

use achart_sdk::Shell;
use achart_sdk::commands::{
    Chord, Command as Declared, Commands, Key as ChordKey, Keybinding, MenuContext,
};
use achart_sdk::core::{ChartId, WindowId};
use achart_sdk::draw::input::{
    Button, Input, Key, KeyState, Modifiers, NamedKey, PointerAction, TextEvent,
};
use achart_sdk::draw::text::{Measure, Run};
use achart_sdk::draw::theme::{ColorToken, FontToken, LengthToken, Lengths, WeightToken};
use achart_sdk::draw::{Command, Font, Length, Point, Rect, Weight};
use achart_sdk::host::command::{self, Availability};
use achart_sdk::host::shell::{call, open_palette};
use achart_sdk::host::{LogLevel, log};
use achart_sdk::palette::Scope;
use achart_sdk::panel::{Cursor, Event, Handled, TextArea};
use achart_sdk::shell::{
    CommandName, Installed, InstalledCommand, Item, KeyboardTarget, MAX_SHELL_STATE_BYTES,
    MAX_SYMBOL_BYTES, ShellCall, ShellCommand, ShellInput, ShellViewed, WindowChart, WindowView,
};
use achart_sdk::view::{Direction, Place};

/// The shell's own commands.
const COMMANDS: Commands = Commands {
    commands: &[
        Declared::new("draw-line", "Select the trendline"),
        Declared::new("clear-tool", "Clear the drawing tool"),
        Declared::new("new-window", "New window"),
        Declared::new("split", "Split chart"),
        Declared::new("break", "Break the shell"),
        Declared::new("spin", "Spin in every View"),
        Declared::new("fail-save", "Fail every Save"),
        Declared::new("bloat", "Save too much"),
        Declared::new("call-on-move", "Call on every pointer move"),
        Declared::new("call-on-wheel", "Call on every wheel event"),
        Declared::new(
            "trap-after-open",
            "Open a window then trap on the next press",
        ),
        Declared::new("hide-panels", "Leave panels out of every View"),
        Declared::new("show-panels", "Dock panels in every View again"),
        Declared::new(
            "run-self-on-press",
            "Run new-window via RunCommand on press",
        ),
        Declared::new(
            "run-two-self-on-press",
            "Run new-window twice via RunCommand on press",
        ),
        Declared::new(
            "run-self-then-close",
            "Run new-window then close window on press",
        ),
        Declared::new(
            "run-self-in-cmd",
            "Run new-window via RunCommand inside Command",
        ),
        Declared::new("act-then-err", "Open a window then return an error"),
        Declared::new("trap-save", "Trap on every Save"),
        Declared::new("fail-input", "Return an error on every Input"),
        Declared::new("alternate", "Show another chart alone than the active one"),
        Declared::new("cover-all", "Cover the whole window and swallow input"),
        Declared::new("burn-fuel", "Burn fuel in every View"),
        Declared::new("open-palette", "Open the command palette"),
        Declared::new("open-palette-scoped", "Open the scoped command palette"),
        Declared::new(
            "open-palette-on-press",
            "Open the command palette on next press",
        ),
        Declared::new(
            "open-palette-on-move",
            "Try opening the command palette on move",
        ),
        Declared::new(
            "open-palette-in-view",
            "Try opening the command palette in View",
        ),
        Declared::new("report", "Log what the shell got"),
        Declared::new("disable-split", "Report Split chart disabled"),
    ],
    keybindings: &[Keybinding {
        chord: Chord {
            modifiers: Modifiers::SHIFT,
            primary: true,
            key: ChordKey::Character("n"),
        },
        command: "new-window",
    }],
    menu: &[],
};

/// The id of the command whose presence in Installed fails it.
const REFUSED: &str = "refuse-shell";

/// The View part of [`Tabs::report`]: its zone and each chart's readout, with `-` for a part it
/// lacks.
fn report_view(view: &WindowView) -> String {
    let readouts: Vec<String> = view.charts.iter().map(report_chart).collect();
    format!(
        "zone: {} {}; readouts: {}",
        view.zone.name,
        view.zone.offset,
        readouts.join(", ")
    )
}

/// A chart as `report` logs it: `symbol=value amount percent direction since reference from
/// name connection`, with `-` for a part it lacks.
fn report_chart(chart: &WindowChart) -> String {
    let readout = match &chart.readout {
        None => "-".to_owned(),
        Some(readout) => match &readout.change {
            None => format!("{} -", readout.value),
            Some(change) => format!(
                "{} {} {} {:?} since {:?}",
                readout.value,
                change.amount,
                change.percent.as_deref().unwrap_or("-"),
                change.direction,
                change.since
            ),
        },
    };
    format!("{}={readout} from {}", chart.symbol, report_source(chart))
}

/// A chart's source as `report` logs it: `name connection`, or `-` without one.
fn report_source(chart: &WindowChart) -> String {
    let Some(source) = &chart.source else {
        return "-".to_owned();
    };
    match source.connection {
        Some(connection) => format!("{} {connection:?}", source.name),
        None => source.name.clone(),
    }
}

/// The width of the panel dock, in pixels, at most a third of the content area.
const DOCK_WIDTH: f32 = 240.0;

/// The tabs and their windows.
#[derive(Debug, Default)]
struct Tabs {
    /// The chart each window shows alone, by window. A window not here shows its layout.
    alone: BTreeMap<WindowId, ChartId>,
    /// What the last Installed offered.
    installed: Installed,
    /// Each window's last View, for `report`.
    views: BTreeMap<WindowId, WindowView>,
    /// Each window's charts, as its last View listed them, and where it put what takes a press.
    windows: BTreeMap<WindowId, Placed>,
    /// The chart menu, while it's open.
    menu: Option<Menu>,
    /// The symbol being typed, while the shell has the keyboard.
    typing: Option<Typing>,
    /// How View behaves for host tests (`break`, `spin`, `hide-panels`).
    view_mode: ViewMode,
    /// What Save does instead of giving the state, after `fail-save` or `bloat`.
    save: Saving,
    /// Whether the `call-on-move` command ran.
    call_on_move: bool,
    /// Whether the `open-palette-on-move` command ran.
    open_palette_on_move: bool,
    /// Fault injected on the next Input for host tests.
    input_fault: InputFault,
}

/// Fault injected on Input for host tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InputFault {
    #[default]
    None,
    CallOnWheel,
    TrapAfterOpen,
    RunSelfOnPress,
    RunTwoSelfOnPress,
    RunSelfThenClose,
    OpenPaletteOnPress,
    FailInput,
}

/// How View behaves for host tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ViewMode {
    /// Normal layout.
    #[default]
    Normal,
    /// Every View fails (`break`).
    Break,
    /// Every View spins (`spin`).
    Spin,
    /// Every View omits panels from its items (`hide-panels`).
    HidePanels,
    /// Every View shows another chart alone than the active one (`alternate`).
    Alternate,
    /// Every View covers the whole window and hides charts and panels (`cover-all`).
    CoverAll,
    /// Every View burns fuel in a tight loop (`burn-fuel`).
    BurnFuel,
    /// Every View tries to call `OpenPalette` before laying out normally (`open-palette-in-view`).
    OpenPaletteInView,
}

/// What Save gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Saving {
    /// The state.
    #[default]
    State,
    /// An error, after `fail-save`.
    Fail,
    /// One byte more than the host takes, after `bloat`.
    Bloat,
    /// Traps during Save (`trap-save`).
    Trap,
}

/// What a window's last View showed.
#[derive(Debug, Default)]
struct Placed {
    charts: Vec<ChartId>,
    targets: Vec<(Rect, Target)>,
}

/// What a press on part of the bar or a panel's header does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// Shows the whole layout.
    All,
    /// Shows the chart alone, or types its symbol if it is already.
    Tab(ChartId),
    /// Opens the first installed panel.
    AddPanel,
    /// Splits the chart shown.
    Split,
    /// Closes the panel.
    Close(u64),
}

/// The open chart menu.
#[derive(Debug)]
struct Menu {
    window: WindowId,
    /// Its top left, where the press was.
    at: Point,
}

/// A symbol being typed for a chart.
#[derive(Debug)]
struct Typing {
    window: WindowId,
    chart: ChartId,
    text: String,
}

/// The sizes the bar is laid out with, from the theme.
#[derive(Clone, Copy)]
struct Metrics {
    size: f32,
    padding: f32,
    height: f32,
}

impl Metrics {
    fn of(lengths: &Lengths) -> Self {
        let size = lengths.length(LengthToken::TextMd);
        let padding = lengths.length(LengthToken::SmallSpace);
        Self {
            size,
            padding,
            height: size + 2.0 * padding,
        }
    }
}

impl Tabs {
    /// What reached the shell, as `report` logs it: `tools: id=name icon, ...; active: id;
    /// shortcuts: command=label, ...`, with `-` for no icon or no active tool, then the last
    /// View of `window`, if it had one, as `; zone: name offset; readouts: symbol=value amount
    /// percent direction, ...`.
    fn report(&self, window: WindowId) -> String {
        let installed = self.report_installed();
        match self.views.get(&window) {
            Some(view) => format!("{installed}; {}", report_view(view)),
            None => installed,
        }
    }

    /// The Installed part of [`report`](Self::report).
    fn report_installed(&self) -> String {
        let installed = &self.installed;
        let tools: Vec<String> = installed
            .tools
            .iter()
            .map(|tool| {
                let icon = tool.icon.as_deref().unwrap_or("-");
                format!("{}={} {icon}", tool.plugin, tool.name)
            })
            .collect();
        let shortcuts: Vec<String> = installed
            .commands
            .iter()
            .filter_map(|command| Some(format!("{}={}", command.id, command.shortcut()?)))
            .collect();
        format!(
            "tools: {}; active: {}; shortcuts: {}",
            tools.join(", "),
            installed.active_tool.as_deref().unwrap_or("-"),
            shortcuts.join(", ")
        )
    }

    /// The installed commands in the chart's menu, which the menu lists.
    fn menu_entries(&self) -> Vec<&InstalledCommand> {
        self.installed
            .commands
            .iter()
            .filter(|command| command.menus.contains(&MenuContext::Chart))
            .collect()
    }

    /// The rect of each of the menu's rows, laid out with `metrics`.
    fn menu_rows(&self, menu: &Menu, metrics: &Metrics) -> Vec<Rect> {
        (0..self.menu_entries().len())
            .map(|row| Rect {
                x: menu.at.x,
                y: menu.at.y + rows(row) * metrics.height,
                width: DOCK_WIDTH / 2.0,
                height: metrics.height,
            })
            .collect()
    }

    /// The chart `window` shows alone, if its last View listed it.
    fn shown(&self, window: WindowId, charts: &[ChartId]) -> Option<ChartId> {
        self.alone
            .get(&window)
            .copied()
            .filter(|chart| charts.contains(chart))
    }

    /// The chart a split in `window` splits: the one shown alone, or its first.
    fn to_split(&self, window: WindowId) -> Option<ChartId> {
        let charts = &self.windows.get(&window)?.charts;
        self.shown(window, charts)
            .or_else(|| charts.first().copied())
    }

    /// Handles a press of the primary button at `point` in `window`.
    fn press(&mut self, window: WindowId, point: Point, metrics: &Metrics) -> Handled {
        // A press in another window leaves the menu open in its own.
        if let Some(menu) = self.menu.take_if(|menu| menu.window == window) {
            let rows = self.menu_rows(&menu, metrics);
            let picked = rows.iter().position(|&row| contains(row, point));
            let entries = self.menu_entries();
            if let Some(entry) = picked.and_then(|row| entries.get(row)) {
                act(ShellCall::RunCommand {
                    window: menu.window,
                    command: CommandName {
                        plugin: entry.plugin.as_deref(),
                        id: &entry.id,
                    },
                    node: None,
                });
            }
            return redrawn(Cursor::Arrow);
        }
        let target = self.windows.get(&window).and_then(|placed| {
            placed
                .targets
                .iter()
                .find(|(rect, _)| contains(*rect, point))
                .map(|&(_, target)| target)
        });
        let Some(target) = target else {
            return Handled::default();
        };
        match target {
            Target::All => {
                self.alone.remove(&window);
            }
            Target::Tab(chart) if self.alone.get(&window) == Some(&chart) => {
                self.typing = Some(Typing {
                    window,
                    chart,
                    text: String::new(),
                });
                act(ShellCall::KeyboardTarget {
                    window,
                    target: KeyboardTarget::Shell,
                });
                return redrawn(Cursor::Text);
            }
            Target::Tab(chart) => {
                self.alone.insert(window, chart);
            }
            Target::AddPanel => {
                if let Some(panel) = self.installed.panels.first() {
                    act(ShellCall::OpenPanel {
                        window,
                        plugin: &panel.plugin,
                    });
                }
            }
            Target::Split => self.split(window),
            Target::Close(node) => act(ShellCall::ClosePanel { node }),
        }
        redrawn(Cursor::Hand)
    }

    /// Splits the chart `window` shows, if it has one.
    fn split(&self, window: WindowId) {
        if let Some(chart) = self.to_split(window) {
            act(ShellCall::SplitChart {
                chart,
                direction: Direction::LeftToRight,
                place: Place::After,
            });
        }
    }

    /// Handles a key or text while a symbol is being typed in `window`, if one is.
    fn typed(&mut self, window: WindowId, event: &Event) -> Option<Handled> {
        let typing = self
            .typing
            .as_mut()
            .filter(|typing| typing.window == window)?;
        match event {
            Event::Text(TextEvent::Commit(text)) => {
                if typing.text.len() + text.len() <= MAX_SYMBOL_BYTES {
                    typing.text.push_str(text);
                }
            }
            Event::Text(TextEvent::FocusLost) => self.typing = None,
            Event::Input(Input::Key(key)) if key.state != KeyState::Released => match &key.key {
                Key::Named(NamedKey::Backspace) => {
                    typing.text.pop();
                }
                Key::Named(NamedKey::Enter) => {
                    let Typing { chart, text, .. } = self.typing.take()?;
                    if !text.is_empty() {
                        act(ShellCall::SetSymbol {
                            chart,
                            symbol: &text,
                        });
                    }
                    give_back(window, chart);
                }
                Key::Named(NamedKey::Escape) => {
                    let Typing { chart, .. } = self.typing.take()?;
                    give_back(window, chart);
                }
                Key::Named(_) | Key::Character(_) | Key::Other => return Some(Handled::default()),
            },
            Event::Input(_) | Event::Text(TextEvent::Preedit { .. } | TextEvent::FocusGained) => {
                return None;
            }
        }
        Some(redrawn(Cursor::Text))
    }

    /// The cursor over `point` in `window`: a hand over what takes a press, or `None`.
    fn hover(&self, window: WindowId, point: Point) -> Option<Cursor> {
        let placed = self.windows.get(&window)?;
        placed
            .targets
            .iter()
            .any(|&(rect, _)| contains(rect, point))
            .then_some(Cursor::Hand)
    }
}

/// Makes `call` and logs it with the host's answer.
fn act(shell_call: ShellCall<'_>) {
    let answer = call(shell_call);
    log(LogLevel::Info, &format!("{shell_call:?}: {answer:?}"));
}

/// Opens the host's command palette through `host::shell::open_palette` and logs the answer.
fn act_open_palette(window: WindowId, scope: Option<Scope>, anchor: Option<Rect>) {
    let shell_call = ShellCall::OpenPalette {
        window,
        scope,
        anchor,
    };
    let answer = open_palette(window, scope, anchor);
    log(LogLevel::Info, &format!("{shell_call:?}: {answer:?}"));
}

/// Invokes this shell's own `new-window` command via `RunCommand`.
fn run_new_window(window: WindowId) {
    act(ShellCall::RunCommand {
        window,
        command: CommandName {
            plugin: Some("test.shell"),
            id: "new-window",
        },
        node: None,
    });
}

/// Gives the keyboard of `window` back to `chart`.
fn give_back(window: WindowId, chart: ChartId) {
    act(ShellCall::KeyboardTarget {
        window,
        target: KeyboardTarget::Chart(chart),
    });
}

/// An answer that used the event and asks for a View.
fn redrawn(cursor: Cursor) -> Handled {
    Handled {
        used: true,
        redraw: true,
        wake: false,
        cursor,
    }
}

fn run(content: &str, size: f32) -> Run<'_> {
    Run {
        content,
        size,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

fn label(content: String, origin: Point, size: f32, color: ColorToken) -> Command {
    Command::Text {
        origin,
        content,
        size: Length::Pixels(size),
        color: color.into(),
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x < rect.x + rect.width
        && point.y >= rect.y
        && point.y < rect.y + rect.height
}

/// `count` rows as a distance in rows: a menu or dock holds a few dozen.
#[expect(
    clippy::cast_precision_loss,
    reason = "a menu or dock holds far fewer than 2^24 rows, which an f32 counts exactly"
)]
fn rows(count: usize) -> f32 {
    count as f32
}

/// What a View draws: the commands, what takes a press and the text field, and the sizes and
/// measurer it lays them out with.
struct Drawn<'a> {
    commands: Vec<Command>,
    targets: Vec<(Rect, Target)>,
    text_area: Option<TextArea>,
    metrics: Metrics,
    measure: &'a dyn Measure,
}

impl Drawn<'_> {
    /// Adds a button with `text` whose top left is `at`, filled with `fill`, and returns where
    /// it is.
    fn button(&mut self, at: Point, text: String, target: Target, fill: ColorToken) -> Rect {
        let Point { x, y: top } = at;
        let Metrics {
            size,
            padding,
            height,
        } = self.metrics;
        let measured = self.measure.measure(&run(&text, size));
        let rect = Rect {
            x,
            y: top,
            width: measured.advance + 2.0 * padding,
            height,
        };
        let origin = Point::new(x + padding, top + padding + measured.ascent);
        self.commands.push(Command::FillRects {
            color: fill.into(),
            rects: vec![rect],
        });
        self.commands
            .push(label(text, origin, size, ColorToken::Text));
        self.targets.push((rect, target));
        rect
    }

    /// Draws the bar along the top of `bar`: the All tab, a tab for each chart of `view`, the
    /// one `shown` alone lit, with the symbol `typing` in its tab, then "+" and Split.
    fn bar(
        &mut self,
        bar: Rect,
        view: &WindowView,
        shown: Option<ChartId>,
        typing: Option<&Typing>,
    ) {
        self.commands.push(Command::FillRects {
            color: ColorToken::Surface1.into(),
            rects: vec![bar],
        });
        let fill = |on: bool| {
            if on {
                ColorToken::Accent
            } else {
                ColorToken::Surface2
            }
        };
        let mut x = bar.x;
        x += self
            .button(
                Point::new(x, bar.y),
                "All".into(),
                Target::All,
                fill(shown.is_none()),
            )
            .width;
        for chart in &view.charts {
            let typed = typing.filter(|typing| typing.chart == chart.id);
            let text = match (typed, &chart.readout) {
                (Some(typing), _) => typing.text.clone(),
                (None, Some(readout)) => {
                    format!("{} {} {}", chart.symbol, chart.timeframe, readout.value)
                }
                (None, None) => format!("{} {}", chart.symbol, chart.timeframe),
            };
            let on = shown == Some(chart.id);
            let tab = self.button(Point::new(x, bar.y), text, Target::Tab(chart.id), fill(on));
            if let Some(typing) = typed {
                let Metrics { size, padding, .. } = self.metrics;
                let advance = self.measure.measure(&run(&typing.text, size)).advance;
                self.text_area = Some(TextArea {
                    field: tab,
                    caret: Rect {
                        x: tab.x + padding + advance,
                        y: tab.y + padding,
                        width: 1.0,
                        height: size,
                    },
                });
            }
            x += tab.width;
        }
        x += self
            .button(
                Point::new(x, bar.y),
                "+".into(),
                Target::AddPanel,
                ColorToken::Surface2,
            )
            .width;
        self.button(
            Point::new(x, bar.y),
            "Split".into(),
            Target::Split,
            ColorToken::Surface2,
        );
    }

    /// Docks `panels` on the right of `below`, each under a header with its title and a "×",
    /// and returns their items, after the charts in the rest of `below`.
    fn dock(
        &mut self,
        below: Rect,
        panels: &[achart_sdk::shell::WindowPanel],
        shown: Option<ChartId>,
    ) -> Vec<Item> {
        let Metrics {
            size,
            padding,
            height,
        } = self.metrics;
        let dock = if panels.is_empty() {
            0.0
        } else {
            DOCK_WIDTH.min(below.width / 3.0)
        };
        let left = below.x + below.width - dock;
        let mut items = vec![Item::Charts {
            area: Rect {
                width: below.width - dock,
                ..below
            },
            chart: shown,
            legend: None,
            header_width: None,
        }];
        let each = below.height / rows(panels.len().max(1));
        for (index, panel) in panels.iter().enumerate() {
            let top = below.y + rows(index) * each;
            self.commands.push(Command::FillRects {
                color: ColorToken::Surface1.into(),
                rects: vec![Rect {
                    x: left,
                    y: top,
                    width: dock,
                    height,
                }],
            });
            self.commands.push(label(
                panel.title.clone(),
                Point::new(left + padding, top + padding + size * 0.75),
                size,
                ColorToken::TextMuted,
            ));
            let close = self.measure.measure(&run("×", size)).advance + 2.0 * padding;
            let target = Target::Close(panel.node);
            self.button(
                Point::new(left + dock - close, top),
                "×".into(),
                target,
                ColorToken::Surface1,
            );
            items.push(Item::Panel {
                node: panel.node,
                area: Rect {
                    x: left,
                    y: top + height,
                    width: dock,
                    height: (each - height).max(0.0),
                },
                step: 1,
            });
        }
        items
    }
}

impl Shell for Tabs {
    fn installed(&mut self, installed: Installed) -> Result<(), String> {
        if installed
            .commands
            .iter()
            .any(|command| command.id == REFUSED)
        {
            return Err(format!("Installed lists the command {REFUSED}"));
        }
        self.installed = installed;
        Ok(())
    }

    fn view(
        &mut self,
        view: &WindowView,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<ShellViewed, String> {
        self.views.insert(view.window, view.clone());
        if let Some(early) = self.view_override(view, measure) {
            return early;
        }
        let content = view.content;
        let charts: Vec<ChartId> = view.charts.iter().map(|chart| chart.id).collect();
        let shown = self.shown(view.window, &charts);
        let mut drawn = Drawn {
            commands: Vec::new(),
            targets: Vec::new(),
            text_area: None,
            metrics: Metrics::of(lengths),
            measure,
        };
        let height = drawn.metrics.height;
        let bar = Rect { height, ..content };
        let typing = self
            .typing
            .as_ref()
            .filter(|typing| typing.window == view.window);
        drawn.bar(bar, view, shown, typing);
        let below = Rect {
            y: content.y + height,
            height: (content.height - height).max(0.0),
            ..content
        };
        let panels = self.visible_panels(view);
        let mut items = drawn.dock(below, panels, shown);
        let regions = drawn
            .targets
            .iter()
            .map(|&(rect, _)| rect)
            .chain([bar])
            .collect();
        items.insert(
            0,
            Item::Drawing {
                step: 1,
                commands: drawn.commands,
                regions,
            },
        );
        if let Some(menu) = self.menu.as_ref().filter(|menu| menu.window == view.window) {
            items.push(self.menu_item(menu, &drawn.metrics));
        }
        self.windows.insert(
            view.window,
            Placed {
                charts,
                targets: drawn.targets,
            },
        );
        Ok(ShellViewed {
            items,
            text_area: drawn.text_area,
        })
    }

    fn input(
        &mut self,
        input: &ShellInput,
        lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        if self.input_fault == InputFault::FailInput {
            return Err("the shell fails input on purpose".into());
        }
        if self.view_mode == ViewMode::CoverAll {
            return Ok(Handled {
                used: true,
                redraw: false,
                wake: false,
                cursor: Cursor::Arrow,
            });
        }
        let window = input.window;
        if let Some(handled) = self.typed(window, &input.event) {
            return Ok(handled);
        }
        let Event::Input(Input::Pointer(pointer)) = &input.event else {
            if matches!(&input.event, Event::Input(Input::Wheel(_)))
                && self.input_fault == InputFault::CallOnWheel
            {
                act(ShellCall::OpenWindow);
            }
            return Ok(Handled::default());
        };
        Ok(match (pointer.action, input.chart) {
            (PointerAction::Pressed(Button::Secondary), Some(_chart)) => {
                self.menu = Some(Menu {
                    window,
                    at: pointer.point,
                });
                redrawn(Cursor::Arrow)
            }
            (PointerAction::Pressed(Button::Primary), _) => {
                self.primary_press(window, pointer.point, lengths)?
            }
            (PointerAction::Moved, _) => self.pointer_moved(window, pointer.point),
            (PointerAction::Left, _) => Handled {
                redraw: true,
                ..Handled::default()
            },
            (PointerAction::Pressed(_) | PointerAction::Released(_), _) => Handled::default(),
        })
    }

    fn command(&mut self, command: &ShellCommand) -> Result<(), String> {
        match command.command.as_str() {
            "draw-line" => achart_sdk::host::shell::set_active_tool(Some("achart.trendline"))
                .map_err(|error| error.message)?,
            "clear-tool" => {
                achart_sdk::host::shell::set_active_tool(None).map_err(|error| error.message)?;
            }
            "new-window" => act(ShellCall::OpenWindow),
            "split" => self.split(command.window),
            "break" => self.view_mode = ViewMode::Break,
            "spin" => self.view_mode = ViewMode::Spin,
            "fail-save" => self.save = Saving::Fail,
            "bloat" => self.save = Saving::Bloat,
            "call-on-move" => self.call_on_move = true,
            "call-on-wheel" => self.input_fault = InputFault::CallOnWheel,
            "trap-after-open" => self.input_fault = InputFault::TrapAfterOpen,
            "hide-panels" => self.view_mode = ViewMode::HidePanels,
            "show-panels" => self.view_mode = ViewMode::Normal,
            "run-self-on-press" => self.input_fault = InputFault::RunSelfOnPress,
            "run-two-self-on-press" => self.input_fault = InputFault::RunTwoSelfOnPress,
            "run-self-then-close" => self.input_fault = InputFault::RunSelfThenClose,
            "run-self-in-cmd" => run_new_window(command.window),
            "act-then-err" => {
                act(ShellCall::OpenWindow);
                return Err("failed after acting".into());
            }
            "trap-save" => self.save = Saving::Trap,
            "fail-input" => self.input_fault = InputFault::FailInput,
            "alternate" => self.view_mode = ViewMode::Alternate,
            "cover-all" => self.view_mode = ViewMode::CoverAll,
            "burn-fuel" => self.view_mode = ViewMode::BurnFuel,
            "open-palette" => act_open_palette(command.window, None, None),
            "open-palette-scoped" => act_open_palette(
                command.window,
                Some(Scope::Symbols),
                Some(Rect {
                    x: 16.0,
                    y: 24.0,
                    width: 200.0,
                    height: 28.0,
                }),
            ),
            "open-palette-on-press" => self.input_fault = InputFault::OpenPaletteOnPress,
            "open-palette-on-move" => self.open_palette_on_move = true,
            "open-palette-in-view" => self.view_mode = ViewMode::OpenPaletteInView,
            "report" => log(LogLevel::Info, &self.report(command.window)),
            "disable-split" => {
                command::set_availability("split", Availability::Disabled)
                    .map_err(|error| error.message)?;
            }
            other => return Err(format!("the shell has no command {other}")),
        }
        Ok(())
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        match self.save {
            Saving::State => {}
            Saving::Fail => return Err("the shell fails every Save on purpose".into()),
            Saving::Bloat => return Ok(vec![0; MAX_SHELL_STATE_BYTES + 1]),
            Saving::Trap => trap()?,
        }
        // The windows closed before Start never get a View, so they drop out here.
        let open = |window: &WindowId| self.windows.is_empty() || self.windows.contains_key(window);
        Ok(self
            .alone
            .iter()
            .filter(|(window, _)| open(window))
            .flat_map(|(window, chart)| {
                window
                    .0
                    .to_le_bytes()
                    .into_iter()
                    .chain(chart.0.to_le_bytes())
            })
            .collect())
    }
}

impl Tabs {
    /// Handles a primary press, applying any armed input fault for host tests.
    fn primary_press(
        &mut self,
        window: WindowId,
        point: Point,
        lengths: &Lengths,
    ) -> Result<Handled, String> {
        match self.input_fault {
            InputFault::TrapAfterOpen => {
                act(ShellCall::OpenWindow);
                trap()?;
                Ok(Handled::default())
            }
            InputFault::RunSelfOnPress => {
                self.input_fault = InputFault::None;
                run_new_window(window);
                Ok(Handled::default())
            }
            InputFault::RunTwoSelfOnPress => {
                self.input_fault = InputFault::None;
                run_new_window(window);
                run_new_window(window);
                Ok(Handled::default())
            }
            InputFault::RunSelfThenClose => {
                self.input_fault = InputFault::None;
                run_new_window(window);
                act(ShellCall::CloseWindow(window));
                Ok(Handled::default())
            }
            InputFault::OpenPaletteOnPress => {
                self.input_fault = InputFault::None;
                act_open_palette(
                    window,
                    Some(Scope::Commands),
                    Some(Rect {
                        x: point.x,
                        y: point.y,
                        width: 120.0,
                        height: 24.0,
                    }),
                );
                Ok(Handled::default())
            }
            InputFault::None | InputFault::CallOnWheel | InputFault::FailInput => {
                Ok(self.press(window, point, &Metrics::of(lengths)))
            }
        }
    }

    /// Handles a pointer move, triggering any move-time fault checks.
    fn pointer_moved(&self, window: WindowId, point: Point) -> Handled {
        if self.call_on_move {
            act(ShellCall::OpenWindow);
        }
        if self.open_palette_on_move {
            act_open_palette(window, None, None);
        }
        Handled {
            cursor: self.hover(window, point).unwrap_or_default(),
            ..Handled::default()
        }
    }

    /// Early return for fault-injection view modes (`break`, `spin`, `burn-fuel`, `cover-all`, `alternate`,
    /// `open-palette-in-view`).
    fn view_override(
        &self,
        view: &WindowView,
        measure: &dyn Measure,
    ) -> Option<Result<ShellViewed, String>> {
        match self.view_mode {
            ViewMode::Break => Some(Err("the shell was broken on purpose".into())),
            ViewMode::Spin => loop {
                let _metrics = measure.measure(&run("spin", 10.0));
            },
            ViewMode::BurnFuel => Some(burn_fuel()),
            ViewMode::CoverAll => Some(Ok(cover_all_view(view))),
            ViewMode::Alternate => Some(Ok(alternate_view(view))),
            ViewMode::OpenPaletteInView => {
                act_open_palette(view.window, None, None);
                None
            }
            ViewMode::Normal | ViewMode::HidePanels => None,
        }
    }

    /// The panels `view` docks, or none while `hide-panels` is active.
    fn visible_panels<'a>(&self, view: &'a WindowView) -> &'a [achart_sdk::shell::WindowPanel] {
        if self.view_mode == ViewMode::HidePanels {
            &[]
        } else {
            &view.panels
        }
    }

    /// The open menu, drawn on step 2 at the press, a row for each entry.
    fn menu_item(&self, menu: &Menu, metrics: &Metrics) -> Item {
        let rects = self.menu_rows(menu, metrics);
        let mut commands = vec![Command::FillRects {
            color: ColorToken::Surface2.into(),
            rects: rects.clone(),
        }];
        for (rect, entry) in rects.iter().zip(self.menu_entries()) {
            commands.push(label(
                entry.title.clone(),
                Point::new(
                    rect.x + metrics.padding,
                    rect.y + metrics.padding + metrics.size * 0.75,
                ),
                metrics.size,
                ColorToken::Text,
            ));
        }
        Item::Drawing {
            step: 2,
            commands,
            regions: rects,
        }
    }
}

/// Starts the shell with the charts each window showed alone, from `state`. A state whose
/// length isn't a multiple of 16 bytes doesn't start, so a host's tests can fail Start.
fn tabs(state: Option<&[u8]>) -> Result<Tabs, String> {
    let mut alone = BTreeMap::new();
    if let Some(state) = state {
        let pairs = state.chunks_exact(16);
        if !pairs.remainder().is_empty() {
            return Err(format!(
                "a saved state of {} bytes doesn't decode",
                state.len()
            ));
        }
        for pair in pairs {
            let (window, chart) = pair.split_at(8);
            let id = |bytes: &[u8]| {
                <[u8; 8]>::try_from(bytes)
                    .map(u64::from_le_bytes)
                    .map_err(|error| error.to_string())
            };
            alone.insert(WindowId(id(window)?), ChartId(id(chart)?));
        }
    }
    Ok(Tabs {
        alone,
        ..Tabs::default()
    })
}

/// The first chart of `view` that isn't the active one, alone in the whole content area.
fn alternate_view(view: &WindowView) -> ShellViewed {
    let mut charts = view.charts.iter().map(|chart| chart.id);
    ShellViewed {
        items: vec![Item::Charts {
            area: view.content,
            chart: charts.find(|&chart| Some(chart) != view.active),
            legend: None,
            header_width: None,
        }],
        text_area: None,
    }
}

fn cover_all_view(view: &WindowView) -> ShellViewed {
    let mut regions = vec![view.content];
    let mut rects = vec![view.content];
    if let Some(bar) = view.title_bar {
        regions.push(bar);
        rects.push(bar);
    }
    ShellViewed {
        items: vec![Item::Drawing {
            step: 1,
            commands: vec![Command::FillRects {
                color: ColorToken::Surface1.into(),
                rects,
            }],
            regions,
        }],
        text_area: None,
    }
}

#[cfg(target_arch = "wasm32")]
fn burn_fuel() -> Result<ShellViewed, String> {
    let mut acc: u64 = 0;
    loop {
        acc = core::hint::black_box(acc.wrapping_add(1));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn burn_fuel() -> Result<ShellViewed, String> {
    Err("burned fuel on purpose".into())
}

#[cfg(target_arch = "wasm32")]
fn trap() -> Result<(), String> {
    core::arch::wasm32::unreachable()
}

#[cfg(not(target_arch = "wasm32"))]
fn trap() -> Result<(), String> {
    Err("trapped on purpose".into())
}

achart_sdk::shell_plugin!(tabs, id = "test.shell", commands = COMMANDS);

#[cfg(test)]
mod tests;
