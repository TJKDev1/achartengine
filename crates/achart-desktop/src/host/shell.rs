//! The shell's side in the desktop host: the one instance that arranges every window, the
//! Theme and Installed it was sent, and each window's items from its last View (ADR 0064).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::TextMeasurer;
use achart_abi::commands::{Availability, Chord, MenuContext};
#[cfg(test)]
use achart_abi::panel::Event;
use achart_abi::panel::{Cursor, Handled};
use achart_abi::shell::{
    Installed, InstalledCommand, PanelPlugin, ShellCall, ShellCallAnswer, ShellCommand, ShellInput,
    ShellViewed, TOOL_USE_COMMAND, ToolPlugin, WindowView,
};
use achart_abi::{ErrorKind, HostError};
use achart_core::WindowId;
use achart_draw::theme::Theme;
use achart_host::manifest::Role;
use achart_host::{
    Commands, Grants, HostServices, Invocation, InvokeError, InvokedBy, Limits, Logs, Measure,
    PluginError, PluginShell, Runtime, ShellActions, ShellCallError, ShellFailure, StopReason,
    StopRecord, StopSlot, Trial,
};
use achart_host_wasmtime::WasmtimePlugin;

use super::panel::{HUNG_VIEW_TICKS, LateViews, PanelTheme, ViewWatch};
use super::{
    CHART_TYPE_COMMAND, FUEL_PER_REQUEST, Host, MEMORY_BYTES, SERIES_COMMAND, note_failed_start,
};
use crate::DesktopError;
use crate::keymap::{CommandRef, Keymap, Owner, Platform, chord_label};
use crate::shell::{ShellChoice, ShellContext};
use crate::windows::{Windows, act_shell_call};

/// A shell that got no message yet, its record, which is on trial, and its bridge if it has the
/// desktop's.
type PreparedShell = (WasmShell, StopRecord, Option<Rc<RefCell<ShellBridge>>>);

/// The host's shell slot (ADR 0064).
#[derive(Debug, Default)]
pub(crate) enum ShellSlot {
    /// The app has not enabled shells: plain window without the host bar (`Placement` mode).
    #[default]
    Unused,
    /// The user chose `"None"` (or the app stopped the shell): plain window with the host bar
    /// and no failure notice.
    None,
    /// A shell plugin was started (may be running or failed).
    Active(Box<HostedShell>),
}

impl ShellSlot {
    pub(crate) fn as_ref(&self) -> Option<&HostedShell> {
        match self {
            Self::Active(hosted) => Some(hosted),
            Self::Unused | Self::None => None,
        }
    }

    pub(crate) fn as_mut(&mut self) -> Option<&mut HostedShell> {
        match self {
            Self::Active(hosted) => Some(hosted),
            Self::Unused | Self::None => None,
        }
    }
}

/// Which plain-window host bar to draw, if any (ADR 0064).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlainBarMode<'a> {
    /// User picked `"None"`: tabs and `Shells`, no failure notice.
    None,
    /// Shell failed: tabs, notice naming the shell and why it stopped, `Restart`, `Reset layout`,
    /// and `Shells`.
    Failed {
        /// The shell's plugin.
        shell: &'a str,
        /// Why it stopped.
        why: StopReason,
    },
    /// Shell is running, user opened the escape hatch: tabs, `Return`, and `Shells` open.
    Escape(&'a str),
}

/// Parameters for starting a prepared shell instance.
struct ShellLaunch<'a> {
    plugin: &'a str,
    state: Option<Vec<u8>>,
    theme: &'a PanelTheme,
    installed: Option<&'a Installed>,
    actions: Option<Rc<RefCell<dyn ShellActions>>>,
}

/// Environment needed to start or swap a shell: its theme, installed list and host actions.
struct ShellEnv {
    theme: PanelTheme,
    installed: Option<Installed>,
    actions: Option<Rc<RefCell<dyn ShellActions>>>,
}

/// Whether relaunching the active shell restores its saved state or starts fresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RelaunchState {
    Saved,
    Reset,
}

/// The running shell's `PluginShell` type.
pub(crate) type WasmShell = PluginShell<WasmtimePlugin<HostServices>>;

/// Temporarily owns the live [`Host`] and [`Windows`] while a WASM shell message executes so
/// synchronous host calls can mutate both without `unsafe`.
#[derive(Debug)]
struct ActiveShell {
    host: Host,
    windows: Windows,
    /// Whether any shell host call succeeded during this message.
    acted: bool,
}

/// The desktop host's [`ShellActions`] bridge wired into a shell started without custom actions.
///
/// [`Windows`] moves itself and [`Host`] in before an Input or Command runs, and restores both
/// via a drop guard as soon as it returns, keeping every committed call even if the shell traps.
#[derive(Debug, Default)]
pub(crate) struct ShellBridge {
    active: Option<ActiveShell>,
}

impl ShellBridge {
    /// Installs `host` and `windows` so synchronous shell host calls act on them.
    pub(crate) fn attach(&mut self, host: Host, windows: Windows) {
        self.active = Some(ActiveShell {
            host,
            windows,
            acted: false,
        });
    }

    /// Takes back the mutated `host` and `windows`, and whether any host call succeeded.
    pub(crate) fn detach(&mut self) -> Option<(Host, Windows, bool)> {
        self.active
            .take()
            .map(|active| (active.host, active.windows, active.acted))
    }
}

impl ShellActions for ShellBridge {
    fn act(&mut self, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
        let Some(active) = self.active.as_mut() else {
            return Err(HostError {
                kind: ErrorKind::Failed,
                message: "the app takes no shell calls without its windows".into(),
            });
        };
        let answer = act_shell_call(&mut active.windows, &mut active.host, call)?;
        active.acted = true;
        Ok(answer)
    }
}

/// The running shell, as the host keeps it.
#[derive(Debug)]
pub(crate) struct HostedShell {
    /// The WASM instance, temporarily `None` while [`Windows`] runs a message through the
    /// [`ShellBridge`] so [`Host`] itself can be moved into the bridge.
    shell: Option<WasmShell>,
    /// Mirrored from `shell.failed()` so [`Host::shell_failure`] and [`Host::running_shell`]
    /// stay accurate while `shell` is temporarily taken.
    failed: Option<ShellFailure>,
    /// The desktop bridge wired into `HostServices::with_shell` when `start_shell` got `None`.
    bridge: Option<Rc<RefCell<ShellBridge>>>,
    /// Focus events generated while the shell was executing (such as from `KeyboardTarget`),
    /// drained after the outer message returns.
    pending_focus: Vec<ShellInput>,
    /// One of the shell's own commands requested via `RunCommand` while handling Input, drained
    /// after the outer Input returns (at most one per Input so a single event can't amplify fuel).
    pending_command: Option<ShellCommand>,
    /// True while a shell Command is currently executing, preventing recursive self-commands.
    in_command: bool,
    /// The plugin's id.
    plugin: String,
    /// What the shell was last sent as a Theme.
    themed: Option<PanelTheme>,
    /// What the shell was last sent as Installed, or `None` before the first.
    installed: Option<Installed>,
    /// Whether the shell's Views stop at the host's [`ViewWatch`].
    watched: bool,
    late_views: LateViews,
    /// Each window's last View and its answer. A Theme, an Installed, a command and an Input
    /// answered with redraw empty it, since one instance arranges every window.
    views: BTreeMap<WindowId, CachedView>,
    /// Counts the shells started, so a window knows when the shell it kept items and input of
    /// was replaced.
    generation: u64,
    /// The events the shell was sent as Inputs, for tests of where input goes.
    #[cfg(test)]
    sent: Vec<Event>,
}

/// A window's last View and what the shell answered.
#[derive(Debug)]
struct CachedView {
    asked: WindowView,
    viewed: ShellViewed,
    version: u64,
}

/// What [`Host::run_command`] did with a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandRun {
    /// The command is the app's, which the app runs itself.
    App,
    /// The command is a plugin's, queued on the bus, which hands it to the plugin's nodes at the
    /// next delivery.
    Queued,
    /// The command is the shell's own, which the shell ran. `redraw` says whether the windows
    /// should draw again.
    Shell {
        /// Whether the windows should draw again.
        redraw: bool,
    },
}

/// A window's items from the shell, and the version of the View that gave them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShellFrame<'a> {
    pub(crate) viewed: &'a ShellViewed,
    pub(crate) version: u64,
}

impl HostedShell {
    /// Forgets every window's items, so each asks the shell again before it draws.
    fn invalidate(&mut self) {
        self.views.clear();
    }
}

impl Host {
    /// Starts the loaded plugin `plugin` as the app's shell, the one instance that arranges
    /// every window (ADR 0064), in place of any shell running: sends it Start with `state`, the
    /// state it saved last in the workspace or `None`, then a Theme of `theme`. Send Installed
    /// right after with [`shell_installed`](Self::shell_installed).
    ///
    /// The shell's calls that change the app go to `actions`, or to [`Windows`](crate::Windows)
    /// when `actions` is `None`, and only while it handles a press, a release, a key, typed text
    /// or one of its commands. [`ShellActions`] lists what custom `actions` must refuse itself.
    ///
    /// A shell that fails, here or later, stays the app's shell until another starts, and
    /// [`shell_failure`](Self::shell_failure) says why; [`Windows`](crate::Windows) then draws
    /// the plain window with its host bar. Starting a shell again, the same or another, makes
    /// each window forget the items and input of the one before. When `state` is `Some`, it is
    /// also stored in the session's shell-state map so restarting the shell uses it.
    ///
    /// Besides the fuel limit, a View's call is stopped after 2 s once the app has called
    /// [`watch_views`](Self::watch_views), as [`run_windows`](crate::run_windows) does.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded,
    /// [`DesktopError::NotAShell`] if it has no shell role, and [`DesktopError::Plugin`] if
    /// wasmtime can't start it. The shell that ran before keeps running then.
    pub fn start_shell(
        &mut self,
        plugin: &str,
        state: Option<Vec<u8>>,
        theme: &Theme,
        actions: Option<Rc<RefCell<dyn ShellActions>>>,
    ) -> Result<(), DesktopError> {
        let prepared = self.prepare_shell_instance(plugin, actions.clone(), Trial::Start)?;
        if let Some(bytes) = state.as_ref() {
            self.keep_shell_state(plugin, bytes.clone());
        }
        let panel_theme = PanelTheme::of(theme, self.measure_generation());
        self.start_prepared(
            prepared,
            ShellLaunch {
                plugin,
                state,
                theme: &panel_theme,
                installed: None,
                actions,
            },
        );
        Ok(())
    }

    /// Switches to `choice`: asks any running shell for Save and stores the answer in the
    /// session's shell-state map (keeping the previous state if Save fails or traps), stops the
    /// old shell, and starts the chosen shell with its state from the map (or `None`), sending
    /// Theme and Installed (ADR 0064).
    ///
    /// Picking [`ShellChoice::None`] stops any running shell and enters plain-window mode with
    /// the host bar and no failure notice.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`], [`DesktopError::NotAShell`] or [`DesktopError::Plugin`]
    /// if the chosen shell isn't loaded, has no shell role or can't be instantiated. The shell
    /// that ran before keeps running then.
    pub fn swap_shell(
        &mut self,
        choice: &ShellChoice,
        context: &ShellContext<'_>,
    ) -> Result<(), DesktopError> {
        let env = self.env_from_context(context);
        self.swap_shell_with(choice, env)
    }

    /// Saves any running shell's state into the session map, stops it, and enters plain-window
    /// mode with the host bar and no failure notice (ADR 0064).
    pub fn stop_shell(&mut self) {
        let _saved = self.save_shell_state();
        self.shell = ShellSlot::None;
        // The place is meant to be empty now, so no shell that didn't start is missing from it.
        self.logs.retain_stops(|_, slot| slot != StopSlot::Shell);
    }

    /// Restarts the active shell (failed or running) with its last saved state from the session
    /// map, sending Theme and Installed (ADR 0064). Returns `false` if no shell is active.
    ///
    /// # Errors
    ///
    /// As [`start_shell`](Self::start_shell).
    pub fn restart_shell(&mut self, context: &ShellContext<'_>) -> Result<bool, DesktopError> {
        self.relaunch_shell(context, RelaunchState::Saved)
    }

    /// Restarts the active shell with no saved state (`None`), leaving its old state untouched
    /// in the session map until the next save (ADR 0064). Returns `false` if no shell is active.
    ///
    /// # Errors
    ///
    /// As [`start_shell`](Self::start_shell).
    pub fn reset_shell_layout(&mut self, context: &ShellContext<'_>) -> Result<bool, DesktopError> {
        self.relaunch_shell(context, RelaunchState::Reset)
    }

    /// Asks the running shell for Save and stores the returned bytes in the session map under
    /// its plugin id (ADR 0064, #309). If no shell is running, or Save errors, traps, runs out
    /// of fuel or exceeds the state size limit, the previous state in the map stays untouched
    /// and this returns `false`.
    pub fn save_shell_state(&mut self) -> bool {
        let ShellSlot::Active(hosted) = &mut self.shell else {
            return false;
        };
        if hosted.failed.is_some() {
            return false;
        }
        let Some(shell) = hosted.shell.as_mut() else {
            return false;
        };
        let result = shell.save();
        hosted.failed = shell.failed().cloned();
        let Ok(bytes) = result else {
            return false;
        };
        let plugin = hosted.plugin.clone();
        self.keep_shell_state(&plugin, bytes);
        true
    }

    /// Loaded plugins that carry the shell role, in byte order.
    #[must_use]
    pub fn installed_shells(&self) -> Vec<String> {
        self.plugins
            .iter()
            .filter(|(_, loaded)| loaded.manifest.roles.contains(&Role::Shell))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The session's saved shell states, by plugin id (#309, ADR 0064).
    #[must_use]
    pub fn shell_states(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.shell_states
    }

    /// The session's saved state for `plugin`, if any. A shell that a developer tool loaded has one
    /// of its own, which [`shell_states`](Self::shell_states) and a save leave out (ADR 0074).
    #[must_use]
    pub fn shell_state(&self, plugin: &str) -> Option<&[u8]> {
        self.shell_states_of(plugin).get(plugin).map(Vec::as_slice)
    }

    /// Replaces the session's saved shell-state map, as when opening a workspace (#309).
    pub fn set_shell_states(&mut self, states: BTreeMap<String, Vec<u8>>) {
        self.shell_states = states;
    }

    /// Sets or removes `plugin`'s saved state in the session map (#309).
    pub fn set_shell_state(&mut self, plugin: impl Into<String>, state: Option<Vec<u8>>) {
        let plugin = plugin.into();
        match state {
            Some(bytes) => {
                self.shell_states.insert(plugin, bytes);
            }
            None => {
                self.shell_states.remove(&plugin);
            }
        }
    }

    /// The current shell choice: [`ShellChoice::Plugin`] when a shell is active (running or
    /// failed), or [`ShellChoice::None`] otherwise.
    #[must_use]
    pub fn shell_choice(&self) -> ShellChoice {
        match &self.shell {
            ShellSlot::Active(hosted) => ShellChoice::Plugin(hosted.plugin.clone()),
            ShellSlot::Unused | ShellSlot::None => ShellChoice::None,
        }
    }

    /// Whether the app has enabled shell management (by starting, swapping or stopping a shell).
    /// Apps that never touch shells keep the plain window without the host bar (ADR 0064).
    #[must_use]
    pub const fn uses_shells(&self) -> bool {
        !matches!(self.shell, ShellSlot::Unused)
    }

    fn env_from_context(&self, context: &ShellContext<'_>) -> ShellEnv {
        ShellEnv {
            theme: PanelTheme::of(context.theme, self.measure_generation()),
            installed: Some(self.installed(context.app, context.keymap, context.reserved)),
            actions: context.actions.clone(),
        }
    }

    fn cached_shell_env(&self) -> ShellEnv {
        ShellEnv {
            theme: self.cached_shell_theme(),
            installed: self.last_shell_installed.clone(),
            actions: self.last_shell_actions.clone(),
        }
    }

    fn swap_shell_with(&mut self, choice: &ShellChoice, env: ShellEnv) -> Result<(), DesktopError> {
        match choice {
            ShellChoice::None => {
                self.stop_shell();
                self.last_shell_theme = Some(env.theme);
                if let Some(installed) = env.installed {
                    self.last_shell_installed = Some(installed);
                }
                self.last_shell_actions = env.actions;
                Ok(())
            }
            ShellChoice::Plugin(plugin) => {
                let prepared =
                    self.prepare_shell_instance(plugin, env.actions.clone(), Trial::Start)?;
                let _saved = self.save_shell_state();
                let state = self.shell_states_of(plugin).get(plugin).cloned();
                self.start_prepared(
                    prepared,
                    ShellLaunch {
                        plugin,
                        state,
                        theme: &env.theme,
                        installed: env.installed.as_ref(),
                        actions: env.actions,
                    },
                );
                Ok(())
            }
        }
    }

    fn relaunch_shell(
        &mut self,
        context: &ShellContext<'_>,
        mode: RelaunchState,
    ) -> Result<bool, DesktopError> {
        if self.shell.as_ref().is_none() {
            return Ok(false);
        }
        let env = self.env_from_context(context);
        self.relaunch_with(mode, env)
    }

    fn relaunch_with(&mut self, mode: RelaunchState, env: ShellEnv) -> Result<bool, DesktopError> {
        let Some(plugin) = self.shell.as_ref().map(|hosted| hosted.plugin.clone()) else {
            return Ok(false);
        };
        let prepared = self.prepare_shell_instance(&plugin, env.actions.clone(), Trial::Start)?;
        let state = match mode {
            RelaunchState::Saved => self.shell_states_of(&plugin).get(&plugin).cloned(),
            RelaunchState::Reset => None,
        };
        self.start_prepared(
            prepared,
            ShellLaunch {
                plugin: &plugin,
                state,
                theme: &env.theme,
                installed: env.installed.as_ref(),
                actions: env.actions,
            },
        );
        Ok(true)
    }

    fn prepare_shell_instance(
        &self,
        plugin: &str,
        actions: Option<Rc<RefCell<dyn ShellActions>>>,
        trial: Trial,
    ) -> Result<PreparedShell, DesktopError> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if !loaded.manifest.roles.contains(&Role::Shell) {
            return Err(DesktopError::NotAShell(plugin.to_owned()));
        }
        let logs = self.logs.written_by(plugin).on_trial(trial);
        let (services, bridge) = self.shell_services(loaded, logs, actions);
        let link = services.link();
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let record = link.stop_record().clone();
        let instance = self
            .runtime
            .instantiate(&loaded.module, limits, services)
            .map_err(DesktopError::Plugin)
            .inspect_err(|error| {
                note_failed_start(&record, error);
                // A shell of the plugin that is in place stays there.
                if self.shell() != Some(plugin) {
                    record.end_trial();
                    record.keep(StopSlot::Shell);
                }
            })?;
        let shell = PluginShell::new(instance, link, FUEL_PER_REQUEST);
        Ok((shell, record, bridge))
    }

    fn start_prepared(&mut self, prepared: PreparedShell, launch: ShellLaunch<'_>) {
        let record = prepared.1.clone();
        let hosted = self.started(prepared, launch);
        self.put_in_place(hosted, &record);
    }

    /// Makes `hosted`, whose stops `record` notes, the app's shell. It may have failed already.
    fn put_in_place(&mut self, hosted: HostedShell, record: &StopRecord) {
        self.shell = ShellSlot::Active(Box::new(hosted));
        record.end_trial();
        record.take_place(StopSlot::Shell);
    }

    /// Starts `prepared` with `launch` and sends it the theme and the installed list, without
    /// putting it in the shell slot.
    fn started(
        &mut self,
        (shell, _, bridge): PreparedShell,
        launch: ShellLaunch<'_>,
    ) -> HostedShell {
        let _fonts = self.measurer.as_ref().map(|m| m.enter(&launch.theme.fonts));
        self.shell_generation = self.shell_generation.wrapping_add(1);
        let mut hosted = HostedShell {
            shell: Some(shell),
            failed: None,
            bridge,
            pending_focus: Vec::new(),
            pending_command: None,
            in_command: false,
            plugin: launch.plugin.to_owned(),
            themed: None,
            installed: None,
            watched: false,
            late_views: LateViews::default(),
            views: BTreeMap::new(),
            generation: self.shell_generation,
            #[cfg(test)]
            sent: Vec::new(),
        };
        if let Some(shell) = hosted.shell.as_mut() {
            let _started = shell.start(launch.state);
            hosted.failed = shell.failed().cloned();
            if hosted.failed.is_none() {
                send_theme(&mut hosted, launch.theme);
            }
            if hosted.failed.is_none()
                && let Some(installed) = launch.installed
            {
                send_installed(&mut hosted, installed.clone());
            }
        }
        self.last_shell_theme = Some(launch.theme.clone());
        if let Some(installed) = launch.installed {
            self.last_shell_installed = Some(installed.clone());
        }
        self.last_shell_actions = launch.actions;
        hosted
    }

    fn cached_shell_theme(&self) -> PanelTheme {
        self.last_shell_theme
            .clone()
            .unwrap_or_else(|| PanelTheme::of(&Theme::default(), self.measure_generation()))
    }

    /// Remembers the theme drawn with so plain-window Restart/Reset/Swap sends an up-to-date Theme.
    pub(crate) fn record_shell_theme(&mut self, theme: &Theme) {
        self.last_shell_theme = Some(PanelTheme::of(theme, self.measure_generation()));
    }

    /// Which plain-window host bar mode applies, or `None` when no host bar should be drawn.
    pub(crate) fn shell_bar_mode(&self, escape: bool) -> Option<PlainBarMode<'_>> {
        match &self.shell {
            ShellSlot::Unused => None,
            ShellSlot::None => Some(PlainBarMode::None),
            ShellSlot::Active(hosted) => match &hosted.failed {
                Some(failure) => Some(PlainBarMode::Failed {
                    shell: &hosted.plugin,
                    why: failure.into(),
                }),
                None if escape => Some(PlainBarMode::Escape(hosted.plugin.as_str())),
                None => None,
            },
        }
    }

    /// Restarts the active shell from the plain window bar using cached Theme/Installed/Actions.
    pub(crate) fn restart_shell_in_place(&mut self) -> bool {
        self.relaunch_in_place(RelaunchState::Saved)
    }

    /// Saves the active shell's state and starts it again on its plugin's module, which a
    /// reload has just replaced. Returns whether it started. A running shell whose new
    /// instance doesn't start, or fails in Start, Theme or Installed, keeps its old instance.
    pub(super) fn restart_shell_on_new_module(&mut self) -> bool {
        // If saving fails, the shell starts with the state it saved last.
        let _saved = self.save_shell_state();
        let Some(old) = self.shell.as_ref() else {
            return false;
        };
        let (plugin, old_running) = (old.plugin.clone(), old.failed.is_none());
        let env = self.cached_shell_env();
        let prepared = self.prepare_shell_instance(&plugin, env.actions.clone(), Trial::NewBuild);
        let Ok(prepared) = prepared else {
            return false;
        };
        let record = prepared.1.clone();
        let launch = ShellLaunch {
            plugin: &plugin,
            state: self.shell_states_of(&plugin).get(&plugin).cloned(),
            theme: &env.theme,
            installed: env.installed.as_ref(),
            actions: env.actions,
        };
        let new = self.started(prepared, launch);
        let started = new.failed.is_none();
        if started || !old_running {
            self.put_in_place(new, &record);
        }
        started
    }

    /// Resets the active shell's layout (`state = None`) from the plain window bar.
    pub(crate) fn reset_shell_layout_in_place(&mut self) -> bool {
        self.relaunch_in_place(RelaunchState::Reset)
    }

    /// Swaps to `choice` from the plain window bar using cached Theme/Installed/Actions.
    pub(crate) fn swap_shell_in_place(&mut self, choice: &ShellChoice) -> bool {
        let env = self.cached_shell_env();
        self.swap_shell_with(choice, env).is_ok()
    }

    fn relaunch_in_place(&mut self, mode: RelaunchState) -> bool {
        let env = self.cached_shell_env();
        self.relaunch_with(mode, env).unwrap_or(false)
    }

    /// Builds [`HostServices`] for the shell `loaded`, wiring either custom `actions` or a fresh
    /// desktop [`ShellBridge`].
    fn shell_services(
        &self,
        loaded: &super::Loaded,
        logs: Logs,
        actions: Option<Rc<RefCell<dyn ShellActions>>>,
    ) -> (HostServices, Option<Rc<RefCell<ShellBridge>>>) {
        // A shell may hold no permission (ADR 0064), so it gets no grants, storage, network or
        // bus: what it sees of the user's work it can't send anywhere. It only reports its
        // toggles' states, which the app shows (ADR 0078).
        let services = HostServices::new(logs, Grants::new(&loaded.manifest, &[]))
            .with_plugin(&loaded.manifest.id)
            .with_command_states(self.bus.clone());
        let services = match &self.measurer {
            Some(measurer) => {
                let measure: Rc<dyn Measure> = Rc::<TextMeasurer>::clone(measurer);
                services.with_measure(measure)
            }
            None => services,
        };
        if let Some(actions) = actions {
            (services.with_shell(actions), None)
        } else {
            let bridge = Rc::new(RefCell::new(ShellBridge::default()));
            let actions: Rc<RefCell<dyn ShellActions>> = Rc::<RefCell<ShellBridge>>::clone(&bridge);
            (services.with_shell(actions), Some(bridge))
        }
    }

    /// The id of the app's shell, which may have failed, or `None` if no shell is active
    /// (never started, stopped, or switched to [`ShellChoice::None`]).
    #[must_use]
    pub fn shell(&self) -> Option<&str> {
        self.shell.as_ref().map(|hosted| hosted.plugin.as_str())
    }

    /// Why the app's shell failed, if it has: a trap, running out of fuel or past a View's
    /// deadline, an error answer to Start, Theme, Installed or View, or an answer that doesn't
    /// decode (ADR 0064). Its windows then draw as the plain window with the host bar and
    /// recovery controls.
    #[must_use]
    pub fn shell_failure(&self) -> Option<&ShellFailure> {
        self.shell.as_ref()?.failed.as_ref()
    }

    /// Sends the shell the installed panel plugins and every command it may offer, as
    /// [`installed`](Self::installed) lists them from the app's commands `app`, its `keymap`
    /// and the commands `reserved` of the chords the host keeps, such as save, the settings
    /// screen and the panic key, which the shell may not reach. Only what changed since the last
    /// call is news: the shell gets Installed when the list differs from the one it has.
    ///
    /// The app calls it right after [`start_shell`](Self::start_shell), and again whenever a
    /// plugin loads or goes or the keymap changes, so the shell can offer "add panel", a
    /// list of commands and context menus (ADR 0064). Until the first call the shell may open
    /// no panel and run no command.
    pub fn shell_installed(&mut self, app: &Commands, keymap: &Keymap, reserved: &[&str]) {
        let installed = self.installed(app, keymap, reserved);
        self.last_shell_installed = Some(installed.clone());
        let Some(hosted) = self.shell.as_mut() else {
            return;
        };
        if hosted.installed.as_ref() == Some(&installed) || hosted.failed.is_some() {
            return;
        }
        send_installed(hosted, installed);
    }

    /// What Installed tells the shell: each loaded panel plugin, the
    /// [loaded](Self::load_tool_plugin) tool plugins and the [active](Self::set_active_tool)
    /// one, and each command of the app's `app` and of the loaded plugins. A command comes with
    /// its title, the chords `keymap` binds to it and their labels on this platform, and the
    /// context menus it is in. The app's commands named in `reserved` are left out, so the
    /// shell can't run them.
    ///
    /// The shell's own commands are among the plugins', with `plugin` the shell's id, so its
    /// menus and palette can list them. The shell has no node for the bus to reach, so the app
    /// runs a command the user picks or presses with [`run_command`](Self::run_command), which
    /// gives the shell's own to [`shell_command`](Self::shell_command).
    #[must_use]
    pub fn installed(&self, app: &Commands, keymap: &Keymap, reserved: &[&str]) -> Installed {
        let panels = self
            .plugins
            .iter()
            .filter(|(_, loaded)| loaded.role == Role::Panel)
            .map(|(id, loaded)| PanelPlugin {
                plugin: id.clone(),
                name: loaded.manifest.display_name().to_owned(),
            })
            .collect();
        let app_commands = app
            .commands
            .iter()
            .filter(|command| !reserved.contains(&command.id.as_str()))
            .map(|command| {
                let marks = self.command_marks(None, &command.id);
                listed(keymap, app, None, command, marks)
            });
        let plugin_commands = self.bus.commands().into_iter().flat_map(|offered| {
            let commands = &offered.commands;
            commands
                .commands
                .iter()
                .map(|command| {
                    let marks = self.command_marks(Some(&offered.plugin), &command.id);
                    listed(keymap, commands, Some(&offered.plugin), command, marks)
                })
                .collect::<Vec<_>>()
        });
        let tools = self.tool_list();
        Installed {
            panels,
            commands: app_commands.chain(plugin_commands).collect(),
            active_tool: self.listed_active_tool(&tools),
            tools,
        }
    }

    /// Sets whether the app's toggle command `id` is on, or `None` for unknown, which shows no
    /// mark (ADR 0078). The host doesn't check that `id` is a toggle, so set it only for the
    /// commands the app's `Commands` flag
    /// [`toggle`](achart_abi::commands::CommandFlags::toggle). It sends the shell Installed
    /// again if the state changed what the shell has.
    pub fn set_app_command_state(&mut self, id: &str, on: Option<bool>) {
        match on {
            Some(on) => self.app_command_states.insert(id.into(), on),
            None => self.app_command_states.remove(id),
        };
        self.refresh_installed_states();
    }

    /// Whether the toggle command `command` of `plugin`, or of the app with `None`, is on, or
    /// `None` if its state is unknown or, for a plugin's command, it isn't a toggle (ADR 0078).
    /// A plugin's state is its latest report while the instance that made it runs, from
    /// [`Bus::command_state`](achart_host::Bus::command_state). An app command's is what the
    /// app set with [`set_app_command_state`](Self::set_app_command_state), except those the
    /// host keeps: a chart type's ([`chart_type_commands`](Self::chart_type_commands)) and a
    /// series setting's ([`series_commands`](Self::series_commands)).
    /// The palette's command rows take their marks from it.
    #[must_use]
    pub fn command_state(&self, plugin: Option<&str>, command: &str) -> Option<bool> {
        match plugin {
            Some(plugin) => self.bus.command_state(plugin, command),
            None => match command.strip_prefix(CHART_TYPE_COMMAND) {
                Some(kind) => self.chart_type_state(kind),
                None if command.starts_with(SERIES_COMMAND) => self.series_command_state(command),
                None => self.app_command_states.get(command).copied(),
            },
        }
    }

    /// Sends the shell Installed again if a toggle's state (ADR 0078) or the active tool changed
    /// since the Installed it last got, so an open menu or the toolbar rail shows it on the next
    /// View, and keeps the snapshot a restarted shell gets up to date. [`step`](Self::step)
    /// calls it after delivering the bus, when the plugins have reported. A shell that has
    /// failed, or has had no Installed yet, gets none.
    pub(crate) fn refresh_installed_states(&mut self) {
        if let Some(updated) = self
            .last_shell_installed
            .as_ref()
            .and_then(|installed| self.with_current_marks(installed))
        {
            self.last_shell_installed = Some(updated);
        }
        let ShellSlot::Active(hosted) = &self.shell else {
            return;
        };
        if hosted.failed.is_some() || hosted.shell.is_none() {
            return;
        }
        let Some(updated) = hosted
            .installed
            .as_ref()
            .and_then(|installed| self.with_current_marks(installed))
        else {
            return;
        };
        if let ShellSlot::Active(hosted) = &mut self.shell {
            send_installed(hosted, updated);
        }
    }

    /// `installed` with each command's current state and availability and the current active
    /// tool, or `None` if none changed.
    fn with_current_marks(&self, installed: &Installed) -> Option<Installed> {
        let marks =
            |command: &InstalledCommand| self.command_marks(command.plugin.as_deref(), &command.id);
        let active_tool = self.listed_active_tool(&installed.tools);
        if installed.active_tool == active_tool
            && installed
                .tools
                .iter()
                .all(|tool| self.drawings.plugins.contains_key(&tool.plugin))
            && installed
                .commands
                .iter()
                .all(|command| Marks::of(command) == marks(command))
        {
            return None;
        }
        let mut updated = installed.clone();
        for command in &mut updated.commands {
            let Marks { on, availability } = marks(command);
            command.on = on;
            command.availability = availability;
        }
        updated
            .tools
            .retain(|tool| self.drawings.plugins.contains_key(&tool.plugin));
        updated.active_tool = active_tool;
        Some(updated)
    }

    /// The active tool if `tools` lists it, since an Installed names only a tool it lists.
    fn listed_active_tool(&self, tools: &[ToolPlugin]) -> Option<String> {
        let active = self.active_tool()?;
        tools
            .iter()
            .any(|tool| tool.plugin == active)
            .then(|| active.to_owned())
    }

    /// Whether the user can see and run `command` of `plugin`, or of the app with `None`, as
    /// [`Bus::command_availability`](achart_host::Bus::command_availability) says (ADR 0078).
    /// The app's `tool.use.<plugin>` command is hidden without its tool, and a
    /// [series command](Self::series_commands) is disabled without a series to act on. The app
    /// leaves other commands that don't apply out of its `Commands`.
    #[must_use]
    pub fn command_availability(&self, plugin: Option<&str>, command: &str) -> Availability {
        if let Some(plugin) = plugin {
            return self.bus.command_availability(plugin, command);
        }
        if let Some(tool) = command.strip_prefix(TOOL_USE_COMMAND)
            && !self.drawings.plugins.contains_key(tool)
        {
            return Availability::Hidden;
        }
        if command.starts_with(SERIES_COMMAND) {
            return self.series_command_availability(command);
        }
        Availability::Enabled
    }

    /// What Installed shows of `command` of `plugin`, or of the app with `None`, beside its name.
    fn command_marks(&self, plugin: Option<&str>, command: &str) -> Marks {
        Marks {
            on: self.command_state(plugin, command),
            availability: self.command_availability(plugin, command),
        }
    }

    /// Runs the shell's own command `command`, which the user ran in the window `window`, as
    /// when the [`Keymap`] gives a command the shell's plugin offers. Returns whether the
    /// windows should draw again, which they do after a command the shell carried out or one
    /// that failed it. An error answer fails only the command. Without a running shell, nothing
    /// runs.
    ///
    /// When the shell was started without custom [`ShellActions`], prefer
    /// [`Windows::shell_command`](crate::Windows::shell_command) so host calls made during the
    /// command act on the app's windows.
    pub fn shell_command(&mut self, window: WindowId, command: &str) -> bool {
        self.without_input(|host| host.run_shell_command(window, command))
    }

    fn run_shell_command(&mut self, window: WindowId, command: &str) -> bool {
        #[cfg(test)]
        self.note_command();
        let Some(hosted) = self.shell.as_mut().filter(|hosted| hosted.failed.is_none()) else {
            return false;
        };
        let Some(shell) = hosted.shell.as_mut() else {
            return false;
        };
        let command = ShellCommand {
            command: command.to_owned(),
            window,
        };
        let _fonts = self
            .measurer
            .as_ref()
            .zip(hosted.themed.as_ref())
            .map(|(m, t)| m.enter(&t.fonts));
        let result = shell.command(command, InvokedBy::User);
        hosted.failed = shell.failed().cloned();
        match result {
            Ok(()) => {
                hosted.invalidate();
                true
            }
            Err(error) => matches!(error, ShellCallError::Failed(_)),
        }
    }

    /// Runs `command`, which the user pressed or picked in the window `window`: the shell's own
    /// in the shell, with [`shell_command`](Self::shell_command), and another plugin's on the
    /// bus with no point on a chart, as [`Keymap::press`] does. The app's command is left for the
    /// app to run.
    ///
    /// When the shell was started without custom [`ShellActions`], prefer
    /// [`Windows::run_command`](crate::Windows::run_command) so host calls made during the shell's
    /// own commands act on the app's windows.
    ///
    /// # Errors
    ///
    /// The [`InvokeError`] from [`Bus::invoke`](achart_host::Bus::invoke) if the bus refused a
    /// plugin's command, and [`InvokeError::Unavailable`] for a disabled or hidden app or shell command.
    pub fn run_command(
        &mut self,
        window: WindowId,
        command: &CommandRef,
    ) -> Result<CommandRun, InvokeError> {
        let Owner::Plugin(plugin) = &command.owner else {
            self.check_command_runs(None, &command.command)?;
            return Ok(CommandRun::App);
        };
        if self.shell() == Some(plugin.as_str()) {
            self.check_command_runs(Some(plugin), &command.command)?;
            let redraw = self.shell_command(window, &command.command);
            return Ok(CommandRun::Shell { redraw });
        }
        let invocation = Invocation {
            command: command.command.clone(),
            point: None,
            arguments: None,
        };
        self.bus.invoke(plugin, &invocation, InvokedBy::User)?;
        Ok(CommandRun::Queued)
    }

    /// App and shell commands skip the bus, which checks other plugins' commands (ADR 0078).
    pub(crate) fn check_command_runs(
        &self,
        plugin: Option<&str>,
        command: &str,
    ) -> Result<(), InvokeError> {
        let availability = self.command_availability(plugin, command);
        if availability.can_run() {
            Ok(())
        } else {
            Err(InvokeError::Unavailable(availability))
        }
    }

    /// How many Views the shells have answered, for tests that check when a window asks again.
    #[cfg(test)]
    pub(crate) const fn shell_views(&self) -> u64 {
        self.shell_version
    }

    /// The last View the shell answered of `window`, for tests of what it says.
    #[cfg(test)]
    pub(crate) fn shell_asked(&self, window: WindowId) -> Option<&WindowView> {
        self.shell
            .as_ref()?
            .views
            .get(&window)
            .map(|view| &view.asked)
    }

    /// The events sent to the shell as Inputs since the last call, for tests of where input
    /// goes.
    #[cfg(test)]
    pub(crate) fn take_shell_inputs(&mut self) -> Vec<Event> {
        self.shell
            .as_mut()
            .map(|hosted| std::mem::take(&mut hosted.sent))
            .unwrap_or_default()
    }

    /// Which shell runs, counting the shells started from 1, or `None` if none runs or it
    /// failed. A window takes its arrangement from the running shell, and forgets what it kept of
    /// a shell when this changes.
    pub(crate) fn running_shell(&self) -> Option<u64> {
        self.shell
            .as_ref()
            .filter(|hosted| hosted.failed.is_none())
            .map(|hosted| hosted.generation)
    }

    /// The id of the plugin of the shell that runs, or `None` if none runs or it failed.
    pub(crate) fn running_shell_plugin(&self) -> Option<&str> {
        self.shell
            .as_ref()
            .filter(|hosted| hosted.failed.is_none())
            .map(|hosted| hosted.plugin.as_str())
    }

    /// What the host last sent the shell as `Installed`, if any.
    pub(crate) fn shell_installed_snapshot(&self) -> Option<&Installed> {
        self.shell.as_ref()?.installed.as_ref()
    }

    pub(crate) fn enter_shell_theme(&self) -> Option<super::fonts::RestoreFonts> {
        let theme = self.last_shell_theme.as_ref()?;
        Some(self.measurer.as_ref()?.enter(&theme.fonts))
    }

    /// Takes the running shell instance and its bridge out so [`Windows`] can execute a message
    /// while moving [`Host`] and [`Windows`] into the bridge.
    pub(crate) fn take_shell(&mut self) -> Option<(WasmShell, Option<Rc<RefCell<ShellBridge>>>)> {
        let hosted = self
            .shell
            .as_mut()
            .filter(|hosted| hosted.failed.is_none())?;
        let shell = hosted.shell.take()?;
        Some((shell, hosted.bridge.clone()))
    }

    /// Restores the shell instance taken by [`take_shell`](Self::take_shell) and mirrors any new
    /// failure.
    pub(crate) fn restore_shell(&mut self, shell: WasmShell) {
        if let Some(hosted) = self.shell.as_mut() {
            hosted.failed = shell.failed().cloned();
            hosted.shell = Some(shell);
        }
    }

    /// Forgets every window's cached shell View, so each asks the shell again before drawing.
    pub(crate) fn invalidate_shell_views(&mut self) {
        if let Some(hosted) = self.shell.as_mut() {
            hosted.invalidate();
        }
    }

    /// Whether the shell is currently running a Command message.
    pub(crate) fn shell_in_command(&self) -> bool {
        self.shell.as_ref().is_some_and(|hosted| hosted.in_command)
    }

    /// Marks whether the shell is currently running a Command message.
    pub(crate) fn set_shell_in_command(&mut self, in_command: bool) {
        if let Some(hosted) = self.shell.as_mut() {
            hosted.in_command = in_command;
        }
    }

    /// Whether the shell instance is currently taken out on the stack executing WASM.
    pub(crate) fn shell_busy(&self) -> bool {
        self.shell
            .as_ref()
            .is_some_and(|hosted| hosted.failed.is_none() && hosted.shell.is_none())
    }

    /// Queues one of the shell's own commands requested via `RunCommand` during an Input.
    /// Returns `false` if a self-command is already queued for this Input.
    pub(crate) fn queue_shell_command(&mut self, command: ShellCommand) -> bool {
        let Some(hosted) = self.shell.as_mut() else {
            return false;
        };
        if hosted.pending_command.is_some() {
            return false;
        }
        hosted.pending_command = Some(command);
        true
    }

    /// Takes focus events generated while the shell was executing.
    pub(crate) fn take_pending_shell_focus(&mut self) -> Vec<ShellInput> {
        self.shell
            .as_mut()
            .map(|hosted| std::mem::take(&mut hosted.pending_focus))
            .unwrap_or_default()
    }

    /// Takes any self-command queued during an Input.
    pub(crate) fn take_pending_shell_command(&mut self) -> Option<ShellCommand> {
        self.shell.as_mut()?.pending_command.take()
    }

    /// The Installed the running shell last got, for tests.
    #[cfg(test)]
    pub(crate) fn shell_installed_sent(&self) -> Option<&Installed> {
        match &self.shell {
            ShellSlot::Active(hosted) => hosted.installed.as_ref(),
            ShellSlot::Unused | ShellSlot::None => None,
        }
    }

    /// Notes an input event sent to the shell through [`Windows`], for tests.
    #[cfg(test)]
    pub(crate) fn note_shell_input(&mut self, event: &Event) {
        if let Some(hosted) = self.shell.as_mut() {
            hosted.sent.push(event.clone());
        }
    }

    /// The window `view.window`'s items: the last the shell gave if it has seen this `view`
    /// and nothing since may have changed them, or a new View's otherwise, after a Theme of
    /// `theme` if that changed. `None` if no shell runs or it failed, now or before.
    pub(crate) fn shell_view(
        &mut self,
        theme: &PanelTheme,
        view: WindowView,
    ) -> Option<ShellFrame<'_>> {
        let _fonts = self.measurer.as_ref().map(|m| m.enter(&theme.fonts));
        self.last_shell_theme = Some(theme.clone());
        let watch = self.view_watch.as_ref();
        let hosted = self.shell.as_mut()?;
        if hosted.failed.is_some() {
            return None;
        }
        if hosted.themed.as_ref() != Some(theme) {
            send_theme(hosted, theme);
        }
        if hosted.failed.is_some() {
            return None;
        }
        let shell = hosted.shell.as_mut()?;
        if watch.is_some() && !hosted.watched {
            hosted.watched = shell.set_view_deadline(HUNG_VIEW_TICKS).is_ok();
        }
        let window = view.window;
        let fresh = hosted
            .views
            .get(&window)
            .is_some_and(|cached| cached.asked == view);
        if !fresh {
            let watch = watch.filter(|_| hosted.watched);
            let (answer, ticks) = ViewWatch::run(watch, || shell.view(view.clone()));
            hosted.failed = shell.failed().cloned();
            let hung = hosted.failed == Some(ShellFailure::Trapped(PluginError::DeadlineExceeded));
            let logs = self.logs.written_by(&hosted.plugin);
            hosted.late_views.note(ticks, hung, &logs);
            // An error answer to a View fails the shell, so there is no last list to keep.
            let viewed = answer.ok()?;
            self.shell_version = self.shell_version.wrapping_add(1);
            let version = self.shell_version;
            hosted.views.insert(
                window,
                CachedView {
                    asked: view,
                    viewed,
                    version,
                },
            );
        }
        let cached = hosted.views.get(&window)?;
        Some(ShellFrame {
            viewed: &cached.viewed,
            version: cached.version,
        })
    }

    /// Sends the shell one input event, and returns its answer. One with redraw makes every
    /// window ask for a View before it draws again. An error answer counts as an event the
    /// shell didn't use; a failure too, and it asks for a redraw so the windows lose the
    /// shell's arrangement. `None` if no shell runs or it failed before.
    ///
    /// If the shell is currently executing a message (for example when `KeyboardTarget` triggers
    /// a focus event), the event is queued and drained as soon as the outer call returns.
    pub(crate) fn shell_input(&mut self, input: ShellInput) -> Option<Handled> {
        let hosted = self.shell.as_mut()?;
        if hosted.failed.is_some() {
            return None;
        }
        let Some(shell) = hosted.shell.as_mut() else {
            hosted.pending_focus.push(input);
            return Some(Handled::default());
        };
        #[cfg(test)]
        hosted.sent.push(input.event.clone());
        let _fonts = self
            .measurer
            .as_ref()
            .zip(hosted.themed.as_ref())
            .map(|(m, t)| m.enter(&t.fonts));
        let result = shell.input(input);
        hosted.failed = shell.failed().cloned();
        let handled = match result {
            Ok(handled) => handled,
            // A failure asks for a redraw, so the windows lose the shell's items.
            Err(error) => Handled {
                used: false,
                redraw: matches!(error, ShellCallError::Failed(_)),
                wake: false,
                cursor: Cursor::default(),
            },
        };
        if handled.redraw {
            hosted.invalidate();
        }
        Some(handled)
    }
}

/// Sends `hosted` a Theme of `theme`, after which every window asks for a View again.
fn send_theme(hosted: &mut HostedShell, theme: &PanelTheme) {
    let Some(shell) = hosted.shell.as_mut() else {
        return;
    };
    // An error answer fails the shell, which `shell_failure` reports.
    let _sent = shell.theme(theme.values().clone());
    hosted.failed = shell.failed().cloned();
    hosted.themed = Some(theme.clone());
    hosted.invalidate();
}

/// Sends `hosted` an Installed snapshot, after which every window asks for a View again.
fn send_installed(hosted: &mut HostedShell, installed: Installed) {
    let Some(shell) = hosted.shell.as_mut() else {
        return;
    };
    // An error answer fails the shell, which `shell_failure` reports.
    let _sent = shell.installed(installed.clone());
    hosted.failed = shell.failed().cloned();
    hosted.installed = Some(installed);
    hosted.invalidate();
}

/// What Installed shows of a command beside its name: whether it is on, for a toggle, and
/// whether the user can see and run it (ADR 0078).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marks {
    on: Option<bool>,
    availability: Availability,
}

impl Marks {
    /// The marks `command` carries now.
    const fn of(command: &InstalledCommand) -> Self {
        Self {
            on: command.on,
            availability: command.availability,
        }
    }
}

/// `command`, offered by `plugin` or the app with `None` in `commands`, as Installed lists
/// it: with the chords `keymap` binds to it and their labels on this platform, the context
/// menus `commands` put it in and its `marks`.
fn listed(
    keymap: &Keymap,
    commands: &Commands,
    plugin: Option<&String>,
    command: &achart_abi::commands::Command,
    Marks { on, availability }: Marks,
) -> InstalledCommand {
    let owner = plugin.map_or(Owner::App, |plugin| Owner::Plugin(plugin.clone()));
    let name = CommandRef {
        owner,
        command: command.id.clone(),
    };
    let chords: Vec<Chord> = keymap
        .bindings()
        .iter()
        .filter(|binding| binding.command == name)
        .map(|binding| binding.chord.clone())
        .collect();
    let chord_labels = chords
        .iter()
        .map(|chord| chord_label(chord, Platform::current()))
        .collect();
    let menus: Vec<MenuContext> = commands
        .menu
        .iter()
        .filter(|entry| entry.command == command.id)
        .map(|entry| entry.context)
        .collect();
    InstalledCommand {
        plugin: plugin.cloned(),
        id: command.id.clone(),
        title: command.title.clone(),
        chords,
        chord_labels,
        menus,
        on,
        availability,
    }
}
