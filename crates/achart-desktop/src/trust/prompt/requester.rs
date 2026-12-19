//! Who asked for an install: the user in the window, or a developer tool over the control
//! channel (ADR 0074).

use core::time::Duration;

/// How long a prompt a developer tool opened ignores clicks, so a click meant for the window
/// behind it can't approve it (ADR 0074).
pub const DEVELOPER_TOOL_CLICK_DELAY: Duration = Duration::from_secs(1);

/// The most characters a [`ToolName`] keeps.
const MAX_TOOL_NAME: usize = 40;

/// Who asked for the install a [`PermissionPrompt`](super::PermissionPrompt) shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requester {
    /// The user, in the window.
    User,
    /// A developer tool, through the control channel's `plugins.load` or `plugins.reload`.
    DeveloperTool(ToolName),
}

impl Requester {
    /// Whether the prompt may offer live orders: only for the user's own install, since a plugin
    /// the channel links may be granted at most `orders: paper` (ADR 0074).
    pub(super) fn may_allow_live(&self) -> bool {
        *self == Self::User
    }
}

/// The name a developer tool gave in its hello, as the prompt shows it.
///
/// The tool picks this name and the host can't check it, so the prompt shows it in quotes as the
/// tool's own words. Only printable ASCII other than `"` stays: whitespace and control
/// characters become one space between words, and every other character becomes `?`. So the
/// name can't close the quotes, break a line, reorder or stack the text around it, or hide
/// characters. It keeps its first 40 characters, and ends with `…` when it had more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolName(String);

impl ToolName {
    /// The name `raw` cleaned for the prompt. A name with nothing left reads `unnamed`.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        let joined = raw
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|word| !word.is_empty())
            .map(|word| word.chars().map(printable).collect::<String>())
            .collect::<Vec<_>>()
            .join(" ");
        if joined.is_empty() {
            return Self("unnamed".into());
        }
        let mut chars = joined.chars();
        let mut name: String = chars.by_ref().take(MAX_TOOL_NAME).collect();
        if chars.next().is_some() {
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

/// `c` if it is printable ASCII other than `"`, and `?` otherwise.
fn printable(c: char) -> char {
    if c.is_ascii_graphic() && c != '"' {
        c
    } else {
        '?'
    }
}
