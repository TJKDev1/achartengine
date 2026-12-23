//! The command palette on the host's layer, above the shell and the panels (ADR 0075).
//!
//! A [`PaletteLayer`] runs `achart-palette`'s [`Palette`] in one window. While it is open it
//! takes that window's keys and pointer: the app asks [`PaletteLayer::input`] before
//! [`Windows::input`] and stops when the layer used the event, as it does for a
//! [`PermissionPrompt`](crate::PermissionPrompt). A row runs only on an Enter or a click
//! pressed after the box opened, and a press outside the box closes it and reaches nothing
//! else.
//!
//! The app opens the layer from [`ShellEffect::OpenPalette`](crate::ShellEffect) or from one of
//! its own [`PALETTE_COMMANDS`], which the keymap binds like any other command. Inside the box
//! the same keymap is read: pressing an open command again switches scope or closes the box,
//! and the app's [`UNDO_COMMAND`] abandons a preview on whatever chord the user bound it to.
//!
//! [`PaletteSources`] builds the rows' inputs from the host: the app's commands and the loaded
//! plugins' with their chords, and settings from any [`SettingsForm`]. [`run_palette_command`]
//! runs a picked command row. [`PaletteReview::open`](crate::PaletteReview::open) opens the permission
//! prompt for a trust row. [`PaletteLayer::apply_add`] adds a plugin's node from an Add row,
//! and previews it while its form's values change; the app asks
//! [`PaletteLayer::before_outside_edit`] before any edit that doesn't come from the palette.
//! [`PaletteLayer::apply_plan`] runs an Ask plan as one undo group. [`PaletteProviders`] runs
//! the search providers and Ask: it starts their instances as the box opens, sends them what
//! ADR 0075 allows, and gives their answers to the palette, with [`PlanSources`] for an answer's
//! plan checks.

use achart_abi::palette::PanePlace;
use achart_abi::palette::Scope;
use achart_abi::panel::{Cursor, TextArea};
use achart_core::{Settings, Timestamp};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, PointerAction, TextEvent, TouchPhase,
};
use achart_draw::semantic::Node as SemanticNode;
use achart_draw::text::Measure;
use achart_draw::theme::Theme;
use achart_draw::{Command, Rect};
use achart_host::{Commands, Invocation, InvokeError, InvokedBy, SettingsForm, TargetState};
use achart_palette::{
    AddPlugin, AppCommand, DrawContext, Palette, PaletteAction, PaletteEffect, PaletteSetting,
    Placement, PluginCommand, PrimaryKey, QueryContext, SeriesPlugin, SettingTarget, Sources,
};

use crate::form::panel_cursor;
use crate::keymap::{CommandRef, Keymap, Owner, Platform, PrimaryModifier, chord_label};
use crate::{CommandRun, Host, LogicalSize, WindowKey, Windows};

mod keys;
pub use keys::PaletteKeys;
mod plan;
mod preview;
mod providers;
#[cfg(test)]
mod tests;

pub use plan::{PalettePlan, PlanError, PlanRan, PlanSources, RunAppCommand, StepError};
pub use preview::{PaletteAdd, PaletteAddError, PaletteAdded};
pub use providers::{
    ASK_CHART_AND_PRICES_SETTING, ASK_QUESTION_ONLY_SETTING, PALETTE_PROVIDERS, PaletteProviders,
    ProvidersContext, ProvidersTick, SEARCH_AS_YOU_TYPE_SETTING, SEARCH_DEBOUNCE_NANOS,
};

/// One of the app's commands that open the palette, and the scope it opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteCommand {
    /// The command's id.
    pub id: &'static str,
    /// The scope the box opens on, or `None` for every scope.
    pub scope: Option<Scope>,
}

/// The app's commands that open the palette: `palette` on every scope and `palette.<scope>` on
/// one. An app declares the ones it offers in its [`Commands`] with their chords, and the user
/// rebinds them like any other (ADR 0075).
pub const PALETTE_COMMANDS: [PaletteCommand; 7] = [
    PaletteCommand {
        id: "palette",
        scope: None,
    },
    PaletteCommand {
        id: "palette.commands",
        scope: Some(Scope::Commands),
    },
    PaletteCommand {
        id: "palette.symbols",
        scope: Some(Scope::Symbols),
    },
    PaletteCommand {
        id: "palette.add",
        scope: Some(Scope::Add),
    },
    PaletteCommand {
        id: "palette.settings",
        scope: Some(Scope::Settings),
    },
    PaletteCommand {
        id: "palette.workspaces",
        scope: Some(Scope::Workspaces),
    },
    PaletteCommand {
        id: "palette.ask",
        scope: Some(Scope::Ask),
    },
];

/// The app's undo command, whose chord abandons a preview while the palette is open.
pub const UNDO_COMMAND: &str = "undo";

/// The app's command whose chord pins or unpins the source whose tab the `@` scope shows. Tab
/// steps through the tabs there, so this chord is the keyboard's way to pin. Outside a source's
/// tab the chord reaches the box as any key.
pub const PIN_COMMAND: &str = "palette.pin";

/// The palette command whose id is `command`, if it is one of [`PALETTE_COMMANDS`].
#[must_use]
pub fn palette_command(command: &str) -> Option<PaletteCommand> {
    PALETTE_COMMANDS
        .iter()
        .find(|palette| palette.id == command)
        .copied()
}

/// The step of the ladder of surfaces the box is drawn on in dark mode, as `achart-palette`'s tokens expect.
const BOX_STEP: u8 = 1;
/// The step an open dropdown's list is drawn on.
const POPOVER_STEP: u8 = 2;

/// What the layer needs from the app for an event or a frame.
#[derive(Clone, Copy)]
pub struct PaletteContext<'a> {
    /// The sources, intents, history and time the rows are built from.
    pub rows: QueryContext<'a>,
    /// The keymap, which says which keys open the palette and which key is undo.
    pub keymap: &'a Keymap,
    /// The theme of the window the palette is in.
    pub theme: &'a Theme,
    /// The text measurer, such as [`Host::measurer`].
    pub measure: &'a dyn Measure,
}

impl core::fmt::Debug for PaletteContext<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PaletteContext")
            .field("rows", &self.rows)
            .field("keymap", &self.keymap)
            .finish_non_exhaustive()
    }
}

impl PaletteContext<'_> {
    const fn draw(&self) -> DrawContext<'_> {
        DrawContext {
            theme: self.theme,
            measure: self.measure,
        }
    }
}

/// What the layer did with an event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteLayerResponse {
    /// What the app does next, in order, such as running a row's action, closing, or routing
    /// the changed query to catalogs and providers.
    pub effects: Vec<PaletteEffect>,
    /// Whether the layer took the event, so nothing under it sees it.
    pub used: bool,
    /// Whether the window draws again.
    pub redraw: bool,
    /// Text the user copied or cut from the box, for the clipboard.
    pub copied: Option<String>,
}

impl PaletteLayerResponse {
    /// An event the layer took and did nothing with.
    fn swallowed() -> Self {
        Self {
            used: true,
            ..Self::default()
        }
    }

    /// An event the layer took, which changed the box and led to `effects`.
    fn handled(effects: Vec<PaletteEffect>) -> Self {
        Self {
            effects,
            used: true,
            redraw: true,
            copied: None,
        }
    }
}

/// What the layer draws in its window.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteLayerFrame {
    /// The draw list in the window's pixels, with the theme's colours and lengths in place of
    /// its tokens, which the app draws last, over the shell and the panels.
    pub commands: Vec<Command>,
    /// The box, kept whole inside the window.
    pub rect: Rect,
    /// The focused text field and its caret, for the input method.
    pub text_area: Option<TextArea>,
    /// The box's accessibility tree.
    pub semantic: Option<SemanticNode>,
}

/// The command palette on the host's layer of one window (ADR 0075).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteLayer {
    palette: Palette,
    key_undo: Option<keys::KeyUndo>,
    pub(super) key_conflict: Option<achart_host::Chord>,
    /// The window the box is open in, or `None` while it's closed.
    window: Option<WindowKey>,
    /// The window the box last opened in, whose chart an Add picked as it closed goes to.
    over: Option<WindowKey>,
    /// The node the chart shows while its row is selected or the form's values change, in an
    /// open undo group.
    preview: Option<preview::Preview>,
    /// The latest revision of the graph that differs only by a preview.
    same_content: Option<preview::SameContent>,
    /// The rectangle the box opens below, from the shell.
    anchor: Option<Rect>,
    /// What went down while the layer took input and hasn't come up.
    held: Vec<Held>,
    /// What the pointer shows over the box at the last event.
    cursor: Cursor,
    /// The focused text field and its caret at the last draw.
    text_area: Option<TextArea>,
}

impl PaletteLayer {
    /// A closed palette.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens the box in `window` on `scope`, below `anchor` or at the top of the window when
    /// it's `None`, with the query empty and no row picked.
    ///
    /// Opening a box that is already open moves it, and the effects abandon its preview if it
    /// has one.
    #[must_use = "the effects abandon the box's preview"]
    pub fn open(
        &mut self,
        window: WindowKey,
        scope: Option<Scope>,
        anchor: Option<Rect>,
        rows: &QueryContext<'_>,
    ) -> Vec<PaletteEffect> {
        let effects = self.leave_preview();
        // Mod+Enter in the box is the platform's primary modifier, as the keymap's chords are.
        self.palette
            .set_primary_key(match PrimaryModifier::of_this_platform() {
                PrimaryModifier::Control => PrimaryKey::Control,
                PrimaryModifier::Meta => PrimaryKey::Command,
            });
        self.palette.open(scope, rows);
        self.window = Some(window);
        self.over = Some(window);
        self.anchor = anchor;
        self.cursor = Cursor::Arrow;
        self.text_area = None;
        effects
    }

    /// Closes the box. The effects abandon a preview if one is open, and end with
    /// [`PaletteEffect::Close`].
    pub fn close(&mut self) -> Vec<PaletteEffect> {
        let effects = self.palette.close();
        self.follow_palette();
        effects
    }

    /// Whether the box is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.window.is_some() && self.palette.is_open()
    }

    /// The window the box is open in.
    #[must_use]
    pub fn window(&self) -> Option<WindowKey> {
        self.window.filter(|_| self.palette.is_open())
    }

    /// The palette, for what it shows.
    #[must_use]
    pub const fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The palette, to give it what arrives later: catalog answers, provider rows and Ask's
    /// answer (#501, #502, #503).
    pub const fn palette_mut(&mut self) -> &mut Palette {
        &mut self.palette
    }

    /// What the pointer shows over the box at the last event.
    #[must_use]
    pub const fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// The focused text field and its caret at the last draw, for the input method.
    #[must_use]
    pub const fn text_area(&self) -> Option<TextArea> {
        self.text_area
    }

    /// Applies `event`, which arrived in `window` in its pixels.
    ///
    /// While the box is open the layer takes every event in its window, and a press in another
    /// window closes it and reaches nothing else. The layer keeps what went down while it took
    /// input and takes its repeats and its release, after the box closed too, so the Escape or
    /// click that closed the box doesn't reach the window. A repeat of what went down before
    /// the box opened reaches nothing, and its release goes to the window, which saw it go
    /// down.
    pub fn input(
        &mut self,
        window: WindowKey,
        event: &Input,
        context: &PaletteContext<'_>,
    ) -> PaletteLayerResponse {
        self.follow_palette();
        let here = self.window == Some(window);
        match change_of(event) {
            None if here => self.forward(event, context),
            None => PaletteLayerResponse::default(),
            Some(change) if change.phase == Phase::Down => {
                self.press(here, change.held, event, context)
            }
            Some(change) => self.repeat_or_lift(here, &change, event, context),
        }
    }

    /// Applies text the input method composed or committed in `window` (ADR 0009). The box
    /// takes it while it's open there.
    pub fn text(
        &mut self,
        window: WindowKey,
        event: &TextEvent,
        context: &PaletteContext<'_>,
    ) -> PaletteLayerResponse {
        if *event == TextEvent::FocusLost {
            // Whatever was down in the window comes up where the layer can't see it.
            self.held.clear();
        }
        self.follow_palette();
        if self.window != Some(window) {
            return PaletteLayerResponse::default();
        }
        let response = self.palette.text(event, &context.rows, &context.draw());
        self.respond(response)
    }

    /// Runs the Enter that waits for loading catalogs once its time is up, at the time in
    /// `rows`. The app calls it on each tick while the box is open.
    pub fn tick(&mut self, rows: &QueryContext<'_>) -> PaletteLayerResponse {
        let effects = self.palette.tick(rows);
        self.follow_palette();
        if effects.is_empty() {
            PaletteLayerResponse::default()
        } else {
            PaletteLayerResponse::handled(effects)
        }
    }

    /// Draws the box if it's open in `window`, which is `size` pixels.
    pub fn draw(
        &mut self,
        window: WindowKey,
        size: LogicalSize<u32>,
        context: &PaletteContext<'_>,
    ) -> Option<PaletteLayerFrame> {
        self.follow_palette();
        if self.window != Some(window) {
            return None;
        }
        let placement = Placement {
            window_width: pixels_to_f32(size.width),
            window_height: pixels_to_f32(size.height),
            anchor: self.anchor,
        };
        let frame = self.palette.draw(placement, &context.draw());
        let mut commands = frame.commands;
        let theme = context.theme;
        theme.resolve_tokens(&mut commands, theme.raised_step(BOX_STEP));
        let mut popover = frame.popover;
        theme.resolve_tokens(&mut popover, POPOVER_STEP);
        commands.extend(popover);
        // `achart-ui`'s text area, as the type the app gives the window's input method.
        let text_area = frame.text_area.map(|area| TextArea {
            field: area.field,
            caret: area.caret,
        });
        self.text_area = text_area;
        Some(PaletteLayerFrame {
            commands,
            rect: frame.rect,
            text_area,
            semantic: frame.semantic,
        })
    }

    /// A key, button or finger going down in `window`, which is the box's when `here`.
    fn press(
        &mut self,
        here: bool,
        held: Held,
        event: &Input,
        context: &PaletteContext<'_>,
    ) -> PaletteLayerResponse {
        if self.window.is_none() {
            // It went down again, so whatever the layer kept of it came up unseen.
            self.held.retain(|old| *old != held);
            return PaletteLayerResponse::default();
        }
        if !here && matches!(held, Held::Key(_)) {
            // A key in another window isn't a press outside the box: that window has the
            // keyboard, and it's the app's to close the box if it wants.
            return PaletteLayerResponse::default();
        }
        if !self.held.contains(&held) {
            self.held.push(held);
        }
        match event {
            _ if !here => PaletteLayerResponse::handled(self.close()),
            Input::Key(key) => self.key_down(key, context),
            Input::Pointer(_) | Input::Touch(_) | Input::Wheel(_) => self.forward(event, context),
        }
    }

    /// A repeat or a release in `window`, which is the box's when `here`.
    fn repeat_or_lift(
        &mut self,
        here: bool,
        change: &Change,
        event: &Input,
        context: &PaletteContext<'_>,
    ) -> PaletteLayerResponse {
        let ours = self.held.contains(&change.held);
        if change.phase == Phase::Up {
            self.held.retain(|old| *old != change.held);
        }
        if ours && here {
            self.forward(event, context)
        } else if ours || (here && change.phase == Phase::Repeat) {
            PaletteLayerResponse::swallowed()
        } else {
            PaletteLayerResponse::default()
        }
    }

    /// A key going down in the box's window. The keymap's palette commands switch scope or
    /// close the box, and its undo abandons a preview; any other key goes to the box.
    fn key_down(&mut self, key: &KeyEvent, context: &PaletteContext<'_>) -> PaletteLayerResponse {
        if self.palette.capturing_keys() {
            return self.forward(&Input::Key(key.clone()), context);
        }
        if let Some(PaletteCommand { scope, .. }) = app_palette_command(context.keymap, key) {
            if scope == self.palette.scope() {
                return PaletteLayerResponse::handled(self.close());
            }
            let effects = self.leave_preview();
            self.palette.open(scope, &context.rows);
            return PaletteLayerResponse::handled(effects);
        }
        if is_app_command(context.keymap, key, UNDO_COMMAND) {
            let effects = self.palette.undo_pressed();
            if !effects.is_empty() {
                return PaletteLayerResponse::handled(effects);
            }
        }
        if is_app_command(context.keymap, key, PIN_COMMAND) {
            let effects = self.palette.pin_pressed();
            if !effects.is_empty() {
                return PaletteLayerResponse::handled(effects);
            }
        }
        self.forward(&Input::Key(key.clone()), context)
    }

    /// Abandons the box's preview before it opens again on another scope or in another
    /// window, and returns the effects that do so.
    fn leave_preview(&mut self) -> Vec<PaletteEffect> {
        if !self.palette.is_open() {
            return Vec::new();
        }
        let mut effects = self.palette.close();
        effects.retain(|effect| *effect != PaletteEffect::Close);
        effects
    }

    /// Gives `event` to the box, which is open in the window it arrived in.
    fn forward(&mut self, event: &Input, context: &PaletteContext<'_>) -> PaletteLayerResponse {
        let response = self.palette.input(event, &context.rows, &context.draw());
        self.respond(response)
    }

    /// The palette's answer as the layer's, which takes the event whatever the palette did
    /// with it.
    fn respond(&mut self, response: achart_palette::PaletteResponse) -> PaletteLayerResponse {
        self.cursor = panel_cursor(response.cursor);
        self.follow_palette();
        PaletteLayerResponse {
            effects: response.effects,
            used: true,
            redraw: response.redraw,
            copied: response.copied,
        }
    }

    /// Forgets the window once the palette closed, whether the layer closed it or it closed
    /// itself, as on Escape or a picked row.
    fn follow_palette(&mut self) {
        if !self.palette.is_open() {
            self.window = None;
            self.text_area = None;
            self.cursor = Cursor::Arrow;
        }
    }
}

/// A key, button or finger the layer saw go down, whose repeats and release it takes.
#[derive(Clone, Debug, PartialEq)]
enum Held {
    /// A key, as the layout names it with no modifier held.
    Key(Key),
    /// A mouse button.
    Button(Button),
    /// A finger, by its id.
    Finger(u64),
}

/// Whether an event puts something down, repeats it or lifts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// It went down.
    Down,
    /// It is held and the platform repeated it.
    Repeat,
    /// It came up.
    Up,
}

/// What an event puts down, repeats or lifts.
#[derive(Clone, Debug, PartialEq)]
struct Change {
    held: Held,
    phase: Phase,
}

/// What `event` puts down, repeats or lifts, or `None` for a move, a wheel or a pointer
/// leaving.
fn change_of(event: &Input) -> Option<Change> {
    let (held, phase) = match event {
        Input::Key(key) => {
            let phase = match key.state {
                KeyState::Pressed => Phase::Down,
                KeyState::Repeated => Phase::Repeat,
                KeyState::Released => Phase::Up,
            };
            (Held::Key(key.unmodified.clone()), phase)
        }
        Input::Pointer(pointer) => match pointer.action {
            PointerAction::Pressed(button) => (Held::Button(button), Phase::Down),
            PointerAction::Released(button) => (Held::Button(button), Phase::Up),
            PointerAction::Moved | PointerAction::Left => return None,
        },
        Input::Touch(touch) => match touch.phase {
            TouchPhase::Started => (Held::Finger(touch.finger), Phase::Down),
            TouchPhase::Ended | TouchPhase::Cancelled => (Held::Finger(touch.finger), Phase::Up),
            TouchPhase::Moved => return None,
        },
        Input::Wheel(_) => return None,
    };
    Some(Change { held, phase })
}

/// The app's palette command that `key` going down runs, if it runs one.
fn app_palette_command(keymap: &Keymap, key: &KeyEvent) -> Option<PaletteCommand> {
    let command = keymap.command_for(key)?;
    match &command.owner {
        Owner::App => palette_command(&command.command),
        Owner::Plugin(_) => None,
    }
}

/// Whether `key` going down runs the app's command `id`.
fn is_app_command(keymap: &Keymap, key: &KeyEvent, id: &str) -> bool {
    keymap
        .command_for(key)
        .is_some_and(|command| command.owner == Owner::App && command.command == id)
}

/// A window's side in pixels as the palette's layout takes it.
#[expect(
    clippy::cast_precision_loss,
    reason = "a window's side is far below 2^24 pixels"
)]
const fn pixels_to_f32(pixels: u32) -> f32 {
    pixels as f32
}

/// What the palette's rows are built from, gathered from the host.
///
/// [`commands`](Self::commands) fills the commands and
/// [`add_settings`](Self::add_settings) adds a form's settings; [`sources`](Self::sources)
/// lends them to the palette. The fields are public so the app can set what the host doesn't
/// know: whether a plugin is bundled and when it was installed, which orders rows that rank
/// the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteSources {
    /// The app's commands, without its palette commands.
    pub app_commands: Vec<AppCommand>,
    /// The commands of the plugins loaded in the host, the shell's among them.
    pub plugin_commands: Vec<PluginCommand>,
    /// The settings a row can set.
    pub settings: Vec<PaletteSetting>,
    /// The plugins an Add row adds.
    pub add_plugins: Vec<AddPlugin>,
    /// The series plugins whose settings the palette ranks.
    pub series_plugins: Vec<SeriesPlugin>,
}

impl PaletteSources {
    /// The app's commands, `app`, and the commands of the plugins loaded in `host`, each with
    /// the first chord `keymap` binds to it as `platform` shows it, and a toggle with whether
    /// it's on as [`Host::command_state`] says. The app's [`PALETTE_COMMANDS`] are left out,
    /// since the box is already open. Build them again when a toggle changes, so an open box
    /// follows it.
    #[must_use]
    pub fn commands(host: &Host, app: &Commands, keymap: &Keymap, platform: Platform) -> Self {
        let shortcut = |owner: Owner, command: &str| {
            let name = CommandRef {
                owner,
                command: command.to_owned(),
            };
            keymap
                .bindings()
                .iter()
                .find(|binding| binding.command == name)
                .map(|binding| chord_label(&binding.chord, platform))
        };
        let app_commands = app
            .commands
            .iter()
            .filter(|command| palette_command(&command.id).is_none())
            .filter(|command| host.command_availability(None, &command.id).can_run())
            .map(|command| AppCommand {
                command: command.clone(),
                shortcut: shortcut(Owner::App, &command.id),
                toggled_on: host.command_state(None, &command.id),
            })
            .collect();
        Self {
            app_commands,
            plugin_commands: plugin_commands(host, shortcut),
            settings: Vec::new(),
            add_plugins: add_plugins(host),
            series_plugins: host
                .series_manifests()
                .map(|manifest| SeriesPlugin {
                    plugin_id: manifest.id.clone(),
                    name: manifest.display_name().to_owned(),
                    bundled: false,
                    installed_at: Timestamp(0),
                })
                .collect(),
        }
    }

    /// Adds each field of `form` as a setting a row sets in `target`: the app's preferences
    /// from [`Preferences::pages`](crate::Preferences::pages), or a node's own layer from
    /// [`Host::settings_form`]. A form the user can't edit adds nothing.
    pub fn add_settings(&mut self, form: &SettingsForm<'_>, target: &SettingTarget) {
        if form.target != TargetState::Editable {
            return;
        }
        for section in &form.sections {
            for entry in &section.entries {
                self.settings.push(PaletteSetting {
                    target: target.clone(),
                    group_label: section.label.to_owned(),
                    field: entry.field.clone(),
                    current: entry.value.clone(),
                });
            }
        }
    }

    /// The sources the palette builds its rows from, with no catalogs, workspaces, providers
    /// or trust rows yet.
    #[must_use]
    pub fn sources(&self) -> Sources<'_> {
        Sources {
            app_commands: &self.app_commands,
            plugin_commands: &self.plugin_commands,
            settings: &self.settings,
            add_plugins: &self.add_plugins,
            series_plugins: &self.series_plugins,
            ..Sources::default()
        }
    }
}

/// The commands of the plugins loaded in `host`, each with the chord `shortcut` gives it and
/// its toggle's state. A command its plugin reported disabled or hidden is left out, since the
/// user can't run it (ADR 0078).
///
/// A plugin whose manifest the host doesn't hold is left out, since the palette can't tell
/// whether its commands are sensitive. The host doesn't know which plugins are bundled or when
/// each was installed, so every plugin is unbundled and installed at time 0 until the app,
/// which keeps its plugin folder, sets them.
fn plugin_commands(
    host: &Host,
    shortcut: impl Fn(Owner, &str) -> Option<String>,
) -> Vec<PluginCommand> {
    let mut commands = Vec::new();
    for offered in host.bus().commands() {
        let Some(manifest) = host.manifest(&offered.plugin) else {
            continue;
        };
        let name = manifest
            .name
            .clone()
            .unwrap_or_else(|| offered.plugin.clone());
        let runnable = offered.commands.commands.iter().filter(|command| {
            host.command_availability(Some(&offered.plugin), &command.id)
                .can_run()
        });
        for command in runnable {
            commands.push(PluginCommand {
                plugin_id: offered.plugin.clone(),
                plugin_name: name.clone(),
                manifest: manifest.clone(),
                bundled: false,
                installed_at: Timestamp(0),
                command: command.clone(),
                shortcut: shortcut(Owner::Plugin(offered.plugin.clone()), &command.id),
                toggled_on: host.command_state(Some(&offered.plugin), &command.id),
            });
        }
    }
    commands
}

/// An Add row for each compute plugin loaded in `host`.
///
/// The palette previews a contained plugin's node from its form (ADR 0075). A manifest doesn't
/// say whether a node is an overlay or an oscillator, so a row adds over the price unless the
/// query or the form says otherwise. The host doesn't know which plugins are bundled or when
/// each was installed, so, as for commands, the app sets those.
fn add_plugins(host: &Host) -> Vec<AddPlugin> {
    host.compute_plugins()
        .map(|(id, manifest, schema)| AddPlugin {
            plugin_id: id.to_owned(),
            name: manifest.display_name().to_owned(),
            aliases: Vec::new(),
            input_aliases: Vec::new(),
            keywords: Vec::new(),
            manifest: manifest.clone(),
            bundled: false,
            installed_at: Timestamp(0),
            schema: schema.cloned().unwrap_or_default(),
            default_place: PanePlace::Price,
        })
        .collect()
}

/// Runs the command of a row picked in `window`.
///
/// A plugin's command goes on the bus with the row's arguments, and the shell's own runs in
/// the shell without them, since a shell call carries none. Returns `None` for a row that runs
/// no command, and [`CommandRun::App`] for the app's command, which the app runs with the
/// arguments in `action`.
///
/// # Errors
///
/// The [`InvokeError`] from [`Bus::invoke`](achart_host::Bus::invoke) if the bus refused a
/// plugin's command.
pub fn run_palette_command(
    windows: &mut Windows,
    host: &mut Host,
    window: WindowKey,
    action: &PaletteAction,
) -> Option<Result<CommandRun, InvokeError>> {
    let (plugin, command, arguments) = match action {
        PaletteAction::RunAppCommand { .. } => return Some(Ok(CommandRun::App)),
        PaletteAction::RunPluginCommand {
            plugin,
            command,
            arguments,
        } => (plugin, command, arguments),
        PaletteAction::OpenCommandForm { .. }
        | PaletteAction::OpenCatalogEntry { .. }
        | PaletteAction::OpenSymbol { .. }
        | PaletteAction::AddPlugin { .. }
        | PaletteAction::OpenAddForm { .. }
        | PaletteAction::SetAppSetting { .. }
        | PaletteAction::SetNodeSetting { .. }
        | PaletteAction::SetSeriesSetting { .. }
        | PaletteAction::SetDefaultSetting { .. }
        | PaletteAction::OpenSettingInForm { .. }
        | PaletteAction::OpenWorkspace { .. }
        | PaletteAction::SearchAllSources
        | PaletteAction::SearchProviderOnce { .. }
        | PaletteAction::RetryProvider { .. }
        | PaletteAction::SubmitAsk { .. }
        | PaletteAction::ReviewPlugin { .. }
        | PaletteAction::UseScope { .. }
        | PaletteAction::NoOp => return None,
    };
    let is_shell = host.shell() == Some(plugin.as_str());
    if let Some(arguments) = arguments.as_ref().filter(|_| !is_shell) {
        return Some(invoke_with(host, plugin, command, arguments.clone()));
    }
    let name = CommandRef {
        owner: Owner::Plugin(plugin.clone()),
        command: command.clone(),
    };
    Some(windows.run_command(host, window, &name))
}

/// Queues `command` of `plugin` with `arguments` on the bus.
fn invoke_with(
    host: &Host,
    plugin: &str,
    command: &str,
    arguments: Settings,
) -> Result<CommandRun, InvokeError> {
    let invocation = Invocation {
        command: command.to_owned(),
        point: None,
        arguments: Some(arguments),
    };
    host.bus().invoke(plugin, &invocation, InvokedBy::User)?;
    Ok(CommandRun::Queued)
}
