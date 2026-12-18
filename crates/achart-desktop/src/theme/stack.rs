//! The stack of theme layers the desktop host draws with, built from the user's choice and the
//! theme files (ADR 0060).

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use achart_abi::Settings;
use achart_draw::theme::{
    BuiltIn, FileError, Layer, Mode, Modes, Problem, Theme, ThemeFile, Token, Value,
};
use achart_workspace::share::{MAX_SHARE_BYTES, ShareBody, ShareError, ShareFile, ShareWarning};

use super::list::ThemeOrigin;
use super::{Appearance, ModeSetting};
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

/// A folder of theme files the app ships, and which one is its default.
///
/// Bundled themes live in their own folder, apart from the user's [`ThemeFiles::themes`], so
/// restoring defaults or upgrading the app never touches the user's themes. Bundled themes and
/// overlays may set the host-only tokens `color.live` and `color.paper` (ADR 0061).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledThemes {
    /// The folder of bundled theme files, each `<name>.toml`.
    pub folder: PathBuf,
    /// The name of the bundled theme the app starts with and restores to, or `None` to keep the
    /// engine's built-in `default` theme as the default.
    pub default: Option<String>,
}

impl BundledThemes {
    /// Bundled themes in `folder`, keeping the engine's built-in `default` theme as the default.
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            default: None,
        }
    }

    /// Bundled themes in `folder`, with `default` as the app's default theme.
    #[must_use]
    pub fn with_default(folder: impl Into<PathBuf>, default: impl Into<String>) -> Self {
        Self {
            folder: folder.into(),
            default: Some(default.into()),
        }
    }
}

/// Where the theme files are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFiles {
    /// The folder of theme files the user added, each `<name>.toml`, such as [`THEMES_FOLDER`]
    /// beside the preferences file. Kept apart from [`bundled`](Self::bundled) so restoring
    /// defaults never touches the user's themes.
    pub themes: PathBuf,
    /// The app's bundled themes folder and default theme, or `None` if the app ships none.
    pub bundled: Option<BundledThemes>,
    /// The user's changes, such as [`THEME_FILE`] beside the preferences file.
    pub user: PathBuf,
    /// The open workspace's changes, [`THEME_FILE`] in its folder, or `None` with no workspace.
    pub workspace: Option<PathBuf>,
}

impl ThemeFiles {
    /// The theme files beside the preferences file at `preferences`, and those of the workspace
    /// in the folder `workspace` if one is open, with no bundled themes.
    #[must_use]
    pub fn beside(preferences: &Path, workspace: Option<&Path>) -> Self {
        let folder = preferences.parent().unwrap_or_else(|| Path::new(""));
        Self {
            themes: folder.join(THEMES_FOLDER),
            bundled: None,
            user: folder.join(THEME_FILE),
            workspace: workspace.map(|workspace| workspace.join(THEME_FILE)),
        }
    }

    /// These theme files with `bundled` as the app's bundled themes folder and default theme.
    #[must_use]
    pub fn with_bundled(mut self, bundled: BundledThemes) -> Self {
        self.bundled = Some(bundled);
        self
    }

    /// The name of the theme the app defaults to: the bundled default if one was named, or
    /// `default`, the engine's built-in base.
    #[must_use]
    pub fn default_theme(&self) -> &str {
        self.bundled
            .as_ref()
            .and_then(|bundled| bundled.default.as_deref())
            .unwrap_or(BuiltIn::Default.name())
    }

    /// The default appearance for these theme files: [`default_theme`](Self::default_theme) in
    /// the operating system's mode, with no overlays.
    #[must_use]
    pub fn default_appearance(&self) -> Appearance {
        Appearance {
            theme: self.default_theme().to_owned(),
            overlays: Vec::new(),
            mode: ModeSetting::System,
        }
    }

    /// The appearance `settings` hold, resolving `default` (including an omitted or pre-ADR-0060
    /// theme) to [`default_theme`](Self::default_theme).
    #[must_use]
    pub fn appearance(&self, settings: &Settings) -> Appearance {
        let mut appearance = Appearance::from_settings(settings);
        if appearance.theme == BuiltIn::Default.name() {
            self.default_theme().clone_into(&mut appearance.theme);
        }
        appearance
    }

    /// Removes the user's changes file (`theme.toml`) if it exists, leaving the user's themes in
    /// [`themes`](Self::themes), any [`bundled`](Self::bundled) folder and any workspace file
    /// untouched. Succeeds when there is no changes file to remove.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the changes file exists and can't be removed.
    pub fn clear_user_changes(&self) -> io::Result<()> {
        match fs::remove_file(&self.user) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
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
    /// When `files.bundled` names a default theme, choosing `default` resolves to that bundled
    /// theme; if it is missing or unreadable, the problem is reported and the stack falls back to
    /// the engine's built-in base. When both `files.bundled` and `files.themes` hold a file with
    /// the same name, the bundled file wins. Layers read from `files.bundled` are trusted to set
    /// the host-only tokens `color.live` and `color.paper` (ADR 0061), and a bundled theme's base
    /// chain reads only built-in and bundled themes.
    ///
    /// The chosen theme's chain is read top down, following each file's `base` (where `base =
    /// "default"` always names the engine's built-in base), and stops at a built-in theme, at the
    /// first base that can't be read or that the chain has already read, or after [`MAX_BASES`]
    /// bases; the theme the chain stopped at lies on the engine's base. A theme's `modes` fix the
    /// mode, and a theme without `modes` takes its base's. The overlays, the user's changes and
    /// the workspace's are layers alone: their `base` and `modes` are ignored. A missing user or
    /// workspace file is no problem, as the user has made no changes, and a workspace in the
    /// folder of the preferences shares the user's file, which is read once.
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
        let (start, scope) = start_theme(&appearance.theme, files);
        let (builtin, chain) = stack.read_chain(start, files, scope);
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
            } else if let Some((file, _origin)) = stack.read_named(source, name, files, Scope::Any)
            {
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
            all.push(Layer::reduced_motion());
        }
        Theme::from_layers(self.mode, all)
    }

    /// Reads the chain of themes from `name` down, and returns the built-in theme it ends on and
    /// the files, the chosen theme first. Once a layer comes from `files.bundled`, the rest of
    /// its chain reads only built-in and bundled themes.
    fn read_chain(
        &mut self,
        name: &str,
        files: &ThemeFiles,
        mut scope: Scope,
    ) -> (BuiltIn, Vec<ThemeFile>) {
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
            let Some((file, origin)) = self.read_named(source, &name, files, scope) else {
                break;
            };
            match origin {
                ThemeOrigin::Bundled => scope = Scope::BundledOnly,
                ThemeOrigin::User | ThemeOrigin::Plugin(_) => {}
            }
            name = file
                .base
                .clone()
                .unwrap_or_else(|| BuiltIn::Default.name().to_owned());
            chain.push(file);
        }
        (BuiltIn::Default, chain)
    }

    /// Reads the theme file called `name` from `files.bundled` first and, when `scope` allows,
    /// `files.themes`, or reports why it couldn't. Bundled files are trusted to set host-only
    /// tokens (ADR 0061); a broken bundled file stops the lookup rather than falling back to an
    /// untrusted user file of the same name.
    fn read_named(
        &mut self,
        source: ThemeSource,
        name: &str,
        files: &ThemeFiles,
        scope: Scope,
    ) -> Option<(ThemeFile, ThemeOrigin)> {
        if !valid_theme_name(name) {
            self.report(source, FileProblem::BadName);
            return None;
        }
        let file_name = format!("{name}.toml");
        if let Some(bundled) = &files.bundled {
            match read(&bundled.folder.join(&file_name), name) {
                Ok(mut file) => {
                    file.layer.trusted = ThemeOrigin::Bundled.is_trusted();
                    return Some((file, ThemeOrigin::Bundled));
                }
                Err(FileProblem::Missing) => {}
                Err(problem) => {
                    self.report(source, problem);
                    return None;
                }
            }
        }
        match scope {
            Scope::BundledOnly => {
                self.report(source, FileProblem::Missing);
                None
            }
            Scope::Any => match read_share(&files.themes.join(file_name), name) {
                Ok(mut file) => {
                    file.layer.trusted = ThemeOrigin::User.is_trusted();
                    Some((file, ThemeOrigin::User))
                }
                Err(problem) => {
                    self.report(source, problem);
                    None
                }
            },
        }
    }

    /// Puts the layer in the file at `path` on top, named `name`, unless there's no such file.
    /// The user's changes may set the host-only tokens, and a workspace's, which may come from
    /// someone else, may not (ADR 0061).
    fn read_changes(&mut self, source: ThemeSource, path: &Path, name: &str) {
        let trusted = matches!(source, ThemeSource::User);
        let loaded = if trusted {
            read(path, name)
        } else {
            read_share(path, name)
        };
        match loaded {
            Ok(mut file) => {
                file.layer.trusted = trusted;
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

/// Which folders a theme lookup may read from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Bundled themes first, then user themes.
    Any,
    /// Built-in and bundled themes alone, never the user folder.
    BundledOnly,
}

/// The theme name to start the chain at for `chosen`, and which folders it may come from.
fn start_theme<'a>(chosen: &'a str, files: &'a ThemeFiles) -> (&'a str, Scope) {
    let Some(default) = files
        .bundled
        .as_ref()
        .and_then(|bundled| bundled.default.as_deref())
    else {
        return (chosen, Scope::Any);
    };
    if chosen == BuiltIn::Default.name() || chosen == default {
        (default, Scope::BundledOnly)
    } else {
        (chosen, Scope::Any)
    }
}

/// Whether `name` may name a theme file: a plugin id safe on every platform, and not one of the
/// engine's [`BuiltIn`] names.
pub(super) fn valid_theme_name(name: &str) -> bool {
    BuiltIn::from_name(name).is_none() && names_a_plugin(name)
}

/// Whether `a` and `b` name one file or folder, such as `data/./theme.toml` and `data/theme.toml`.
/// Paths that can't be resolved, as when a path is missing, are compared as they are written.
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        (Err(_), _) | (_, Err(_)) => a == b,
    }
}

/// Whether `name` names the engine's `color-blind` layer.
fn is_color_blind(name: &str) -> bool {
    name == BuiltIn::ColorBlind.name()
}

/// The trusted theme file at `path`, read into a layer called `name`, at most
/// [`ThemeFile::MAX_SIZE`] bytes of it.
pub(super) fn read(path: &Path, name: &str) -> Result<ThemeFile, FileProblem> {
    let limit = u64::try_from(ThemeFile::MAX_SIZE).unwrap_or(u64::MAX);
    let bytes = read_bounded(path, limit)?;
    let text = String::from_utf8(bytes).map_err(|_not_utf8| FileProblem::NotText)?;
    ThemeFile::parse(name, &text).map_err(FileProblem::Invalid)
}

/// The untrusted theme or overlay share file at `path`, read via [`ShareFile::from_bytes`] up to
/// [`MAX_SHARE_BYTES`] bytes (ADR 0062).
pub(super) fn read_share(path: &Path, name: &str) -> Result<ThemeFile, FileProblem> {
    let limit = u64::try_from(MAX_SHARE_BYTES).unwrap_or(u64::MAX);
    let bytes = read_bounded(path, limit)?;
    let parsed = ShareFile::from_bytes(name, &bytes)
        .map_err(|error| share_error_to_problem(name, &bytes, error))?;
    let mut theme = match parsed.file.body {
        ShareBody::Theme(theme) | ShareBody::Overlay(theme) => theme,
        ShareBody::Preset(_)
        | ShareBody::Defaults(_)
        | ShareBody::StudySet(_)
        | ShareBody::Layout(_)
        | ShareBody::Setup(_) => {
            return Err(FileProblem::Invalid(FileError {
                line: 0,
                problem: Problem::UnknownSection(format!(
                    "about.kind = \"{}\"",
                    parsed.file.kind()
                )),
            }));
        }
    };
    theme.layer.trusted = false;
    restore_host_only_for_warning(&mut theme, &parsed.warnings);
    Ok(theme)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, FileProblem> {
    match read_at_most(path, limit) {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Err(FileProblem::TooLarge),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(FileProblem::Missing),
        Err(error) => Err(FileProblem::Io(error.kind())),
    }
}

fn restore_host_only_for_warning(theme: &mut ThemeFile, warnings: &[ShareWarning]) {
    for warning in warnings {
        let ShareWarning::HostOnlyToken { token, .. } = warning else {
            continue;
        };
        if let Some(tok) = Token::from_name(token)
            && let Ok(placeholder) = Value::parse_for(tok.kind(), "#000000")
        {
            theme.layer.values.entry(tok).or_insert(placeholder);
        }
    }
}

fn share_error_to_problem(name: &str, bytes: &[u8], error: ShareError) -> FileProblem {
    match error {
        ShareError::TooLarge { .. } => FileProblem::TooLarge,
        ShareError::NotUtf8 { .. } => FileProblem::NotText,
        ShareError::InvalidThemeValue {
            line, value, error, ..
        } => FileProblem::Invalid(FileError {
            line,
            problem: Problem::BadValue(value, error),
        }),
        ShareError::DuplicateKey { line, key: dup }
        | ShareError::DuplicateSection { line, section: dup } => FileProblem::Invalid(FileError {
            line,
            problem: Problem::Repeated(dup),
        }),
        ShareError::InvalidField {
            line,
            field,
            expected,
        } => {
            let problem = if expected == "before the first section" {
                Problem::InSection(field)
            } else if field == "base" {
                Problem::BadBase(field)
            } else if field == "modes" {
                Problem::BadModes(field)
            } else {
                Problem::NotAssignment
            };
            FileProblem::Invalid(FileError { line, problem })
        }
        ShareError::Syntax { line } => {
            if bytes.len() <= ThemeFile::MAX_SIZE
                && let Ok(text) = core::str::from_utf8(bytes)
                && let Err(file_error) = ThemeFile::parse(name, text)
            {
                return FileProblem::Invalid(file_error);
            }
            FileProblem::Invalid(FileError {
                line,
                problem: Problem::NotAssignment,
            })
        }
        ShareError::UnsupportedFormat { line, .. }
        | ShareError::UnknownKind { line, .. }
        | ShareError::InvalidPluginId { line, .. }
        | ShareError::InvalidVersionRange { line, .. }
        | ShareError::MultiplePluginsInPreset { line, .. }
        | ShareError::InvalidPath { line, .. } => FileProblem::Invalid(FileError {
            line,
            problem: Problem::NotAssignment,
        }),
        ShareError::MissingField { .. }
        | ShareError::UnknownStudyNode { .. }
        | ShareError::StudySetCycle { .. } => FileProblem::Invalid(FileError {
            line: 0,
            problem: Problem::NotAssignment,
        }),
    }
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
    /// The file is larger than the theme size limit ([`MAX_SHARE_BYTES`] for shared themes,
    /// [`ThemeFile::MAX_SIZE`] for bundled and user-changes theme files).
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
            Self::TooLarge => write!(f, "is larger than {MAX_SHARE_BYTES} bytes"),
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
