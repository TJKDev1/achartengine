//! The stack of theme layers the desktop host draws with, built from the user's choice and the
//! theme files (ADR 0060).

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use achart_draw::theme::{
    BuiltIn, FileError, Layer, Mode, Modes, MotionToken, Theme, ThemeFile, Value,
};

use super::Appearance;
use crate::settings::read_at_most;
use crate::storage::names_a_plugin;

/// The folder beside the preferences file that holds the theme files the user added, each
/// `<name>.toml`, named by the theme and overlay settings.
pub const THEMES_FOLDER: &str = "themes";

/// The name of the user's changes to the theme, beside the preferences file, and of a workspace's
/// changes, in the workspace's folder.
pub const THEME_FILE: &str = "theme.toml";

/// The most themes a chain reads below the chosen theme. A theme names its own base, so without a
/// limit a chain of files could keep the host reading; with it, a chain is at most 17 files.
pub const MAX_BASES: usize = 16;

/// The most overlays the stack takes. The rest are left out and reported.
pub const MAX_OVERLAYS: usize = 16;

/// Where the theme files are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFiles {
    /// The folder of theme files, each `<name>.toml`, such as [`THEMES_FOLDER`] beside the
    /// preferences file.
    pub themes: PathBuf,
    /// The user's changes, such as [`THEME_FILE`] beside the preferences file.
    pub user: PathBuf,
    /// The open workspace's changes, [`THEME_FILE`] in its folder, or `None` with no workspace.
    pub workspace: Option<PathBuf>,
}

impl ThemeFiles {
    /// The theme files beside the preferences file at `preferences`, and those of the workspace
    /// in the folder `workspace` if one is open.
    #[must_use]
    pub fn beside(preferences: &Path, workspace: Option<&Path>) -> Self {
        let folder = preferences.parent().unwrap_or_else(|| Path::new(""));
        Self {
            themes: folder.join(THEMES_FOLDER),
            user: folder.join(THEME_FILE),
            workspace: workspace.map(|workspace| workspace.join(THEME_FILE)),
        }
    }
}

/// What the operating system and the app ask of the theme besides the user's choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThemeOptions {
    /// The operating system's mode, which the `system` mode setting follows.
    pub system_mode: Mode,
    /// Whether to stop motion, as the operating system asks (#373). Every duration is then 0,
    /// whatever a layer sets.
    pub reduced_motion: bool,
    /// Whether the app runs in safe mode, which reads no theme file: the stack is the base, the
    /// built-in `color-blind` overlay if the user picked it, and the mode.
    pub safe_mode: bool,
}

/// The layers the desktop host draws with, from the bottom up: the themes the chosen theme builds
/// on, the theme itself, the overlays, the user's changes and the workspace's (ADR 0060).
///
/// [`ThemeStack::build`] reads the files once, and a file that can't be read is left out and
/// listed in [`problems`](Self::problems), so a broken file never keeps the app from drawing.
/// Build the stack again when the user's choice, the system's mode or a file changes.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeStack {
    layers: Vec<Layer>,
    mode: Mode,
    options: ThemeOptions,
    problems: Vec<ThemeProblem>,
}

impl ThemeStack {
    /// The stack for `appearance`, reading the theme files in `files`.
    ///
    /// The chosen theme's chain is read top down, following each file's `base`, and stops at
    /// a built-in theme, at the first base that can't be read or that the chain has already read,
    /// or after [`MAX_BASES`] bases; the theme the chain stopped at lies on the engine's base. A
    /// theme's `modes` fix the mode, and a theme without `modes` takes its base's. The overlays,
    /// the user's changes and the workspace's are layers alone: their `base` and `modes` are
    /// ignored. A missing user or workspace file is no problem, as the user has made no changes,
    /// and a workspace in the folder of the preferences shares the user's file, which is read once.
    #[must_use]
    pub fn build(appearance: &Appearance, files: &ThemeFiles, options: ThemeOptions) -> Self {
        let chosen = appearance.mode.mode(options.system_mode);
        let mut stack = Self {
            layers: Vec::new(),
            mode: chosen,
            options,
            problems: Vec::new(),
        };
        if options.safe_mode {
            if appearance.overlays.iter().any(|name| is_color_blind(name)) {
                stack.layers.push(Layer::color_blind());
            }
            return stack;
        }
        let (builtin, chain) = stack.read_chain(&appearance.theme, &files.themes);
        let fixed = chain.iter().find_map(|file| file.modes).map_or_else(
            || builtin.only_mode(),
            |modes| match modes {
                Modes::Light => Some(Mode::Light),
                Modes::Dark => Some(Mode::Dark),
                Modes::Both => None,
            },
        );
        stack.mode = fixed.unwrap_or(chosen);
        stack.layers = builtin.layers();
        stack
            .layers
            .extend(chain.into_iter().rev().map(|file| file.layer));
        for (index, name) in appearance.overlays.iter().enumerate() {
            let source = ThemeSource::Overlay(name.clone());
            if index >= MAX_OVERLAYS {
                stack.report(source, FileProblem::TooManyOverlays);
            } else if is_color_blind(name) {
                stack.layers.push(Layer::color_blind());
            } else if let Some(file) = stack.read_named(source, name, &files.themes) {
                stack.layers.push(file.layer);
            }
        }
        stack.read_changes(ThemeSource::User, &files.user, "Your changes");
        let shared = |path: &&PathBuf| same_file(path, &files.user);
        if let Some(workspace) = files.workspace.as_ref().filter(|path| !shared(path)) {
            stack.read_changes(ThemeSource::Workspace, workspace, "This workspace");
        }
        stack
    }

    /// The layers, the last on top, without the one that stops motion.
    #[must_use]
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The mode the stack draws in: the theme's if it has one mode, or else the user's.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// The files that were left out, and why.
    #[must_use]
    pub fn problems(&self) -> &[ThemeProblem] {
        &self.problems
    }

    /// The theme to draw with.
    #[must_use]
    pub fn theme(&self) -> Theme {
        self.with(Vec::new())
    }

    /// The theme with `layers` on top, such as a window's and a chart's. Safe mode leaves them
    /// out, as they come from a workspace's file. With reduced motion, a layer that sets every
    /// duration to 0 lies above them all.
    #[must_use]
    pub fn with(&self, layers: Vec<Layer>) -> Theme {
        let mut all = self.layers.clone();
        if !self.options.safe_mode {
            all.extend(layers);
        }
        if self.options.reduced_motion {
            all.push(still());
        }
        Theme::from_layers(self.mode, all)
    }

    /// Reads the chain of themes from `name` down, and returns the built-in theme it ends on and
    /// the files, the chosen theme first.
    fn read_chain(&mut self, name: &str, themes: &Path) -> (BuiltIn, Vec<ThemeFile>) {
        let mut chain: Vec<ThemeFile> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut name = name.to_owned();
        loop {
            if let Some(builtin) = BuiltIn::from_name(&name) {
                return (builtin, chain);
            }
            let source = ThemeSource::Theme(name.clone());
            if chain.len() > MAX_BASES {
                self.report(source, FileProblem::TooManyBases);
                break;
            }
            if !seen.insert(name.clone()) {
                self.report(source, FileProblem::Repeated);
                break;
            }
            let Some(file) = self.read_named(source, &name, themes) else {
                break;
            };
            name = file
                .base
                .clone()
                .unwrap_or_else(|| BuiltIn::Default.name().to_owned());
            chain.push(file);
        }
        (BuiltIn::Default, chain)
    }

    /// Reads the theme file called `name` in `themes`, or reports why it couldn't.
    fn read_named(&mut self, source: ThemeSource, name: &str, themes: &Path) -> Option<ThemeFile> {
        if BuiltIn::from_name(name).is_some() || !names_a_plugin(name) {
            self.report(source, FileProblem::BadName);
            return None;
        }
        let path = themes.join(format!("{name}.toml"));
        read(&path, name)
            .map_err(|problem| self.report(source, problem))
            .ok()
    }

    /// Puts the layer in the file at `path` on top, named `name`, unless there's no such file.
    /// The user's changes may set the host-only tokens, and a workspace's, which may come from
    /// someone else, may not (ADR 0061).
    fn read_changes(&mut self, source: ThemeSource, path: &Path, name: &str) {
        match read(path, name) {
            Ok(mut file) => {
                file.layer.trusted = matches!(source, ThemeSource::User);
                self.layers.push(file.layer);
            }
            Err(FileProblem::Missing) => {}
            Err(problem) => self.report(source, problem),
        }
    }

    fn report(&mut self, source: ThemeSource, problem: FileProblem) {
        self.problems.push(ThemeProblem { source, problem });
    }
}

/// Whether `a` and `b` name one file, such as `data/./theme.toml` and `data/theme.toml`. Paths
/// that can't be resolved, as when a file is missing, are compared as they are written.
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        (Err(_), _) | (_, Err(_)) => a == b,
    }
}

/// Whether `name` names the engine's `color-blind` layer.
fn is_color_blind(name: &str) -> bool {
    name == BuiltIn::ColorBlind.name()
}

/// The theme file at `path`, read into a layer called `name`, at most
/// [`ThemeFile::MAX_SIZE`] bytes of it.
fn read(path: &Path, name: &str) -> Result<ThemeFile, FileProblem> {
    let limit = u64::try_from(ThemeFile::MAX_SIZE).unwrap_or(u64::MAX);
    let bytes = match read_at_most(path, limit) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Err(FileProblem::TooLarge),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(FileProblem::Missing);
        }
        Err(error) => return Err(FileProblem::Io(error.kind())),
    };
    let text = String::from_utf8(bytes).map_err(|_not_utf8| FileProblem::NotText)?;
    ThemeFile::parse(name, &text).map_err(FileProblem::Invalid)
}

/// The layer that stops motion: every duration 0.
fn still() -> Layer {
    let mut layer = Layer::new("Reduced motion");
    if let Ok(zero) = Value::try_from(0.0) {
        for token in MotionToken::ALL {
            layer.set(token, zero.clone());
        }
    }
    layer
}

/// A theme file the stack left out, and why ([`ThemeStack::problems`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeProblem {
    /// The file.
    pub source: ThemeSource,
    /// Why it was left out.
    pub problem: FileProblem,
}

impl fmt::Display for ThemeProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.source, self.problem)
    }
}

/// Which file a [`ThemeProblem`] is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeSource {
    /// The chosen theme, or a theme its chain builds on, by name.
    Theme(String),
    /// An overlay, by name.
    Overlay(String),
    /// The user's changes.
    User,
    /// The workspace's changes.
    Workspace,
}

impl fmt::Display for ThemeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Theme(name) => write!(f, "theme `{name}`"),
            Self::Overlay(name) => write!(f, "overlay `{name}`"),
            Self::User => f.write_str("your theme changes"),
            Self::Workspace => f.write_str("the workspace's theme changes"),
        }
    }
}

/// Why the stack left a theme file out.
#[derive(Clone, Debug, PartialEq)]
pub enum FileProblem {
    /// The name isn't one a theme file can have, such as one with a capital letter, or it names a
    /// built-in theme where only a file fits, such as `dark` as an overlay.
    BadName,
    /// There's no such file.
    Missing,
    /// The file couldn't be read.
    Io(io::ErrorKind),
    /// The file is larger than [`ThemeFile::MAX_SIZE`].
    TooLarge,
    /// The file isn't UTF-8 text.
    NotText,
    /// The file isn't a theme file.
    Invalid(FileError),
    /// The chain already read this theme, so the theme above it lies on the engine's base.
    Repeated,
    /// The chain read [`MAX_BASES`] bases above this one, so the theme above it lies on the
    /// engine's base.
    TooManyBases,
    /// The overlays before it fill [`MAX_OVERLAYS`].
    TooManyOverlays,
}

impl fmt::Display for FileProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadName => f.write_str("isn't a name a theme file can have"),
            Self::Missing => f.write_str("there's no such file"),
            Self::Io(kind) => write!(f, "couldn't be read: {kind}"),
            Self::TooLarge => write!(f, "is larger than {} bytes", ThemeFile::MAX_SIZE),
            Self::NotText => f.write_str("isn't UTF-8 text"),
            Self::Invalid(error) => write!(f, "{error}"),
            Self::Repeated => f.write_str("is already a base of the theme, so it's left out"),
            Self::TooManyBases => {
                write!(f, "is more than {MAX_BASES} bases down, so it's left out")
            }
            Self::TooManyOverlays => {
                write!(
                    f,
                    "is past the first {MAX_OVERLAYS} overlays, so it's left out"
                )
            }
        }
    }
}

#[cfg(test)]
mod tests;
