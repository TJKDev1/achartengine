//! Filesystem reading for share files and setup folders, and safe atomic copying into user
//! folders (ADR 0062).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use achart_abi::settings_schema::SettingsSchema;
use achart_draw::theme::BuiltIn;
use achart_workspace::share::{
    MAX_SHARE_BYTES, ReadShare, ShareBody, ShareError, ShareFile, ShareHeader, ShareKind,
    ShareWarning, valid_relative_path,
};

use crate::settings::{read_at_most, replace_unique};
use crate::storage::names_a_plugin;
use crate::theme::THEMES_FOLDER;

/// Manifest filename inside a setup folder (ADR 0062).
pub const SETUP_MANIFEST: &str = "about.toml";

/// Maximum files allowed inside a setup folder (ADR 0062).
pub const MAX_SETUP_FILES: usize = 1_000;

/// Maximum total size in bytes across all files in a setup folder: 16 MiB (ADR 0062).
pub const MAX_SETUP_BYTES: u64 = 16_777_216;

/// Maximum size in bytes of a single share file: 1 MiB (ADR 0062).
pub const MAX_SHARE_FILE_BYTES: u64 = MAX_SHARE_BYTES as u64;

/// Folder beside `preferences.toml` holding user presets, under `<plugin-id>/<name>.toml`.
pub const PRESETS_FOLDER: &str = "presets";

/// Folder beside `preferences.toml` holding imported defaults files.
pub const DEFAULTS_FOLDER: &str = "defaults";

/// Maximum directory depth traversed inside a setup folder.
const MAX_SETUP_DEPTH: usize = 32;

/// User folders where imported theme, preset and defaults share files are copied (ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserShareFolders {
    /// `<data>/themes`, storing `<name>.toml` theme and overlay files.
    pub themes: PathBuf,
    /// `<data>/presets`, storing `<plugin-id>/<name>.toml` preset files.
    pub presets: PathBuf,
    /// `<data>/defaults`, storing `<name>.toml` defaults files.
    pub defaults: PathBuf,
}

impl UserShareFolders {
    /// Folders placed beside `preferences`, matching [`ThemeFiles::beside`](crate::ThemeFiles::beside).
    #[must_use]
    pub fn beside(preferences: &Path) -> Self {
        let root = preferences.parent().unwrap_or_else(|| Path::new(""));
        Self {
            themes: root.join(THEMES_FOLDER),
            presets: root.join(PRESETS_FOLDER),
            defaults: root.join(DEFAULTS_FOLDER),
        }
    }

    /// Copies a sanitized share file atomically into the appropriate user folder under `name`,
    /// omitting all `local` fields and host-only theme tokens and leaving any source file alone.
    ///
    /// # Errors
    ///
    /// [`ShareFileError::InvalidName`] if `name` or the preset's plugin id cannot safely name a
    /// file, [`ShareFileError::UnsupportedCopyKind`] for study sets, layouts or setups, or
    /// [`ShareFileError::Io`] if writing fails.
    pub fn copy_share<'a>(
        &self,
        name: &str,
        file: &ShareFile,
        schema_for: impl Fn(&str) -> Option<&'a SettingsSchema>,
    ) -> Result<PathBuf, ShareFileError> {
        let dest = self.destination_for(name, file)?;
        let mut sanitized = file.clone();
        let _stripped = sanitized.strip_local(schema_for);
        let _host_only = sanitized.strip_host_only_tokens();
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|error| ShareFileError::Io {
                path: parent.to_path_buf(),
                error,
            })?;
        }
        let bytes = sanitized.to_toml().into_bytes();
        replace_unique(&dest, &bytes)
            .map_err(|(path, error)| ShareFileError::Io { path, error })?;
        Ok(dest)
    }

    pub(super) fn destination_for(
        &self,
        name: &str,
        file: &ShareFile,
    ) -> Result<PathBuf, ShareFileError> {
        if !names_a_plugin(name) {
            return Err(ShareFileError::InvalidName(name.into()));
        }
        let filename = format!("{name}.toml");
        match &file.body {
            ShareBody::Theme(_) | ShareBody::Overlay(_) => {
                if BuiltIn::from_name(name).is_some() {
                    return Err(ShareFileError::InvalidName(name.into()));
                }
                Ok(self.themes.join(filename))
            }
            ShareBody::Preset(preset) => {
                if !names_a_plugin(&preset.plugin) {
                    return Err(ShareFileError::InvalidName(preset.plugin.clone()));
                }
                Ok(self.presets.join(&preset.plugin).join(filename))
            }
            ShareBody::Defaults(_) => Ok(self.defaults.join(filename)),
            ShareBody::StudySet(_) | ShareBody::Layout(_) | ShareBody::Setup(_) => {
                Err(ShareFileError::UnsupportedCopyKind(file.kind()))
            }
        }
    }
}

/// One share file loaded from a setup folder, with its relative path and stem name.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedShare {
    /// Relative path inside the setup folder.
    pub path: String,
    /// Stem name derived from the filename.
    pub name: String,
    /// Parsed share file.
    pub file: ShareFile,
}

/// Setup folder validated and loaded from disk (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct ReadSetup {
    /// Header from `about.toml`.
    pub header: ShareHeader,
    /// Optional theme referenced by `about.toml`.
    pub theme: Option<NamedShare>,
    /// Overlay files referenced by `about.toml`, in stack order.
    pub overlays: Vec<NamedShare>,
    /// Optional layout file referenced by `about.toml`.
    pub layout: Option<NamedShare>,
    /// Optional defaults file referenced by `about.toml`.
    pub defaults: Option<NamedShare>,
    /// Preset files referenced by `about.toml`.
    pub presets: Vec<NamedShare>,
    /// Study-set files referenced by `about.toml`.
    pub study_sets: Vec<NamedShare>,
    /// Non-fatal warnings from scanning the folder and parsing its files.
    pub warnings: Vec<SetupWarning>,
}

/// Non-fatal warning recorded while scanning or reading a setup folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupWarning {
    /// A `.wasm` file inside the setup folder was skipped without reading or loading it.
    SkippedWasm {
        /// Relative path inside the setup folder.
        path: String,
    },
    /// A file that is not a share file was skipped.
    SkippedNonShareFile {
        /// Relative path inside the setup folder.
        path: String,
    },
    /// A symlink file or directory was not followed.
    SkippedSymlink {
        /// Relative path inside the setup folder.
        path: String,
    },
    /// A valid share file was present in the folder but not referenced by `about.toml`.
    UnreferencedFile {
        /// Relative path inside the setup folder.
        path: String,
    },
    /// A non-fatal warning from parsing one of the setup's share files.
    Share {
        /// Relative path of the share file.
        path: String,
        /// The parser warning.
        warning: ShareWarning,
    },
}

impl fmt::Display for SetupWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SkippedWasm { path } => write!(f, "skipped plugin module `{path}`"),
            Self::SkippedNonShareFile { path } => write!(f, "skipped non-share file `{path}`"),
            Self::SkippedSymlink { path } => write!(f, "skipped symlink `{path}`"),
            Self::UnreferencedFile { path } => {
                write!(f, "ignored unreferenced share file `{path}`")
            }
            Self::Share { path, warning } => write!(f, "{path}: {warning}"),
        }
    }
}

/// Why reading or copying a single share file failed.
#[derive(Debug)]
pub enum ShareFileError {
    /// File could not be read or written.
    Io {
        /// File or folder path.
        path: PathBuf,
        /// Underlying OS error.
        error: io::Error,
    },
    /// Path is a symlink, which share file readers do not follow.
    Symlink(PathBuf),
    /// File exceeds [`MAX_SHARE_FILE_BYTES`] (1 MiB).
    TooLarge(PathBuf),
    /// Share file failed validation or parsing.
    Parse(ShareError),
    /// Target filename or plugin id cannot safely name a file on every platform.
    InvalidName(String),
    /// Only theme, overlay, preset and defaults share files copy into user folders.
    UnsupportedCopyKind(ShareKind),
}

impl fmt::Display for ShareFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Symlink(path) => write!(f, "{}: symlinks are not followed", path.display()),
            Self::TooLarge(path) => write!(
                f,
                "{}: exceeds {MAX_SHARE_FILE_BYTES}-byte share file limit",
                path.display()
            ),
            Self::Parse(error) => write!(f, "{error}"),
            Self::InvalidName(name) => write!(f, "`{name}` isn't a valid share file name"),
            Self::UnsupportedCopyKind(kind) => {
                write!(f, "`{kind}` share files aren't copied into user folders")
            }
        }
    }
}

impl std::error::Error for ShareFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Parse(error) => Some(error),
            Self::Symlink(_)
            | Self::TooLarge(_)
            | Self::InvalidName(_)
            | Self::UnsupportedCopyKind(_) => None,
        }
    }
}

/// Why reading a setup folder failed.
#[derive(Debug)]
pub enum SetupError {
    /// Filesystem I/O failed.
    Io {
        /// Path that failed.
        path: PathBuf,
        /// Underlying OS error.
        error: io::Error,
    },
    /// Setup root is not a regular directory.
    NotAFolder(PathBuf),
    /// Setup root or a referenced path crosses a symlink.
    Symlink(String),
    /// Setup folder exceeds [`MAX_SETUP_FILES`] (1,000 files).
    TooManyFiles,
    /// Setup folder exceeds [`MAX_SETUP_BYTES`] (16 MiB total).
    TooLarge {
        /// Observed byte count.
        bytes: u64,
    },
    /// Setup folder nesting exceeded the safety depth limit.
    TooDeep(String),
    /// A `.toml` file inside the setup folder exceeded [`MAX_SHARE_FILE_BYTES`] (1 MiB).
    FileTooLarge(String),
    /// Setup folder has no `about.toml`.
    MissingManifest,
    /// `about.toml` does not have `about.kind = "setup"`.
    ManifestWrongKind(ShareKind),
    /// A path named in `about.toml` is missing or is not a readable `.toml` file.
    MissingReferencedFile(String),
    /// A referenced file has a different `about.kind` than its slot expects.
    WrongReferencedKind {
        /// Relative path.
        path: String,
        /// Expected kind description.
        expected: &'static str,
        /// Actual kind found.
        found: ShareKind,
    },
    /// Parsing `about.toml` or a referenced share file failed.
    Parse {
        /// Relative path inside the setup folder.
        path: String,
        /// Parser error.
        error: ShareError,
    },
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::NotAFolder(path) => write!(f, "{}: not a setup folder", path.display()),
            Self::Symlink(path) => write!(f, "`{path}`: symlinks are not followed in setups"),
            Self::TooManyFiles => write!(f, "setup folder exceeds {MAX_SETUP_FILES} files"),
            Self::TooLarge { bytes } => write!(
                f,
                "setup folder size ({bytes} bytes) exceeds {MAX_SETUP_BYTES}-byte limit"
            ),
            Self::TooDeep(path) => write!(f, "`{path}` exceeds maximum setup folder depth"),
            Self::FileTooLarge(path) => {
                write!(f, "`{path}` exceeds {MAX_SHARE_FILE_BYTES}-byte limit")
            }
            Self::MissingManifest => write!(f, "setup folder is missing `{SETUP_MANIFEST}`"),
            Self::ManifestWrongKind(kind) => {
                write!(f, "`{SETUP_MANIFEST}` has kind `{kind}` instead of `setup`")
            }
            Self::MissingReferencedFile(path) => {
                write!(f, "referenced setup file `{path}` is missing")
            }
            Self::WrongReferencedKind {
                path,
                expected,
                found,
            } => write!(f, "`{path}` has kind `{found}`, expected {expected}"),
            Self::Parse { path, error } => write!(f, "{path}: {error}"),
        }
    }
}

impl std::error::Error for SetupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Parse { error, .. } => Some(error),
            Self::NotAFolder(_)
            | Self::Symlink(_)
            | Self::TooManyFiles
            | Self::TooLarge { .. }
            | Self::TooDeep(_)
            | Self::FileTooLarge(_)
            | Self::MissingManifest
            | Self::ManifestWrongKind(_)
            | Self::MissingReferencedFile(_)
            | Self::WrongReferencedKind { .. } => None,
        }
    }
}

/// Reads and parses a single share file at `path`, refusing symlinks and files over 1 MiB.
///
/// # Errors
///
/// [`ShareFileError::Symlink`], [`ShareFileError::TooLarge`], [`ShareFileError::Io`] or
/// [`ShareFileError::Parse`].
pub fn read_share_file(path: &Path) -> Result<ReadShare, ShareFileError> {
    let meta = fs::symlink_metadata(path).map_err(|error| ShareFileError::Io {
        path: path.to_path_buf(),
        error,
    })?;
    if meta.file_type().is_symlink() {
        return Err(ShareFileError::Symlink(path.to_path_buf()));
    }
    if meta.len() > MAX_SHARE_FILE_BYTES {
        return Err(ShareFileError::TooLarge(path.to_path_buf()));
    }
    let bytes = match read_at_most(path, MAX_SHARE_FILE_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Err(ShareFileError::TooLarge(path.to_path_buf())),
        Err(error) => {
            return Err(ShareFileError::Io {
                path: path.to_path_buf(),
                error,
            });
        }
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("share");
    ShareFile::from_bytes(stem, &bytes).map_err(ShareFileError::Parse)
}

/// Reads and validates a setup folder rooted at `root` (ADR 0062).
///
/// Enforces relative paths staying inside `root`, never follows symlinks, caps total files at
/// [`MAX_SETUP_FILES`] (1,000) and total bytes at [`MAX_SETUP_BYTES`] (16 MiB), refuses single
/// share files over 1 MiB, and skips `.wasm` and other non-share files with warnings.
///
/// # Errors
///
/// A [`SetupError`] if `root` is missing, isn't a directory, crosses a symlink, exceeds count or
/// size caps, lacks a valid `about.toml`, or names a missing, escaping or invalid share file.
pub fn read_setup_folder(root: &Path) -> Result<ReadSetup, SetupError> {
    let meta = fs::symlink_metadata(root).map_err(|error| SetupError::Io {
        path: root.to_path_buf(),
        error,
    })?;
    if meta.file_type().is_symlink() {
        return Err(SetupError::Symlink(root.display().to_string()));
    }
    if !meta.file_type().is_dir() {
        return Err(SetupError::NotAFolder(root.to_path_buf()));
    }
    let mut scan = FolderScan::default();
    scan.walk(root)?;
    build_setup(scan)
}

/// One directory entry discovered while walking a setup folder.
enum EntryName {
    Utf8(String),
    NonUtf8(String),
}

enum WalkEntry {
    Utf8 { rel: String, abs: PathBuf },
    NonUtf8 { rel: String, abs: PathBuf },
}

impl EntryName {
    fn as_str(&self) -> &str {
        match self {
            Self::Utf8(name) | Self::NonUtf8(name) => name,
        }
    }
}

/// Accumulated files, symlinks and warnings from scanning a setup folder.
#[derive(Default)]
struct FolderScan {
    entry_count: usize,
    total_bytes: u64,
    toml_files: BTreeMap<String, Vec<u8>>,
    symlinks: BTreeSet<String>,
    warnings: Vec<SetupWarning>,
}

impl FolderScan {
    fn walk(&mut self, root: &Path) -> Result<(), SetupError> {
        let mut stack = vec![(String::new(), root.to_path_buf(), 0_usize)];
        while let Some((rel_dir, abs_dir, depth)) = stack.pop() {
            if depth > MAX_SETUP_DEPTH {
                return Err(SetupError::TooDeep(rel_dir));
            }
            let entries = self.read_sorted_entries(&abs_dir)?;
            for (name, abs_path) in entries {
                let rel = join_rel(&rel_dir, name.as_str());
                let entry = match name {
                    EntryName::Utf8(_) => WalkEntry::Utf8 { rel, abs: abs_path },
                    EntryName::NonUtf8(_) => WalkEntry::NonUtf8 { rel, abs: abs_path },
                };
                self.visit_entry(entry, depth, &mut stack)?;
            }
        }
        Ok(())
    }

    /// Reads one directory, counting every entry (directories, symlinks, special files and
    /// non-UTF-8 entries) against [`MAX_SETUP_FILES`] during iteration before buffering them.
    fn read_sorted_entries(&mut self, dir: &Path) -> Result<Vec<(EntryName, PathBuf)>, SetupError> {
        let reader = fs::read_dir(dir).map_err(|error| SetupError::Io {
            path: dir.to_path_buf(),
            error,
        })?;
        let mut entries = Vec::new();
        for entry in reader {
            let entry = entry.map_err(|error| SetupError::Io {
                path: dir.to_path_buf(),
                error,
            })?;
            self.entry_count += 1;
            if self.entry_count > MAX_SETUP_FILES {
                return Err(SetupError::TooManyFiles);
            }
            let name = match entry.file_name().into_string() {
                Ok(utf8) => EntryName::Utf8(utf8),
                Err(os) => EntryName::NonUtf8(os.to_string_lossy().into_owned()),
            };
            entries.push((name, entry.path()));
        }
        entries.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()).then_with(|| a.1.cmp(&b.1)));
        Ok(entries)
    }

    fn visit_entry(
        &mut self,
        entry: WalkEntry,
        depth: usize,
        stack: &mut Vec<(String, PathBuf, usize)>,
    ) -> Result<(), SetupError> {
        let (rel, abs, is_non_utf8) = match entry {
            WalkEntry::Utf8 { rel, abs } => (rel, abs, false),
            WalkEntry::NonUtf8 { rel, abs } => (rel, abs, true),
        };
        let meta = fs::symlink_metadata(&abs).map_err(|error| SetupError::Io {
            path: abs.clone(),
            error,
        })?;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            self.symlinks.insert(rel.clone());
            self.warnings
                .push(SetupWarning::SkippedSymlink { path: rel });
            return Ok(());
        }
        if is_non_utf8 {
            if file_type.is_file() {
                self.add_bytes(meta.len())?;
            }
            self.warnings
                .push(SetupWarning::SkippedNonShareFile { path: rel });
            return Ok(());
        }
        if file_type.is_dir() {
            stack.push((rel, abs, depth + 1));
            return Ok(());
        }
        if !file_type.is_file() {
            self.warnings
                .push(SetupWarning::SkippedNonShareFile { path: rel });
            return Ok(());
        }
        self.visit_file(rel, &abs, meta.len())
    }

    fn visit_file(&mut self, rel: String, abs: &Path, meta_len: u64) -> Result<(), SetupError> {
        if has_ext_ignore_case(&rel, ".wasm") {
            self.add_bytes(meta_len)?;
            self.warnings.push(SetupWarning::SkippedWasm { path: rel });
            return Ok(());
        }
        if !has_ext_ignore_case(&rel, ".toml") {
            self.add_bytes(meta_len)?;
            self.warnings
                .push(SetupWarning::SkippedNonShareFile { path: rel });
            return Ok(());
        }
        if meta_len > MAX_SHARE_FILE_BYTES {
            return Err(SetupError::FileTooLarge(rel));
        }
        let projected = self.total_bytes.saturating_add(meta_len);
        if projected > MAX_SETUP_BYTES {
            return Err(SetupError::TooLarge { bytes: projected });
        }
        let bytes = match read_at_most(abs, MAX_SHARE_FILE_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Err(SetupError::FileTooLarge(rel)),
            Err(error) => {
                return Err(SetupError::Io {
                    path: abs.to_path_buf(),
                    error,
                });
            }
        };
        let actual = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.add_bytes(actual)?;
        self.toml_files.insert(rel, bytes);
        Ok(())
    }

    fn add_bytes(&mut self, added: u64) -> Result<(), SetupError> {
        self.total_bytes = self.total_bytes.saturating_add(added);
        if self.total_bytes > MAX_SETUP_BYTES {
            return Err(SetupError::TooLarge {
                bytes: self.total_bytes,
            });
        }
        Ok(())
    }
}

fn build_setup(mut scan: FolderScan) -> Result<ReadSetup, SetupError> {
    if scan.symlinks.contains(SETUP_MANIFEST) {
        return Err(SetupError::Symlink(SETUP_MANIFEST.into()));
    }
    let Some(manifest_bytes) = scan.toml_files.remove(SETUP_MANIFEST) else {
        return Err(SetupError::MissingManifest);
    };
    let manifest_read =
        ShareFile::from_bytes("setup", &manifest_bytes).map_err(|error| SetupError::Parse {
            path: SETUP_MANIFEST.into(),
            error,
        })?;
    push_share_warnings(&mut scan.warnings, SETUP_MANIFEST, manifest_read.warnings);
    let ShareBody::Setup(setup) = manifest_read.file.body else {
        return Err(SetupError::ManifestWrongKind(manifest_read.file.kind()));
    };
    let mut loader = ReferencedLoader::new(&mut scan);
    let theme = match &setup.theme {
        Some(path) => Some(loader.load(path, "a theme", |k| k == ShareKind::Theme)?),
        None => None,
    };
    let overlays = loader.load_many(&setup.overlays, "an overlay or theme", |k| {
        matches!(k, ShareKind::Overlay | ShareKind::Theme)
    })?;
    let layout = match &setup.layout {
        Some(path) => Some(loader.load(path, "a layout", |k| k == ShareKind::Layout)?),
        None => None,
    };
    let defaults = match &setup.defaults {
        Some(path) => Some(loader.load(path, "defaults", |k| k == ShareKind::Defaults)?),
        None => None,
    };
    let presets = loader.load_many(&setup.presets, "a preset", |k| k == ShareKind::Preset)?;
    let study_sets = loader.load_many(&setup.study_sets, "a study set", |k| {
        k == ShareKind::StudySet
    })?;
    loader.warn_unreferenced();
    Ok(ReadSetup {
        header: manifest_read.file.header,
        theme,
        overlays,
        layout,
        defaults,
        presets,
        study_sets,
        warnings: scan.warnings,
    })
}

struct ReferencedLoader<'a> {
    scan: &'a mut FolderScan,
    used: BTreeSet<String>,
}

impl<'a> ReferencedLoader<'a> {
    fn new(scan: &'a mut FolderScan) -> Self {
        Self {
            scan,
            used: BTreeSet::new(),
        }
    }

    fn load_many(
        &mut self,
        paths: &[String],
        expected: &'static str,
        accept: impl Fn(ShareKind) -> bool,
    ) -> Result<Vec<NamedShare>, SetupError> {
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            out.push(self.load(path, expected, &accept)?);
        }
        Ok(out)
    }

    fn load(
        &mut self,
        path: &str,
        expected: &'static str,
        accept: impl Fn(ShareKind) -> bool,
    ) -> Result<NamedShare, SetupError> {
        if !valid_relative_path(path) {
            return Err(SetupError::MissingReferencedFile(path.into()));
        }
        if crosses_symlink(path, &self.scan.symlinks) {
            return Err(SetupError::Symlink(path.into()));
        }
        let Some(bytes) = self.scan.toml_files.get(path) else {
            return Err(SetupError::MissingReferencedFile(path.into()));
        };
        let name = stem_of_rel(path);
        let parsed = ShareFile::from_bytes(&name, bytes).map_err(|error| SetupError::Parse {
            path: path.into(),
            error,
        })?;
        let kind = parsed.file.kind();
        if !accept(kind) {
            return Err(SetupError::WrongReferencedKind {
                path: path.into(),
                expected,
                found: kind,
            });
        }
        self.used.insert(path.into());
        push_share_warnings(&mut self.scan.warnings, path, parsed.warnings);
        Ok(NamedShare {
            path: path.into(),
            name,
            file: parsed.file,
        })
    }

    fn warn_unreferenced(self) {
        for (path, bytes) in std::mem::take(&mut self.scan.toml_files) {
            if self.used.contains(&path) {
                continue;
            }
            let stem = stem_of_rel(&path);
            if ShareFile::from_bytes(&stem, &bytes).is_ok() {
                self.scan
                    .warnings
                    .push(SetupWarning::UnreferencedFile { path });
            } else {
                self.scan
                    .warnings
                    .push(SetupWarning::SkippedNonShareFile { path });
            }
        }
    }
}

fn join_rel(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.into()
    } else {
        format!("{dir}/{name}")
    }
}

fn has_ext_ignore_case(path: &str, ext: &str) -> bool {
    path.len() >= ext.len()
        && path
            .get(path.len() - ext.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(ext))
}

fn crosses_symlink(rel: &str, symlinks: &BTreeSet<String>) -> bool {
    let mut prefix = String::new();
    for segment in rel.split('/') {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(segment);
        if symlinks.contains(&prefix) {
            return true;
        }
    }
    false
}

fn stem_of_rel(rel: &str) -> String {
    let filename = rel.rsplit('/').next().unwrap_or(rel);
    if has_ext_ignore_case(filename, ".toml") {
        filename
            .get(..filename.len().saturating_sub(5))
            .unwrap_or(filename)
            .into()
    } else {
        filename.into()
    }
}

fn push_share_warnings(out: &mut Vec<SetupWarning>, path: &str, warnings: Vec<ShareWarning>) {
    for warning in warnings {
        out.push(SetupWarning::Share {
            path: path.into(),
            warning,
        });
    }
}
