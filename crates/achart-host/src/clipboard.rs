//! The clipboard the host writes a panel's copies to and reads a paste from (ADR 0009).

use alloc::string::String;

/// The app's clipboard, for text only.
///
/// [`HostServices`](crate::HostServices) writes a panel's copy or cut to it, behind the
/// `clipboard` permission, and the app reads it on the paste chord. A desktop app puts the
/// platform's clipboard behind it, and tests a [`MemoryClipboard`], so they never touch the
/// machine's.
pub trait Clipboard {
    /// The text on the clipboard, or `None` if it holds an image or nothing.
    ///
    /// # Errors
    ///
    /// Why the platform's clipboard couldn't be read.
    fn read_text(&mut self) -> Result<Option<String>, String>;

    /// Puts `text` on the clipboard in place of what it held.
    ///
    /// # Errors
    ///
    /// Why the platform's clipboard couldn't be written.
    fn write_text(&mut self, text: &str) -> Result<(), String>;
}

/// A clipboard in memory, for tests and for an app without a platform clipboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryClipboard {
    /// The text it holds.
    pub text: Option<String>,
}

impl Clipboard for MemoryClipboard {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        Ok(self.text.clone())
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        self.text = Some(text.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
