//! Who asked for an install: the user in the window, or a developer tool over the control
//! channel (ADR 0074).

use core::time::Duration;

use super::super::mark::is_disallowed_control;

/// How long a prompt a developer tool opened ignores clicks, so a click meant for the window
/// behind it can't approve it (ADR 0074).
pub const DEVELOPER_TOOL_CLICK_DELAY: Duration = Duration::from_secs(1);

/// The most characters a [`ToolName`] keeps, before its `…`.
const MAX_TOOL_NAME: usize = 40;

/// Who asked for the install a [`PermissionPrompt`](super::PermissionPrompt) shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requester {
    /// The user, in the window.
    User,
    /// A developer tool, through the control channel's `plugins.load` or `plugins.reload`.
    DeveloperTool(ToolName),
}

/// The name a developer tool gave in its hello, as the prompt shows it.
///
/// The tool picks this name and the host can't check it, so the prompt shows it in quotes as the
/// tool's own words. Building one drops control, bidirectional and invisible format characters,
/// so the name can't break a line or reorder the text around it, turns each run of whitespace
/// into one space, and cuts it to 40 characters and a `…`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolName(String);

impl ToolName {
    /// The name `raw` cleaned for the prompt. A name with nothing left reads `unnamed`.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        let words: Vec<String> = raw
            .split(char::is_whitespace)
            .map(|word| {
                word.chars()
                    .filter(|&c| !is_disallowed_control(c))
                    .collect()
            })
            .filter(|word: &String| !word.is_empty())
            .collect();
        let joined = words.join(" ");
        if joined.is_empty() {
            return Self("unnamed".into());
        }
        let mut name: String = joined.chars().take(MAX_TOOL_NAME).collect();
        if joined.chars().nth(MAX_TOOL_NAME).is_some() {
            name.push('…');
        }
        Self(name)
    }

    /// The cleaned name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
