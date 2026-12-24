//! Runs the shell plugin, which arranges every window, and answers its calls (ADR 0064).

use achart_abi::commands::{Chord, ChordKey, MenuContext};
use achart_abi::panel::{Handled, ThemeValues};
pub use achart_abi::shell::MAX_SHELL_STATE_BYTES;
use achart_abi::shell::{
    Installed, Item, ShellCall, ShellCallAnswer, ShellCommand, ShellInput, ShellRequest,
    ShellResponse, ShellViewed, WindowView,
};
use achart_abi::{CallValue, ErrorKind, HostError, HostResponse};
use achart_core::ChartId;
use achart_draw::input::NamedKey;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::link::ShellMessage;
use crate::node::call_export;
use crate::{InvokedBy, NodeLink, Plugin, PluginError, StopReason};

/// What carries out the shell's calls for the app: opening and closing windows and panels,
/// changing charts, running commands and opening the host's screens (ADR 0064).
///
/// The shell's [`HostServices`](crate::HostServices) call it, through
/// [`with_shell`](crate::HostServices::with_shell), only while the shell handles an Input that
/// [`acts`](ShellInput::acts) or one of its commands, and answer the shell at once with what it
/// returns. It answers with the kind of [`ShellCallAnswer`] that [`ShellCall::answer`] names, or
/// a [`HostError`].
///
/// # What the host checks, and what the app must refuse
///
/// The host passes on [`ShellCall::OpenPanel`] only for a plugin the app's last
/// [`Installed`] lists as a panel, and [`ShellCall::RunCommand`] only for a command it lists,
/// with a node only if that command is in [`MenuContext::Node`]'s menu. Before the first
/// Installed it refuses both. [`ShellCall::SetActiveTool`] may select only a tool in the
/// last Installed whose [availability](Installed::tool_availability) permits it, or clear the
/// selection. Leave every action of a chord the host reserves, such as save,
/// the settings screen and the panic key, out of Installed, so the shell can't run it.
///
/// The rest only the app knows, so `act` refuses, with Denied or Malformed:
///
/// - a `node` in [`ShellCall::ClosePanel`], [`ShellCall::MovePanel`],
///   [`KeyboardTarget::Panel`](achart_abi::shell::KeyboardTarget::Panel) or
///   [`ShellCall::RunCommand`] that isn't a panel in one of the app's windows, such as a broker
///   or a strategy;
/// - [`ShellCall::OpenSettings`] for a node the user can't reach from a window;
/// - a window or chart that doesn't exist.
pub trait ShellActions {
    /// Carries out `call` and returns its answer.
    ///
    /// # Errors
    ///
    /// The [`HostError`] the shell gets in place of the answer.
    fn act(&mut self, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError>;
}

/// The answer to the shell's `call`, which `actions` carry out if `installed`, what the app
/// last sent the shell, offers what it names.
pub(crate) fn answer_shell_call(
    actions: Option<&Rc<RefCell<dyn ShellActions>>>,
    installed: Option<&Installed>,
    call: ShellCall<'_>,
) -> HostResponse {
    let failed = |message: String| {
        HostResponse::Error(HostError {
            kind: ErrorKind::Failed,
            message,
        })
    };
    if let Some(refusal) = refuse_unoffered(installed, call) {
        return HostResponse::Error(HostError {
            kind: ErrorKind::Denied,
            message: refusal,
        });
    }
    let Some(actions) = actions else {
        return failed("the app takes no shell calls".into());
    };
    let Ok(mut actions) = actions.try_borrow_mut() else {
        return failed("the app is already carrying out a shell call".into());
    };
    let answer = match actions.act(call) {
        Ok(answer) => answer,
        Err(error) => return HostResponse::Error(error),
    };
    let value = match (call.answer(), answer) {
        (ShellCallAnswer::Done, ShellCallAnswer::Done) => ().encode(),
        (ShellCallAnswer::Window(_), ShellCallAnswer::Window(window)) => window.0.encode(),
        (ShellCallAnswer::Node(_), ShellCallAnswer::Node(node)) => node.encode(),
        (ShellCallAnswer::Chart(_), ShellCallAnswer::Chart(chart)) => chart.0.encode(),
        (
            ShellCallAnswer::Done
            | ShellCallAnswer::Window(_)
            | ShellCallAnswer::Node(_)
            | ShellCallAnswer::Chart(_),
            _,
        ) => {
            return failed(format!(
                "the app answered {call:?} with {answer:?}, another kind of answer"
            ));
        }
    };
    value.map_or_else(
        |too_large| failed(too_large.to_string()),
        HostResponse::Value,
    )
}

/// Why the shell may not make `call`, if it names a panel, tool or command `installed`
/// doesn't offer it.
fn refuse_unoffered(installed: Option<&Installed>, call: ShellCall<'_>) -> Option<String> {
    let offered = |plugin: &str| {
        installed
            .is_some_and(|installed| installed.panels.iter().any(|panel| panel.plugin == plugin))
    };
    match call {
        ShellCall::OpenPanel { plugin, .. } if !offered(plugin) => Some(format!(
            "the app didn't offer the shell {plugin} as a panel"
        )),
        ShellCall::SetActiveTool(Some(plugin)) => {
            let enabled = installed.is_some_and(|list| list.tool_availability(plugin).can_run());
            (!enabled).then(|| format!("the shell can't select tool {plugin}"))
        }
        ShellCall::RunCommand { command, node, .. } => {
            let listed = installed.and_then(|installed| {
                installed.commands.iter().find(|listed| {
                    listed.plugin.as_deref() == command.plugin && listed.id == command.id
                })
            });
            let (who, id) = (command.plugin.unwrap_or("the app"), command.id);
            match listed {
                None => Some(format!(
                    "the app didn't offer the shell {who}'s command {id}"
                )),
                Some(listed) if !listed.availability.can_run() => Some(format!(
                    "{who}'s command {id} is {} now, so it doesn't run",
                    listed.availability
                )),
                Some(listed) if node.is_some() && !listed.menus.contains(&MenuContext::Node) => {
                    Some(format!(
                        "{who}'s command {id} isn't in a node's menu, so it takes no node"
                    ))
                }
                Some(_) => None,
            }
        }
        ShellCall::OpenWindow
        | ShellCall::CloseWindow(_)
        | ShellCall::KeyboardTarget { .. }
        | ShellCall::OpenPanel { .. }
        | ShellCall::ClosePanel { .. }
        | ShellCall::MovePanel { .. }
        | ShellCall::SplitChart { .. }
        | ShellCall::RemoveChart(_)
        | ShellCall::MoveChart { .. }
        | ShellCall::SetSymbol { .. }
        | ShellCall::SetTimeframe { .. }
        | ShellCall::SetLinkGroup { .. }
        | ShellCall::OpenSettings { .. }
        | ShellCall::PluginManager
        | ShellCall::Install
        | ShellCall::OpenPalette { .. }
        | ShellCall::SetActiveTool(None)
        | ShellCall::SetChartType { .. } => None,
    }
}

/// The shell plugin: one instance outside the graph that arranges every window (ADR 0064).
///
/// The app starts the plugin with [`HostServices`](crate::HostServices) that have no grants and
/// [`with_shell`](crate::HostServices::with_shell), and gives `PluginShell` the services' link.
/// It sends Start first, then Theme and Installed, and Views and Inputs as it needs them. Each
/// message runs on a fresh tank of `fuel`, so a shell that loops stops at the same point every
/// time.
///
/// A trap, running out of fuel, passing a View's deadline, an error answer to Start, Theme,
/// Installed or View, and an answer that doesn't decode or answers another request fail the
/// shell: every later message returns [`ShellCallError::Failed`] with the same
/// [`ShellFailure`], and the app shows the plain window. An error answer to Input, Command or
/// Save, and a state larger than [`MAX_SHELL_STATE_BYTES`], fail only that message. Calls the
/// shell made before it failed stay done.
///
/// While the shell answers a message its services answer a log and a measure, and its own calls
/// only during an Input that [`acts`](ShellInput::acts) or a Command.
#[derive(Debug)]
pub struct PluginShell<P> {
    plugin: P,
    link: NodeLink,
    fuel: u64,
    /// The deadline of each export call during a View, in the backend's ticks, if the app gives
    /// one.
    view_deadline: Option<u64>,
    failed: Option<ShellFailure>,
}

impl<P: Plugin> PluginShell<P> {
    /// The shell `plugin`, whose services' link is `link`, giving each message `fuel`.
    #[must_use]
    pub fn new(plugin: P, link: NodeLink, fuel: u64) -> Self {
        Self {
            plugin,
            link,
            fuel,
            view_deadline: None,
            failed: None,
        }
    }

    /// Makes the shell's Views stop after `ticks` of the backend's clock, besides running out
    /// of fuel, counted from the start of each export call, as
    /// [`PluginPanel::set_view_deadline`](crate::PluginPanel::set_view_deadline) does.
    ///
    /// # Errors
    ///
    /// The backend's refusal, if it has no deadlines. The shell then keeps the deadline it had.
    pub fn set_view_deadline(&mut self, ticks: u64) -> Result<(), PluginError> {
        let previous = self.plugin.set_deadline(Some(ticks))?;
        self.plugin.set_deadline(previous)?;
        self.view_deadline = Some(ticks);
        Ok(())
    }

    /// Why the shell failed, if it has.
    #[must_use]
    pub fn failed(&self) -> Option<&ShellFailure> {
        self.failed.as_ref()
    }

    /// Starts the shell with the state it saved last in the workspace, or `None`.
    ///
    /// # Errors
    ///
    /// The [`ShellCallError`] of the message. Any error but [`ShellCallError::TooLarge`] fails
    /// the shell.
    pub fn start(&mut self, state: Option<Vec<u8>>) -> Result<(), ShellCallError> {
        let answer = self.ask(ShellMessage::Start, &ShellRequest::Start(state), true)?;
        self.expect_done("Start", &answer)
    }

    /// Sends the theme's resolved lengths and durations. Ask for Views after it.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start).
    pub fn theme(&mut self, values: ThemeValues) -> Result<(), ShellCallError> {
        let answer = self.ask(ShellMessage::Theme, &ShellRequest::Theme(values), true)?;
        self.expect_done("Theme", &answer)
    }

    /// Sends the installed panel plugins and commands, which are then the only panels the
    /// shell may open and the only commands it may run (see [`ShellActions`]).
    /// ABI 11 shells receive no Menu shortcuts or labels for those shortcuts.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start).
    pub fn installed(&mut self, mut installed: Installed) -> Result<(), ShellCallError> {
        // Older ABI 11 shells reject the whole list on tag 30. Keep each command
        // and its other shortcuts, with their labels in the same order.
        let supported = |chord: &Chord| chord.key != ChordKey::Named(NamedKey::ContextMenu);
        for command in &mut installed.commands {
            let mut chords = command.chords.iter();
            command
                .chord_labels
                .retain(|_| chords.next().is_none_or(supported));
            command.chords.retain(supported);
        }
        let request = ShellRequest::Installed(installed);
        let answer = self.ask(ShellMessage::Installed, &request, true)?;
        self.expect_done("Installed", &answer)?;
        if let ShellRequest::Installed(installed) = request {
            self.link.set_shell_installed(installed);
        }
        Ok(())
    }

    /// Asks the shell to arrange a window, and returns its items.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start). Items that name a chart or a panel `view` doesn't list fail
    /// the shell too.
    pub fn view(&mut self, view: WindowView) -> Result<ShellViewed, ShellCallError> {
        let listed = Listed {
            charts: view.charts.iter().map(|chart| chart.id).collect(),
            panels: view.panels.iter().map(|panel| panel.node).collect(),
        };
        let request = ShellRequest::View(view);
        let answer = match self.view_deadline {
            Some(ticks) => {
                self.with_deadline(ticks, |shell| shell.ask(ShellMessage::View, &request, true))?
            }
            None => self.ask(ShellMessage::View, &request, true)?,
        };
        let ShellResponse::Viewed(viewed) = answer else {
            return Err(self.fail(wrong_answer("View", &answer)));
        };
        if let Some(item) = viewed.items.iter().find(|item| !listed.holds(item)) {
            return Err(self.fail(ShellFailure::Answer(format!(
                "the shell placed {item:?}, which the View doesn't list"
            ))));
        }
        Ok(viewed)
    }

    /// Sends one input event in a window, and returns what it did. After an answer with
    /// `redraw`, the app asks for a View.
    ///
    /// # Errors
    ///
    /// As [`command`](Self::command).
    pub fn input(&mut self, mut input: ShellInput) -> Result<Handled, ShellCallError> {
        crate::panel_role::hide_menu_from_abi_11_plugins(&mut input.event);
        let message = ShellMessage::Input { acts: input.acts() };
        let answer = self.ask(message, &ShellRequest::Input(input), false)?;
        let ShellResponse::Handled(handled) = answer else {
            return Err(self.fail(wrong_answer("Input", &answer)));
        };
        Ok(handled)
    }

    /// Runs one of the shell's own commands, which `by` started. While the shell runs one a
    /// developer tool started, its own calls are refused as Denied (ADR 0074).
    ///
    /// # Errors
    ///
    /// [`ShellCallError::Plugin`] if the shell answered with an error, which fails only this
    /// message, and [`ShellCallError::Failed`] if the shell has failed.
    pub fn command(&mut self, command: ShellCommand, by: InvokedBy) -> Result<(), ShellCallError> {
        let answer = self.ask(
            ShellMessage::Command { by },
            &ShellRequest::Command(command),
            false,
        )?;
        self.expect_done("Command", &answer)
    }

    /// Asks for the shell's state, which the app saves in the workspace.
    ///
    /// # Errors
    ///
    /// As [`command`](Self::command), and [`ShellCallError::StateTooLarge`] for a state larger
    /// than [`MAX_SHELL_STATE_BYTES`], which fails only this message. The app then keeps the
    /// state it had.
    pub fn save(&mut self) -> Result<Vec<u8>, ShellCallError> {
        let answer = self.ask(ShellMessage::Save, &ShellRequest::Save, false)?;
        let ShellResponse::Saved(state) = answer else {
            return Err(self.fail(wrong_answer("Save", &answer)));
        };
        if state.len() > MAX_SHELL_STATE_BYTES {
            return Err(ShellCallError::StateTooLarge(state.len()));
        }
        Ok(state)
    }

    fn expect_done(&mut self, request: &str, answer: &ShellResponse) -> Result<(), ShellCallError> {
        match answer {
            ShellResponse::Done => Ok(()),
            ShellResponse::Handled(_)
            | ShellResponse::Viewed(_)
            | ShellResponse::Saved(_)
            | ShellResponse::Error(_) => Err(self.fail(wrong_answer(request, answer))),
        }
    }

    /// Records `failure` as the shell's, and returns the error for it.
    fn fail(&mut self, failure: ShellFailure) -> ShellCallError {
        // The states the shell reported of its toggles no longer hold (ADR 0078).
        self.link.inbox().mark_failed();
        self.link.stop_record().note(StopReason::from(&failure));
        self.failed = Some(failure.clone());
        ShellCallError::Failed(failure)
    }

    /// Runs `ask` with the plugin's deadline set to `ticks`, and puts the deadline back after.
    fn with_deadline(
        &mut self,
        ticks: u64,
        ask: impl FnOnce(&mut Self) -> Result<ShellResponse, ShellCallError>,
    ) -> Result<ShellResponse, ShellCallError> {
        let previous = self
            .plugin
            .set_deadline(Some(ticks))
            .map_err(|error| self.fail(ShellFailure::Trapped(error)))?;
        let answer = ask(self);
        let restored = self.plugin.set_deadline(previous);
        let answer = answer?;
        restored.map_err(|error| self.fail(ShellFailure::Trapped(error)))?;
        Ok(answer)
    }

    /// Sends `request` as `message` and returns the shell's answer. An error answer fails the
    /// shell if `error_fails`, and only the message otherwise.
    fn ask(
        &mut self,
        message: ShellMessage,
        request: &ShellRequest,
        error_fails: bool,
    ) -> Result<ShellResponse, ShellCallError> {
        if let Some(failure) = &self.failed {
            return Err(ShellCallError::Failed(failure.clone()));
        }
        let request = request
            .encode()
            .map_err(|_too_large| ShellCallError::TooLarge)?;
        self.link.set_shell_message(Some(message));
        let answer = self
            .plugin
            .set_fuel(self.fuel)
            .and_then(|()| call_export(&mut self.plugin, &request));
        self.link.set_shell_message(None);
        let answer = answer.map_err(|error| self.fail(ShellFailure::Trapped(error)))?;
        match ShellResponse::decode(&answer) {
            Ok(ShellResponse::Error(why)) if error_fails => {
                Err(self.fail(ShellFailure::Refused(why)))
            }
            Ok(ShellResponse::Error(why)) => Err(ShellCallError::Plugin(why)),
            Ok(response) => Ok(response),
            Err(error) => Err(self.fail(ShellFailure::Answer(format!(
                "couldn't decode the shell's answer: {error}"
            )))),
        }
    }
}

/// The charts and panels a View listed, which the shell may place.
struct Listed {
    charts: Vec<ChartId>,
    panels: Vec<u64>,
}

impl Listed {
    /// Whether the panel or each chart that `item` names is listed.
    fn holds(&self, item: &Item) -> bool {
        match item {
            Item::Drawing { .. } => true,
            Item::Charts {
                chart, by_chart, ..
            } => {
                let named = by_chart.iter().map(|header| &header.chart);
                chart.iter().chain(named).all(|id| self.charts.contains(id))
            }
            Item::Panel { node, .. } => self.panels.contains(node),
        }
    }
}

/// Why a message to a [`PluginShell`] failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellCallError {
    /// The shell answered an Input, a Command or a Save with this error. Only this message
    /// failed.
    Plugin(String),
    /// The shell has failed, in this message or an earlier one, and every later message fails
    /// with this.
    Failed(ShellFailure),
    /// The request has a list or a string longer than `u32::MAX`, which the ABI can't carry.
    TooLarge,
    /// The shell answered Save with a state of this many bytes, more than
    /// [`MAX_SHELL_STATE_BYTES`]. Only this message failed.
    StateTooLarge(usize),
}

impl fmt::Display for ShellCallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugin(message) => f.write_str(message),
            Self::Failed(failure) => write!(f, "the shell failed: {failure}"),
            Self::TooLarge => f.write_str("the request is too large for the ABI"),
            Self::StateTooLarge(bytes) => write!(
                f,
                "the shell's state takes {bytes} bytes, more than the {MAX_SHELL_STATE_BYTES} \
                 it may"
            ),
        }
    }
}

impl core::error::Error for ShellCallError {}

/// Why the shell failed, after which the app shows the plain window (ADR 0064).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellFailure {
    /// The call failed in the plugin: a trap, running out of fuel, passing a View's deadline,
    /// or a buffer that breaks the ABI.
    Trapped(PluginError),
    /// The shell answered Start, Theme, Installed or View with this error.
    Refused(String),
    /// The shell's answer didn't decode, answered another request, or placed a chart or panel
    /// the View didn't list.
    Answer(String),
}

impl fmt::Display for ShellFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trapped(error) => write!(f, "{error}"),
            Self::Refused(message) | Self::Answer(message) => f.write_str(message),
        }
    }
}

impl core::error::Error for ShellFailure {}

impl From<&ShellFailure> for StopReason {
    fn from(failure: &ShellFailure) -> Self {
        match failure {
            ShellFailure::Trapped(error) => Self::from(error),
            ShellFailure::Refused(_) | ShellFailure::Answer(_) => Self::Crashed,
        }
    }
}

/// The failure for an answer of the wrong kind to `request`.
fn wrong_answer(request: &str, answer: &ShellResponse) -> ShellFailure {
    let name = match answer {
        ShellResponse::Done => "done",
        ShellResponse::Handled(_) => "a handled input",
        ShellResponse::Viewed(_) => "a window's items",
        ShellResponse::Saved(_) => "its state",
        ShellResponse::Error(_) => "an error",
    };
    ShellFailure::Answer(format!("the shell answered {request} with {name}"))
}

#[cfg(test)]
mod tests;
