use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use achart_workspace::share::ShareKind;
use winit::window::Window;

use super::{SharePurpose, ShareRequest, check_save, check_share, suggested_file_name};
use crate::folder_dialog::{
    DialogAnswer, DialogBusy, DialogRequest, FileDialogs, FilePicker, FolderAnswer, FolderPurpose,
    FolderRequest, Picked,
};
use crate::share::{SETUP_MANIFEST, SetupError, ShareFileError};
use crate::tests::empty_folder;
use crate::windows::WindowKey;
use crate::{Host, ShareAnswer, ShareDialog};

fn share_request(purpose: SharePurpose) -> ShareRequest {
    ShareRequest {
        purpose,
        title: "Import".into(),
        start: None,
    }
}

fn folder_request() -> FolderRequest {
    FolderRequest {
        purpose: FolderPurpose::Open,
        title: "Open workspace".into(),
        start: None,
    }
}

fn save_as(name: &str) -> SharePurpose {
    SharePurpose::SaveFile { name: name.into() }
}

/// A folder named after `test` holding `files`, each a relative path and its text.
fn folder_with(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = empty_folder(test);
    fs::create_dir_all(&folder).unwrap();
    for (name, text) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    folder
}

const OVERLAY: &str = "about.kind = \"overlay\"\ncolor.up = \"#ff0000\"\n";

fn empty_host(test: &str) -> (Host, PathBuf) {
    let folder = empty_folder(test);
    let storage = crate::FileStorage::new(folder.join("plugins"), 1024);
    let catalogs = crate::FileStorage::new(folder.join("catalogs"), 1024);
    let host = Host::new(1, storage, catalogs).unwrap();
    (host, folder)
}

#[test]
fn open_file_reads_the_share_file() {
    let folder = folder_with(
        "share-dialog-open-file",
        &[("red.achart", OVERLAY), ("broken.achart", "= = =")],
    );

    let good = folder.join("red.achart");
    let answer = check_share(&SharePurpose::OpenFile, good.clone());
    assert!(
        matches!(&answer, ShareAnswer::File { path, share }
            if *path == good && share.file.kind() == ShareKind::Overlay),
        "a share file reads, got {answer:?}"
    );

    let broken = folder.join("broken.achart");
    let answer = check_share(&SharePurpose::OpenFile, broken.clone());
    assert!(
        matches!(&answer, ShareAnswer::BadFile { path, error: ShareFileError::Parse(_) }
            if *path == broken),
        "a file that isn't a share file, got {answer:?}"
    );

    let missing = folder.join("missing.achart");
    let answer = check_share(&SharePurpose::OpenFile, missing.clone());
    assert!(
        matches!(&answer, ShareAnswer::BadFile { path, error: ShareFileError::Io { .. } }
            if *path == missing),
        "a file that isn't there, got {answer:?}"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn open_setup_reads_the_setup_folder() {
    let manifest = "about.format = 1\nabout.kind = \"setup\"\nabout.name = \"Swing\"\n\
                    overlays = [\"red.toml\"]\n";
    let setup = folder_with(
        "share-dialog-open-setup",
        &[(SETUP_MANIFEST, manifest), ("red.toml", OVERLAY)],
    );
    let answer = check_share(&SharePurpose::OpenSetup, setup.clone());
    assert!(
        matches!(&answer, ShareAnswer::Setup { folder, setup: read }
            if *folder == setup && read.header.about.name.as_deref() == Some("Swing")
                && read.overlays.len() == 1),
        "a setup folder reads, got {answer:?}"
    );

    let empty = folder_with("share-dialog-open-empty", &[]);
    let answer = check_share(&SharePurpose::OpenSetup, empty.clone());
    assert!(
        matches!(&answer, ShareAnswer::BadSetup { folder, error: SetupError::MissingManifest }
            if *folder == empty),
        "a folder without about.toml, got {answer:?}"
    );
    let _cleanup = fs::remove_dir_all(&setup);
    let _cleanup = fs::remove_dir_all(&empty);
}

#[test]
fn save_adds_the_extension_and_asks_about_a_file_the_dialog_didnt_check() {
    let folder = folder_with("share-dialog-save", &[("taken.achart", OVERLAY)]);
    let at = |name: &str| folder.join(name);
    let cases: [(&str, &Path, ShareAnswer); 6] = [
        (
            "only the extension",
            &at(".achart"),
            ShareAnswer::Save(at(".achart")),
        ),
        (
            "named with the extension",
            &at("mine.achart"),
            ShareAnswer::Save(at("mine.achart")),
        ),
        (
            "upper-case extension",
            &at("MINE.ACHART"),
            ShareAnswer::Save(at("MINE.ACHART")),
        ),
        (
            "extension added",
            &at("mine"),
            ShareAnswer::Save(at("mine.achart")),
        ),
        (
            "another extension kept",
            &at("mine.toml"),
            ShareAnswer::Save(at("mine.toml.achart")),
        ),
        (
            "added name is taken",
            &at("taken"),
            ShareAnswer::Exists(at("taken.achart")),
        ),
    ];
    for (case, typed, expected) in cases {
        let answer = check_share(&save_as("ignored"), typed.to_path_buf());
        assert_eq!(format!("{answer:?}"), format!("{expected:?}"), "{case}");
    }
    // A file the dialog already asked about is the user's to replace.
    assert!(
        matches!(check_save(at("taken.achart")), ShareAnswer::Save(path) if path == at("taken.achart")),
        "a typed name that is taken"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn the_suggested_name_gets_the_extension_once() {
    for (name, expected) in [
        ("Swing", "Swing.achart"),
        ("Swing.achart", "Swing.achart"),
        ("Swing.ACHART", "Swing.ACHART"),
        ("Swing achart", "Swing achart.achart"),
        ("Swing.toml", "Swing.toml.achart"),
    ] {
        assert_eq!(suggested_file_name(name), expected, "{name}");
    }
}

#[test]
fn share_and_folder_dialogs_share_one_queue() {
    let (mut host, root) = empty_host("share-dialog-host");
    let asked = share_request(save_as("Swing"));
    let first = host
        .choose_share(Some(WindowKey(2)), asked.clone())
        .unwrap();
    assert_eq!(
        host.choose_folder(None, folder_request()),
        Err(DialogBusy { open: first }),
        "a folder dialog waits for the share dialog"
    );
    assert_eq!(
        host.choose_share(None, share_request(SharePurpose::OpenFile)),
        Err(DialogBusy { open: first }),
        "a second share dialog waits too"
    );
    assert!(
        host.take_folder_dialog().is_none(),
        "the queued dialog isn't a folder dialog"
    );
    assert!(
        host.answer_folder_dialog(first, None).is_none(),
        "a folder answer doesn't answer a share dialog"
    );
    assert_eq!(
        host.take_share_dialog(),
        Some(ShareDialog {
            id: first,
            parent: Some(WindowKey(2)),
            request: asked,
        }),
        "the queued share dialog, still there after the folder calls"
    );
    assert!(host.take_share_dialog().is_none(), "taken once");

    let answer = host.answer_share_dialog(first, None);
    assert!(
        matches!(answer, Some(ShareAnswer::Cancelled)),
        "None is Cancelled, got {answer:?}"
    );
    assert!(
        host.answer_share_dialog(first, None).is_none(),
        "already answered"
    );
    let second = host.choose_folder(None, folder_request()).unwrap();
    assert!(second > first, "the queue's next id");
    let _cleanup = fs::remove_dir_all(&root);
}

#[test]
fn share_calls_leave_a_folder_dialog_alone() {
    let (mut host, root) = empty_host("share-dialog-host-folder");
    let second = host.choose_folder(None, folder_request()).unwrap();
    assert!(
        host.take_share_dialog().is_none(),
        "the queued dialog isn't a share dialog"
    );
    assert!(
        host.answer_share_dialog(second, None).is_none(),
        "a share answer doesn't answer a folder dialog"
    );
    assert!(
        host.take_folder_dialog().is_some(),
        "the folder dialog is still queued"
    );
    let answer = host.answer_folder_dialog(second, None);
    assert!(
        matches!(answer, Some(FolderAnswer::Cancelled)),
        "the folder dialog answers, got {answer:?}"
    );
    let _cleanup = fs::remove_dir_all(&root);
}

/// A picker that answers each dialog with `path` at once.
struct Picks(Option<PathBuf>);

impl FilePicker for Picks {
    fn show(&self, _request: &DialogRequest, _parent: Option<&Window>) -> Picked {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

#[test]
fn the_worker_reads_what_the_user_opened() {
    let folder = folder_with("share-dialog-worker", &[("red.achart", OVERLAY)]);
    let file = folder.join("red.achart");
    let mut dialogs = FileDialogs::default();
    let (rang, rings) = mpsc::channel();
    dialogs.wake().set(move || {
        let _test_over = rang.send(());
    });
    let id = dialogs
        .ask(
            None,
            DialogRequest::Share(share_request(SharePurpose::OpenFile)),
        )
        .unwrap();
    let queued = dialogs.take_queued().expect("queued");
    dialogs.show(queued, &Picks(Some(file.clone())), None);
    rings
        .recv_timeout(Duration::from_secs(2))
        .expect("the answer rang");
    let answer = dialogs.take_answer();
    assert!(
        matches!(&answer, Some((got, DialogAnswer::Share(ShareAnswer::File { path, .. })))
            if *got == id && *path == file),
        "the share file, read on the worker, got {answer:?}"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}
