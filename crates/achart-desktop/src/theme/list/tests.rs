use std::fs;
use std::io;
use std::path::PathBuf;

use achart_draw::theme::{About, Modes, Problem, ThemeFile};

use super::*;
use crate::BundledThemes;
use crate::tests::empty_folder;

fn setup(test: &str, bundled: &[(&str, &str)], user: &[(&str, &str)]) -> (PathBuf, ThemeFiles) {
    let root = empty_folder(test);
    let bundled_dir = root.join("bundled");
    fs::create_dir_all(&bundled_dir).unwrap();
    for (name, text) in bundled {
        fs::write(bundled_dir.join(name), text).unwrap();
    }
    let data = root.join("data");
    let mut files = ThemeFiles::beside(&data.join("preferences.toml"), None);
    fs::create_dir_all(&files.themes).unwrap();
    for (name, text) in user {
        fs::write(files.themes.join(name), text).unwrap();
    }
    files.bundled = Some(BundledThemes::with_default(bundled_dir, "achart"));
    (root, files)
}

#[test]
fn theme_origin_trust_display_and_order_cover_all_variants() {
    let cases = [
        (ThemeOrigin::Bundled, true, "bundled"),
        (ThemeOrigin::User, false, "user"),
        (
            ThemeOrigin::Plugin("acme.themes".to_owned()),
            false,
            "plugin `acme.themes`",
        ),
    ];
    for (origin, trusted, text) in cases {
        assert_eq!(origin.is_trusted(), trusted, "{origin:?} trust");
        assert_eq!(origin.to_string(), text, "{origin:?} display");
    }
    assert!(
        ThemeOrigin::Bundled < ThemeOrigin::User,
        "bundled precedes user"
    );
    assert!(
        ThemeOrigin::User < ThemeOrigin::Plugin("a".to_owned()),
        "user precedes plugin"
    );
}

#[test]
fn folder_problem_displays_origin_path_and_error() {
    let problem = FolderProblem {
        origin: ThemeOrigin::Bundled,
        path: PathBuf::from("assets/themes"),
        error: io::ErrorKind::PermissionDenied,
    };
    assert_eq!(
        problem.to_string(),
        "bundled themes folder assets/themes: permission denied",
        "folder problem message"
    );
}

#[test]
fn missing_and_empty_folders_list_nothing() {
    let root = empty_folder("theme-list-empty");
    let missing = ThemeFiles::beside(&root.join("missing/preferences.toml"), None).with_bundled(
        BundledThemes::with_default(root.join("no-bundled"), "achart"),
    );
    assert_eq!(
        missing.list(),
        ThemeList::default(),
        "missing folders produce an empty list with no problems"
    );

    let empty_bundled = root.join("empty-bundled");
    let empty_user = root.join("empty-user");
    fs::create_dir_all(&empty_bundled).unwrap();
    fs::create_dir_all(&empty_user).unwrap();
    let empty = ThemeFiles {
        themes: empty_user,
        bundled: Some(BundledThemes::new(empty_bundled)),
        user: root.join("theme.toml"),
        workspace: None,
    };
    assert_eq!(
        empty.list(),
        ThemeList::default(),
        "empty folders produce an empty list with no problems"
    );
    fs::remove_dir_all(root).unwrap();
}

#[derive(Debug, PartialEq, Eq)]
struct EntrySummary<'a> {
    name: &'a str,
    origin: ThemeOrigin,
    trusted: bool,
    about_name: Option<&'a str>,
    modes: Option<Modes>,
}

fn summarize(entry: &ListedTheme) -> EntrySummary<'_> {
    let parsed = entry.file.as_ref().unwrap();
    EntrySummary {
        name: entry.name.as_str(),
        origin: entry.origin.clone(),
        trusted: parsed.layer.trusted,
        about_name: parsed.layer.about.name.as_deref(),
        modes: parsed.modes,
    }
}

fn entry_summary<'a>(
    name: &'a str,
    origin: ThemeOrigin,
    trusted: bool,
    about_name: Option<&'a str>,
    modes: Option<Modes>,
) -> EntrySummary<'a> {
    EntrySummary {
        name,
        origin,
        trusted,
        about_name,
        modes,
    }
}

#[test]
fn lists_bundled_and_user_themes_sorted_with_origin_trust_and_metadata() {
    let (root, files) = setup(
        "theme-list-origins",
        &[
            (
                "stone.toml",
                "about.name = \"Stone\"\nabout.author = \"AChart\"\nbase = \"graphite\"\ncolor.up = \"#112233\"",
            ),
            (
                "achart.toml",
                "about.name = \"AChart\"\nmodes = \"light dark\"\ncolor.up = \"#223344\"",
            ),
        ],
        &[
            (
                "midnight.toml",
                "about.name = \"Midnight\"\nmodes = \"dark\"\ncolor.up = \"#334455\"",
            ),
            ("amber.toml", "color.up = \"#445566\""),
        ],
    );

    let list = files.list();
    assert_eq!(list.shadowed, [], "no name collisions");
    assert_eq!(list.problems, [], "no folder errors");

    let summary: Vec<_> = list.themes.iter().map(summarize).collect();
    let expected = [
        entry_summary(
            "achart",
            ThemeOrigin::Bundled,
            true,
            Some("AChart"),
            Some(Modes::Both),
        ),
        entry_summary("amber", ThemeOrigin::User, false, None, None),
        entry_summary(
            "midnight",
            ThemeOrigin::User,
            false,
            Some("Midnight"),
            Some(Modes::Dark),
        ),
        entry_summary("stone", ThemeOrigin::Bundled, true, Some("Stone"), None),
    ];
    assert_eq!(summary, expected, "sorted with origin, trust and modes");

    let stone = list
        .themes
        .iter()
        .find(|entry| entry.name == "stone")
        .unwrap();
    let stone_file = stone.file.as_ref().unwrap();
    assert_eq!(
        stone_file.layer.about,
        About {
            name: Some("Stone".to_owned()),
            author: Some("AChart".to_owned()),
            ..About::default()
        },
        "about fields preserved"
    );
    assert_eq!(stone_file.base.as_deref(), Some("graphite"), "base kept");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn user_only_list_works_without_a_bundled_folder() {
    let root = empty_folder("theme-list-user-only");
    let files = ThemeFiles::beside(&root.join("preferences.toml"), None);
    fs::create_dir_all(&files.themes).unwrap();
    fs::write(files.themes.join("custom.toml"), "color.up = \"#123456\"").unwrap();

    let list = files.list();
    assert_eq!(list.themes.len(), 1, "one user theme");
    let entry = list.themes.first().unwrap();
    assert_eq!(entry.name, "custom", "name");
    assert_eq!(entry.origin, ThemeOrigin::User, "origin");
    assert!(
        !entry.file.as_ref().unwrap().layer.trusted,
        "user theme is untrusted"
    );
    assert_eq!(list.shadowed, [], "none shadowed");
    assert_eq!(list.problems, [], "no problems");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bundled_themes_shadow_colliding_user_themes_without_modifying_them() {
    let (root, files) = setup(
        "theme-list-collisions",
        &[
            ("stone.toml", "about.name = \"Bundled Stone\""),
            ("broken.toml", "color.up = #bad"),
        ],
        &[
            ("stone.toml", "about.name = \"User Stone\""),
            ("broken.toml", "about.name = \"User Broken\""),
            ("mine.toml", "about.name = \"Mine\""),
        ],
    );

    let list = files.list();
    assert_eq!(list.problems, [], "no folder problems");
    let active: Vec<(&str, &ThemeOrigin, bool)> = list
        .themes
        .iter()
        .map(|entry| (entry.name.as_str(), &entry.origin, entry.file.is_ok()))
        .collect();
    assert_eq!(
        active,
        [
            ("broken", &ThemeOrigin::Bundled, false),
            ("mine", &ThemeOrigin::User, true),
            ("stone", &ThemeOrigin::Bundled, true),
        ],
        "bundled wins active slot even when broken"
    );

    let shadowed: Vec<(&str, &ThemeOrigin, Option<&str>, bool)> = list
        .shadowed
        .iter()
        .map(|entry| {
            let parsed = entry.file.as_ref().unwrap();
            (
                entry.name.as_str(),
                &entry.origin,
                parsed.layer.about.name.as_deref(),
                parsed.layer.trusted,
            )
        })
        .collect();
    assert_eq!(
        shadowed,
        [
            ("broken", &ThemeOrigin::User, Some("User Broken"), false),
            ("stone", &ThemeOrigin::User, Some("User Stone"), false),
        ],
        "colliding user themes are reported as shadowed and untrusted"
    );

    assert_eq!(
        fs::read_to_string(files.themes.join("stone.toml")).unwrap(),
        "about.name = \"User Stone\"",
        "user file stays untouched on disk"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn same_folder_for_bundled_and_user_lists_each_theme_once() {
    let root = empty_folder("theme-list-shared-folder");
    let shared = root.join("themes");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("achart.toml"), "color.up = \"#112233\"").unwrap();

    let files = ThemeFiles {
        themes: shared.join("."),
        bundled: Some(BundledThemes::with_default(&shared, "achart")),
        user: root.join("theme.toml"),
        workspace: None,
    };
    let list = files.list();
    assert_eq!(list.themes.len(), 1, "listed once");
    assert_eq!(
        list.themes
            .first()
            .map(|entry| (&entry.name, &entry.origin)),
        Some((&"achart".to_owned(), &ThemeOrigin::Bundled)),
        "listed as bundled"
    );
    assert_eq!(list.shadowed, [], "not reported as shadowed by itself");
    assert_eq!(list.problems, [], "no folder problems");
    fs::remove_dir_all(root).unwrap();
}

fn file_status(file: &Result<ThemeFile, FileProblem>) -> &'static str {
    match file {
        Ok(_) => "ok",
        Err(FileProblem::Invalid(error)) if matches!(error.problem, Problem::NeedsQuotes(_)) => {
            "invalid"
        }
        Err(FileProblem::TooLarge) => "too large",
        Err(FileProblem::NotText) => "not text",
        Err(FileProblem::Io(_)) => "io",
        Err(
            FileProblem::BadName
            | FileProblem::Missing
            | FileProblem::Invalid(_)
            | FileProblem::Repeated
            | FileProblem::TooManyBases
            | FileProblem::TooManyOverlays,
        ) => "other",
    }
}

#[test]
fn invalid_unreadable_and_non_theme_files_are_handled_cleanly() {
    let (root, files) = setup(
        "theme-list-bad-files",
        &[
            ("valid.toml", "color.up = \"#112233\""),
            ("syntax.toml", "color.up = #000000"),
            ("README.md", "# not a theme"),
            ("valid.toml.partial", "color.up = \"#000000\""),
            (".toml", "color.up = \"#000000\""),
            ("UPPER.toml", "color.up = \"#000000\""),
            ("con.toml", "color.up = \"#000000\""),
            ("default.toml", "color.up = \"#000000\""),
            ("light.toml", "color.up = \"#000000\""),
            ("dark.toml", "color.up = \"#000000\""),
            ("color-blind.toml", "color.up = \"#000000\""),
        ],
        &[],
    );
    fs::write(files.themes.join("binary.toml"), [0xff, 0xfe]).unwrap();
    fs::write(
        files.themes.join("huge.toml"),
        "#".repeat(achart_workspace::share::MAX_SHARE_BYTES + 1),
    )
    .unwrap();
    fs::create_dir_all(files.themes.join("dir.toml")).unwrap();

    let list = files.list();
    assert_eq!(list.problems, [], "no folder-level problems");
    assert_eq!(list.shadowed, [], "no collisions");

    let kinds: Vec<(&str, &ThemeOrigin, &'static str)> = list
        .themes
        .iter()
        .map(|entry| (entry.name.as_str(), &entry.origin, file_status(&entry.file)))
        .collect();
    assert_eq!(
        kinds,
        [
            ("binary", &ThemeOrigin::User, "not text"),
            ("dir", &ThemeOrigin::User, "io"),
            ("huge", &ThemeOrigin::User, "too large"),
            ("syntax", &ThemeOrigin::Bundled, "invalid"),
            ("valid", &ThemeOrigin::Bundled, "ok"),
        ],
        "broken files are reported per entry and non-theme or reserved names are skipped"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unreadable_folder_is_reported_while_the_other_folder_still_lists() {
    let root = empty_folder("theme-list-unreadable-folder");
    fs::create_dir_all(&root).unwrap();
    let not_a_dir = root.join("not-a-dir");
    fs::write(&not_a_dir, "plain file").unwrap();

    let user_dir = root.join("user-themes");
    fs::create_dir_all(&user_dir).unwrap();
    fs::write(user_dir.join("mine.toml"), "color.up = \"#112233\"").unwrap();

    // Unreadable bundled folder, valid user folder.
    let bad_bundled = ThemeFiles {
        themes: user_dir.clone(),
        bundled: Some(BundledThemes::new(&not_a_dir)),
        user: root.join("theme.toml"),
        workspace: None,
    };
    let list = bad_bundled.list();
    assert_eq!(
        list.themes.len(),
        1,
        "user themes still list when bundled folder fails"
    );
    assert_eq!(
        list.themes
            .first()
            .map(|entry| (&entry.name, &entry.origin)),
        Some((&"mine".to_owned(), &ThemeOrigin::User)),
        "user theme present"
    );
    assert_eq!(list.problems.len(), 1, "one bundled folder problem");
    let problem = list.problems.first().unwrap();
    assert_eq!(problem.origin, ThemeOrigin::Bundled, "bundled origin");
    assert_eq!(problem.path, not_a_dir, "path recorded");

    // Valid bundled folder, unreadable user folder.
    let bad_user = ThemeFiles {
        themes: not_a_dir.clone(),
        bundled: Some(BundledThemes::new(&user_dir)),
        user: root.join("theme.toml"),
        workspace: None,
    };
    let list = bad_user.list();
    assert_eq!(
        list.themes.len(),
        1,
        "bundled themes still list when user folder fails"
    );
    assert_eq!(
        list.themes
            .first()
            .map(|entry| (&entry.name, &entry.origin)),
        Some((&"mine".to_owned(), &ThemeOrigin::Bundled)),
        "bundled theme present"
    );
    assert_eq!(list.problems.len(), 1, "one user folder problem");
    let problem = list.problems.first().unwrap();
    assert_eq!(problem.origin, ThemeOrigin::User, "user origin");
    assert_eq!(problem.path, not_a_dir, "path recorded");
    fs::remove_dir_all(root).unwrap();
}
