//! Listing the themes available to the app, with where each one came from.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use achart_draw::theme::ThemeFile;

use super::stack::{FileProblem, ThemeFiles, read, read_share, same_file, valid_theme_name};

/// Where a theme came from: shipped with the app, added by the user, or supplied by a plugin.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThemeOrigin {
    /// Shipped in the app's bundled themes folder. Bundled themes and overlays may set the
    /// host-only tokens `color.live` and `color.paper` (ADR 0061).
    Bundled,
    /// Added by the user in their [`ThemeFiles::themes`] folder, kept apart from bundled themes
    /// so restoring defaults never touches them.
    User,
    /// Supplied by a plugin, by its plugin id. Reserved until plugins can ship themes.
    Plugin(String),
}

impl ThemeOrigin {
    /// Whether layers from this origin may set the host-only tokens `color.live` and
    /// `color.paper` (ADR 0061). Only bundled themes are trusted; user and plugin themes aren't.
    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        match self {
            Self::Bundled => true,
            Self::User | Self::Plugin(_) => false,
        }
    }
}

impl fmt::Display for ThemeOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundled => f.write_str("bundled"),
            Self::User => f.write_str("user"),
            Self::Plugin(id) => write!(f, "plugin `{id}`"),
        }
    }
}

/// One theme file found by [`ThemeFiles::list`]: its name, where it came from, and the parsed
/// file or why it couldn't be read.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedTheme {
    /// The theme's name, from its `<name>.toml` file name, which goes in
    /// [`Appearance::theme`](crate::Appearance::theme) or
    /// [`Appearance::overlays`](crate::Appearance::overlays).
    pub name: String,
    /// Where the theme came from.
    pub origin: ThemeOrigin,
    /// The parsed theme file (with [`Layer::trusted`](achart_draw::theme::Layer::trusted) set
    /// according to [`origin`](Self::origin)), or why it couldn't be read.
    pub file: Result<ThemeFile, FileProblem>,
}

/// A themes folder that [`ThemeFiles::list`] couldn't read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderProblem {
    /// Which origin the folder belongs to.
    pub origin: ThemeOrigin,
    /// The folder path.
    pub path: PathBuf,
    /// What went wrong.
    pub error: io::ErrorKind,
}

impl fmt::Display for FolderProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} themes folder {}: {}",
            self.origin,
            self.path.display(),
            self.error
        )
    }
}

/// The themes found by [`ThemeFiles::list`], with any shadowed files and unreadable folders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeList {
    /// The active theme for each name, sorted by name. When the user's folder holds a file with
    /// the same name as a bundled theme, the bundled theme stays here and the user's goes in
    /// [`shadowed`](Self::shadowed).
    pub themes: Vec<ListedTheme>,
    /// Theme files whose name is already taken by a higher-precedence origin, such as a user
    /// theme named after a bundled theme. They stay untouched on disk; an app may warn the user
    /// that picking that name loads the higher-precedence theme instead.
    pub shadowed: Vec<ListedTheme>,
    /// Themes folders that couldn't be read. A missing folder holds no themes and isn't listed
    /// here.
    pub problems: Vec<FolderProblem>,
}

impl ThemeFiles {
    /// Lists every theme file in [`bundled`](Self::bundled) and [`themes`](Self::themes), with
    /// where each came from.
    ///
    /// A missing or empty folder holds no themes. Entries that don't end in `.toml`, or whose
    /// stem isn't a valid theme name or collides with an engine
    /// [`BuiltIn`](achart_draw::theme::BuiltIn), are left out. A theme file that can't be read or
    /// parsed is still listed with its [`FileProblem`] in [`ListedTheme::file`]. If the user's
    /// folder has a file with the same name as a bundled theme, the bundled theme stays in
    /// [`ThemeList::themes`] and the user's goes in [`ThemeList::shadowed`].
    #[must_use]
    pub fn list(&self) -> ThemeList {
        let mut collector = Collector::default();
        if let Some(bundled) = &self.bundled {
            collector.scan(&bundled.folder, &ThemeOrigin::Bundled);
        }
        let shared = self
            .bundled
            .as_ref()
            .is_some_and(|bundled| same_file(&bundled.folder, &self.themes));
        if !shared {
            collector.scan(&self.themes, &ThemeOrigin::User);
        }
        ThemeList {
            themes: collector.active.into_values().collect(),
            shadowed: collector.shadowed,
            problems: collector.problems,
        }
    }
}

/// Accumulates listed themes across folders in precedence order.
#[derive(Default)]
struct Collector {
    active: BTreeMap<String, ListedTheme>,
    shadowed: Vec<ListedTheme>,
    problems: Vec<FolderProblem>,
}

impl Collector {
    /// Scans `folder` for `<name>.toml` files of `origin`, placing each into `active` unless a
    /// higher-precedence origin already claimed its name, in which case it goes into `shadowed`.
    fn scan(&mut self, folder: &Path, origin: &ThemeOrigin) {
        let names = match theme_names_in(folder) {
            Ok(names) => names,
            Err(error) => {
                self.problems.push(FolderProblem {
                    origin: origin.clone(),
                    path: folder.to_path_buf(),
                    error,
                });
                return;
            }
        };
        for name in names {
            let path = folder.join(format!("{name}.toml"));
            let loaded = if origin.is_trusted() {
                read(&path, &name)
            } else {
                read_share(&path, &name)
            };
            let file = loaded.map(|mut parsed| {
                parsed.layer.trusted = origin.is_trusted();
                parsed
            });
            let entry = ListedTheme {
                name: name.clone(),
                origin: origin.clone(),
                file,
            };
            match self.active.entry(name) {
                Entry::Vacant(slot) => {
                    slot.insert(entry);
                }
                Entry::Occupied(_) => self.shadowed.push(entry),
            }
        }
    }
}

/// Every valid `<name>.toml` stem in `folder`, sorted in byte order. A missing folder gives an
/// empty list.
fn theme_names_in(folder: &Path) -> Result<Vec<String>, io::ErrorKind> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.kind()),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.kind())?;
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(stem) = file_name.strip_suffix(".toml") else {
            continue;
        };
        if valid_theme_name(stem) {
            names.push(stem.to_owned());
        }
    }
    // `read_dir` order depends on the file system.
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests;
