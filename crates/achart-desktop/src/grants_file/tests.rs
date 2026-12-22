use std::fs;
use std::io;

use achart_host::manifest::{Manifest, Orders, Permission, Role};

use super::{
    Approval, DamagedGrants, GrantsFileError, MAX_HOST_LEN, ModuleStamp, load, read_limited,
    replace_with, save, valid_host,
};
use crate::tests::empty_folder;

/// The stamp of a one-byte module, `a`, whose FNV-1a hash is well known.
fn stamp() -> ModuleStamp {
    ModuleStamp::of(b"a")
}

/// The header and the module line of a file written for [`stamp`].
const START: &str = "achart-grants 1\nmodule 1 af63dc4c8601ec8c\n";

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|&item| item.into()).collect()
}

fn net(hosts: &[&str]) -> Permission {
    Permission::Net(strs(hosts))
}

fn bus(publish: &[&str], subscribe: &[&str]) -> Permission {
    Permission::Bus {
        publish: strs(publish),
        subscribe: strs(subscribe),
    }
}

fn manifest(permissions: Vec<Permission>) -> Manifest {
    Manifest {
        id: "test.a".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions,
        name: None,
        icon: None,
    }
}

/// An approval with one permission of every kind.
fn every_kind() -> Approval {
    Approval {
        asked: vec![
            net(&["api.example.com", "[::1]:8080"]),
            Permission::Storage,
            Permission::Secrets(strs(&["exchange.key"])),
            Permission::Orders(Orders::Live),
            Permission::ReadGraph,
            Permission::Notify,
            Permission::Clipboard,
            Permission::FilesPick,
            bus(&["crosshair.1", "alerts"], &["symbol"]),
            Permission::UserHosts,
        ],
        approved: vec![
            net(&[]),
            Permission::Orders(Orders::Paper),
            bus(&[], &["symbol"]),
            Permission::Secrets(Vec::new()),
        ],
    }
}

#[test]
fn an_approval_is_written_as_lines_of_words() {
    let approval = Approval {
        asked: vec![
            net(&["a.com", "b.com:8443"]),
            Permission::Orders(Orders::Live),
        ],
        approved: vec![
            net(&["a.com"]),
            Permission::Orders(Orders::Paper),
            bus(&["x"], &[]),
        ],
    };
    assert_eq!(
        approval.encode(stamp()),
        "achart-grants 1\n\
         module 1 af63dc4c8601ec8c\n\
         asked net a.com b.com:8443\n\
         asked orders live\n\
         approved net a.com\n\
         approved orders paper\n\
         approved bus x |\n"
    );
}

#[test]
fn every_kind_reads_back() {
    let approval = every_kind();
    assert_eq!(
        Approval::decode(&approval.encode(stamp())),
        Ok((stamp(), approval))
    );
    let empty = Approval::default();
    assert_eq!(empty.encode(stamp()), START, "nothing decided");
    assert_eq!(Approval::decode(START), Ok((stamp(), empty)));
}

#[test]
fn a_module_is_stamped_with_its_length_and_hash() {
    let empty = Approval::default();
    let line = |wasm: &[u8]| {
        let text = empty.encode(ModuleStamp::of(wasm));
        text.lines().nth(1).unwrap_or_default().to_owned()
    };
    assert_eq!(line(b""), "module 0 cbf29ce484222325", "no bytes");
    assert_eq!(line(b"a"), "module 1 af63dc4c8601ec8c", "one byte");
    assert_eq!(line(b"foobar"), "module 6 85944171f73967e8", "six bytes");
    assert_ne!(
        ModuleStamp::of(b"xy"),
        ModuleStamp::of(b"yx"),
        "the order of the bytes counts"
    );
}

#[test]
fn a_damaged_module_line_is_named() {
    for (module, case) in [
        ("", "no module line"),
        ("asked storage", "a permission in its place"),
        ("module 1", "no hash"),
        ("module 1 af63dc4c8601ec8c x", "words after the hash"),
        ("module x af63dc4c8601ec8c", "a length that isn't a number"),
        ("module +1 af63dc4c8601ec8c", "a length with a sign"),
        ("module  af63dc4c8601ec8c", "no length"),
        ("module 1 af63dc4c8601ec8", "a short hash"),
        ("module 1 AF63DC4C8601EC8C", "upper-case digits"),
        ("module 1 af63dc4c8601ec8g", "a digit that isn't hex"),
        (
            "module 99999999999999999999 af63dc4c8601ec8c",
            "a length past 64 bits",
        ),
    ] {
        let error = Approval::decode(&format!("achart-grants 1\n{module}\n")).unwrap_err();
        assert_eq!(error.line, 2, "{case}: {error}");
    }
}

#[test]
fn a_file_without_the_header_is_damaged_at_line_1() {
    for (text, case) in [
        ("", "an empty file"),
        (
            "achart-grants 2\nmodule 1 af63dc4c8601ec8c\n",
            "another format version",
        ),
    ] {
        assert_eq!(Approval::decode(text).unwrap_err().line, 1, "{case}");
    }
}

#[test]
fn a_damaged_line_is_named() {
    // Each case's lines, after the header and the module line, and the line that is damaged.
    let cases = [
        ("asked storage\ngranted storage", 4, "an unknown list"),
        ("asked teleport", 3, "an unknown permission"),
        ("asked net a.com b\tc", 3, "a host with a tab"),
        ("asked net a.com  b.com", 3, "an empty host"),
        ("asked secrets Key", 3, "a secret that isn't an id"),
        ("asked bus a b", 3, "a bus without a bar"),
        ("asked bus a | B", 3, "a topic that isn't an id"),
        ("asked orders", 3, "orders without a mode"),
        ("asked orders live paper", 3, "orders with two modes"),
        ("asked storage now", 3, "a flag with words after it"),
        ("asked net a\nasked net b", 4, "two of one kind"),
        ("asked", 3, "a line with no permission"),
        (
            "approved notify\nasked notify\napproved notify",
            5,
            "a kind in a list twice",
        ),
    ];
    for (lines, line, case) in cases {
        let error = Approval::decode(&format!("{START}{lines}\n")).unwrap_err();
        assert_eq!(error.line, line, "{case}: {error}");
    }
}

#[test]
fn a_damaged_file_says_why() {
    let error = DamagedGrants {
        line: 3,
        reason: "a list has two permissions of one kind",
    };
    assert_eq!(
        error.to_string(),
        "line 3: a list has two permissions of one kind"
    );
}

#[test]
fn an_upgrade_asks_again_for_what_it_adds() {
    let before = vec![
        net(&["a.com"]),
        Permission::Storage,
        Permission::Orders(Orders::Paper),
        bus(&["x"], &["y"]),
    ];
    let approval = Approval {
        asked: before.clone(),
        approved: Vec::new(),
    };
    let cases = [
        (before.clone(), vec![], "the same"),
        (vec![net(&["a.com"])], vec![], "fewer"),
        (
            vec![net(&["a.com", "b.com"])],
            vec![net(&["b.com"])],
            "a new host",
        ),
        (
            vec![Permission::Notify],
            vec![Permission::Notify],
            "a new kind",
        ),
        (
            vec![Permission::Orders(Orders::Live)],
            vec![Permission::Orders(Orders::Live)],
            "live where paper was asked",
        ),
        (
            vec![bus(&["x"], &["y", "z"])],
            vec![bus(&[], &["z"])],
            "a new topic",
        ),
        (
            vec![Permission::Secrets(strs(&["k"]))],
            vec![Permission::Secrets(strs(&["k"]))],
            "new secrets",
        ),
        (
            vec![Permission::UserHosts],
            vec![Permission::UserHosts],
            "user hosts",
        ),
    ];
    for (asked, new, case) in cases {
        assert_eq!(approval.newly_asked(&manifest(asked)), new, "{case}");
    }
}

#[test]
fn paper_where_live_was_asked_is_nothing_new_and_topics_compare_per_list() {
    let lives = Approval {
        asked: vec![
            Permission::Orders(Orders::Live),
            Permission::Secrets(strs(&["k"])),
        ],
        approved: Vec::new(),
    };
    let paper = manifest(vec![
        Permission::Orders(Orders::Paper),
        Permission::Secrets(strs(&["k"])),
    ]);
    assert_eq!(
        lives.newly_asked(&paper),
        vec![],
        "paper where live was asked"
    );
    let published = Approval {
        asked: vec![bus(&["x"], &[])],
        approved: Vec::new(),
    };
    assert_eq!(
        published.newly_asked(&manifest(vec![bus(&["w", "x"], &[])])),
        vec![bus(&["w"], &[])],
        "a new publish topic"
    );
}

#[test]
fn empty_lists_are_never_new() {
    let approval = Approval::default();
    let asked = manifest(vec![
        net(&[]),
        Permission::Secrets(Vec::new()),
        bus(&[], &[]),
    ]);
    assert_eq!(approval.newly_asked(&asked), vec![]);
    let first = manifest(vec![net(&["a.com"]), Permission::Storage]);
    assert_eq!(
        approval.newly_asked(&first),
        first.permissions,
        "everything is new before the user decides"
    );
}

#[test]
fn grants_are_what_both_allow() {
    let approval = Approval {
        asked: vec![net(&["a.com", "b.com"]), Permission::Orders(Orders::Live)],
        approved: vec![
            net(&["b.com"]),
            Permission::Orders(Orders::Paper),
            Permission::Notify,
        ],
    };
    let asked = manifest(approval.asked.clone());
    assert_eq!(
        approval.grants(&asked).permissions(),
        [net(&["b.com"]), Permission::Orders(Orders::Paper)]
    );
}

#[test]
fn hosts_are_what_a_url_can_name() {
    let cases = [
        ("api.example.com", true),
        ("stream.example.com:8443", true),
        ("[::1]:8080", true),
        ("localhost", true),
        ("API.example.com", false),
        ("[::A]", false),
        ("a.com:80", true),
        ("a.com:65535", true),
        ("a.com:443", false),
        ("localhost:443", true),
        ("127.0.0.1:443", true),
        ("[::1]:443", true),
        ("[2001:db8::1]:443", false),
        ("[2001:db8::1]:8443", true),
        ("[::]:8443", true),
        ("[::]:443", false),
        ("a.com:", false),
        ("a.com:0", false),
        ("a.com:65536", false),
        ("a.com:08080", false),
        ("a.com:123456", false),
        ("a:b:c", false),
        ("::1", false),
        ("", false),
        ("a b", false),
        ("a\nb.com", false),
        ("exämple.com", false),
        ("a/b", false),
        ("user@host", false),
    ];
    for (host, valid) in cases {
        assert_eq!(valid_host(host), valid, "{host:?}");
    }
    assert!(valid_host(&"a".repeat(MAX_HOST_LEN)), "the longest host");
    assert!(
        !valid_host(&"a".repeat(MAX_HOST_LEN + 1)),
        "one byte past it"
    );
}

#[test]
fn a_grants_file_reads_back_after_a_restart() {
    let folder = empty_folder("grants-restart");
    fs::create_dir_all(&folder).unwrap();
    assert!(load(&folder).unwrap().is_none(), "no file yet");
    let approval = every_kind();
    save(&folder, stamp(), &approval).unwrap();
    assert_eq!(
        load(&folder).unwrap(),
        Some((stamp(), approval)),
        "what was saved"
    );
    assert!(
        !folder.join("grants.partial").exists(),
        "the partial file was renamed"
    );
    let fewer = Approval::default();
    let other = ModuleStamp::of(b"b");
    save(&folder, other, &fewer).unwrap();
    assert_eq!(load(&folder).unwrap(), Some((other, fewer)), "saved over");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_failed_replace_leaves_no_partial_file() {
    let folder = empty_folder("replace-fails");
    fs::create_dir_all(folder.join("target/inside")).unwrap();
    let partial = folder.join("partial");
    // A rename over a folder that isn't empty fails on every platform.
    let error = replace_with(&partial, &folder.join("target"), b"bytes");
    assert!(error.is_err(), "the rename fails");
    assert!(!partial.exists(), "the partial file is removed");
    let error = replace_with(&folder.join("target"), &folder.join("other"), b"bytes");
    assert!(error.is_err(), "the write fails");
    assert!(
        folder.join("target/inside").exists(),
        "a folder isn't removed"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_damaged_or_huge_file_is_an_error() {
    let folder = empty_folder("grants-damaged");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("grants");
    fs::write(&path, format!("{START}asked nothing\n")).unwrap();
    assert!(
        matches!(load(&folder), Err(GrantsFileError::Damaged(error)) if error.line == 3),
        "an unknown permission"
    );
    fs::write(&path, b"achart-grants 1\n\xff\n").unwrap();
    assert!(
        matches!(load(&folder), Err(GrantsFileError::Damaged(error)) if error.line == 1),
        "not UTF-8"
    );
    fs::write(&path, vec![b'a'; 1 << 20 | 1]).unwrap();
    assert!(
        matches!(load(&folder), Err(GrantsFileError::Io(error)) if error.kind() == io::ErrorKind::FileTooLarge),
        "past the limit"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_limited_read_takes_the_limit_and_no_more() {
    let folder = empty_folder("read-limited");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("file");
    fs::write(&path, [7; 10]).unwrap();
    assert_eq!(read_limited(&path, 10).unwrap(), [7; 10], "at the limit");
    assert_eq!(
        read_limited(&path, 9).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge,
        "one past it"
    );
    assert_eq!(
        read_limited(&folder.join("missing"), 9).unwrap_err().kind(),
        io::ErrorKind::NotFound,
        "a missing file"
    );
    fs::remove_dir_all(&folder).unwrap();
}
