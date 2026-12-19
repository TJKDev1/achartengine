use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use std::{fs, future};

use achart_workspace::{FORMAT_VERSION, ReadError};
use winit::window::Window;

use super::{
    DialogAnswer, DialogBusy, DialogId, DialogKind, DialogRequest, FileDialogs, FilePicker,
    FolderAnswer, FolderDialog, FolderPurpose, FolderRequest, NativeAction, NativeDialog, Picked,
    block_on, check_folder, newer_version, start_directory,
};
use crate::share_dialog::{SharePurpose, ShareRequest};
use crate::tests::empty_folder;
use crate::windows::WindowKey;
use crate::{Host, WORKSPACE_FILE};

/// How long a test waits for the worker thread before it fails.
const PATIENCE: Duration = Duration::from_secs(2);

fn folder_request(purpose: FolderPurpose) -> FolderRequest {
    FolderRequest {
        purpose,
        title: "Open workspace".into(),
        start: None,
    }
}

fn request(purpose: FolderPurpose) -> DialogRequest {
    DialogRequest::Folder(folder_request(purpose))
}

/// The folder answer in `answer`, which a test of folder dialogs expects.
fn folder(answer: Option<(DialogId, DialogAnswer)>) -> Option<(DialogId, FolderAnswer)> {
    match answer? {
        (id, DialogAnswer::Folder(answer)) => Some((id, answer)),
        (_, DialogAnswer::Share(answer)) => panic!("a folder answer, got {answer:?}"),
    }
}

/// A picker that answers each dialog with `folder` at once, and records what it was asked.
struct Answers {
    folder: Option<PathBuf>,
    asked: Mutex<Vec<DialogRequest>>,
}

impl FilePicker for Answers {
    fn show(&self, request: &DialogRequest, _parent: Option<&Window>) -> Picked {
        self.asked.lock().unwrap().push(request.clone());
        Box::pin(future::ready(self.folder.clone()))
    }
}

/// Whether the test has given the [`Later`] picker an answer yet.
#[derive(Default)]
enum Choice {
    #[default]
    Waiting,
    Given(Option<PathBuf>),
}

/// The answer the user gives later, which a [`Later`] future waits for.
#[derive(Default)]
struct Pending {
    choice: Choice,
    waker: Option<Waker>,
}

impl Pending {
    /// Gives the pending dialog `folder` (`None` for cancelled) and wakes its worker thread.
    fn finish(pending: &Arc<Mutex<Self>>, folder: Option<PathBuf>) {
        let mut guard = pending.lock().unwrap();
        guard.choice = Choice::Given(folder);
        if let Some(waker) = guard.waker.take() {
            waker.wake();
        }
    }
}

/// A picker whose dialog stays open until the test answers through the `Pending` it shares.
struct Later(Arc<Mutex<Pending>>);

impl FilePicker for Later {
    fn show(&self, _request: &DialogRequest, _parent: Option<&Window>) -> Picked {
        let pending = Arc::clone(&self.0);
        Box::pin(future::poll_fn(move |context: &mut Context<'_>| {
            let mut guard = pending.lock().unwrap();
            if let Choice::Given(folder) = std::mem::take(&mut guard.choice) {
                Poll::Ready(folder)
            } else {
                guard.waker = Some(context.waker().clone());
                Poll::Pending
            }
        }))
    }
}

/// Dialogs whose wake sends on the returned channel, so a test waits for the answer.
fn dialogs() -> (FileDialogs, Receiver<()>) {
    let dialogs = FileDialogs::default();
    let (rang, rings) = mpsc::channel();
    dialogs.wake().set(move || {
        let _test_over = rang.send(());
    });
    (dialogs, rings)
}

/// Shows the queued request with `picker`, waits for the ring, and takes the answer.
fn show_and_wait(
    dialogs: &mut FileDialogs,
    rings: &Receiver<()>,
    picker: &dyn FilePicker,
) -> Option<(DialogId, FolderAnswer)> {
    let dialog = dialogs.take_queued().expect("a request is queued");
    dialogs.show(dialog, picker, None);
    rings.recv_timeout(PATIENCE).expect("the answer rang");
    folder(dialogs.take_answer())
}

fn empty_host(test: &str) -> (Host, PathBuf) {
    let folder = empty_folder(test);
    let storage = crate::FileStorage::new(folder.join("plugins"), 1024);
    let catalogs = crate::FileStorage::new(folder.join("catalogs"), 1024);
    let host = Host::new(1, storage, catalogs).unwrap();
    (host, folder)
}

#[test]
fn one_dialog_shows_at_a_time_until_its_answer_is_taken() {
    let (mut dialogs, rings) = dialogs();
    let first = dialogs
        .ask(Some(WindowKey(3)), request(FolderPurpose::Open))
        .unwrap();
    assert_eq!(
        dialogs.ask(None, request(FolderPurpose::SaveInto)),
        Err(DialogBusy { open: first }),
        "a second request while the first is queued"
    );
    let queued = dialogs.take_queued().expect("the first request is queued");
    assert_eq!(queued.parent, Some(WindowKey(3)), "the parent window");
    assert!(dialogs.take_queued().is_none(), "a request shows once");

    let pending = Arc::new(Mutex::new(Pending::default()));
    dialogs.show(queued, &Later(Arc::clone(&pending)), None);
    assert!(
        dialogs.take_answer().is_none(),
        "no answer while the dialog is open"
    );
    assert_eq!(
        dialogs.ask(None, request(FolderPurpose::SaveInto)),
        Err(DialogBusy { open: first }),
        "a second request while the first shows"
    );

    Pending::finish(&pending, None);
    rings.recv_timeout(PATIENCE).expect("the answer rang");
    let answer = folder(dialogs.take_answer());
    assert!(
        matches!(answer, Some((id, FolderAnswer::Cancelled)) if id == first),
        "the cancelled answer, got {answer:?}"
    );
    let second = dialogs
        .ask(None, request(FolderPurpose::SaveInto))
        .expect("another request once the answer is taken");
    assert!(second > first, "each request gets the next id");
}

#[test]
fn the_picker_gets_the_request_and_the_folder_is_checked() {
    let folder = empty_folder("dialog-checked");
    fs::create_dir_all(&folder).unwrap();
    let (mut dialogs, rings) = dialogs();
    let asked = DialogRequest::Folder(FolderRequest {
        purpose: FolderPurpose::SaveInto,
        title: "Save workspace as".into(),
        start: Some(folder.clone()),
    });
    let id = dialogs.ask(Some(WindowKey(9)), asked.clone()).unwrap();
    let picker = Answers {
        folder: Some(folder.clone()),
        asked: Mutex::new(Vec::new()),
    };
    // Even if the parent window closed before showing (passed `None`), the dialog still runs.
    let answer = show_and_wait(&mut dialogs, &rings, &picker);
    assert_eq!(
        *picker.asked.lock().unwrap(),
        [asked],
        "what the picker showed"
    );
    assert!(
        matches!(&answer, Some((got, FolderAnswer::Chosen(chosen))) if *got == id && *chosen == folder),
        "an empty folder to save into, got {answer:?}"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_ring_after_the_answers_were_taken_wakes_the_loop_again() {
    let (mut dialogs, rings) = dialogs();
    let picker = Answers {
        folder: None,
        asked: Mutex::new(Vec::new()),
    };
    for round in 0..2 {
        dialogs.ask(None, request(FolderPurpose::Open)).unwrap();
        let answer = show_and_wait(&mut dialogs, &rings, &picker);
        assert!(answer.is_some(), "round {round}: one answer");
    }
}

#[test]
fn stale_worker_answers_are_discarded_after_synchronous_answer() {
    let (mut dialogs, rings) = dialogs();

    let first = dialogs.ask(None, request(FolderPurpose::Open)).unwrap();
    let queued = dialogs.take_queued().expect("first queued");
    let pending_first = Arc::new(Mutex::new(Pending::default()));
    dialogs.show(queued, &Later(Arc::clone(&pending_first)), None);
    let answered = dialogs.answer(first, DialogKind::Folder, None);
    assert!(
        matches!(
            answered,
            Some(DialogAnswer::Folder(FolderAnswer::Cancelled))
        ),
        "synchronous answer closes first dialog, got {answered:?}"
    );
    Pending::finish(&pending_first, None);
    rings.recv_timeout(PATIENCE).expect("stale worker rang");
    assert!(
        dialogs.take_answer().is_none(),
        "stale answer is discarded when no dialog is open"
    );

    let second = dialogs.ask(None, request(FolderPurpose::Open)).unwrap();
    let queued_second = dialogs.take_queued().expect("second queued");
    let pending_second = Arc::new(Mutex::new(Pending::default()));
    dialogs.show(queued_second, &Later(Arc::clone(&pending_second)), None);
    dialogs
        .answer(second, DialogKind::Folder, None)
        .expect("answered second");

    let third = dialogs.ask(None, request(FolderPurpose::SaveInto)).unwrap();
    let queued_third = dialogs.take_queued().expect("third queued");
    let pending_third = Arc::new(Mutex::new(Pending::default()));
    dialogs.show(queued_third, &Later(Arc::clone(&pending_third)), None);

    Pending::finish(&pending_second, None);
    rings
        .recv_timeout(PATIENCE)
        .expect("second stale worker rang");
    assert!(
        dialogs.take_answer().is_none(),
        "stale answer is discarded while a newer dialog is open"
    );
    assert_eq!(
        dialogs.ask(None, request(FolderPurpose::Open)),
        Err(DialogBusy { open: third }),
        "newer dialog remains open after a stale worker finishes"
    );

    let empty = empty_folder("stale-third");
    fs::create_dir_all(&empty).unwrap();
    Pending::finish(&pending_third, Some(empty.clone()));
    rings.recv_timeout(PATIENCE).expect("third worker rang");
    let got = folder(dialogs.take_answer());
    assert!(
        matches!(&got, Some((id, FolderAnswer::Chosen(folder))) if *id == third && *folder == empty),
        "newer dialog delivers its own answer, got {got:?}"
    );
    fs::remove_dir_all(&empty).unwrap();
}

#[test]
fn take_answer_returns_the_open_dialog_when_a_stale_answer_is_in_the_same_batch() {
    for (case, stale_first) in [("stale before open", true), ("open before stale", false)] {
        let (mut dialogs, _rings) = dialogs();
        let first = dialogs.ask(None, request(FolderPurpose::Open)).unwrap();
        dialogs
            .answer(first, DialogKind::Folder, None)
            .expect("answered first");
        let second = dialogs.ask(None, request(FolderPurpose::SaveInto)).unwrap();
        let _queued = dialogs.take_queued().expect("second queued");

        if stale_first {
            dialogs
                .sender
                .send((first, DialogAnswer::Folder(FolderAnswer::Cancelled)))
                .unwrap();
            dialogs
                .sender
                .send((second, DialogAnswer::Folder(FolderAnswer::Cancelled)))
                .unwrap();
        } else {
            dialogs
                .sender
                .send((second, DialogAnswer::Folder(FolderAnswer::Cancelled)))
                .unwrap();
            dialogs
                .sender
                .send((first, DialogAnswer::Folder(FolderAnswer::Cancelled)))
                .unwrap();
        }

        let got = folder(dialogs.take_answer());
        assert!(
            matches!(got, Some((id, FolderAnswer::Cancelled)) if id == second),
            "{case}: open dialog answer is returned, got {got:?}"
        );
        assert!(
            dialogs.take_answer().is_none(),
            "{case}: channel is drained"
        );
    }
}

#[test]
fn dropping_dialogs_while_one_is_open_lets_its_worker_finish_cleanly() {
    let (mut dialogs, rings) = dialogs();
    dialogs.ask(None, request(FolderPurpose::Open)).unwrap();
    let queued = dialogs.take_queued().expect("queued");
    let pending = Arc::new(Mutex::new(Pending::default()));
    dialogs.show(queued, &Later(Arc::clone(&pending)), None);
    drop(dialogs);

    Pending::finish(&pending, None);
    rings
        .recv_timeout(PATIENCE)
        .expect("worker finished and rang even after dialogs dropped");
}

#[test]
fn the_host_queues_takes_and_answers_dialogs_without_an_event_loop() {
    let (mut host, root) = empty_host("dialog-host");
    let workspace = saved_workspace("dialog-host-ws");
    assert!(
        host.take_folder_dialog().is_none(),
        "nothing queued at start"
    );

    let asked = FolderRequest {
        purpose: FolderPurpose::Open,
        title: "Open workspace".into(),
        start: Some(workspace.clone()),
    };
    let first = host
        .choose_folder(Some(WindowKey(1)), asked.clone())
        .unwrap();
    assert_eq!(
        host.choose_folder(None, folder_request(FolderPurpose::SaveInto)),
        Err(DialogBusy { open: first }),
        "refuses a second dialog while the first is open"
    );
    assert_eq!(
        host.take_folder_dialog(),
        Some(FolderDialog {
            id: first,
            parent: Some(WindowKey(1)),
            request: asked,
        }),
        "the queued dialog"
    );
    assert!(
        host.take_folder_dialog().is_none(),
        "taken once, while still open"
    );
    assert!(
        host.answer_folder_dialog(DialogId(first.0 + 1), None)
            .is_none(),
        "answering another id does nothing"
    );
    assert_eq!(
        host.choose_folder(None, folder_request(FolderPurpose::SaveInto)),
        Err(DialogBusy { open: first }),
        "still open after a wrong id"
    );

    let answer = host
        .answer_folder_dialog(first, Some(workspace.clone()))
        .expect("answering the open dialog");
    assert!(
        matches!(&answer, FolderAnswer::Chosen(got) if *got == workspace),
        "checked against Open, got {answer:?}"
    );
    assert!(
        host.answer_folder_dialog(first, None).is_none(),
        "already answered"
    );

    let _cleanup = fs::remove_dir_all(&workspace);
    let _cleanup = fs::remove_dir_all(&root);
}

#[test]
fn answering_a_dialog_without_taking_it_first_clears_the_queue() {
    let (mut host, root) = empty_host("dialog-host-clear");
    let first = host
        .choose_folder(None, folder_request(FolderPurpose::SaveInto))
        .unwrap();
    let cancelled = host
        .answer_folder_dialog(first, None)
        .expect("cancelled answer");
    assert!(
        matches!(cancelled, FolderAnswer::Cancelled),
        "None is Cancelled, got {cancelled:?}"
    );
    assert!(
        host.take_folder_dialog().is_none(),
        "answering cleared the untaken queue entry"
    );
    let second = host
        .choose_folder(None, folder_request(FolderPurpose::Open))
        .expect("open again once answered");
    assert!(second > first, "next dialog id");
    let _cleanup = fs::remove_dir_all(&root);
}

#[test]
fn busy_says_which_dialog_is_open() {
    assert_eq!(
        DialogBusy { open: DialogId(4) }.to_string(),
        "file dialog 4 is open already",
        "busy display text"
    );
}

/// The `workspace.json` text of format version `version`, which reads as far as its version.
fn workspace_of_version(version: u64) -> String {
    format!("{{\"version\": {version}}}")
}

/// A folder named after `test` holding `files`, each a name and its text.
fn folder_with(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = empty_folder(test);
    fs::create_dir_all(&folder).unwrap();
    for (name, text) in files {
        fs::write(folder.join(name), text).unwrap();
    }
    folder
}

/// A saved workspace of an empty graph, as this engine writes it.
fn saved_workspace(test: &str) -> PathBuf {
    let folder = empty_folder(test);
    let storage = crate::FileStorage::new(folder.join("plugins"), 1024);
    let catalogs = crate::FileStorage::new(empty_folder(&format!("{test}-catalogs")), 1024);
    let mut host = Host::new(1, storage, catalogs).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    folder
}

#[test]
fn newer_version_accepts_only_versions_above_the_current_format() {
    let cases = [
        ("zero", ReadError::UnknownVersion { version: 0 }, None),
        (
            "current format",
            ReadError::UnknownVersion {
                version: FORMAT_VERSION,
            },
            None,
        ),
        (
            "newer format",
            ReadError::UnknownVersion {
                version: FORMAT_VERSION + 1,
            },
            Some(FORMAT_VERSION + 1),
        ),
        (
            "other read error",
            ReadError::Field {
                path: "version".into(),
                expected: "an unsigned integer",
            },
            None,
        ),
    ];
    for (case, error, expected) in cases {
        assert_eq!(newer_version(&error), expected, "{case}");
    }
}

#[test]
fn open_wants_a_workspace_this_engine_reads() {
    let readable = saved_workspace("open-readable");
    let newer = workspace_of_version(FORMAT_VERSION + 1);
    let zero = workspace_of_version(0);
    let cases: [(&str, Vec<(&str, &str)>); 4] = [
        ("open-empty", vec![]),
        ("open-newer", vec![(WORKSPACE_FILE, &newer)]),
        ("open-zero", vec![(WORKSPACE_FILE, &zero)]),
        ("open-damaged", vec![(WORKSPACE_FILE, "not json")]),
    ];
    let answer = check_folder(FolderPurpose::Open, readable.clone());
    assert!(
        matches!(&answer, FolderAnswer::Chosen(folder) if *folder == readable),
        "a saved workspace, got {answer:?}"
    );
    for (test, files) in cases {
        let folder = folder_with(test, &files);
        let answer = check_folder(FolderPurpose::Open, folder.clone());
        let fits = match test {
            "open-empty" => matches!(&answer, FolderAnswer::NoWorkspace(got) if *got == folder),
            "open-newer" => matches!(
                &answer,
                FolderAnswer::Newer { folder: got, version } if *got == folder && *version == FORMAT_VERSION + 1
            ),
            _ => matches!(&answer, FolderAnswer::Damaged { folder: got, .. } if *got == folder),
        };
        assert!(fits, "{test}: got {answer:?}");
        fs::remove_dir_all(&folder).unwrap();
    }
    fs::remove_dir_all(&readable).unwrap();
}

#[test]
fn save_into_takes_an_empty_folder_and_asks_about_the_rest() {
    let newer = workspace_of_version(FORMAT_VERSION + 1);
    let current = workspace_of_version(FORMAT_VERSION);
    let zero = workspace_of_version(0);
    let cases: [(&str, Vec<(&str, &str)>); 8] = [
        ("save-empty", vec![]),
        (
            "save-system-files",
            vec![(".DS_Store", ""), ("Thumbs.db", ""), ("desktop.ini", "")],
        ),
        (
            "save-system-and-user-file",
            vec![(".DS_Store", ""), ("notes.txt", "mine")],
        ),
        ("save-files", vec![("notes.txt", "mine")]),
        ("save-workspace", vec![(WORKSPACE_FILE, &current)]),
        ("save-zero", vec![(WORKSPACE_FILE, &zero)]),
        ("save-damaged", vec![(WORKSPACE_FILE, "not json")]),
        ("save-newer", vec![(WORKSPACE_FILE, &newer)]),
    ];
    for (test, files) in cases {
        let folder = folder_with(test, &files);
        let answer = check_folder(FolderPurpose::SaveInto, folder.clone());
        let fits = match test {
            "save-empty" | "save-system-files" => {
                matches!(&answer, FolderAnswer::Chosen(got) if *got == folder)
            }
            "save-files" | "save-system-and-user-file" => {
                matches!(&answer, FolderAnswer::NotEmpty(got) if *got == folder)
            }
            "save-workspace" | "save-zero" | "save-damaged" => {
                matches!(&answer, FolderAnswer::HoldsWorkspace(got) if *got == folder)
            }
            _ => matches!(
                &answer,
                FolderAnswer::Newer { folder: got, version } if *got == folder && *version == FORMAT_VERSION + 1
            ),
        };
        assert!(fits, "{test}: got {answer:?}");
        fs::remove_dir_all(&folder).unwrap();
    }
}

#[test]
fn save_into_flags_a_subfolder_as_not_empty() {
    let folder = empty_folder("save-subfolder");
    fs::create_dir_all(folder.join("nested")).unwrap();
    let answer = check_folder(FolderPurpose::SaveInto, folder.clone());
    assert!(
        matches!(&answer, FolderAnswer::NotEmpty(got) if *got == folder),
        "a subfolder makes it not empty, got {answer:?}"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn start_directory_resolves_only_existing_directories() {
    let dir = empty_folder("start-dir");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("notes.txt");
    fs::write(&file, "not a directory").unwrap();
    let missing = dir.join("missing");

    assert_eq!(
        start_directory(&dir),
        Some(std::path::absolute(&dir).unwrap()),
        "existing directory resolves to an absolute path"
    );

    let relative = Path::new(".");
    assert!(!relative.is_absolute(), "test path is relative");
    let resolved = start_directory(relative).expect("existing relative directory resolves");
    assert!(resolved.is_absolute(), "resolved path is absolute");
    assert_eq!(
        resolved,
        std::path::absolute(relative).unwrap(),
        "relative directory resolves against the working directory"
    );

    assert_eq!(
        start_directory(&missing),
        None,
        "missing path falls back to system default"
    );
    assert_eq!(
        start_directory(&file),
        None,
        "regular file falls back to system default"
    );

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_that_doesnt_list_is_unreadable() {
    for (test, purpose) in [
        ("open-missing", FolderPurpose::Open),
        ("save-missing", FolderPurpose::SaveInto),
    ] {
        let folder = empty_folder(test);
        let answer = check_folder(purpose, folder.clone());
        assert!(
            matches!(&answer, FolderAnswer::Unreadable { path, .. } if *path == folder),
            "{test}: got {answer:?}"
        );
    }
}

#[test]
fn a_regular_file_is_unreadable() {
    for (test, purpose) in [
        ("open-regular-file", FolderPurpose::Open),
        ("save-regular-file", FolderPurpose::SaveInto),
    ] {
        let dir = empty_folder(test);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("not-a-folder");
        fs::write(&file, "plain file").unwrap();
        let answer = check_folder(purpose, file.clone());
        assert!(
            matches!(&answer, FolderAnswer::Unreadable { path, .. } if *path == file),
            "{test}: got {answer:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn a_workspace_json_that_isnt_a_file_is_unreadable() {
    for (test, purpose) in [
        ("open-folder-file", FolderPurpose::Open),
        ("save-folder-file", FolderPurpose::SaveInto),
    ] {
        let folder = empty_folder(test);
        fs::create_dir_all(folder.join(WORKSPACE_FILE)).unwrap();
        let answer = check_folder(purpose, folder.clone());
        assert!(
            matches!(&answer, FolderAnswer::Unreadable { path, .. } if *path == folder.join(WORKSPACE_FILE)),
            "{test}: got {answer:?}"
        );
        fs::remove_dir_all(&folder).unwrap();
    }
}

#[test]
fn block_on_waits_for_a_wake_from_another_thread() {
    assert_eq!(
        block_on(future::ready(Some(PathBuf::from("/now")))),
        Some(PathBuf::from("/now")),
        "an already ready future returns at once"
    );
    let pending = Arc::new(Mutex::new(Pending::default()));
    let future = Later(Arc::clone(&pending)).show(&request(FolderPurpose::Open), None);
    let (done, finished) = mpsc::channel();
    let runner = std::thread::spawn(move || {
        let _test_over = done.send(block_on(future));
    });
    let answerer = std::thread::spawn(move || {
        loop {
            let mut guard = pending.lock().unwrap();
            if let Some(waker) = guard.waker.take() {
                guard.choice = Choice::Given(Some(PathBuf::from("/chosen")));
                waker.wake();
                return;
            }
            drop(guard);
            std::thread::yield_now();
        }
    });
    let chosen = finished
        .recv_timeout(PATIENCE)
        .expect("block_on woke and finished");
    assert_eq!(
        chosen,
        Some(PathBuf::from("/chosen")),
        "the future woken from another thread"
    );
    answerer.join().unwrap();
    runner.join().unwrap();
}

/// A request for `purpose` titled `title` that starts in `start`.
fn titled(purpose: FolderPurpose, title: &str, start: &Path) -> DialogRequest {
    DialogRequest::Folder(FolderRequest {
        purpose,
        title: title.into(),
        start: Some(start.to_path_buf()),
    })
}

/// A share request for `purpose` titled `title` that starts in `start`.
fn share_titled(purpose: SharePurpose, title: &str, start: &Path) -> DialogRequest {
    DialogRequest::Share(ShareRequest {
        purpose,
        title: title.into(),
        start: Some(start.to_path_buf()),
    })
}

#[test]
fn the_native_dialog_fits_each_request() {
    let start = empty_folder("native-dialog-start");
    fs::create_dir_all(&start).unwrap();
    let native = |title: &str, create, share_only, action| NativeDialog {
        title: title.into(),
        start: start_directory(&start),
        can_create_directories: create,
        share_files_only: share_only,
        action,
    };
    let save_as = SharePurpose::SaveFile {
        name: "Swing".into(),
    };
    let cases = [
        (
            titled(FolderPurpose::Open, "Open workspace", &start),
            native("Open workspace", false, false, NativeAction::PickFolder),
        ),
        (
            titled(FolderPurpose::SaveInto, "Save workspace", &start),
            native("Save workspace", true, false, NativeAction::PickFolder),
        ),
        (
            share_titled(SharePurpose::OpenFile, "Import file", &start),
            native("Import file", false, true, NativeAction::PickFile),
        ),
        (
            share_titled(SharePurpose::OpenSetup, "Import setup", &start),
            native("Import setup", false, false, NativeAction::PickFolder),
        ),
        (
            share_titled(save_as, "Export", &start),
            native(
                "Export",
                true,
                true,
                NativeAction::SaveFile("Swing.achart".into()),
            ),
        ),
    ];
    assert!(
        start_directory(&start).is_some(),
        "each dialog starts in `start`"
    );
    for (request, expected) in cases {
        assert_eq!(
            NativeDialog::for_request(&request),
            expected,
            "{}",
            expected.title
        );
    }
    fs::remove_dir_all(&start).unwrap();
}
