//! The native folder dialog an app opens to choose a workspace's folder (#478, ADR 0055), and
//! the queue it shares with the share dialogs.
//!
//! The app asks with [`Host::choose_folder`]. The event loop shows the dialog over the window
//! the app names, a worker thread waits for the user's choice and checks the folder, and the
//! loop gives the answer to [`MultiWindowApp::folder_chosen`](crate::MultiWindowApp::folder_chosen)
//! (or [`App::folder_chosen`](crate::App::folder_chosen)). The graph steps and the windows draw
//! while the dialog is open.
//!
//! The share dialogs of [`Host::choose_share`] (#599) go through the same queue and picker, so
//! one dialog of either kind shows at a time.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::task::{Context, Poll, Waker};
use std::{error, fmt, fs, thread};

use achart_workspace::{ReadError, Workspace};
use rfd::FileHandle;
use winit::window::Window;

use crate::locks::LOCK_FILE;
use crate::net::Wake;
use crate::share_dialog::{
    SHARE_EXTENSION, ShareAnswer, SharePurpose, ShareRequest, check_share, suggested_file_name,
};
use crate::windows::WindowKey;
use crate::workspace::newer_version;
use crate::{Host, WORKSPACE_FILE};

/// What a folder dialog is for, which decides what [`FolderAnswer`] says about the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderPurpose {
    /// Open the workspace an existing folder holds.
    Open,
    /// Save the workspace into a folder the user picks or creates in the dialog, with
    /// [`Host::save_workspace`].
    SaveInto,
}

/// The folder dialog an app asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderRequest {
    /// What the folder is for.
    pub purpose: FolderPurpose,
    /// The dialog's title, such as "Open workspace".
    pub title: String,
    /// The folder the dialog starts in. `None`, or a path that isn't an existing directory,
    /// falls back to the system default, which is usually the folder the user last chose.
    pub start: Option<PathBuf>,
}

/// Which dialog an answer is for: [`Host::choose_folder`] gives each request the next id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DialogId(u64);

/// A folder dialog the app asked for with [`Host::choose_folder`] that hasn't been shown yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderDialog {
    /// The dialog's id.
    pub id: DialogId,
    /// The window the dialog belongs to, if any.
    pub parent: Option<WindowKey>,
    /// What the dialog asks the user for.
    pub request: FolderRequest,
}

/// What came of a folder dialog: the folder the user chose and whether it fits the
/// [`FolderPurpose`], or that they cancelled.
///
/// The host never opens or writes a folder itself. A `SaveInto` answer other than `Chosen`
/// leaves the save to the app: it asks the user to confirm (#277) and calls
/// [`Host::save_workspace`] if they do, except over a [`Newer`](Self::Newer) workspace, which
/// it never replaces.
#[derive(Debug)]
pub enum FolderAnswer {
    /// The user chose `folder`, and it fits: for [`FolderPurpose::Open`] it holds a
    /// `workspace.json` this engine reads, and for [`FolderPurpose::SaveInto`] it is empty, but
    /// for files the system's file manager leaves, such as `.DS_Store`.
    Chosen(PathBuf),
    /// The user closed the dialog without choosing.
    Cancelled,
    /// For [`FolderPurpose::Open`]: the folder holds no `workspace.json`.
    NoWorkspace(PathBuf),
    /// The folder's `workspace.json` has a format version above the one this engine reads, so
    /// it can't be opened, and saving over it would lose what the newer engine wrote.
    Newer {
        /// The folder the user chose.
        folder: PathBuf,
        /// The version its `workspace.json` has.
        version: u64,
    },
    /// For [`FolderPurpose::Open`]: the folder's `workspace.json` isn't a workspace.
    Damaged {
        /// The folder the user chose.
        folder: PathBuf,
        /// Why it doesn't read.
        error: ReadError,
    },
    /// For [`FolderPurpose::SaveInto`]: the folder holds a workspace already, which a save
    /// replaces, so the app asks the user first.
    HoldsWorkspace(PathBuf),
    /// For [`FolderPurpose::SaveInto`]: the folder holds files and no workspace, which a save
    /// would put its files among, so the app asks the user first.
    NotEmpty(PathBuf),
    /// The folder or its `workspace.json` couldn't be read.
    Unreadable {
        /// The folder or file.
        path: PathBuf,
        /// What the system reported.
        error: io::Error,
    },
    /// The host couldn't start the thread that waits for the dialog.
    Failed(io::Error),
}

/// Why [`Host::choose_folder`] or [`Host::choose_share`] refused: the app's dialog `open`
/// hasn't answered yet. One dialog shows at a time for the whole app, so two dialogs for the
/// one workspace can't race.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialogBusy {
    /// The dialog that is open.
    pub open: DialogId,
}

impl fmt::Display for DialogBusy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "file dialog {} is open already", self.open.0)
    }
}

impl error::Error for DialogBusy {}

impl Host {
    /// Asks for the folder dialog `request` over the window `parent`, and returns its id. The
    /// event loop shows it once the app's call returns, and gives the answer to
    /// [`MultiWindowApp::folder_chosen`](crate::MultiWindowApp::folder_chosen) with the id.
    ///
    /// The dialog is the system's: on macOS a sheet on the window, on Windows a dialog the
    /// window owns, and on Linux the XDG desktop portal's. With `parent` `None`, or a window
    /// that has closed by the time the loop shows the dialog, it has no explicit parent (on
    /// macOS, `AppKit` still attaches the sheet to the active window so the loop keeps running).
    /// Only the app can ask: plugins have no host call for it. A host that no event loop runs
    /// never shows it on its own; tests drive it with [`take_folder_dialog`](Self::take_folder_dialog)
    /// and [`answer_folder_dialog`](Self::answer_folder_dialog).
    ///
    /// # Errors
    ///
    /// [`DialogBusy`] if a dialog the app asked for hasn't answered yet.
    pub fn choose_folder(
        &mut self,
        parent: Option<WindowKey>,
        request: FolderRequest,
    ) -> Result<DialogId, DialogBusy> {
        self.file_dialogs
            .ask(parent, DialogRequest::Folder(request))
    }

    /// Takes the folder dialog the app asked for that hasn't been shown yet, leaving it open
    /// until it is answered. A queued share dialog stays for
    /// [`take_share_dialog`](Self::take_share_dialog).
    ///
    /// [`run`](crate::run) and [`run_windows`](crate::run_windows) take queued dialogs
    /// themselves; this is for driving or testing a host without an event loop.
    pub fn take_folder_dialog(&mut self) -> Option<FolderDialog> {
        let QueuedDialog {
            id,
            parent,
            request: DialogRequest::Folder(request),
        } = self.file_dialogs.take_queued_if(DialogKind::Folder)?
        else {
            return None;
        };
        Some(FolderDialog {
            id,
            parent,
            request,
        })
    }

    /// Answers the open folder dialog `id` with `folder` (`None` for cancelled), checks the
    /// folder against the request's [`FolderPurpose`], and frees the host for another dialog.
    /// Returns `None` if `id` isn't the open folder dialog.
    ///
    /// This is for driving or testing a host without [`run`](crate::run) or
    /// [`run_windows`](crate::run_windows), using the same folder checks the event loop runs.
    pub fn answer_folder_dialog(
        &mut self,
        id: DialogId,
        folder: Option<PathBuf>,
    ) -> Option<FolderAnswer> {
        let DialogAnswer::Folder(answer) =
            self.file_dialogs.answer(id, DialogKind::Folder, folder)?
        else {
            return None;
        };
        Some(answer)
    }
}

/// What the app asked a dialog for: a folder from [`Host::choose_folder`] or a share file or
/// setup folder from [`Host::choose_share`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DialogRequest {
    Folder(FolderRequest),
    Share(ShareRequest),
}

impl DialogRequest {
    fn kind(&self) -> DialogKind {
        match self {
            Self::Folder(_) => DialogKind::Folder,
            Self::Share(_) => DialogKind::Share,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Folder(request) => &request.title,
            Self::Share(request) => &request.title,
        }
    }

    fn start(&self) -> Option<&Path> {
        match self {
            Self::Folder(request) => request.start.as_deref(),
            Self::Share(request) => request.start.as_deref(),
        }
    }
}

/// Which of the app's calls a dialog answers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogKind {
    Folder,
    Share,
}

/// A dialog the app asked for that the event loop hasn't shown yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueuedDialog {
    pub(crate) id: DialogId,
    /// The window the dialog belongs to, if any.
    pub(crate) parent: Option<WindowKey>,
    pub(crate) request: DialogRequest,
}

/// What came of a dialog, for [`MultiWindowApp::folder_chosen`](crate::MultiWindowApp::folder_chosen)
/// or [`MultiWindowApp::share_chosen`](crate::MultiWindowApp::share_chosen).
#[derive(Debug)]
pub(crate) enum DialogAnswer {
    Folder(FolderAnswer),
    Share(ShareAnswer),
}

/// The future a [`FilePicker`] gives: the path the user chose, or `None` if they cancelled.
pub(crate) type Picked = Pin<Box<dyn Future<Output = Option<PathBuf>> + Send>>;

/// Shows a file or folder dialog. The native one can't run in CI, so the tests show a fake.
pub(crate) trait FilePicker {
    /// Shows `request` over `parent`, and returns a future of the answer, which another thread
    /// waits for. On macOS this has to run on the main thread, and `parent` must stay alive until
    /// the returned future finishes because Wayland and Windows read its raw handle lazily.
    fn show(&self, request: &DialogRequest, parent: Option<&Window>) -> Picked;
}

/// The system's file and folder dialogs, through rfd.
pub(crate) struct NativePicker;

impl FilePicker for NativePicker {
    fn show(&self, request: &DialogRequest, parent: Option<&Window>) -> Picked {
        let native = NativeDialog::for_request(request);
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(native.title)
            .set_can_create_directories(native.can_create_directories);
        if let Some(start) = native.start {
            dialog = dialog.set_directory(start);
        }
        if let Some(parent) = parent {
            dialog = dialog.set_parent(parent);
        }
        if native.share_files_only {
            dialog = dialog.add_filter("AChart share file", &[SHARE_EXTENSION]);
        }
        // On macOS, `pick_folder` and the others build the `NSOpenPanel` or `NSSavePanel` and
        // start the sheet on this thread (the main thread); its completion block extracts the
        // path on the main thread too, so the worker thread only awaits a `PathBuf`. On Windows
        // and Linux (XDG portal without GTK), they hand off to a background dialog thread when
        // polled.
        match native.action {
            NativeAction::PickFolder => picked(dialog.pick_folder()),
            NativeAction::PickFile => picked(dialog.pick_file()),
            NativeAction::SaveFile(name) => picked(dialog.set_file_name(name).save_file()),
        }
    }
}

/// How [`NativePicker`] sets up rfd's dialog for a request. It is separate so tests can check
/// it: the native dialog itself can't run in CI.
#[derive(Debug, PartialEq, Eq)]
struct NativeDialog {
    title: String,
    /// The folder the dialog starts in, from [`start_directory`].
    start: Option<PathBuf>,
    can_create_directories: bool,
    /// Whether the dialog lists only `.achart` files.
    share_files_only: bool,
    action: NativeAction,
}

/// Which of rfd's dialogs [`NativePicker`] shows.
#[derive(Debug, PartialEq, Eq)]
enum NativeAction {
    PickFolder,
    PickFile,
    /// A save dialog suggesting this file name.
    SaveFile(String),
}

impl NativeDialog {
    fn for_request(request: &DialogRequest) -> Self {
        let (can_create_directories, share_files_only, action) = match request {
            DialogRequest::Folder(folder) => (
                folder.purpose == FolderPurpose::SaveInto,
                false,
                NativeAction::PickFolder,
            ),
            DialogRequest::Share(share) => match &share.purpose {
                SharePurpose::OpenFile => (false, true, NativeAction::PickFile),
                SharePurpose::OpenSetup => (false, false, NativeAction::PickFolder),
                SharePurpose::SaveFile { name } => (
                    true,
                    true,
                    NativeAction::SaveFile(suggested_file_name(name)),
                ),
            },
        };
        Self {
            title: request.title().to_owned(),
            start: request.start().and_then(start_directory),
            can_create_directories,
            share_files_only,
            action,
        }
    }
}

/// The path an rfd dialog's `handle` gives, as a [`Picked`].
fn picked(handle: impl Future<Output = Option<FileHandle>> + Send + 'static) -> Picked {
    Box::pin(async move { handle.await.map(|handle| handle.path().to_path_buf()) })
}

/// Resolves `start` to an absolute existing directory for `rfd`, or `None` to fall back to the
/// system default. Relative or missing paths make zenity, Windows' folder dialog and the XDG
/// desktop portal fail or cancel.
fn start_directory(start: &Path) -> Option<PathBuf> {
    let absolute = std::path::absolute(start).ok()?;
    absolute.is_dir().then_some(absolute)
}

/// The folder or share dialog the app asked for, from the request until the app has its
/// answer.
#[derive(Debug)]
pub(crate) struct FileDialogs {
    /// The id the next request gets.
    next: u64,
    /// The dialog asked for or showing, with its request, until its answer is taken. At most
    /// one at a time: two dialogs for the one workspace, such as an open and a save, would
    /// race.
    open: Option<(DialogId, DialogRequest)>,
    /// The request the event loop hasn't shown yet.
    queued: Option<QueuedDialog>,
    /// Where the worker thread sends the answer, and where the loop takes it from.
    sender: Sender<(DialogId, DialogAnswer)>,
    answers: Receiver<(DialogId, DialogAnswer)>,
    /// What the worker thread rings once it has sent the answer.
    wake: Wake,
}

impl Default for FileDialogs {
    fn default() -> Self {
        let (sender, answers) = mpsc::channel();
        Self {
            next: 0,
            open: None,
            queued: None,
            sender,
            answers,
            wake: Wake::default(),
        }
    }
}

impl FileDialogs {
    /// What rings when an answer arrives. The event loop sets it to wake itself.
    pub(crate) fn wake(&self) -> &Wake {
        &self.wake
    }

    pub(crate) fn ask(
        &mut self,
        parent: Option<WindowKey>,
        request: DialogRequest,
    ) -> Result<DialogId, DialogBusy> {
        if let Some((open, _)) = self.open {
            return Err(DialogBusy { open });
        }
        let id = DialogId(self.next);
        self.next += 1;
        self.open = Some((id, request.clone()));
        self.queued = Some(QueuedDialog {
            id,
            parent,
            request,
        });
        Ok(id)
    }

    /// Takes the request to show, if the app asked for one since the last take.
    pub(crate) fn take_queued(&mut self) -> Option<QueuedDialog> {
        self.queued.take()
    }

    /// Takes the request to show if it is of `kind`.
    pub(crate) fn take_queued_if(&mut self, kind: DialogKind) -> Option<QueuedDialog> {
        self.queued.take_if(|queued| queued.request.kind() == kind)
    }

    /// Answers the open dialog `id`, if it is of `kind`, synchronously without a native dialog
    /// or worker thread.
    pub(crate) fn answer(
        &mut self,
        id: DialogId,
        kind: DialogKind,
        path: Option<PathBuf>,
    ) -> Option<DialogAnswer> {
        let (_, request) = self
            .open
            .take_if(|(open, request)| *open == id && request.kind() == kind)?;
        self.queued = None;
        Some(answer_for(&request, path))
    }

    /// Shows `dialog` with `picker` over `parent`, and waits for the answer on a worker thread,
    /// which checks the path, sends the answer and rings. The event loop never blocks on the
    /// dialog, and there is no async runtime: the thread polls the one future itself.
    pub(crate) fn show(
        &self,
        dialog: QueuedDialog,
        picker: &dyn FilePicker,
        parent: Option<&Window>,
    ) {
        let QueuedDialog { id, request, .. } = dialog;
        let future = picker.show(&request, parent);
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let kind = request.kind();
        let started = thread::Builder::new()
            .name("achart-file-dialog".into())
            .spawn(move || {
                let answer = answer_for(&request, block_on(future));
                // The receiver lives as long as the host; once it's gone no one wants the answer.
                let _host_gone = sender.send((id, answer));
                wake.ring();
            });
        if let Err(error) = started {
            let failed = match kind {
                DialogKind::Folder => DialogAnswer::Folder(FolderAnswer::Failed(error)),
                DialogKind::Share => DialogAnswer::Share(ShareAnswer::Failed(error)),
            };
            let _host_gone = self.sender.send((id, failed));
            self.wake.ring();
        }
    }

    /// Takes the answer for the open dialog if it has arrived, after which the app may ask for
    /// another dialog. Any answer whose dialog was already answered with
    /// [`Host::answer_folder_dialog`] or [`Host::answer_share_dialog`] is discarded.
    pub(crate) fn take_answer(&mut self) -> Option<(DialogId, DialogAnswer)> {
        self.wake.clear();
        let mut matched = None;
        for (id, answer) in self.answers.try_iter() {
            if self.open.as_ref().is_some_and(|(open, _)| *open == id) {
                self.open = None;
                matched = Some((id, answer));
            }
        }
        matched
    }
}

/// Checks `path` against what `request` asked for, or answers cancelled for `None`.
fn answer_for(request: &DialogRequest, path: Option<PathBuf>) -> DialogAnswer {
    match request {
        DialogRequest::Folder(request) => DialogAnswer::Folder(match path {
            Some(folder) => check_folder(request.purpose, folder),
            None => FolderAnswer::Cancelled,
        }),
        DialogRequest::Share(request) => DialogAnswer::Share(match path {
            Some(path) => check_share(&request.purpose, path),
            None => ShareAnswer::Cancelled,
        }),
    }
}

/// What `folder`, which the user chose in a dialog for `purpose`, holds.
pub(crate) fn check_folder(purpose: FolderPurpose, folder: PathBuf) -> FolderAnswer {
    match purpose {
        FolderPurpose::Open => check_open(folder),
        FolderPurpose::SaveInto => check_save_into(folder),
    }
}

fn check_open(folder: PathBuf) -> FolderAnswer {
    let path = folder.join(WORKSPACE_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return match fs::read_dir(&folder) {
                Ok(_) => FolderAnswer::NoWorkspace(folder),
                Err(error) => FolderAnswer::Unreadable {
                    path: folder,
                    error,
                },
            };
        }
        Err(error) => return FolderAnswer::Unreadable { path, error },
    };
    match Workspace::from_json(&text) {
        Ok(_) => FolderAnswer::Chosen(folder),
        Err(error) => match newer_version(&error) {
            Some(version) => FolderAnswer::Newer { folder, version },
            None => FolderAnswer::Damaged { folder, error },
        },
    }
}

fn check_save_into(folder: PathBuf) -> FolderAnswer {
    let path = folder.join(WORKSPACE_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => {
            if let Err(error) = Workspace::from_json(&text)
                && let Some(version) = newer_version(&error)
            {
                return FolderAnswer::Newer { folder, version };
            }
            return FolderAnswer::HoldsWorkspace(folder);
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) => {}
        Err(error) => return FolderAnswer::Unreadable { path, error },
    }
    match holds_files(&folder) {
        Ok(true) => FolderAnswer::NotEmpty(folder),
        Ok(false) => FolderAnswer::Chosen(folder),
        Err(error) => FolderAnswer::Unreadable {
            path: folder,
            error,
        },
    }
}

/// Files that don't make a folder one with the user's files: those the system's file manager
/// adds, and the lock file that a save or an open leaves.
const IGNORED_FILES: [&str; 4] = [".DS_Store", "desktop.ini", "Thumbs.db", LOCK_FILE];

/// Whether `folder` holds anything other than [`IGNORED_FILES`].
fn holds_files(folder: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name();
        if !IGNORED_FILES.iter().any(|ignored| name == *ignored) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Polls `future` on this thread until it is ready, parking the thread between polls.
fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            // A wake before the park makes the park return at once, so none is lost.
            Poll::Pending => thread::park(),
        }
    }
}

/// Wakes [`block_on`]'s thread.
struct Unpark(thread::Thread);

impl std::task::Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

#[cfg(test)]
mod tests;
