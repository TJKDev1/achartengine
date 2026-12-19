//! The platform's clipboard, which a panel's copies go to and the paste chord reads (ADR 0009).

use achart_host::Clipboard;

/// The system clipboard, through `arboard`.
///
/// It connects on its first use, not when the host starts: on Linux that opens a connection to
/// the display server, which a host that never copies or pastes doesn't need, and a machine
/// without one, such as a headless CI runner, fails only the call that needed it. A call that
/// fails drops the connection, so the next one connects again, as after the display server
/// restarted.
#[derive(Default)]
pub(crate) struct SystemClipboard {
    /// The connection, once a call made it.
    connection: Option<arboard::Clipboard>,
}

impl Clipboard for SystemClipboard {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        match self.connection()?.get_text() {
            Ok(text) => Ok(Some(text)),
            // An image, or nothing at all.
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(error) => Err(self.disconnect(&error)),
        }
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        let written = self.connection()?.set_text(text);
        written.map_err(|error| self.disconnect(&error))
    }
}

impl SystemClipboard {
    fn connection(&mut self) -> Result<&mut arboard::Clipboard, String> {
        let connection = match self.connection.take() {
            Some(connection) => connection,
            None => arboard::Clipboard::new().map_err(|error| error.to_string())?,
        };
        Ok(self.connection.insert(connection))
    }

    /// Drops the connection after `error`, and returns the error's message.
    fn disconnect(&mut self, error: &arboard::Error) -> String {
        self.connection = None;
        error.to_string()
    }
}

impl std::fmt::Debug for SystemClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemClipboard")
            .field("connected", &self.connection.is_some())
            .finish()
    }
}
