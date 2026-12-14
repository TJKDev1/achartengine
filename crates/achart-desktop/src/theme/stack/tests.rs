use std::fs;

use achart_draw::Color;
use achart_draw::theme::{ColorToken, Knob, MotionToken, Problem, Resolved, Token, Value};

use super::*;
use crate::ModeSetting;
use crate::tests::empty_folder;

/// A preferences folder for one test, with a theme file for each of `themes`, by name.
fn folder(test: &str, themes: &[(&str, &str)]) -> (PathBuf, ThemeFiles) {
    let folder = empty_folder(test);
    let files = ThemeFiles::beside(&folder.join("preferences.toml"), None);
    fs::create_dir_all(&files.themes).unwrap();
    for (name, text) in themes {
        fs::write(files.themes.join(format!("{name}.toml")), text).unwrap();
    }
    (folder, files)
}

fn appearance(theme: &str, overlays: &[&str], mode: ModeSetting) -> Appearance {
    Appearance {
        theme: theme.to_owned(),
        overlays: overlays.iter().map(|&name| name.to_owned()).collect(),
        mode,
    }
}

fn options(system_mode: Mode) -> ThemeOptions {
    ThemeOptions {
        system_mode,
        ..ThemeOptions::default()
    }
}

fn names(stack: &ThemeStack) -> Vec<&str> {
    stack
        .layers()
        .iter()
        .map(|layer| layer.name.as_str())
        .collect()
}

fn problem(source: ThemeSource, problem: FileProblem) -> ThemeProblem {
    ThemeProblem { source, problem }
}

fn theme(name: &str) -> ThemeSource {
    ThemeSource::Theme(name.to_owned())
}

/// What kind of problem `problem` is, for problems whose details depend on the system.
fn kind(problem: &FileProblem) -> &'static str {
    match problem {
        FileProblem::BadName => "bad name",
        FileProblem::Missing => "missing",
        FileProblem::Io(_) => "io",
        FileProblem::TooLarge => "too large",
        FileProblem::NotText => "not text",
        FileProblem::Invalid(_) => "invalid",
        FileProblem::Repeated => "repeated",
        FileProblem::TooManyBases => "too many bases",
        FileProblem::TooManyOverlays => "too many overlays",
    }
}

fn up(theme: &Theme) -> Color {
    theme.color(ColorToken::Up)
}

#[test]
fn the_default_theme_follows_the_mode_the_user_picks() {
    let (folder, files) = folder("theme-default", &[]);
    for (mode, system, expected) in [
        (ModeSetting::System, Mode::Light, Mode::Light),
        (ModeSetting::System, Mode::Dark, Mode::Dark),
        (ModeSetting::Light, Mode::Dark, Mode::Light),
        (ModeSetting::Dark, Mode::Light, Mode::Dark),
    ] {
        let stack = ThemeStack::build(&appearance("default", &[], mode), &files, options(system));
        assert_eq!(stack.mode(), expected, "{mode:?} with the system {system}");
        assert_eq!(stack.theme(), Theme::new(expected), "the base alone");
        assert_eq!(stack.problems(), [], "no user file is no problem");
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_theme_lies_on_the_themes_it_builds_on() {
    let (folder, files) = folder(
        "theme-chain",
        &[
            ("stone", "base = \"warm\"\ncolor.up = \"#010101\""),
            (
                "warm",
                "base = \"dark\"\ncolor.up = \"#020202\"\ncolor.down = \"#030303\"",
            ),
            ("pale", "base = \"stone\"\nmodes = \"light\""),
            ("both", "base = \"warm\"\nmodes = \"light dark\""),
        ],
    );
    let light = options(Mode::Light);
    let stone = ThemeStack::build(&appearance("stone", &[], ModeSetting::Light), &files, light);
    assert_eq!(names(&stone), ["warm", "stone"], "the base first");
    assert_eq!(stone.mode(), Mode::Dark, "the built-in base's mode");
    assert_eq!(stone.problems(), []);
    let theme = stone.theme();
    assert_eq!(up(&theme), Color::rgb(1, 1, 1), "the theme wins");
    assert_eq!(
        theme.color(ColorToken::Down),
        Color::rgb(3, 3, 3),
        "the base's"
    );

    let pale = ThemeStack::build(&appearance("pale", &[], ModeSetting::Dark), &files, light);
    assert_eq!(names(&pale), ["warm", "stone", "pale"]);
    assert_eq!(pale.mode(), Mode::Light, "the top theme's modes win");

    let both = ThemeStack::build(&appearance("both", &[], ModeSetting::Light), &files, light);
    assert_eq!(names(&both), ["warm", "both"]);
    assert_eq!(
        both.mode(),
        Mode::Light,
        "a theme for both modes takes the user's over its dark base's"
    );

    let blind = ThemeStack::build(
        &appearance("color-blind", &[], ModeSetting::Dark),
        &files,
        light,
    );
    assert_eq!(
        blind.layers(),
        [Layer::color_blind()],
        "a built-in theme's layers"
    );
    assert_eq!(blind.mode(), Mode::Light);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_theme_whose_base_cant_be_read_lies_on_the_engines_base() {
    let (folder, files) = folder(
        "theme-broken-base",
        &[
            ("stone", "base = \"nope\"\nmodes = \"light dark\""),
            ("loop-a", "base = \"loop-b\"\nmodes = \"dark\""),
            ("loop-b", "base = \"loop-a\""),
            ("bad", "base = \"broken\""),
            ("broken", "color.up = #000000"),
        ],
    );
    let build = |name| {
        ThemeStack::build(
            &appearance(name, &[], ModeSetting::Light),
            &files,
            options(Mode::Dark),
        )
    };
    let stone = build("stone");
    assert_eq!(names(&stone), ["stone"]);
    assert_eq!(stone.mode(), Mode::Light, "the user's mode");
    assert_eq!(
        stone.problems(),
        [problem(theme("nope"), FileProblem::Missing)]
    );

    let looped = build("loop-a");
    assert_eq!(names(&looped), ["loop-b", "loop-a"], "each once");
    assert_eq!(looped.mode(), Mode::Dark);
    assert_eq!(
        looped.problems(),
        [problem(theme("loop-a"), FileProblem::Repeated)]
    );

    let bad = build("bad");
    assert_eq!(names(&bad), ["bad"]);
    let [
        ThemeProblem {
            source,
            problem: FileProblem::Invalid(error),
        },
    ] = bad.problems()
    else {
        panic!("one problem: {:?}", bad.problems());
    };
    assert_eq!(source, &theme("broken"));
    assert_eq!(error.problem, Problem::NeedsQuotes("#000000".to_owned()));

    let missing = build("gone");
    assert_eq!(missing.layers(), [], "the engine's base alone");
    assert_eq!(missing.mode(), Mode::Light);
    assert_eq!(
        missing.problems(),
        [problem(theme("gone"), FileProblem::Missing)]
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_chain_reads_at_most_16_bases() {
    let texts: Vec<(String, String)> = (0..=MAX_BASES + 2)
        .map(|n| (format!("t{n}"), format!("base = \"t{}\"", n + 1)))
        .collect();
    let themes: Vec<(&str, &str)> = texts
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let (folder, files) = folder("theme-long-chain", &themes);
    let stack = ThemeStack::build(
        &appearance("t0", &[], ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(
        stack.layers().len(),
        MAX_BASES + 1,
        "the theme and 16 bases"
    );
    assert_eq!(
        stack.layers().last().map(|layer| layer.name.as_str()),
        Some("t0")
    );
    assert_eq!(
        stack.layers().first().map(|layer| layer.name.as_str()),
        Some("t16")
    );
    assert_eq!(
        stack.problems(),
        [problem(theme("t17"), FileProblem::TooManyBases)]
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn overlays_lie_on_the_theme_in_order() {
    let (folder, files) = folder(
        "theme-overlays",
        &[
            (
                "red-up",
                "base = \"light\"\nmodes = \"light\"\ncolor.up = \"#ff0000\"",
            ),
            ("projector", "knob.contrast = 2"),
        ],
    );
    let stack = ThemeStack::build(
        &appearance(
            "default",
            &[
                "color-blind",
                "red-up",
                "projector",
                "gone",
                "dark",
                "Bad/Name",
            ],
            ModeSetting::Dark,
        ),
        &files,
        options(Mode::Light),
    );
    assert_eq!(names(&stack), ["color-blind", "red-up", "projector"]);
    assert_eq!(stack.mode(), Mode::Dark, "an overlay's modes are ignored");
    assert_eq!(up(&stack.theme()), Color::rgb(255, 0, 0));
    let overlay = |name: &str| ThemeSource::Overlay(name.to_owned());
    assert_eq!(
        stack.problems(),
        [
            problem(overlay("gone"), FileProblem::Missing),
            problem(overlay("dark"), FileProblem::BadName),
            problem(overlay("Bad/Name"), FileProblem::BadName),
        ]
    );

    let many: Vec<String> = (0..=MAX_OVERLAYS).map(|n| format!("o{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let stack = ThemeStack::build(
        &appearance("default", &many, ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(stack.problems().len(), MAX_OVERLAYS + 1);
    assert_eq!(
        stack.problems().last(),
        Some(&problem(overlay("o16"), FileProblem::TooManyOverlays)),
        "past the limit, without reading it"
    );
    assert_eq!(
        stack.problems().get(MAX_OVERLAYS - 1),
        Some(&problem(overlay("o15"), FileProblem::Missing)),
        "the last one read"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_users_and_the_workspaces_changes_lie_on_top() {
    let (folder, mut files) = folder("theme-changes", &[("stone", "color.up = \"#010101\"")]);
    let workspace = folder.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    files.workspace = Some(workspace.join(THEME_FILE));
    fs::write(
        &files.user,
        "base = \"nope\"\nmodes = \"light\"\ncolor.up = \"#020202\"",
    )
    .unwrap();
    fs::write(
        workspace.join(THEME_FILE),
        "[dark]\ncolor.down = \"#030303\"",
    )
    .unwrap();
    let stack = ThemeStack::build(
        &appearance("stone", &["color-blind"], ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(
        names(&stack),
        ["stone", "color-blind", "Your changes", "This workspace"]
    );
    assert_eq!(stack.mode(), Mode::Dark, "their modes are ignored");
    assert_eq!(stack.problems(), [], "their base too");
    let theme = stack.theme();
    assert_eq!(up(&theme), Color::rgb(2, 2, 2));
    assert_eq!(theme.color(ColorToken::Down), Color::rgb(3, 3, 3));

    files.workspace = Some(files.user.clone());
    let shared = ThemeStack::build(
        &appearance("stone", &[], ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(
        names(&shared),
        ["stone", "Your changes"],
        "a workspace beside the preferences shares the user's file"
    );
    let folder_of_user = files.user.parent().unwrap().to_owned();
    for other in [
        folder_of_user.join(".").join(THEME_FILE),
        folder_of_user.join("workspace").join("..").join(THEME_FILE),
    ] {
        files.workspace = Some(other.clone());
        let shared = ThemeStack::build(
            &appearance("stone", &[], ModeSetting::Dark),
            &files,
            options(Mode::Dark),
        );
        assert_eq!(
            names(&shared),
            ["stone", "Your changes"],
            "the same file by another path: {}",
            other.display()
        );
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn files_that_cant_be_read_are_left_out() {
    let (folder, mut files) = folder("theme-unreadable", &[("big", "")]);
    let big = format!(
        "color.up = \"#010101\"\n{}",
        "#".repeat(ThemeFile::MAX_SIZE)
    );
    fs::write(files.themes.join("big.toml"), big).unwrap();
    fs::write(files.themes.join("binary.toml"), [0xff, 0xfe]).unwrap();
    fs::create_dir_all(files.themes.join("folder.toml")).unwrap();
    fs::write(&files.user, "color.up = \"#01\"").unwrap();
    let workspace = folder.join("workspace");
    files.workspace = Some(workspace.join(THEME_FILE));
    fs::create_dir_all(workspace.join(THEME_FILE)).unwrap();
    let fits = "#".repeat(ThemeFile::MAX_SIZE);
    fs::write(files.themes.join("fits.toml"), fits).unwrap();
    let stack = ThemeStack::build(
        &appearance(
            "big",
            &["binary", "folder", "fits", "con", "../stone"],
            ModeSetting::Dark,
        ),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(names(&stack), ["fits"], "64 KiB fits");
    let overlay = |name: &str| ThemeSource::Overlay(name.to_owned());
    let found: Vec<_> = stack
        .problems()
        .iter()
        .map(|problem| (problem.source.clone(), kind(&problem.problem)))
        .collect();
    assert_eq!(
        found,
        [
            (theme("big"), "too large"),
            (overlay("binary"), "not text"),
            (overlay("folder"), "io"),
            (overlay("con"), "bad name"),
            (overlay("../stone"), "bad name"),
            (ThemeSource::User, "invalid"),
            (ThemeSource::Workspace, "io"),
        ],
        "in the order of the stack"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn safe_mode_reads_no_file() {
    let (folder, mut files) = folder(
        "theme-safe",
        &[("stone", "modes = \"light\"\ncolor.up = \"#010101\"")],
    );
    fs::write(&files.user, "color.up = \"#020202\"").unwrap();
    files.workspace = Some(folder.join("nowhere").join(THEME_FILE));
    let safe = ThemeOptions {
        system_mode: Mode::Dark,
        safe_mode: true,
        ..ThemeOptions::default()
    };
    let stack = ThemeStack::build(
        &appearance("stone", &["red-up", "color-blind"], ModeSetting::System),
        &files,
        safe,
    );
    assert_eq!(stack.layers(), [Layer::color_blind()]);
    assert_eq!(stack.mode(), Mode::Dark, "the user's mode");
    assert_eq!(stack.problems(), []);
    let mut chart = Layer::new("Chart");
    chart.set(ColorToken::Up, Color::rgb(4, 4, 4));
    assert_eq!(
        stack.with(vec![chart.clone()]),
        Theme::from_layers(Mode::Dark, vec![Layer::color_blind()]),
        "a workspace's layers are left out"
    );
    let plain = ThemeStack::build(
        &appearance("stone", &["red-up"], ModeSetting::Light),
        &files,
        safe,
    );
    assert_eq!(plain.layers(), [], "no overlay");
    assert_eq!(plain.theme(), Theme::new(Mode::Light));

    let normal = ThemeStack::build(
        &appearance("default", &[], ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(
        up(&normal.with(vec![chart])),
        Color::rgb(4, 4, 4),
        "kept outside safe mode"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn reduced_motion_stops_every_duration() {
    let (folder, files) = folder("theme-still", &[]);
    fs::write(&files.user, "motion.fast = 50\nknob.motion = 2").unwrap();
    let still = ThemeOptions {
        system_mode: Mode::Dark,
        reduced_motion: true,
        ..ThemeOptions::default()
    };
    let stack = ThemeStack::build(
        &appearance("default", &[], ModeSetting::Dark),
        &files,
        still,
    );
    assert_eq!(
        names(&stack),
        ["Your changes"],
        "the layer isn't one of the stack's"
    );
    let mut chart = Layer::new("Chart");
    chart.set(MotionToken::Slow, Value::try_from(500.0).unwrap());
    for theme in [stack.theme(), stack.with(vec![chart])] {
        for token in MotionToken::ALL {
            assert_eq!(theme.motion(token), 0, "{token:?}");
        }
        assert_eq!(
            theme.resolved(Token::Knob(Knob::Motion)),
            Resolved::Number(2.0),
            "the knob is left alone"
        );
    }
    let moving = ThemeStack::build(
        &appearance("default", &[], ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    assert_eq!(moving.theme().motion(MotionToken::Fast), 50);
    assert_eq!(moving.theme().motion(MotionToken::Slow), 600);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn theme_files_lie_beside_the_preferences_and_in_the_workspace() {
    let preferences = Path::new("data").join("preferences.toml");
    let workspace = Path::new("work");
    assert_eq!(
        ThemeFiles::beside(&preferences, Some(workspace)),
        ThemeFiles {
            themes: Path::new("data").join("themes"),
            user: Path::new("data").join("theme.toml"),
            workspace: Some(workspace.join("theme.toml")),
        }
    );
    assert_eq!(
        ThemeFiles::beside(Path::new("preferences.toml"), None),
        ThemeFiles {
            themes: PathBuf::from("themes"),
            user: PathBuf::from("theme.toml"),
            workspace: None,
        }
    );
}

#[test]
fn problems_explain_themselves() {
    let error = ThemeFile::parse("x", "color.up").unwrap_err();
    let cases = [
        (
            theme("stone"),
            FileProblem::BadName,
            "theme `stone`: isn't a name a theme file can have",
        ),
        (
            ThemeSource::Overlay("red-up".into()),
            FileProblem::Missing,
            "overlay `red-up`: there's no such file",
        ),
        (
            ThemeSource::User,
            FileProblem::Io(io::ErrorKind::PermissionDenied),
            "your theme changes: couldn't be read: permission denied",
        ),
        (
            ThemeSource::Workspace,
            FileProblem::TooLarge,
            "the workspace's theme changes: is larger than 65536 bytes",
        ),
        (
            theme("a"),
            FileProblem::NotText,
            "theme `a`: isn't UTF-8 text",
        ),
        (
            theme("a"),
            FileProblem::Invalid(error),
            "theme `a`: line 1: expected `name = value`",
        ),
        (
            theme("a"),
            FileProblem::Repeated,
            "theme `a`: is already a base of the theme, so it's left out",
        ),
        (
            theme("a"),
            FileProblem::TooManyBases,
            "theme `a`: is more than 16 bases down, so it's left out",
        ),
        (
            ThemeSource::Overlay("o".into()),
            FileProblem::TooManyOverlays,
            "overlay `o`: is past the first 16 overlays, so it's left out",
        ),
    ];
    for (source, kind, message) in cases {
        assert_eq!(problem(source, kind).to_string(), message);
    }
}

#[test]
fn missing_files_are_compared_as_written() {
    let folder = empty_folder("theme-same-missing");
    let missing = folder.join("nowhere").join(THEME_FILE);
    assert!(missing.canonicalize().is_err(), "can't be resolved");
    assert!(same_file(&missing, &missing.clone()), "equal paths");
    assert!(
        !same_file(&missing, &folder.join("elsewhere").join(THEME_FILE)),
        "different paths"
    );
}

#[test]
fn only_the_users_changes_and_built_in_layers_are_trusted() {
    let (folder, mut files) = folder("theme-trust", &[("stone", "color.up = \"#010101\"")]);
    let workspace = folder.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    files.workspace = Some(workspace.join(THEME_FILE));
    fs::write(&files.user, "color.up = \"#020202\"").unwrap();
    fs::write(workspace.join(THEME_FILE), "color.down = \"#030303\"").unwrap();
    let stack = ThemeStack::build(
        &appearance("stone", &["color-blind"], ModeSetting::Dark),
        &files,
        options(Mode::Dark),
    );
    let trusted: Vec<bool> = stack.layers().iter().map(|layer| layer.trusted).collect();
    assert_eq!(
        trusted,
        [false, true, true, false],
        "the color-blind layer and the user's changes may set the live and paper marks"
    );
}
