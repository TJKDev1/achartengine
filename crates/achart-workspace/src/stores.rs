//! The folder that holds a workspace's stores (ADR 0096).

use core::fmt;

/// The folder beside `workspace.json` that holds each plugin's store.
///
/// A save that brings its stores from elsewhere puts them in a folder of its own, which this
/// names. So the one rename that replaces `workspace.json` replaces the stores with it
/// (ADR 0096). The name can only be one of these two forms, so a workspace from elsewhere can't
/// point a host outside its folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StoresFolder {
    /// `plugins`, where every file before format version 9 has its stores.
    #[default]
    Plugins,
    /// `stores-<number>`.
    Numbered(u32),
}

impl StoresFolder {
    /// The folder `name` names, or `None` if it isn't a name [`Display`](fmt::Display) writes.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        if name == "plugins" {
            return Some(Self::Plugins);
        }
        let digits = name.strip_prefix("stores-")?;
        // `parse` also takes a sign and leading zeros, which would give a folder two names.
        let canonical = digits.bytes().all(|byte| byte.is_ascii_digit())
            && (digits == "0" || !digits.starts_with('0'));
        if !canonical {
            return None;
        }
        digits.parse().ok().map(Self::Numbered)
    }
}

impl fmt::Display for StoresFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugins => f.write_str("plugins"),
            Self::Numbered(number) => write!(f, "stores-{number}"),
        }
    }
}
