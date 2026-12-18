//! The shell's side in the desktop host: the one instance that arranges every window, the
//! Theme and Installed it was sent, and each window's items from its last View (ADR 0064).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use achart_abi::commands::MenuContext;
#[cfg(test)]
use achart_abi::panel::Event;
use achart_abi::panel::{Cursor, Handled};
use achart_abi::shell::{
    Installed, InstalledCommand, PanelPlugin, ShellCall, ShellCallAnswer, ShellCommand, ShellInput,
    ShellViewed, WindowView,
};
use achart_abi::{ErrorKind, HostError};
use achart_core::WindowId;
use achart_draw::theme::Theme;
use achart_frontend_wgpu::TextMeasurer;
use achart_host::manifest::Role;
use achart_host::{
    Commands, Grants, HostServices, Invocation, InvokeError, Limits, Measure, PluginShell, Runtime,
    ShellActions, ShellCallError, ShellFailure,
};
use achart_host_wasmtime::WasmtimePlugin;

use super::panel::{PanelTheme, ViewWatch};
use super::{FUEL_PER_REQUEST, Host, MEMORY_BYTES};
use crate::DesktopError;
use crate::keymap::{CommandRef, Keymap, Owner};
use crate::windows::{Windows, act_shell_call};

/// The running shell's `PluginShell` type.
pub(crate) type WasmShell = PluginShell<WasmtimePlugin<HostServices>>;

/// Temporarily owns the live [`Host`] and [`Windows`] while a WASM shell message executes so
/// synchronous host calls (`17..=32`) can mutate both without `unsafe`.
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
    /// Each window's last View and its answer. A Theme, an Installed, a command and an Input
    /// answered with redraw empty it, since one instance arranges every window.
    views: BTreeMap<WindowId, CachedView>,
    /// Moves on with each answer to a View, so a window resolves its items again only when they
    /// changed. A shell started later goes on from the last one's, so no two Views share one.
    version: u64,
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
    /// [`shell_failure`](Self::shell_failure) says why; [`Windows`](crate::Windows) then lays
    /// out each window as it would without a shell. Starting a shell again, the same or
    /// another, makes each window forget the items and input of the one before.
    ///
    /// Each View stops after 16 ms, besides its fuel, once the app has called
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
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if !loaded.manifest.roles.contains(&Role::Shell) {
            return Err(DesktopError::NotAShell(plugin.to_owned()));
        }
        let (services, bridge) = self.shell_services(loaded, actions);
        let link = services.link();
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let instance = self.runtime.instantiate(&loaded.module, limits, services)?;
        let (version, generation) = self
            .shell
            .as_ref()
            .map_or((0, 0), |old| (old.version, old.generation));
        let mut hosted = HostedShell {
            shell: Some(PluginShell::new(instance, link, FUEL_PER_REQUEST)),
            failed: None,
            bridge,
            pending_focus: Vec::new(),
            pending_command: None,
            in_command: false,
            plugin: plugin.to_owned(),
            themed: None,
            installed: None,
            watched: false,
            views: BTreeMap::new(),
            version,
            generation: generation.wrapping_add(1),
            #[cfg(test)]
            sent: Vec::new(),
        };
        // A failed Start leaves the shell failed, which `shell_failure` reports.
        if let Some(shell) = hosted.shell.as_mut() {
            let started = shell.start(state).is_ok();
            hosted.failed = shell.failed().cloned();
            if started {
                send_theme(
                    &mut hosted,
                    &PanelTheme::of(theme, self.measure_generation()),
                );
            }
        }
        self.shell = Some(hosted);
        Ok(())
    }

    /// Builds [`HostServices`] for the shell `loaded`, wiring either custom `actions` or a fresh
    /// desktop [`ShellBridge`].
    fn shell_services(
        &self,
        loaded: &super::Loaded,
        actions: Option<Rc<RefCell<dyn ShellActions>>>,
    ) -> (HostServices, Option<Rc<RefCell<ShellBridge>>>) {
        // A shell may hold no permission (ADR 0064), so it gets no grants, storage, network or
        // bus: what it sees of the user's work it can't send anywhere.
        let services = HostServices::new(self.logs.clone(), Grants::new(&loaded.manifest, &[]));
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

    /// The id of the app's shell, which may have failed, or `None` if no shell was started.
    #[must_use]
    pub fn shell(&self) -> Option<&str> {
        self.shell.as_ref().map(|hosted| hosted.plugin.as_str())
    }

    /// Why the app's shell failed, if it has: a trap, running out of fuel or past a View's
    /// deadline, an error answer to Start, Theme, Installed or View, or an answer that doesn't
    /// decode (ADR 0064). Its windows are then laid out as without a shell.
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
    /// command palette and context menus (ADR 0064). Until the first call the shell may open
    /// no panel and run no command.
    pub fn shell_installed(&mut self, app: &Commands, keymap: &Keymap, reserved: &[&str]) {
        let installed = self.installed(app, keymap, reserved);
        let Some(hosted) = self.shell.as_mut() else {
            return;
        };
        if hosted.installed.as_ref() == Some(&installed) || hosted.failed.is_some() {
            return;
        }
        let Some(shell) = hosted.shell.as_mut() else {
            return;
        };
        // An error answer fails the shell, which `shell_failure` reports.
        let _sent = shell.installed(installed.clone());
        hosted.failed = shell.failed().cloned();
        hosted.installed = Some(installed);
        hosted.invalidate();
    }

    /// What Installed tells the shell: each loaded plugin with the panel role, and each command
    /// of the app's `app` and of the loaded plugins, with its title, the chords `keymap` binds
    /// to it and the context menus it is in. The app's commands named in `reserved` are left
    /// out, so the shell can't run them.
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
            .map(|(id, _)| PanelPlugin {
                plugin: id.clone(),
                // A manifest has no display name yet, so the shell shows the id.
                name: id.clone(),
            })
            .collect();
        let app_commands = app
            .commands
            .iter()
            .filter(|command| !reserved.contains(&command.id.as_str()))
            .map(|command| listed(keymap, app, None, command));
        let plugin_commands = self.bus.commands().into_iter().flat_map(|offered| {
            let commands = &offered.commands;
            commands
                .commands
                .iter()
                .map(|command| listed(keymap, commands, Some(&offered.plugin), command))
                .collect::<Vec<_>>()
        });
        Installed {
            panels,
            commands: app_commands.chain(plugin_commands).collect(),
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
        let result = shell.command(command);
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
    /// plugin's command.
    pub fn run_command(
        &mut self,
        window: WindowId,
        command: &CommandRef,
    ) -> Result<CommandRun, InvokeError> {
        let Owner::Plugin(plugin) = &command.owner else {
            return Ok(CommandRun::App);
        };
        if self.shell() == Some(plugin.as_str()) {
            let redraw = self.shell_command(window, &command.command);
            return Ok(CommandRun::Shell { redraw });
        }
        let invocation = Invocation {
            command: command.command.clone(),
            point: None,
            arguments: None,
        };
        self.bus.invoke(plugin, &invocation)?;
        Ok(CommandRun::Queued)
    }

    /// How many Views the shells have answered, for tests that check when a window asks again.
    #[cfg(test)]
    pub(crate) fn shell_views(&self) -> u64 {
        self.shell.as_ref().map_or(0, |hosted| hosted.version)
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

    /// What the host last sent the shell as `Installed`, if any.
    pub(crate) fn shell_installed_snapshot(&self) -> Option<&Installed> {
        self.shell.as_ref()?.installed.as_ref()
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
        let watch = self.view_watch.as_ref();
        let hosted = self.shell.as_mut()?;
        if hosted.failed.is_some() {
            return None;
        }
        if hosted.themed.as_ref() != Some(theme) {
            send_theme(hosted, theme);
        }
        let shell = hosted.shell.as_mut()?;
        if watch.is_some() && !hosted.watched {
            // Every View then stops at the first tick of the watch after its call starts.
            hosted.watched = shell.set_view_deadline(1).is_ok();
        }
        let window = view.window;
        let fresh = hosted
            .views
            .get(&window)
            .is_some_and(|cached| cached.asked == view);
        if !fresh {
            let answer = {
                let _armed = watch.filter(|_| hosted.watched).map(ViewWatch::arm);
                shell.view(view.clone())
            };
            hosted.failed = shell.failed().cloned();
            // An error answer to a View fails the shell, so there is no last list to keep.
            let viewed = answer.ok()?;
            hosted.version = hosted.version.wrapping_add(1);
            let version = hosted.version;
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

/// `command`, offered by `plugin` or the app with `None` in `commands`, as Installed lists
/// it: with the chords `keymap` binds to it and the context menus `commands` put it in.
fn listed(
    keymap: &Keymap,
    commands: &Commands,
    plugin: Option<&String>,
    command: &achart_abi::commands::Command,
) -> InstalledCommand {
    let owner = plugin.map_or(Owner::App, |plugin| Owner::Plugin(plugin.clone()));
    let name = CommandRef {
        owner,
        command: command.id.clone(),
    };
    let chords = keymap
        .bindings()
        .iter()
        .filter(|binding| binding.command == name)
        .map(|binding| binding.chord.clone())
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
        menus,
    }
}
