//! The native dialogs an app opens to import and export shared setups (#599, ADR 0062): open a
//! share file, open a setup folder, and save a share file.
//!
//! The app asks with [`Host::choose_share`], and the answer reaches
//! [`MultiWindowApp::share_chosen`](crate::MultiWindowApp::share_chosen) (or
//! [`App::share_chosen`](crate::App::share_chosen)) the way a folder dialog's reaches
//! `folder_chosen`: the dialogs share one queue, so one dialog of either kind shows at a time.
//! The worker thread reads what the user opened with [`read_share_file`] or
//! [`read_setup_folder`], so the event loop never waits on the disk.

use std::io;
use std::path::PathBuf;

use achart_workspace::share::ReadShare;

use crate::Host;
use crate::folder_dialog::{
    DialogAnswer, DialogBusy, DialogId, DialogKind, DialogRequest, QueuedDialog,
};
use crate::share::{ReadSetup, SetupError, ShareFileError, read_setup_folder, read_share_file};
use crate::windows::WindowKey;

/// The extension of a single share file, without the dot.
pub const SHARE_EXTENSION: &str = "achart";

/// What a share dialog is for, which decides what [`ShareAnswer`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SharePurpose {
    /// Open one `.achart` share file. The dialog lists only `.achart` files.
    OpenFile,
    /// Open a setup folder, which holds an `about.toml` and the share files it names.
    OpenSetup,
    /// Save a share file. The dialog suggests `name` with `.achart` after it.
    SaveFile {
        /// The file name the dialog suggests, without the extension, such as "My theme".
        name: String,
    },
}

/// The share dialog an app asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareRequest {
    /// What the dialog is for.
    pub purpose: SharePurpose,
    /// The dialog's title, such as "Import setup".
    pub title: String,
    /// The folder the dialog starts in. `None`, or a path that isn't an existing directory,
    /// falls back to the system default.
    pub start: Option<PathBuf>,
}

/// A share dialog the app asked for with [`Host::choose_share`] that hasn't been shown yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareDialog {
    /// The dialog's id.
    pub id: DialogId,
    /// The window the dialog belongs to, if any.
    pub parent: Option<WindowKey>,
    /// What the dialog asks the user for.
    pub request: ShareRequest,
}

/// What came of a share dialog: what the user opened, where they chose to save, or that they
/// cancelled.
///
/// The host reads the file or folder the user opens and writes nothing. The app previews and
/// imports what it read with [`Host::preview_share`] or [`Host::preview_setup`], and writes an
/// export to the path a save gives.
#[derive(Debug)]
pub enum ShareAnswer {
    /// For [`SharePurpose::OpenFile`]: the user chose the share file `path`, which reads as
    /// `share`.
    File {
        /// The file the user chose.
        path: PathBuf,
        /// What it holds, with the warnings reading it gave.
        share: Box<ReadShare>,
    },
    /// For [`SharePurpose::OpenSetup`]: the user chose the setup folder `folder`, which reads
    /// as `setup`.
    Setup {
        /// The folder the user chose.
        folder: PathBuf,
        /// What it holds, with the warnings reading it gave.
        setup: Box<ReadSetup>,
    },
    /// For [`SharePurpose::SaveFile`]: the user chose to save as `path`, which ends in
    /// `.achart`. If a file is there, the dialog asked the user to replace it.
    Save(PathBuf),
    /// For [`SharePurpose::SaveFile`]: the dialog gave a name without `.achart`, and the name
    /// with it, `path`, is taken. The dialog didn't ask about that file, so the app asks the
    /// user before it replaces it. The host checks when the dialog answers; a file made after
    /// that is the app's write to notice.
    Exists(PathBuf),
    /// For [`SharePurpose::OpenFile`]: the file the user chose doesn't read as a share file.
    BadFile {
        /// The file the user chose.
        path: PathBuf,
        /// Why it doesn't read.
        error: ShareFileError,
    },
    /// For [`SharePurpose::OpenSetup`]: the folder the user chose doesn't read as a setup.
    BadSetup {
        /// The folder the user chose.
        folder: PathBuf,
        /// Why it doesn't read.
        error: SetupError,
    },
    /// The user closed the dialog without choosing.
    Cancelled,
    /// The host couldn't start the thread that waits for the dialog.
    Failed(io::Error),
}

impl Host {
    /// Asks for the share dialog `request` over the window `parent`, and returns its id. The
    /// event loop shows it once the app's call returns, and gives the answer to
    /// [`MultiWindowApp::share_chosen`](crate::MultiWindowApp::share_chosen) with the id.
    ///
    /// The dialog and its parent work as [`choose_folder`](Self::choose_folder)'s do, and a host
    /// without an event loop is driven with [`take_share_dialog`](Self::take_share_dialog) and
    /// [`answer_share_dialog`](Self::answer_share_dialog).
    ///
    /// # Errors
    ///
    /// [`DialogBusy`] if a folder or share dialog the app asked for hasn't answered yet.
    pub fn choose_share(
        &mut self,
        parent: Option<WindowKey>,
        request: ShareRequest,
    ) -> Result<DialogId, DialogBusy> {
        self.file_dialogs.ask(parent, DialogRequest::Share(request))
    }

    /// Takes the share dialog the app asked for that hasn't been shown yet, leaving it open
    /// until it is answered, as [`take_folder_dialog`](Self::take_folder_dialog) does for
    /// folder dialogs.
    pub fn take_share_dialog(&mut self) -> Option<ShareDialog> {
        let QueuedDialog {
            id,
            parent,
            request: DialogRequest::Share(request),
        } = self.file_dialogs.take_queued_if(DialogKind::Share)?
        else {
            return None;
        };
        Some(ShareDialog {
            id,
            parent,
            request,
        })
    }

    /// Answers the open share dialog `id` with `path` (`None` for cancelled), reads or checks
    /// it for the request's [`SharePurpose`] as the event loop does, and frees the host for
    /// another dialog. Returns `None` if `id` isn't the open share dialog.
    pub fn answer_share_dialog(
        &mut self,
        id: DialogId,
        path: Option<PathBuf>,
    ) -> Option<ShareAnswer> {
        let DialogAnswer::Share(answer) = self.file_dialogs.answer(id, DialogKind::Share, path)?
        else {
            return None;
        };
        Some(answer)
    }
}

/// What `path`, which the user chose in a share dialog for `purpose`, holds.
pub(crate) fn check_share(purpose: &SharePurpose, path: PathBuf) -> ShareAnswer {
    match purpose {
        SharePurpose::OpenFile => match read_share_file(&path) {
            Ok(share) => ShareAnswer::File {
                path,
                share: Box::new(share),
            },
            Err(error) => ShareAnswer::BadFile { path, error },
        },
        SharePurpose::OpenSetup => match read_setup_folder(&path) {
            Ok(setup) => ShareAnswer::Setup {
                folder: path,
                setup: Box::new(setup),
            },
            Err(error) => ShareAnswer::BadSetup {
                folder: path,
                error,
            },
        },
        SharePurpose::SaveFile { .. } => check_save(path),
    }
}

/// Where a save the user chose as `path` goes. The XDG portal and zenity return the name as
/// typed, so the host adds `.achart` when it's missing, and checks the new name itself because
/// the dialog only checked the typed one.
fn check_save(path: PathBuf) -> ShareAnswer {
    if path
        .file_name()
        .is_some_and(|name| ends_in_extension(&name.to_string_lossy()))
    {
        return ShareAnswer::Save(path);
    }
    let mut named = path.into_os_string();
    named.push(".");
    named.push(SHARE_EXTENSION);
    let path = PathBuf::from(named);
    // A path whose metadata doesn't read counts as free: the app's write then says why.
    if path.symlink_metadata().is_ok() {
        ShareAnswer::Exists(path)
    } else {
        ShareAnswer::Save(path)
    }
}

/// The file name a save dialog suggests for `name`: `name` with `.achart` after it, unless it
/// ends in `.achart` already.
pub(crate) fn suggested_file_name(name: &str) -> String {
    if ends_in_extension(name) {
        name.to_owned()
    } else {
        format!("{name}.{SHARE_EXTENSION}")
    }
}

/// Whether the file name `name` ends in `.achart`, in any case. A name that is only `.achart`
/// counts, which [`Path::extension`](std::path::Path::extension) would call a stem.
fn ends_in_extension(name: &str) -> bool {
    name.to_ascii_lowercase()
        .strip_suffix(SHARE_EXTENSION)
        .is_some_and(|stem| stem.ends_with('.'))
}

#[cfg(test)]
mod tests;
