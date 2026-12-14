//! A shell plugin: one instance outside the graph that arranges every window, keeping its state
//! between messages (ADR 0064).

use core::fmt;

use achart_abi::panel::Handled;
use achart_abi::shell::{
    Installed, MAX_SHELL_STATE_BYTES, ShellCommand, ShellInput, ShellRequest, ShellResponse,
    ShellViewed, WindowView,
};
use achart_draw::text::Measure;
use achart_draw::theme::Lengths;

use crate::host::Measurer;
use crate::panel_role::Themed;

/// A shell, which arranges the app's windows: where each window's charts and panels go, and the
/// toolbars, tabs and menus it draws around them (ADR 0064).
///
/// The host keeps the windows, charts and panels, and asks the shell to arrange one window at a
/// time. The shell changes them only through the calls of [`host::shell`](crate::host::shell),
/// which the host takes while the shell handles a press, a key, typed text or one of its own
/// commands. Its view and input get the theme's lengths and durations, as the last Theme message
/// gave them, and a measurer for text, which in a plugin asks the host.
pub trait Shell {
    /// Takes the installed panel plugins and every command, which the host sends after Start and
    /// again when a plugin is installed or removed or the keymap changes.
    ///
    /// # Errors
    ///
    /// Why the shell can't take them. The host then fails the shell.
    fn installed(&mut self, installed: Installed) -> Result<(), String>;

    /// The window's items, in the window's pixels, bottom first, and the focused text field.
    ///
    /// # Errors
    ///
    /// Why the shell can't arrange the window. The host then fails the shell.
    fn view(
        &mut self,
        view: &WindowView,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<ShellViewed, String>;

    /// Handles one input event in a window and says what it did: whether the shell used it,
    /// needs a View, and the cursor to show. A shell is no node, so `wake` stays false.
    ///
    /// # Errors
    ///
    /// Why the shell can't take the event. Only this event fails.
    fn input(
        &mut self,
        input: &ShellInput,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Handled, String>;

    /// Runs one of the shell's own commands, which the user ran in a window.
    ///
    /// # Errors
    ///
    /// Why the command can't run. Only this command fails.
    fn command(&mut self, command: &ShellCommand) -> Result<(), String>;

    /// The shell's state, which the host saves in the workspace and gives back to the function
    /// that builds the shell when it starts again. At most [`MAX_SHELL_STATE_BYTES`]; the SDK
    /// answers a larger state with an error, as the host would fail it.
    ///
    /// # Errors
    ///
    /// Why the state can't be saved. The host then keeps the state it had.
    fn save(&self) -> Result<Vec<u8>, String>;
}

/// The function that builds a shell from its saved state, boxed.
type Make = Box<dyn Fn(Option<&[u8]>) -> Result<Box<dyn Shell>, String>>;

/// A shell plugin's state between requests: its shell, built at Start, and the theme's lengths
/// from the last Theme message.
///
/// [`shell_plugin!`](crate::shell_plugin) keeps one for the exports. A plugin's tests can make
/// their own, with a measurer of their own, and answer requests with
/// [`answer_shell`](Self::answer_shell), or encoded with `achart-abi` with
/// [`answer`](Self::answer).
pub struct ShellPlugin {
    make: Make,
    shell: Option<Box<dyn Shell>>,
    lengths: Lengths,
    measure: Themed,
}

impl ShellPlugin {
    /// A plugin whose shell `make` builds from the state in Start, `None` when the shell has
    /// saved none, which measures text through the host.
    #[must_use]
    pub fn new<S: Shell + 'static>(make: fn(Option<&[u8]>) -> Result<S, String>) -> Self {
        Self {
            make: Box::new(move |state| {
                let shell: Box<dyn Shell> = Box::new(make(state)?);
                Ok(shell)
            }),
            shell: None,
            lengths: Lengths::base(),
            measure: Themed {
                measure: Box::new(Measurer),
                themes: 0,
            },
        }
    }

    /// The same plugin, measuring text with `measure`, as a test does natively, where there's
    /// no host to ask.
    #[must_use]
    pub fn with_measure(self, measure: impl Measure + 'static) -> Self {
        Self {
            measure: Themed {
                measure: Box::new(measure),
                themes: self.measure.themes,
            },
            ..self
        }
    }

    /// The theme's lengths and durations, as the last Theme message gave them: the base values
    /// before one, and the base value of each token the host didn't send.
    #[must_use]
    pub fn lengths(&self) -> &Lengths {
        &self.lengths
    }

    /// Answers an encoded request with an encoded response, as the `call` export does. A
    /// request that doesn't decode is answered with an error.
    #[must_use]
    pub fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        let response = match ShellRequest::decode(request) {
            Ok(request) => self.answer_shell(request),
            Err(error) => ShellResponse::Error(format!("couldn't decode the request: {error}")),
        };
        // Encoding fails only for a list over 4 GiB, which wasm32 memory can't hold, so the
        // empty fallback never runs.
        response
            .encode()
            .or_else(|too_large| ShellResponse::Error(too_large.to_string()).encode())
            .unwrap_or_default()
    }

    /// Answers `request` as [`answer`](Self::answer) does, without the encoding.
    ///
    /// Start builds the shell again from the state it carries, and answers Done. Theme keeps
    /// the lengths, moves the measurer's generation on, and answers Done; a name the SDK
    /// doesn't know is skipped. Installed, View, Input, Command and Save call the shell's
    /// [`Shell`] methods, and before Start are answered with an error. A saved state larger
    /// than [`MAX_SHELL_STATE_BYTES`] is answered with an error too.
    pub fn answer_shell(&mut self, request: ShellRequest) -> ShellResponse {
        self.answered(request).unwrap_or_else(ShellResponse::Error)
    }

    fn answered(&mut self, request: ShellRequest) -> Result<ShellResponse, String> {
        match request {
            ShellRequest::Start(state) => {
                // A shell that fails to build leaves none, so later messages say so.
                self.shell = None;
                self.shell = Some((self.make)(state.as_deref())?);
                Ok(ShellResponse::Done)
            }
            ShellRequest::Theme(values) => {
                self.lengths = values.lengths();
                self.measure.themes = self.measure.themes.wrapping_add(1);
                Ok(ShellResponse::Done)
            }
            ShellRequest::Installed(installed) => started(&mut self.shell, "Installed")?
                .installed(installed)
                .map(|()| ShellResponse::Done),
            ShellRequest::View(view) => started(&mut self.shell, "View")?
                .view(&view, &self.lengths, &self.measure)
                .map(ShellResponse::Viewed),
            ShellRequest::Input(input) => {
                let handled = started(&mut self.shell, "Input")?.input(
                    &input,
                    &self.lengths,
                    &self.measure,
                )?;
                if handled.wake {
                    return Err("a shell is no node, so it can't ask to be woken".into());
                }
                Ok(ShellResponse::Handled(handled))
            }
            ShellRequest::Command(command) => started(&mut self.shell, "Command")?
                .command(&command)
                .map(|()| ShellResponse::Done),
            ShellRequest::Save => {
                let state = started(&mut self.shell, "Save")?.save()?;
                if state.len() > MAX_SHELL_STATE_BYTES {
                    return Err(format!(
                        "the shell's state takes {} bytes, more than the \
                         {MAX_SHELL_STATE_BYTES} it may",
                        state.len()
                    ));
                }
                Ok(ShellResponse::Saved(state))
            }
        }
    }
}

/// The shell Start built, or the error for `request`, which came before it.
fn started<'a>(
    shell: &'a mut Option<Box<dyn Shell>>,
    request: &str,
) -> Result<&'a mut dyn Shell, String> {
    match shell {
        Some(shell) => Ok(shell.as_mut()),
        None => Err(format!("{request} came before Start")),
    }
}

impl fmt::Debug for ShellPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellPlugin")
            .field("started", &self.shell.is_some())
            .field("lengths", &self.lengths)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
