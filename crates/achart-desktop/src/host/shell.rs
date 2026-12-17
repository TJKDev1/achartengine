//! The shell's side in the desktop host: the one instance that arranges every window, the
//! Theme and Installed it was sent, and each window's items from its last View (ADR 0064).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use achart_abi::commands::MenuContext;
use achart_abi::panel::{Cursor, Handled};
use achart_abi::shell::{
    Installed, InstalledCommand, PanelPlugin, ShellCommand, ShellInput, ShellViewed, WindowView,
};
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

/// The running shell, as the host keeps it.
#[derive(Debug)]
pub(crate) struct HostedShell {
    shell: PluginShell<WasmtimePlugin<HostServices>>,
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
    sent: Vec<achart_abi::panel::Event>,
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
    /// The shell's calls that change the app go to `actions`, and only while it handles a
    /// press, a key, typed text or one of its commands. Without `actions` each call fails.
    /// [`ShellActions`] lists what `actions` must refuse itself.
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
        let services = match actions {
            Some(actions) => services.with_shell(actions),
            None => services,
        };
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
            shell: PluginShell::new(instance, link, FUEL_PER_REQUEST),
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
        if hosted.shell.start(state).is_ok() {
            send_theme(
                &mut hosted,
                &PanelTheme::of(theme, self.measure_generation()),
            );
        }
        self.shell = Some(hosted);
        Ok(())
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
        self.shell.as_ref()?.shell.failed()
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
        if hosted.installed.as_ref() == Some(&installed) || hosted.shell.failed().is_some() {
            return;
        }
        // An error answer fails the shell, which `shell_failure` reports.
        let _sent = hosted.shell.installed(installed.clone());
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
    pub fn shell_command(&mut self, window: WindowId, command: &str) -> bool {
        let Some(hosted) = self
            .shell
            .as_mut()
            .filter(|hosted| hosted.shell.failed().is_none())
        else {
            return false;
        };
        let command = ShellCommand {
            command: command.to_owned(),
            window,
        };
        match hosted.shell.command(command) {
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
    /// app to run. An app routes a key the [`Keymap`] binds, and a command the shell asks to run,
    /// through here.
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
    pub(crate) fn take_shell_inputs(&mut self) -> Vec<achart_abi::panel::Event> {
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
            .filter(|hosted| hosted.shell.failed().is_none())
            .map(|hosted| hosted.generation)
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
        if hosted.shell.failed().is_some() {
            return None;
        }
        if hosted.themed.as_ref() != Some(theme) {
            send_theme(hosted, theme);
        }
        if watch.is_some() && !hosted.watched {
            // Every View then stops at the first tick of the watch after its call starts.
            hosted.watched = hosted.shell.set_view_deadline(1).is_ok();
        }
        let window = view.window;
        let fresh = hosted
            .views
            .get(&window)
            .is_some_and(|cached| cached.asked == view);
        if !fresh {
            let answer = {
                let _armed = watch.filter(|_| hosted.watched).map(ViewWatch::arm);
                hosted.shell.view(view.clone())
            };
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
    pub(crate) fn shell_input(&mut self, input: ShellInput) -> Option<Handled> {
        let hosted = self.shell.as_mut()?;
        if hosted.shell.failed().is_some() {
            return None;
        }
        #[cfg(test)]
        hosted.sent.push(input.event.clone());
        let handled = match hosted.shell.input(input) {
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
    // An error answer fails the shell, which `shell_failure` reports.
    let _sent = hosted.shell.theme(theme.values().clone());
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
