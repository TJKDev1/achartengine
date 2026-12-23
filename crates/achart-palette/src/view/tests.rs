mod fit;
mod footer;
mod grid;
mod groups;
mod row_preview;
mod symbol_level;
mod symbols;
mod weights;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::Problem;
use achart_abi::commands::CommandFlags;
use achart_abi::manifest::Permission;
use achart_abi::palette::{AskAnswer, PanePlace, PlanStep, Scope};
use achart_core::{Setting, Settings, Timestamp};
use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey,
    PointerAction, PointerEvent, TextEvent, TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::semantic::{Node as SemanticNode, Role};
use achart_draw::theme::LengthToken;
use achart_draw::{Command, Point, Rect};
use achart_ui::Rows as _;

use super::*;
use crate::history::{History, RowId, Sensitivity};
use crate::plan::{PlanEnvironment, PlanPlugin};
use crate::query::NoIntents;
use crate::routing::AskSharing;
use crate::rows::{
    AppCommand, PaletteAction, PluginCommand, ProviderStatus, QueryContext, SearchProvider,
    Sources, build_rows,
};
use crate::test_support::{
    HalfEm, add_plugin, app_cmd, ask_provider, command_with, dark_theme, indicator_schema,
    manifest_with,
};

fn qctx<'a>(sources: &'a Sources<'a>, history: &'a History, now: i64) -> QueryContext<'a> {
    QueryContext {
        sources,
        intents: &NoIntents,
        history,
        now: Timestamp(now),
    }
}

fn key_event(key: KeyName, state: KeyState) -> Input {
    Input::Key(KeyEvent {
        unmodified: key.clone(),
        key,
        state,
        modifiers: Modifiers::default(),
    })
}

fn key_press(key: KeyName) -> Input {
    key_event(key, KeyState::Pressed)
}

fn named_key(named: NamedKey) -> Input {
    key_press(KeyName::Named(named))
}

fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        point: Point { x, y },
        action,
        modifiers: Modifiers::default(),
    })
}

fn commit(
    palette: &mut Palette,
    text: &str,
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
) -> PaletteResponse {
    palette.text(&TextEvent::Commit(String::from(text)), ctx, draw)
}

fn find_label<'a>(node: &'a SemanticNode, part: &str) -> Option<&'a SemanticNode> {
    if node.name.contains(part) {
        return Some(node);
    }
    node.children.iter().find_map(|c| find_label(c, part))
}

fn find_role(node: &SemanticNode, role: Role) -> Option<&SemanticNode> {
    if node.role == role {
        return Some(node);
    }
    node.children.iter().find_map(|c| find_role(c, role))
}

fn count_label(node: &SemanticNode, exact: &str) -> usize {
    let here = usize::from(node.name == exact);
    here + node
        .children
        .iter()
        .map(|c| count_label(c, exact))
        .sum::<usize>()
}

fn count_token_fills(commands: &[Command], token: ColorToken) -> usize {
    commands
        .iter()
        .map(|cmd| match cmd {
            Command::FillRects { color, rects } if *color == Paint::Token(token) => rects.len(),
            Command::FillTriangles { color, .. } if *color == Paint::Token(token) => 1,
            Command::Clip { commands, .. } => count_token_fills(commands, token),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. } => 0,
        })
        .sum()
}

fn click_label(
    palette: &mut Palette,
    area: Placement,
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
    label: &str,
) -> PaletteResponse {
    let frame = palette.draw(area, draw);
    let node = find_label(
        frame.semantic.as_ref().expect("semantic tree present"),
        label,
    )
    .expect("label present");
    let (x, y) = (
        node.rect.x + node.rect.width * 0.5,
        node.rect.y + node.rect.height * 0.5,
    );
    drop(palette.input(
        &pointer(PointerAction::Pressed(MouseButton::Primary), x, y),
        ctx,
        draw,
    ));
    palette.input(
        &pointer(PointerAction::Released(MouseButton::Primary), x, y),
        ctx,
        draw,
    )
}

fn placement() -> Placement {
    Placement {
        window_width: 960.0,
        window_height: 700.0,
        anchor: None,
    }
}

fn far_placement() -> Placement {
    Placement {
        window_width: 1200.0,
        window_height: 800.0,
        anchor: Some(Rect {
            x: 600.0,
            y: 240.0,
            width: 40.0,
            height: 12.0,
        }),
    }
}

fn draw_ctx(theme: &Theme) -> DrawContext<'_> {
    DrawContext {
        theme,
        measure: &HalfEm,
    }
}

#[test]
fn palette_rect_positions_centred_and_anchored() {
    let style = PaletteStyle::default();
    let width = dark_theme().length(style.width);
    let p_center = Placement {
        window_width: 1200.0,
        window_height: 800.0,
        anchor: None,
    };
    let c = palette_rect(p_center, width, style.max_height, 16.0);
    assert!(
        (c.x - 320.0).abs() < 0.01 && (c.y - 16.0).abs() < 0.01,
        "exact centred"
    );
    assert!(
        (c.width - 560.0).abs() < 0.01 && (c.height - 540.0).abs() < 0.01,
        "centred box uses preferred width and height"
    );
    let odd = Placement {
        window_width: 1201.0,
        ..p_center
    };
    let c = palette_rect(odd, width, style.max_height, 16.0);
    assert!((c.x - 320.0).abs() < 0.01, "on a whole pixel: {}", c.x);

    let anchor = Some(Rect {
        x: 100.0,
        y: 40.0,
        width: 120.0,
        height: 28.0,
    });
    let p_anchor = Placement {
        window_width: 1200.0,
        window_height: 800.0,
        anchor,
    };
    let a = palette_rect(p_anchor, width, style.max_height, 10.0);
    assert!(
        (a.y - 73.0).abs() < 0.01 && (a.x - 100.0).abs() < 0.01,
        "anchored gap"
    );
}

#[test]
fn palette_rect_clamps_small_and_tiny_windows() {
    let style = PaletteStyle::default();
    let width = dark_theme().length(style.width);
    let corner = Some(Rect {
        x: 380.0,
        y: 280.0,
        width: 50.0,
        height: 20.0,
    });
    let p_small = Placement {
        window_width: 400.0,
        window_height: 300.0,
        anchor: corner,
    };
    let clamped = palette_rect(p_small, width, style.max_height, 16.0);
    assert!(
        (clamped.width - 368.0).abs() < 0.01 && (clamped.height - 268.0).abs() < 0.01,
        "small window shrinks box by double margin"
    );
    assert!(
        clamped.x >= 0.0 && clamped.x + clamped.width <= 400.0,
        "clamped x"
    );
    assert!(
        clamped.y >= 0.0 && clamped.y + clamped.height <= 300.0,
        "clamped y"
    );

    let p_tiny = Placement {
        window_width: 32.0,
        window_height: 32.0,
        anchor: None,
    };
    let tiny = palette_rect(p_tiny, 560.0, 440.0, 16.0);
    assert!(
        (tiny.width - 32.0).abs() < 0.01 && (tiny.height - 32.0).abs() < 0.01,
        "usable==0"
    );
}

#[test]
fn search_prefix_and_backspace_scope_transitions() {
    let app_cmds = vec![AppCommand {
        shortcut: Some(String::from("Cmd+0")),
        ..app_cmd("view.reset", "Reset View")
    }];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 1_000);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    assert!(
        !palette.is_open() && palette.draw(placement(), &draw).commands.is_empty(),
        "closed palette draws no commands"
    );
    palette.open(None, &ctx);
    let frame = palette.draw(placement(), &draw);
    assert!(
        !frame.commands.is_empty() && frame.text_area.is_some(),
        "open palette draws surface and focused text area"
    );
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    assert!(
        find_role(sem, Role::TextField).is_some(),
        "open palette exposes a TextField semantic node"
    );
    assert!(
        palette
            .input(&named_key(NamedKey::Enter), &ctx, &draw)
            .effects
            .is_empty(),
        "empty Enter runs nothing"
    );

    let prefix = commit(&mut palette, ">", &ctx, &draw);
    assert_eq!(
        (palette.scope(), palette.query()),
        (Some(Scope::Commands), ""),
        "`>` selects Commands and strips prefix"
    );
    let changed = PaletteEffect::QueryChanged {
        scope: Some(Scope::Commands),
        query: String::new(),
    };
    assert!(prefix.effects.contains(&changed), "QueryChanged emitted");
    drop(palette.draw(placement(), &draw));
    assert!(
        palette
            .input(&named_key(NamedKey::Backspace), &ctx, &draw)
            .used,
        "Backspace consumed"
    );
    assert_eq!(palette.scope(), None, "Backspace clears scope");
}

#[test]
fn ime_preedit_holds_escape_and_commit_updates_query() {
    let app_cmds = vec![app_cmd("view.reset", "Reset View")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 1_000);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    let pre = TextEvent::Preedit {
        text: String::from("re"),
        cursor: Some((2, 2)),
    };
    drop(palette.text(&pre, &ctx, &draw));
    assert!(
        palette
            .input(&named_key(NamedKey::Escape), &ctx, &draw)
            .used,
        "IME Escape consumed"
    );
    assert!(
        palette.is_open(),
        "Escape during IME preedit keeps palette open"
    );
    drop(commit(&mut palette, "reset", &ctx, &draw));
    assert_eq!(palette.rows().len(), 1, "IME commit filters rows");
}

/// A provider with network whose "search as you type" is on.
fn web_lookup() -> SearchProvider {
    SearchProvider {
        plugin_id: String::from("net.search"),
        name: String::from("WebLookup"),
        manifest: manifest_with("net.search", vec![Permission::UserHosts]),
        bundled: false,
        installed_at: Timestamp(10),
        commands: vec![],
        search_as_you_type: true,
        status: ProviderStatus::Idle,
        refused: None,
    }
}

#[test]
fn pointer_click_guard_turn_off_banner_and_row_activation() {
    let app_cmds = vec![app_cmd("view.reset", "Reset View")];
    let providers = vec![web_lookup()];
    let sources = Sources {
        app_commands: &app_cmds,
        search_providers: &providers,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 1_000);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "reset", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let row = find_label(
        frame.semantic.as_ref().expect("semantic tree present"),
        "Reset View",
    )
    .expect("Reset View row present");
    let (rx, ry) = (
        row.rect.x + row.rect.width * 0.5,
        row.rect.y + row.rect.height * 0.5,
    );
    let stray = palette.input(
        &pointer(PointerAction::Released(MouseButton::Primary), rx, ry),
        &ctx,
        &draw,
    );
    assert!(
        stray.used && stray.effects.is_empty(),
        "stray release ignored"
    );

    let off = click_label(&mut palette, placement(), &ctx, &draw, "Turn off");
    let disable = PaletteEffect::DisableSearchAsYouType {
        plugin: String::from("net.search"),
    };
    assert!(off.effects.contains(&disable), "Turn off disables sayt");

    let clicked = click_label(&mut palette, placement(), &ctx, &draw, "Reset View");
    let act = PaletteAction::RunAppCommand {
        command: String::from("view.reset"),
        arguments: None,
    };
    assert!(
        clicked.effects.contains(&PaletteEffect::Activate(act)) && !palette.is_open(),
        "clicking row activates command and closes palette"
    );
}

#[test]
fn pointer_and_touch_outside_close_palette() {
    let app_cmds = vec![app_cmd("view.reset", "Reset View")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 1_000);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    let out = palette.input(
        &pointer(PointerAction::Pressed(MouseButton::Primary), 2.0, 2.0),
        &ctx,
        &draw,
    );
    assert!(
        out.used && out.effects.contains(&PaletteEffect::Close),
        "outside click closes"
    );

    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    let touch = Input::Touch(TouchEvent {
        finger: 1,
        point: Point { x: 2.0, y: 2.0 },
        phase: TouchPhase::Started,
    });
    assert!(
        palette
            .input(&touch, &ctx, &draw)
            .effects
            .contains(&PaletteEffect::Close),
        "touch closes"
    );
}

#[test]
fn enter_wait_resolves_on_catalog_answer_escape_or_deadline() {
    let app_cmds = vec![app_cmd("cmd.a", "Alpha"), app_cmd("cmd.b", "Alpine")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let t0 = 10_000_000_000;
    let ctx0 = qctx(&sources, &history, t0);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx0);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "alp", &ctx0, &draw));
    palette.set_pending_catalogs(vec![String::from("cat.slow")]);
    assert!(
        palette
            .input(&named_key(NamedKey::Enter), &ctx0, &draw)
            .effects
            .is_empty(),
        "Enter waits while catalog is pending"
    );
    assert!(palette.is_waiting_for_catalogs(), "waiting active");
    assert!(
        palette
            .catalog_answered("cat.slow", &ctx0)
            .contains(&PaletteEffect::Close),
        "last pending catalog answering fires top row and closes palette"
    );

    palette.open(None, &ctx0);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "alp", &ctx0, &draw));
    palette.set_pending_catalogs(vec![String::from("cat.slow")]);
    drop(palette.input(&named_key(NamedKey::Enter), &ctx0, &draw));
    let rep = palette.input(
        &key_event(KeyName::Named(NamedKey::Escape), KeyState::Repeated),
        &ctx0,
        &draw,
    );
    assert!(
        rep.used && palette.is_waiting_for_catalogs(),
        "repeated Escape keeps waiting"
    );
    let esc = palette.input(&named_key(NamedKey::Escape), &ctx0, &draw);
    assert!(
        esc.used && esc.redraw && palette.is_open() && !palette.is_waiting_for_catalogs(),
        "pressed Escape cancels catalog wait while keeping palette open"
    );

    drop(palette.input(&named_key(NamedKey::Enter), &ctx0, &draw));
    let late = qctx(&sources, &history, t0 + crate::CATALOG_WAIT_TIMEOUT_NANOS);
    assert!(
        palette.tick(&late).contains(&PaletteEffect::Close),
        "deadline resolves wait"
    );
}

#[test]
fn arrow_selection_locks_to_row_id_across_refresh() {
    let app_cmds = vec![app_cmd("cmd.a", "Alpha"), app_cmd("cmd.b", "Alpine")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 1_000);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "alp", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    assert_eq!(
        palette.selected_row().map(|r| r.title.as_str()),
        Some("Alpine"),
        "ArrowDown moves"
    );
    palette.refresh(&ctx);
    assert_eq!(
        palette.selected_row().map(|r| r.title.as_str()),
        Some("Alpine"),
        "keeps RowId"
    );
}

#[test]
fn form_drill_in_previews_contained_and_skips_uncontained() {
    let adds = vec![
        add_plugin(
            "achart.rsi",
            "RSI",
            vec![Permission::Storage],
            PanePlace::New,
        ),
        add_plugin(
            "net.sig",
            "NetSignal",
            vec![Permission::UserHosts],
            PanePlace::Price,
        ),
    ];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "rsi", &ctx, &draw));
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        matches!(palette.level(), PaletteLevel::Form { .. }),
        "drills into Form"
    );
    let previewed = enter.effects.iter().any(
        |e| matches!(e, PaletteEffect::UpdatePreview { plugin, .. } if plugin == "achart.rsi"),
    );
    assert!(previewed, "contained emits preview");
    assert_eq!(
        palette.undo_pressed(),
        vec![PaletteEffect::AbandonPreview],
        "undo abandons"
    );
    assert!(
        palette.before_external_edit().is_empty(),
        "no duplicate abandon"
    );

    let confirm = click_label(&mut palette, placement(), &ctx, &draw, "Add");
    let added = confirm.effects.iter().any(|e| matches!(e, PaletteEffect::Activate(PaletteAction::AddPlugin { plugin, .. }) if plugin == "achart.rsi"));
    assert!(added && !palette.is_open(), "Add confirms and closes");
}

#[test]
fn non_contained_add_form_skips_preview_and_escape_returns_to_search() {
    let adds = vec![add_plugin(
        "net.sig",
        "NetSignal",
        vec![Permission::UserHosts],
        PanePlace::Price,
    )];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "netsignal", &ctx, &draw));
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(enter.effects.is_empty(), "non-contained never previews");
    let back = palette.input(&named_key(NamedKey::Escape), &ctx, &draw);
    assert!(
        matches!(palette.level(), PaletteLevel::Search) && back.effects.is_empty(),
        "Escape leaves non-contained form and returns to search"
    );
}

#[test]
fn ask_session_problem_follow_up_and_reopen_thread() {
    let asks = vec![ask_provider(
        "ai.analyst",
        "Analyst",
        vec![Permission::UserHosts],
        AskSharing::Chart,
    )];
    let sources = Sources {
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };
    let env = PlanEnvironment::default();

    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "setup rsi", &ctx, &draw));
    let submit = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        matches!(
            submit.effects.as_slice(),
            [PaletteEffect::SubmitAsk { thread: 1, .. }]
        ),
        "first Ask submission starts conversation thread 1"
    );

    let prob = AskAnswer::Problem {
        problem: Problem::Failed,
        message: String::from("rate limit"),
    };
    palette.receive_ask_answer(prob, &env);
    assert!(
        matches!(palette.level(), PaletteLevel::Ask(s) if s.problem.is_some()),
        "problem shown"
    );

    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "change period", &ctx, &draw));
    let follow = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        matches!(
            follow.effects.as_slice(),
            [PaletteEffect::SubmitAsk { thread: 1, .. }]
        ),
        "follow-up reuses conversation thread 1 while palette stays open"
    );

    palette.open(Some(Scope::Ask), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "fresh", &ctx, &draw));
    let next = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        matches!(next.effects.as_slice(), [PaletteEffect::SubmitAsk { thread, .. }] if *thread > 1),
        "new thread"
    );
}

fn rsi_plan_plugin() -> PlanPlugin {
    PlanPlugin {
        id: String::from("achart.rsi"),
        name: String::from("RSI"),
        manifest: manifest_with("achart.rsi", vec![]),
        schema: indicator_schema(),
        commands: Vec::new(),
    }
}

fn sample_ask_plan() -> AskAnswer {
    AskAnswer::Answer {
        text: String::from("Plan."),
        plan: Some(vec![
            PlanStep::Command {
                command: String::from("view.reset"),
                arguments: None,
            },
            PlanStep::Add {
                plugin: String::from("achart.rsi"),
                inputs: Settings::new().with("period", Setting::Int(14)),
                place: PanePlace::New,
            },
        ]),
    }
}

#[test]
fn ask_plan_edit_and_run_emits_run_plan() {
    let flags = CommandFlags {
        undoable: true,
        plannable: true,
        sensitive: false,
        toggle: false,
    };
    let app_cmds = vec![AppCommand {
        command: command_with("view.reset", "Reset View", flags),
        shortcut: None,
        toggled_on: None,
    }];
    let adds = vec![add_plugin("achart.rsi", "RSI", vec![], PanePlace::New)];
    let asks = vec![ask_provider(
        "ai.analyst",
        "Analyst",
        vec![Permission::UserHosts],
        AskSharing::Chart,
    )];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "setup", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));

    let plan_cmds = vec![app_cmds[0].command.clone()];
    let plan_plugins = vec![rsi_plan_plugin()];
    let env = PlanEnvironment {
        app_commands: &plan_cmds,
        plugins: &plan_plugins,
        chart_nodes: &[],
    };
    palette.receive_ask_answer(sample_ask_plan(), &env);

    drop(click_label(&mut palette, placement(), &ctx, &draw, "Edit"));
    let in_form = matches!(
        palette.level(),
        PaletteLevel::Form {
            return_to_ask: Some(_),
            ..
        }
    );
    assert!(in_form, "Edit opens Form");
    let update = click_label(&mut palette, placement(), &ctx, &draw, "Update step");
    drop(update);
    let run = click_label(&mut palette, placement(), &ctx, &draw, "Run 2 steps");
    let ran = run
        .effects
        .iter()
        .any(|e| matches!(e, PaletteEffect::RunPlan { steps, .. } if steps.len() == 2));
    assert!(ran && !palette.is_open(), "RunPlan closes palette");
}

#[test]
fn frame_geometry_and_clip_inset_match_theme_padding() {
    let adds = vec![add_plugin("achart.rsi", "RSI", vec![], PanePlace::New)];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };
    assert!(
        format!("{draw:?}").contains("DrawContext"),
        "DrawContext Debug"
    );

    let mut palette = Palette::new();
    assert!(!palette.show_plugin_ids(), "show_plugin_ids starts false");
    palette.set_show_plugin_ids(true);
    assert!(palette.show_plugin_ids(), "show_plugin_ids toggles true");
    palette.open(Some(Scope::Add), &ctx);
    assert_eq!(palette.selected_index(), None, "empty selected_index None");

    let frame = palette.draw(placement(), &draw);
    let pad = theme.length(LengthToken::MediumSpace);
    let ta = frame.text_area.expect("text_area present");
    assert!(
        ta.field.x >= frame.rect.x + pad && ta.field.x < frame.rect.x + frame.rect.width,
        "focused text field horizontal position stays inside padded palette bounds"
    );
    assert!(
        (ta.field.y - (frame.rect.y + pad)).abs() < 8.0,
        "y = inner.y + local.y"
    );
    let clip = frame
        .commands
        .iter()
        .find_map(|c| match c {
            Command::Clip { offset, rect, .. } => Some((*offset, *rect)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. } => None,
        })
        .expect("Clip");
    assert!(
        (clip.0.x - (frame.rect.x + pad)).abs() < 0.01
            && (clip.0.y - (frame.rect.y + pad)).abs() < 0.01,
        "offset"
    );
    assert!(
        (clip.1.width - (frame.rect.width - 2.0 * pad)).abs() < 0.01,
        "inner width"
    );
    assert!(
        (clip.1.height - (frame.rect.height - 2.0 * pad)).abs() < 0.01,
        "inner height"
    );
}

#[test]
fn close_and_external_edit_abandon_active_preview_only_when_active() {
    let adds = vec![add_plugin("achart.rsi", "RSI", vec![], PanePlace::New)];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "rsi", &ctx, &draw));
    assert_eq!(palette.query(), "rsi", "query accessor");
    assert_eq!(palette.selected_index(), Some(0), "matched selects 0");
    assert!(
        palette
            .input(&named_key(NamedKey::Enter), &ctx, &draw)
            .redraw,
        "drills into Form"
    );
    assert_eq!(
        palette.before_external_edit(),
        vec![PaletteEffect::AbandonPreview],
        "external edit abandons active form preview"
    );
    assert_eq!(
        palette.close(),
        vec![PaletteEffect::Close],
        "close without active preview"
    );

    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "rsi", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    assert_eq!(
        palette.close(),
        vec![PaletteEffect::AbandonPreview, PaletteEffect::Close],
        "close with active preview abandons first"
    );
}

#[test]
fn arrow_and_page_navigation_wrap_and_clamp_selection() {
    let app_cmds: Vec<AppCommand> = ["A0", "A1", "A2", "A3"]
        .into_iter()
        .enumerate()
        .map(|(i, t)| app_cmd(&format!("c.{i}"), t))
        .collect();
    let mut history = History::new();
    for i in 0_i64..4 {
        assert!(
            history.record(
                &RowId::app_command(&format!("c.{i}")),
                Sensitivity::Normal,
                Timestamp(100 + i)
            ),
            "history records sample command for navigation test"
        );
    }
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let ctx = qctx(&sources, &history, 200);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::with_style(PaletteStyle {
        max_group_rows: 2,
        ..PaletteStyle::default()
    });
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    let up = palette.input(&named_key(NamedKey::ArrowUp), &ctx, &draw);
    assert!(
        up.used && up.redraw && palette.selected_index() == Some(3),
        "ArrowUp from unselected wraps to last row"
    );
    let dn = palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw);
    assert!(
        dn.redraw && palette.selected_index() == Some(0),
        "Down wraps"
    );
    let up2 = palette.input(&named_key(NamedKey::ArrowUp), &ctx, &draw);
    assert!(
        up2.redraw && palette.selected_index() == Some(3),
        "Up wraps"
    );
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::PageDown), &ctx, &draw));
    assert_eq!(palette.selected_index(), Some(2), "PageDown +2");
    drop(palette.input(&named_key(NamedKey::PageDown), &ctx, &draw));
    assert_eq!(palette.selected_index(), Some(3), "PageDown clamps");
    drop(palette.input(&named_key(NamedKey::PageUp), &ctx, &draw));
    assert_eq!(palette.selected_index(), Some(1), "PageUp -2");

    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    assert_eq!(palette.selected_index(), Some(0), "Down from None -> 0");
    let rep_key = key_event(KeyName::Named(NamedKey::Enter), KeyState::Repeated);
    let rep = palette.input(&rep_key, &ctx, &draw);
    assert!(rep.used && rep.effects.is_empty(), "repeated Enter ignored");
}

#[test]
fn backspace_scope_guard_and_sensitive_footer() {
    let sens = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    let app_cmds = vec![
        app_cmd("c.0", "A0"),
        AppCommand {
            command: command_with("c.4", "A4", sens),
            shortcut: None,
            toggled_on: None,
        },
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 200);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "a", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Backspace), &ctx, &draw));
    assert_eq!(
        palette.scope(),
        Some(Scope::Commands),
        "non-empty keeps scope"
    );
    let clear = palette.input(&named_key(NamedKey::Backspace), &ctx, &draw);
    assert!(
        clear.used && clear.redraw && !clear.effects.is_empty(),
        "empty clears"
    );

    drop(commit(&mut palette, "a4", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let sens_f = palette.draw(placement(), &draw);
    assert!(
        find_label(
            sens_f.semantic.as_ref().expect("semantic tree present"),
            "Sensitive command"
        )
        .is_some(),
        "sensitive command footer warning is shown when selected"
    );
}

#[test]
fn wait_footer_and_wait_cancelling_key_distinction() {
    let app_cmds = vec![app_cmd("c.0", "A0")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 200);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "a0", &ctx, &draw));
    palette.set_pending_catalogs(vec![String::from("cat.a")]);
    let w_enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        w_enter.used && w_enter.redraw && palette.is_waiting_for_catalogs(),
        "Enter enters catalog wait when pending catalogs exist"
    );
    let wf = palette.draw(placement(), &draw);
    assert!(
        find_label(
            wf.semantic.as_ref().expect("semantic tree present"),
            "Waiting for sources"
        )
        .is_some(),
        "waiting footer notice is displayed while catalogs load"
    );
    drop(palette.input(&key_press(KeyName::Other), &ctx, &draw));
    assert!(
        palette.is_waiting_for_catalogs(),
        "KeyName::Other keeps waiting"
    );
    drop(palette.input(
        &key_press(KeyName::Character(String::from("z"))),
        &ctx,
        &draw,
    ));
    assert!(
        !palette.is_waiting_for_catalogs(),
        "character key cancels wait"
    );
}

fn multi_group_sources() -> (Vec<AppCommand>, Vec<crate::rows::AddPlugin>) {
    let app_cmds = vec![
        AppCommand {
            shortcut: Some(String::from("G")),
            toggled_on: Some(true),
            ..app_cmd("cmd.grid", "Grid Toggle")
        },
        app_cmd("cmd.grid2", "Grid Reset"),
    ];
    let adds = vec![add_plugin(
        "achart.grid",
        "Grid Ind",
        vec![],
        PanePlace::New,
    )];
    (app_cmds, adds)
}

#[test]
fn multi_group_lists_headings_selection_and_secondary_click() {
    let (app_cmds, adds) = multi_group_sources();
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let built = build_rows(None, "grid", &ctx);
    assert!(built.len() == 3 && built.key(0).is_some(), "Rows trait");

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    let toggle = find_label(sem, "Grid Toggle").expect("the toggle's row");
    let add = find_label(sem, "Grid Ind").expect("the add row");
    assert!(
        toggle.states.checked == Some(true)
            && toggle.value == "G"
            && add.value == "Configure inputs",
        "an on toggle is checked with its key, and a hint is the row's value"
    );
    let counts = (count_label(sem, "Commands"), count_label(sem, "Add"));
    assert_eq!(counts, (1, 1), "each group heading appears once");
    assert_eq!(
        count_token_fills(&frame.commands, ColorToken::PaletteSelectedRow),
        1,
        "one PaletteSelectedRow fill"
    );
    let scroll = find_role(sem, Role::ScrollArea).expect("Scroll").rect;
    let footer = find_label(sem, "Esc Clear").expect("the footer").rect;
    let padding = theme.length(LengthToken::MediumSpace) + theme.length(LengthToken::FocusWidth);
    let gap = frame.rect.y + frame.rect.height - (footer.y + footer.height + padding);
    assert!(
        footer.y > scroll.y + scroll.height && gap.abs() < 0.01,
        "the scroll area fits its three rows, the footer follows, and the box ends under it"
    );

    let r = frame.rect;
    let sec = pointer(
        PointerAction::Pressed(MouseButton::Secondary),
        r.x + 10.0,
        r.y + 10.0,
    );
    assert!(
        palette.input(&sec, &ctx, &draw).used && palette.is_open(),
        "secondary click inside palette is consumed without closing"
    );
    let btn = click_label(&mut palette, placement(), &ctx, &draw, "Grid Toggle");
    let act = PaletteAction::RunAppCommand {
        command: String::from("cmd.grid"),
        arguments: None,
    };
    assert!(
        btn.effects.contains(&PaletteEffect::Activate(act)),
        "clicking multi-group row activates command"
    );
}

#[test]
fn clicking_outside_each_edge_closes_with_redraw() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    let rect = palette.draw(placement(), &draw).rect;
    for (ox, oy) in [
        (rect.x - 5.0, rect.y + 10.0),
        (rect.x + rect.width + 5.0, rect.y + 10.0),
        (rect.x + 10.0, rect.y - 5.0),
        (rect.x + 10.0, rect.y + rect.height + 5.0),
    ] {
        palette.open(None, &ctx);
        drop(palette.draw(placement(), &draw));
        let click = pointer(PointerAction::Pressed(MouseButton::Primary), ox, oy);
        let out = palette.input(&click, &ctx, &draw);
        assert!(
            out.used && out.redraw && !palette.is_open(),
            "outside closes"
        );
    }
}

#[test]
fn far_anchor_single_group_list_and_touch_translate_coords() {
    let app_cmds = vec![
        app_cmd("cmd.grid", "Grid Toggle"),
        app_cmd("cmd.grid2", "Grid Reset"),
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let far = far_placement();

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(far, &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let f2 = palette.draw(far, &draw);
    let sem2 = f2.semantic.as_ref().expect("semantic tree present");
    assert!(
        find_role(sem2, Role::List).is_some(),
        "single group renders List"
    );
    let r2 = find_label(sem2, "Grid Toggle").expect("Grid Toggle row present");
    let pt = Point::new(
        r2.rect.x + r2.rect.width * 0.5,
        r2.rect.y + r2.rect.height * 0.5,
    );
    let ended = Input::Touch(TouchEvent {
        finger: 1,
        point: pt,
        phase: TouchPhase::Ended,
    });
    let stray = palette.input(&ended, &ctx, &draw);
    assert!(
        stray.used && stray.effects.is_empty(),
        "stray touch ignored"
    );
    let started = Input::Touch(TouchEvent {
        finger: 1,
        point: pt,
        phase: TouchPhase::Started,
    });
    drop(palette.input(&started, &ctx, &draw));
    let tap = palette.input(&ended, &ctx, &draw);
    assert!(
        tap.used && tap.effects.contains(&PaletteEffect::Close),
        "touch press and release on row activates and closes palette"
    );
}

#[test]
fn far_anchor_wheel_scrolls_overflowing_scroll_area() {
    let app_cmds = vec![
        app_cmd("cmd.grid", "Grid Toggle"),
        app_cmd("cmd.grid2", "Grid Reset"),
    ];
    let adds = vec![add_plugin(
        "achart.grid",
        "Grid Ind",
        vec![],
        PanePlace::New,
    )];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };
    let far = Placement {
        window_width: 1200.0,
        window_height: 800.0,
        anchor: Some(Rect {
            x: 600.0,
            y: 240.0,
            width: 40.0,
            height: 12.0,
        }),
    };

    let mut small = Palette::with_style(PaletteStyle {
        max_height: 150.0,
        ..PaletteStyle::default()
    });
    small.open(None, &ctx);
    drop(small.draw(far, &draw));
    drop(commit(&mut small, "grid", &ctx, &draw));
    let f3 = small.draw(far, &draw);
    let sc = find_role(
        f3.semantic.as_ref().expect("semantic tree present"),
        Role::ScrollArea,
    )
    .expect("ScrollArea present");
    let wpt = Point::new(
        sc.rect.x + sc.rect.width * 0.5,
        sc.rect.y + sc.rect.height * 0.5,
    );
    let wh = Input::Wheel(WheelEvent {
        point: wpt,
        delta: WheelDelta::Pixels { x: 0.0, y: -40.0 },
        modifiers: Modifiers::default(),
    });
    let wheel = small.input(&wh, &ctx, &draw);
    assert!(
        wheel.used && wheel.redraw,
        "wheel over far-anchored ScrollArea scrolls"
    );
}

#[test]
fn app_command_form_validates_and_submits_arguments() {
    let param_cmd = |id, title| AppCommand {
        command: command_with(id, title, CommandFlags::default())
            .with_parameters(indicator_schema()),
        shortcut: None,
        toggled_on: None,
    };
    let app_cmds = vec![
        param_cmd("app.first", "First"),
        param_cmd("app.second", "Second App"),
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "second app", &ctx, &draw));
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(enter.used && enter.redraw, "enters app form");
    assert!(
        matches!(palette.level(), PaletteLevel::Form { state, .. } if state.title() == "Second App"),
        "app command form displays command title"
    );
    let ff = palette.draw(placement(), &draw);
    let sc = find_role(
        ff.semantic.as_ref().expect("semantic tree present"),
        Role::ScrollArea,
    )
    .expect("form ScrollArea present");
    assert!(
        // Far below the 540 the box may take: two fields' rows of `size.control` and the
        // form's buttons.
        sc.rect.height < 150.0 && ff.rect.height < 250.0,
        "the form's scroll area and the box fit its two fields: {} {}",
        sc.rect.height,
        ff.rect.height
    );
    drop(palette.input(&key_press(KeyName::Other), &ctx, &draw));
    assert!(
        matches!(palette.level(), PaletteLevel::Form { .. }),
        "non-Escape stays"
    );
    let run = click_label(&mut palette, placement(), &ctx, &draw, "Run");
    let matched = run.effects.iter().any(|e| {
        matches!(e, PaletteEffect::Activate(PaletteAction::RunAppCommand { command, arguments: Some(_) }) if command == "app.second")
    });
    assert!(matched, "app cmd form submits args");
}

#[test]
fn command_chevron_opens_keys_but_locked_commands_cannot_capture_or_reset() {
    let flags = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    let commands = [AppCommand {
        command: command_with("view.reset", "Reset View", flags),
        shortcut: None,
        toggled_on: None,
    }];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.set_locked_commands(vec!["view.reset".into()]);
    assert!(!palette.locked_command("view.other"));
    palette.open(Some(Scope::Commands), &ctx);
    drop(commit(&mut palette, "reset", &ctx, &draw));
    let original = palette
        .rows()
        .iter()
        .find(|row| row.title == "Reset View")
        .unwrap()
        .clone();
    let frame = palette.draw(placement(), &draw);
    let row = find_label(frame.semantic.as_ref().unwrap(), "Reset View")
        .unwrap()
        .rect;
    let chevron = (
        row.x + row.width - row.height * 0.5,
        row.y + row.height * 0.5,
    );
    let opened = click_point(&mut palette, chevron, &ctx, &draw);
    assert!(opened.effects.is_empty());
    assert_eq!(palette.selected_row().unwrap().hint, "App key");
    assert!(!palette.selected_row().unwrap().sensitive);
    let run = palette.rows().last().unwrap();
    assert_eq!(run.id, original.id);
    assert!(run.sensitive);
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(enter.effects.is_empty() && !palette.capturing_keys());
    assert_eq!(
        palette
            .rows()
            .iter()
            .map(|row| row.title.as_str())
            .collect::<Vec<_>>(),
        ["Keys", "Run"]
    );
}

#[test]
fn shortcut_conflicts_keep_the_current_owner_unless_the_user_selects_take() {
    let commands = [app_cmd("view.reset", "Reset View")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "reset", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert_eq!(palette.selected_row().unwrap().hint, "Unbound");
    let owner = crate::CommandOwner::Plugin("grid".into());
    let conflict = KeyFeedback::Conflict {
        edit: Box::new(KeyEdit::Reset),
        chord: "Ctrl+0".into(),
        other: (owner.clone(), "toggle".into(), "Toggle Grid".into()),
    };
    palette.key_feedback(conflict.clone());
    assert_eq!(palette.selected_row().unwrap().title, "Keep on Toggle Grid");
    let PaletteLevel::Command(level) = palette.level() else {
        panic!("expected command level");
    };
    assert_eq!(level.pending(), Some((&KeyEdit::Reset, &owner, "toggle")));
    let keep = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(keep.effects.is_empty() && !palette.capturing_keys());
    assert_eq!(palette.selected_row().unwrap().hint, "Unbound");
    palette.key_feedback(conflict);
    drop(palette.input(&named_key(NamedKey::ArrowUp), &ctx, &draw));
    let take = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert_eq!(take.effects, [PaletteEffect::Rebind(KeyEdit::Take)]);
}

#[test]
fn capture_treats_only_plain_backspace_as_remove_and_escape_restores_the_shortcut() {
    let commands = [AppCommand {
        shortcut: Some("Cmd+0".into()),
        ..app_cmd("view.reset", "Reset View")
    }];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "reset", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert_eq!(palette.selected_row().unwrap().hint, "Cmd+0");
    assert_eq!(palette.rows().last().unwrap().title, "Reset keys");
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    assert!(palette.capturing_keys());
    assert_eq!(palette.rows().len(), 1);
    assert_eq!(palette.selected_row().unwrap().hint, "Press keys");
    let frame = palette.draw(placement(), &draw);
    let root = frame.semantic.as_ref().unwrap();
    assert!(find_label(root, "Esc Cancel").is_some());
    assert!(find_label(root, "Esc Back").is_none());
    let shifted = KeyEvent {
        key: KeyName::Named(NamedKey::Backspace),
        unmodified: KeyName::Named(NamedKey::Backspace),
        state: KeyState::Pressed,
        modifiers: Modifiers::SHIFT,
    };
    let bind = palette.input(&Input::Key(shifted.clone()), &ctx, &draw);
    assert_eq!(
        bind.effects,
        [PaletteEffect::Rebind(KeyEdit::Bind(shifted))]
    );
    palette.key_feedback(KeyFeedback::Refused("Reserved".into()));
    assert!(palette.capturing_keys());
    assert_eq!(palette.selected_row().unwrap().hint, "Reserved");
    let remove = palette.input(&named_key(NamedKey::Backspace), &ctx, &draw);
    assert_eq!(remove.effects, [PaletteEffect::Rebind(KeyEdit::Remove)]);
    drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
    assert!(!palette.capturing_keys());
    assert_eq!(palette.selected_row().unwrap().hint, "Cmd+0");
}

#[test]
fn an_external_edit_does_not_undo_a_shortcut() {
    let commands = [app_cmd("view.reset", "Reset View")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };
    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "reset", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    palette.key_feedback(KeyFeedback::Refused("App key".into()));
    assert!(
        !palette.capturing_keys(),
        "refusing Reset must not start capture"
    );
    palette.key_feedback(KeyFeedback::Saved {
        shortcut: None,
        message: "Removed keys".into(),
        undo: true,
    });
    assert!(palette.before_external_edit().is_empty());
    assert_eq!(
        palette.undo_pressed(),
        [PaletteEffect::Rebind(KeyEdit::Undo)]
    );
}

#[test]
fn plugin_command_form_matches_owner_and_submits_arguments() {
    let mk_plug = |pid, cid, title, ts| PluginCommand {
        plugin_id: String::from(pid),
        plugin_name: String::from(pid),
        manifest: manifest_with(pid, vec![]),
        bundled: false,
        installed_at: Timestamp(ts),
        command: command_with(cid, title, CommandFlags::default())
            .with_parameters(indicator_schema()),
        shortcut: None,
        toggled_on: None,
    };
    let plug_cmds = vec![
        mk_plug("p.one", "exec", "Wrong P1", 1),
        mk_plug("p.two", "exec", "Plug Execute", 2),
    ];
    let sources = Sources {
        plugin_commands: &plug_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "plug execute", &ctx, &draw));
    let original = palette.selected_row().unwrap().action.clone();
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert_eq!(palette.selected_row().unwrap().title, "Keys");
    assert_eq!(palette.rows().last().unwrap().title, "p.two");
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    assert_eq!(palette.selected_row().unwrap().action, original);
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    assert!(
        matches!(palette.level(), PaletteLevel::Form { state, .. } if state.title() == "Plug Execute"),
        "plugin command form displays command title"
    );
    let run = click_label(&mut palette, placement(), &ctx, &draw, "Run");
    let matched = run.effects.iter().any(|e| {
        matches!(e, PaletteEffect::Activate(PaletteAction::RunPluginCommand { plugin, command, arguments: Some(_) }) if plugin == "p.two" && command == "exec")
    });
    assert!(matched, "plugin cmd form submits args");
}

#[test]
fn ask_second_provider_timeout_and_plan_place_edit() {
    let adds = vec![add_plugin("achart.rsi", "RSI", vec![], PanePlace::New)];
    let asks = vec![
        ask_provider("ai.one", "OneAI", vec![], AskSharing::QuestionOnly),
        ask_provider("ai.two", "TwoAI", vec![], AskSharing::QuestionOnly),
    ];
    let sources = Sources {
        add_plugins: &adds,
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "help", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let go = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(go.used && go.redraw, "Ask submit used+redraw");
    let is_two = matches!(palette.level(), PaletteLevel::Ask(s) if s.provider_name == "TwoAI" && s.problem.is_none());
    assert!(is_two, "2nd provider selected");
    palette.ask_timed_out();
    let timed =
        matches!(palette.level(), PaletteLevel::Ask(s) if !s.loading && s.problem.is_some());
    assert!(timed, "timeout sets problem");

    let plan_plugins = vec![rsi_plan_plugin()];
    let env = PlanEnvironment {
        app_commands: &[],
        plugins: &plan_plugins,
        chart_nodes: &[],
    };
    let step = PlanStep::Add {
        plugin: String::from("achart.rsi"),
        inputs: Settings::new().with("period", Setting::Int(14)),
        place: PanePlace::New,
    };
    let ans = AskAnswer::Answer {
        text: String::from("ok"),
        plan: Some(vec![step]),
    };
    palette.receive_ask_answer(ans, &env);
    for btn in ["Edit", "Price pane", "Update step"] {
        drop(click_label(&mut palette, placement(), &ctx, &draw, btn));
    }
    let updated = matches!(palette.level(), PaletteLevel::Ask(s) if s.plan.as_ref().expect("checked plan present").steps[0].title.contains("price pane"));
    assert!(updated, "edited Add step updates title");
}

#[test]
fn ask_enter_matches_sorted_displayed_top_provider_not_unsorted_first() {
    let mut online_newer = ask_provider(
        "ai.online",
        "OnlineAI",
        vec![Permission::UserHosts],
        AskSharing::Chart,
    );
    online_newer.installed_at = Timestamp(50);
    let mut local_older = ask_provider("ai.local", "LocalAI", vec![], AskSharing::Chart);
    local_older.installed_at = Timestamp(10);
    // Online provider is listed first in the unsorted input slice, yet older local provider sorts first.
    let asks = vec![online_newer, local_older];
    let sources = Sources {
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "explain volume", &ctx, &draw));
    assert_eq!(
        palette.rows()[0].id,
        RowId::ask("ai.local"),
        "older local Ask provider is displayed at row 0"
    );
    let submit = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        submit.used && submit.redraw,
        "pressing Enter in Ask scope consumes the key and requests a redraw"
    );
    assert!(
        matches!(
            submit.effects.as_slice(),
            [PaletteEffect::SubmitAsk { plugin, .. }] if plugin == "ai.local"
        ),
        "pressing Enter submits to the displayed top Ask provider instead of unsorted ask_providers[0]"
    );
}

fn label_center(frame: &PaletteFrame, label: &str) -> (f32, f32) {
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    let node = find_label(sem, label).expect("label present");
    (
        node.rect.x + node.rect.width * 0.5,
        node.rect.y + node.rect.height * 0.5,
    )
}

#[test]
fn single_group_list_drag_off_cancels_activation() {
    let cmds = vec![
        app_cmd("cmd.grid_a", "Grid Alpha"),
        app_cmd("cmd.grid_b", "Grid Beta"),
    ];
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let pt_a = label_center(&frame, "Grid Alpha");
    let pt_b = label_center(&frame, "Grid Beta");

    drop(palette.input(
        &pointer(PointerAction::Pressed(MouseButton::Primary), pt_a.0, pt_a.1),
        &ctx,
        &draw,
    ));
    let dragged = palette.input(
        &pointer(
            PointerAction::Released(MouseButton::Primary),
            pt_b.0,
            pt_b.1,
        ),
        &ctx,
        &draw,
    );
    assert!(
        dragged.effects.is_empty() && palette.is_open(),
        "releasing after dragging onto another row cancels activation"
    );

    // Pressing and releasing row 1 (Grid Beta) activates Grid Beta, verifying exact row lookup.
    drop(palette.input(
        &pointer(PointerAction::Pressed(MouseButton::Primary), pt_b.0, pt_b.1),
        &ctx,
        &draw,
    ));
    let activated_b = palette.input(
        &pointer(
            PointerAction::Released(MouseButton::Primary),
            pt_b.0,
            pt_b.1,
        ),
        &ctx,
        &draw,
    );
    let expected_b = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.grid_b"),
        arguments: None,
    });
    assert!(
        activated_b.effects.contains(&expected_b) && !palette.is_open(),
        "pressing and releasing second list row activates that specific row"
    );
}

#[test]
fn single_group_list_refresh_while_pressed_resolves_by_row_id() {
    let initial_cmds = vec![
        app_cmd("cmd.grid_a", "Grid Alpha"),
        app_cmd("cmd.grid_b", "Grid Beta"),
    ];
    let initial_sources = Sources {
        app_commands: &initial_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let initial_ctx = qctx(&initial_sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &initial_ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &initial_ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let pt_a = label_center(&frame, "Grid Alpha");

    drop(palette.input(
        &pointer(PointerAction::Pressed(MouseButton::Primary), pt_a.0, pt_a.1),
        &initial_ctx,
        &draw,
    ));
    let shifted_cmds = vec![
        app_cmd("cmd.grid_exact", "grid"),
        app_cmd("cmd.grid_a", "Grid Alpha"),
        app_cmd("cmd.grid_b", "Grid Beta"),
    ];
    let shifted_sources = Sources {
        app_commands: &shifted_cmds,
        ..Sources::default()
    };
    let shifted_ctx = qctx(&shifted_sources, &history, 100);
    palette.refresh(&shifted_ctx);
    assert_eq!(
        (palette.rows()[0].id.as_str(), palette.rows()[1].id.as_str()),
        ("cmd:app:cmd.grid_exact", "cmd:app:cmd.grid_a"),
        "refresh prepended exact match and shifted pressed row to index 1"
    );
    let released = palette.input(
        &pointer(
            PointerAction::Released(MouseButton::Primary),
            pt_a.0,
            pt_a.1,
        ),
        &shifted_ctx,
        &draw,
    );
    let expected = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.grid_a"),
        arguments: None,
    });
    assert!(
        released.effects.contains(&expected),
        "release after refresh activates the originally pressed RowId rather than index 0"
    );
}

#[test]
fn non_contained_add_form_confirms_immediately_on_enter() {
    let adds = vec![add_plugin(
        "net.sig",
        "NetSignal",
        vec![Permission::UserHosts],
        PanePlace::Price,
    )];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "netsignal", &ctx, &draw));
    let opened = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        opened.effects.is_empty() && matches!(palette.level(), PaletteLevel::Form { .. }),
        "first Enter opens non-contained Add form without preview"
    );
    let confirmed = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    let added = confirmed.effects.iter().any(|e| {
        matches!(
            e,
            PaletteEffect::Activate(PaletteAction::AddPlugin { plugin, .. }) if plugin == "net.sig"
        )
    });
    assert!(
        added && !palette.is_open(),
        "pressing Enter immediately in Form confirms non-contained Add and closes palette"
    );
}

fn choice_only_schema() -> achart_abi::settings_schema::SettingsSchema {
    achart_abi::settings_schema::SettingsSchema {
        version: 1,
        groups: vec![achart_abi::settings_schema::Group {
            label: String::from("Inputs"),
            role: achart_abi::settings_schema::GroupRole::Inputs,
            fields: vec![crate::test_support::field(
                "mode",
                "Mode",
                achart_abi::settings_schema::FieldKind::Choice {
                    default: String::from("sma"),
                    options: vec![
                        achart_abi::settings_schema::Choice {
                            value: String::from("sma"),
                            label: String::from("Simple"),
                        },
                        achart_abi::settings_schema::Choice {
                            value: String::from("ema"),
                            label: String::from("Exponential"),
                        },
                    ],
                },
            )],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

#[test]
fn form_enter_respects_ime_preedit_and_dropdown_focus() {
    let app_cmds = vec![
        AppCommand {
            command: command_with("cmd.note", "Set Note", CommandFlags::default())
                .with_parameters(crate::test_support::note_schema()),
            shortcut: None,
            toggled_on: None,
        },
        AppCommand {
            command: command_with("cmd.choice", "Pick Mode", CommandFlags::default())
                .with_parameters(choice_only_schema()),
            shortcut: None,
            toggled_on: None,
        },
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "set note", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    drop(palette.draw(placement(), &draw));
    let pre = TextEvent::Preedit {
        text: String::from("あ"),
        cursor: Some((3, 3)),
    };
    drop(palette.text(&pre, &ctx, &draw));
    let during_ime = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        during_ime.effects.is_empty() && matches!(palette.level(), PaletteLevel::Form { .. }),
        "Enter during IME preedit keeps Form open without submitting"
    );

    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "pick mode", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    drop(palette.draw(placement(), &draw));
    let dropdown_enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        dropdown_enter.effects.is_empty() && matches!(palette.level(), PaletteLevel::Form { .. }),
        "Enter on focused Dropdown opens options rather than confirming the Form"
    );
}

#[test]
fn an_open_dropdown_is_the_popover_not_a_box_command() {
    let app_cmds = vec![AppCommand {
        command: command_with("cmd.choice", "Pick Mode", CommandFlags::default())
            .with_parameters(choice_only_schema()),
        shortcut: None,
        toggled_on: None,
    }];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "pick mode", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    let closed = palette.draw(placement(), &draw);
    assert!(
        closed.popover.is_empty(),
        "no list before the dropdown opens"
    );

    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    let open = palette.draw(placement(), &draw);
    let [Command::Clip { offset, rect, .. }] = open.popover.as_slice() else {
        panic!("the open list is the popover: {:?}", open.popover);
    };
    let window = Rect {
        x: offset.x + rect.x,
        y: offset.y + rect.y,
        ..*rect
    };
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: 960.0,
        height: 700.0,
    };
    assert_eq!(window, whole, "its shadow may reach past the list");
    assert_eq!(
        open.commands.len(),
        closed.commands.len(),
        "the list isn't among the box's commands"
    );
}

fn empty_and_bool_param_commands() -> Vec<AppCommand> {
    let empty_schema = achart_abi::settings_schema::SettingsSchema {
        version: 1,
        groups: Vec::new(),
        presets: Vec::new(),
        steps: Vec::new(),
    };
    let bool_schema = achart_abi::settings_schema::SettingsSchema {
        version: 1,
        groups: vec![achart_abi::settings_schema::Group {
            label: String::from("Inputs"),
            role: achart_abi::settings_schema::GroupRole::Inputs,
            fields: vec![crate::test_support::field(
                "smooth",
                "Smooth",
                achart_abi::settings_schema::FieldKind::Bool { default: true },
            )],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    };
    vec![
        AppCommand {
            command: command_with("cmd.empty", "Empty Params", CommandFlags::default())
                .with_parameters(empty_schema),
            shortcut: None,
            toggled_on: None,
        },
        AppCommand {
            command: command_with("cmd.toggle", "Bool Params", CommandFlags::default())
                .with_parameters(bool_schema),
            shortcut: None,
            toggled_on: None,
        },
    ]
}

#[test]
fn empty_and_checkbox_command_forms_confirm_immediately_on_enter() {
    let app_cmds = empty_and_bool_param_commands();
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    for (query, cmd_id, msg) in [
        (
            "empty params",
            "cmd.empty",
            "Enter on zero-field Form activates focused submit button",
        ),
        (
            "bool params",
            "cmd.toggle",
            "Enter on Checkbox-focused Form confirms when widget leaves Enter unused",
        ),
    ] {
        palette.open(Some(Scope::Commands), &ctx);
        drop(palette.draw(placement(), &draw));
        drop(commit(&mut palette, query, &ctx, &draw));
        drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
        let run = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
        assert!(
            run.effects.iter().any(|e| matches!(
                e,
                PaletteEffect::Activate(PaletteAction::RunAppCommand { command, .. }) if command == cmd_id
            )),
            "{msg}"
        );
    }
}

fn open_note_plan_step_editor(ctx: &QueryContext<'_>, draw: &DrawContext<'_>) -> Palette {
    let plan_plugins = vec![PlanPlugin {
        id: String::from("achart.note"),
        name: String::from("Note"),
        manifest: manifest_with("achart.note", vec![]),
        schema: crate::test_support::note_schema(),
        commands: Vec::new(),
    }];
    let env = PlanEnvironment {
        app_commands: &[],
        plugins: &plan_plugins,
        chart_nodes: &[],
    };
    let answer = AskAnswer::Answer {
        text: String::from("Adding note."),
        plan: Some(vec![PlanStep::Add {
            plugin: String::from("achart.note"),
            inputs: Settings::new().with("note", Setting::Str(String::from("ok"))),
            place: PanePlace::New,
        }]),
    };
    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), ctx);
    drop(palette.draw(placement(), draw));
    drop(commit(&mut palette, "add note", ctx, draw));
    drop(palette.input(&named_key(NamedKey::Enter), ctx, draw));
    palette.receive_ask_answer(answer, &env);
    drop(click_label(&mut palette, placement(), ctx, draw, "Edit"));
    palette
}

#[test]
fn editing_plan_add_step_surfaces_size_and_rejection_errors_instead_of_dropping_edit() {
    let mut note_plugin = add_plugin("achart.note", "Note", vec![], PanePlace::New);
    note_plugin.schema = crate::test_support::note_schema();
    let adds = vec![note_plugin];
    let asks = vec![ask_provider("ai.a", "Analyst", vec![], AskSharing::Chart)];
    let sources = Sources {
        add_plugins: &adds,
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = open_note_plan_step_editor(&ctx, &draw);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, &"z".repeat(1020), &ctx, &draw));
    drop(click_label(
        &mut palette,
        placement(),
        &ctx,
        &draw,
        "Update step",
    ));
    assert!(
        matches!(palette.level(), PaletteLevel::Form { state, .. } if state.error.is_some()),
        "oversized PlanAddStep edit stays in Form with a size error instead of silently dropping"
    );

    let empty_sources = Sources {
        ask_providers: &asks,
        ..Sources::default()
    };
    let empty_ctx = qctx(&empty_sources, &history, 100);
    let mut palette2 = open_note_plan_step_editor(&ctx, &draw);
    drop(click_label(
        &mut palette2,
        placement(),
        &empty_ctx,
        &draw,
        "Update step",
    ));
    assert!(
        matches!(
            palette2.level(),
            PaletteLevel::Form { state, .. } if state.error.as_deref() == Some("Not installed")
        ),
        "rejected PlanAddStep update stays in Form with the rejection reason"
    );
}

fn focus_test_providers() -> Vec<SearchProvider> {
    let mk = |id, name, ts, sayt, status| SearchProvider {
        plugin_id: String::from(id),
        name: String::from(name),
        manifest: manifest_with(id, vec![Permission::UserHosts]),
        bundled: false,
        installed_at: Timestamp(ts),
        commands: vec![],
        search_as_you_type: sayt,
        status,
        refused: None,
    };
    vec![
        mk("net.sayt", "LiveWeb", 10, true, ProviderStatus::Idle),
        mk("net.manual", "ManualWeb", 20, false, ProviderStatus::Idle),
        mk(
            "net.retry",
            "FlakyWeb",
            30,
            false,
            ProviderStatus::Problem {
                problem: Problem::Unavailable,
                message: String::from("Offline"),
            },
        ),
    ]
}

#[test]
fn clicking_controls_restores_search_box_focus_for_typing() {
    let app_cmds = vec![app_cmd("cmd.alpha", "Alpha")];
    let providers = focus_test_providers();
    let sources = Sources {
        app_commands: &app_cmds,
        search_providers: &providers,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let area = placement();

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(area, &draw));
    drop(click_label(&mut palette, area, &ctx, &draw, "Commands"));
    assert_eq!(palette.scope(), None, "clicking scope badge clears scope");
    drop(commit(&mut palette, "a", &ctx, &draw));
    assert_eq!(palette.query(), "a", "typing after ClearScope works");

    drop(click_label(&mut palette, area, &ctx, &draw, "Turn off"));
    drop(commit(&mut palette, "l", &ctx, &draw));
    assert_eq!(palette.query(), "al", "typing after Turn off works");

    let manual = click_label(&mut palette, area, &ctx, &draw, "Search ManualWeb");
    assert!(
        manual.effects.iter().any(|e| matches!(
            e,
            PaletteEffect::Activate(PaletteAction::SearchProviderOnce { .. })
        )),
        "clicking Search ManualWeb emits SearchProviderOnce"
    );
    drop(commit(&mut palette, "p", &ctx, &draw));
    assert_eq!(palette.query(), "alp", "typing after Search works");

    let retry = click_label(&mut palette, area, &ctx, &draw, "FlakyWeb unavailable");
    assert!(
        retry.effects.iter().any(|e| matches!(
            e,
            PaletteEffect::Activate(PaletteAction::RetryProvider { .. })
        )),
        "clicking unavailable provider row emits RetryProvider"
    );
    drop(commit(&mut palette, "ha", &ctx, &draw));
    assert_eq!(palette.query(), "alpha", "typing after Retry works");
}

#[test]
fn palette_rect_treats_non_finite_anchor_fields_as_unanchored() {
    let style = PaletteStyle::default();
    let width = dark_theme().length(style.width);
    let centred = palette_rect(
        Placement {
            window_width: 1000.0,
            window_height: 800.0,
            anchor: None,
        },
        width,
        style.max_height,
        16.0,
    );
    let bad_anchors = [
        Rect {
            x: f32::NAN,
            y: 40.0,
            width: 80.0,
            height: 20.0,
        },
        Rect {
            x: 40.0,
            y: f32::INFINITY,
            width: 80.0,
            height: 20.0,
        },
        Rect {
            x: 40.0,
            y: 40.0,
            width: f32::NEG_INFINITY,
            height: 20.0,
        },
        Rect {
            x: 40.0,
            y: 40.0,
            width: 80.0,
            height: f32::NAN,
        },
    ];
    for anchor in bad_anchors {
        let actual = palette_rect(
            Placement {
                window_width: 1000.0,
                window_height: 800.0,
                anchor: Some(anchor),
            },
            width,
            style.max_height,
            16.0,
        );
        assert_eq!(
            actual, centred,
            "non-finite anchor field falls back to centred placement"
        );
    }
}

#[test]
fn interleaved_unscoped_matches_render_each_group_heading_once() {
    let app_cmds = vec![
        app_cmd("cmd.alpha", "Alpha"),
        app_cmd("cmd.beta_alpha", "Beta Alpha"),
    ];
    let adds = vec![add_plugin(
        "achart.alpha_band",
        "Alpha Band",
        vec![],
        PanePlace::Price,
    )];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "alpha", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    assert_eq!(
        (count_label(sem, "Commands"), count_label(sem, "Add")),
        (1, 1),
        "each group heading renders exactly once even when match tiers interleave"
    );
}

fn ask_enter_after_arrows(
    query: &str,
    arrows: usize,
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
) -> Vec<PaletteEffect> {
    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), ctx);
    drop(palette.draw(placement(), draw));
    if !query.is_empty() {
        drop(commit(&mut palette, query, ctx, draw));
    }
    for _ in 0..arrows {
        drop(palette.input(&named_key(NamedKey::ArrowDown), ctx, draw));
    }
    palette
        .input(&named_key(NamedKey::Enter), ctx, draw)
        .effects
}

#[test]
fn ask_scope_enter_on_selected_trust_row_activates_trust_not_ask() {
    let asks = vec![ask_provider(
        "ai.local",
        "Local AI",
        vec![],
        AskSharing::QuestionOnly,
    )];
    let notices = vec![
        crate::rows::TrustNotice {
            plugin_id: String::from("third.party"),
            plugin_name: String::from("Third Party"),
            bundled: false,
            installed_at: Timestamp(20),
            reason: String::from("Network denied"),
        },
        crate::rows::TrustNotice {
            plugin_id: String::from("bundled.tool"),
            plugin_name: String::from("Bundled"),
            bundled: true,
            installed_at: Timestamp(30),
            reason: String::from("Bundled info"),
        },
    ];
    let sources = Sources {
        ask_providers: &asks,
        trust_notices: &notices,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let expected_review = PaletteEffect::Activate(PaletteAction::ReviewPlugin {
        plugin: String::from("third.party"),
    });

    // Rows: [0] Ask(ai.local), [1] Trust(third.party), [2] Trust(bundled.tool).
    let review = ask_enter_after_arrows("why?", 2, &ctx, &draw);
    assert!(
        review.contains(&expected_review),
        "Enter on selected third-party trust row opens ReviewPlugin instead of SubmitAsk: {review:?}"
    );
    assert!(
        !review
            .iter()
            .any(|e| matches!(e, PaletteEffect::SubmitAsk { .. })),
        "Enter on selected trust row never submits to Ask"
    );
    let bundled = ask_enter_after_arrows("why?", 3, &ctx, &draw);
    assert!(
        bundled.is_empty(),
        "Enter on selected bundled trust row does nothing instead of submitting to Ask: {bundled:?}"
    );
    let empty_review = ask_enter_after_arrows("", 2, &ctx, &draw);
    assert!(
        empty_review.contains(&expected_review),
        "Enter on selected trust row with empty Ask query still opens ReviewPlugin"
    );
}

#[test]
fn touch_started_inside_palette_clears_ime_composing_state() {
    let cmds = vec![app_cmd("cmd.grid", "Toggle Grid")];
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    let frame = palette.draw(placement(), &draw);
    drop(palette.text(
        &TextEvent::Preedit {
            text: String::from("gr"),
            cursor: Some((0, 2)),
        },
        &ctx,
        &draw,
    ));
    let inside = Point {
        x: frame.rect.x + 12.0,
        y: frame.rect.y + 12.0,
    };
    drop(palette.input(
        &Input::Touch(TouchEvent {
            finger: 1,
            phase: TouchPhase::Started,
            point: inside,
        }),
        &ctx,
        &draw,
    ));
    drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
    assert!(
        !palette.is_open(),
        "Escape closes palette because TouchPhase::Started cleared stale IME composing state"
    );
}

fn find_filled_rects(commands: &[Command], token: ColorToken) -> Vec<Rect> {
    let mut out = Vec::new();
    for cmd in commands {
        match cmd {
            Command::FillRects { color, rects } if *color == Paint::Token(token) => {
                out.extend(rects.iter().copied());
            }
            Command::Clip { commands, .. } => out.extend(find_filled_rects(commands, token)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. } => {}
        }
    }
    out
}

fn has_text_with_token(commands: &[Command], needle: &str, token: ColorToken) -> bool {
    commands.iter().any(|cmd| match cmd {
        Command::Text { content, color, .. } => {
            content.contains(needle) && *color == Paint::Token(token)
        }
        Command::Clip { commands, .. } => has_text_with_token(commands, needle, token),
        Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Shadow { .. } => false,
    })
}

fn themed_with(text: &str) -> Theme {
    let file = achart_draw::theme::ThemeFile::parse("palette-custom", text)
        .expect("custom palette theme parses");
    Theme::from_layers(achart_draw::theme::Mode::Dark, vec![file.layer])
}

#[test]
fn the_box_casts_a_shadow_under_its_surface() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    let frame = palette.draw(placement(), &draw);
    assert_eq!(
        frame.commands.first(),
        Some(&Command::Shadow {
            rect: frame.rect,
            radius: Length::Pixels(theme.length(LengthToken::PaletteRadius)),
            color: Paint::Token(ColorToken::Shadow),
            offset: Length::Token(LengthToken::ShadowOffset),
            blur: Length::Token(LengthToken::ShadowBlur),
        }),
        "the shadow comes first, so the surface covers its inside"
    );
}

#[test]
fn palette_draws_with_palette_theme_tokens_in_single_and_multi_group() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let adds = vec![add_plugin(
        "achart.grid",
        "Grid Ind",
        vec![],
        PanePlace::New,
    )];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    for scope in [Some(Scope::Commands), None] {
        let mut palette = Palette::new();
        palette.open(scope, &ctx);
        drop(palette.draw(placement(), &draw));
        drop(commit(&mut palette, "grid", &ctx, &draw));
        let frame = palette.draw(placement(), &draw);
        assert!(
            (frame.rect.width - 560.0).abs() < 0.01,
            "default width.palette"
        );
        assert!(
            matches!(
                frame.commands.get(1),
                Some(Command::FillTriangles { color, triangles })
                    if *color == Paint::Token(ColorToken::PaletteSurface) && triangles.len() == 20
            ),
            "default radius.palette (8px) fills rounded surface with PaletteSurface"
        );
        assert!(
            matches!(
                frame.commands.get(2),
                Some(Command::Polyline { stroke, points })
                    if stroke.color == Paint::Token(ColorToken::Divider) && points.len() == 21
            ),
            "default rounded border uses the Divider token in a closed 21-point loop"
        );
        let selected = find_filled_rects(&frame.commands, ColorToken::PaletteSelectedRow);
        assert_eq!(selected.len(), 1, "selected row uses PaletteSelectedRow");
        assert!(
            (selected[0].height - 24.0).abs() < 0.01,
            "default height.palette-row is 24px"
        );
        assert!(
            has_text_with_token(&frame.commands, "Grid Toggle", ColorToken::PaletteText),
            "row label uses PaletteText"
        );
    }
}

fn assert_rounded_outline(rect: Rect, points: &[Point], expected_radius: f32) {
    assert_eq!(points.len(), 21, "4 corners * 5 samples + closing point");
    assert_eq!(points.first(), points.last(), "outline polyline closes");
    let eps = 1e-3;
    let (l, t, r, b) = (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    for pt in points {
        assert!(
            pt.x >= l - eps && pt.x <= r + eps && pt.y >= t - eps && pt.y <= b + eps,
            "point {pt:?} lies inside {rect:?}"
        );
    }
    let inset = expected_radius * (1.0 - 0.707_106_77);
    let checks = [
        (0, l, t + expected_radius, "TL start"),
        (2, l + inset, t + inset, "TL 45deg"),
        (4, l + expected_radius, t, "TL end"),
        (5, r - expected_radius, t, "TR start"),
        (7, r - inset, t + inset, "TR 45deg"),
        (9, r, t + expected_radius, "TR end"),
        (10, r, b - expected_radius, "BR start"),
        (12, r - inset, b - inset, "BR 45deg"),
        (14, r - expected_radius, b, "BR end"),
        (15, l + expected_radius, b, "BL start"),
        (17, l + inset, b - inset, "BL 45deg"),
        (19, l, b - expected_radius, "BL end"),
    ];
    for (idx, ex, ey, label) in checks {
        assert!(
            (points[idx].x - ex).abs() < eps && (points[idx].y - ey).abs() < eps,
            "{label}: expected ({ex}, {ey}), got {:?}",
            points[idx]
        );
    }
}

#[test]
fn overriding_palette_length_tokens_updates_width_row_height_and_radius() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let adds = vec![add_plugin(
        "achart.grid",
        "Grid Ind",
        vec![],
        PanePlace::New,
    )];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let wide = themed_with("width.palette = 640\nheight.palette-row = 36\nradius.palette = 16\n");
    let draw = draw_ctx(&wide);

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    assert!(
        (frame.rect.width - 640.0).abs() < 0.01,
        "custom width.palette"
    );
    let selected = find_filled_rects(&frame.commands, ColorToken::PaletteSelectedRow);
    assert_eq!(selected.len(), 1, "one selected row fill");
    assert!(
        (selected[0].height - 36.0).abs() < 0.01,
        "custom height.palette-row"
    );
    let Some(Command::Polyline { points, .. }) = frame.commands.get(2) else {
        panic!("expected rounded border polyline");
    };
    assert_rounded_outline(frame.rect, points, 16.0);
    let Some(Command::FillTriangles { triangles, .. }) = frame.commands.get(1) else {
        panic!("expected rounded surface triangles");
    };
    assert_eq!(triangles.len(), 20, "20 fan triangles cover the perimeter");
    let center = Point::new(
        frame.rect.x + frame.rect.width / 2.0,
        frame.rect.y + frame.rect.height / 2.0,
    );
    assert_eq!(triangles[0][0], center, "fan radiates from box center");
    assert_eq!(
        triangles[19][1], points[19],
        "closing triangle ends on last point"
    );
    assert_eq!(
        triangles[19][2], points[0],
        "closing triangle wraps to first point"
    );
}

#[test]
fn zero_huge_and_empty_box_radius_cases_render_safely() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let sharp = themed_with("radius.palette = 0\n");
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    let sharp_frame = palette.draw(placement(), &draw_ctx(&sharp));
    assert!(
        matches!(
            sharp_frame.commands.get(1),
            Some(Command::FillRects { color, rects })
                if *color == Paint::Token(ColorToken::PaletteSurface) && rects == &[sharp_frame.rect]
        ),
        "radius 0 uses FillRects"
    );
    assert!(
        matches!(
            sharp_frame.commands.get(2),
            Some(Command::StrokeRects { stroke, rects })
                if stroke.color == Paint::Token(ColorToken::Divider) && rects == &[sharp_frame.rect]
        ),
        "radius 0 uses StrokeRects"
    );

    let huge = themed_with("radius.palette = 999\n");
    let huge_frame = palette.draw(placement(), &draw_ctx(&huge));
    let Some(Command::Polyline { points, .. }) = huge_frame.commands.get(2) else {
        panic!("huge radius clamps to rounded outline");
    };
    let max_r = huge_frame.rect.width.min(huge_frame.rect.height) / 2.0;
    assert_rounded_outline(huge_frame.rect, points, max_r);

    let zero_area = Placement {
        window_width: 0.0,
        window_height: 0.0,
        anchor: None,
    };
    let empty_frame = palette.draw(zero_area, &draw_ctx(&huge));
    assert!(
        matches!(empty_frame.commands.get(1), Some(Command::FillRects { .. })),
        "zero-area box falls back to FillRects"
    );
}

#[test]
fn multi_group_drag_off_keeps_enter_activation_and_group_rows_handle_bounds() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let adds = vec![
        add_plugin("achart.grid", "Grid Alpha", vec![], PanePlace::New),
        add_plugin("achart.grid2", "Grid Beta", vec![], PanePlace::New),
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let pt_beta = label_center(&frame, "Grid Beta");
    let pt_cmd = label_center(&frame, "Grid Toggle");
    // Press second row of group 1 (start=1, local=1 -> global 2), then drag off to cancel click.
    drop(palette.input(
        &pointer(
            PointerAction::Pressed(MouseButton::Primary),
            pt_beta.0,
            pt_beta.1,
        ),
        &ctx,
        &draw,
    ));
    let cancelled = palette.input(
        &pointer(
            PointerAction::Released(MouseButton::Primary),
            pt_cmd.0,
            pt_cmd.1,
        ),
        &ctx,
        &draw,
    );
    assert!(cancelled.effects.is_empty(), "drag-off cancels activation");
    // Pressing Enter while group 1's List has focus activates "Grid Beta" (not index 0).
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        enter.used
            && matches!(palette.level(), PaletteLevel::Form { state, .. } if state.title() == "Grid Beta"),
        "Enter activates the second row in group 1"
    );
    let groups = tree::build_groups(&build_rows(None, "grid", &ctx).rows, None);
    assert_eq!(groups[0].row(99), "", "out-of-bounds GroupRows::row");
    assert_eq!(groups[0].key(99), None, "out-of-bounds GroupRows::key");
    assert_eq!(
        groups[0].local_selected(Some(groups[0].items.len())),
        None,
        "boundary index belongs to the next group, not group 0"
    );
}

#[test]
fn enter_does_not_activate_row_when_scope_clear_button_has_focus() {
    let app_cmds = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    drop(palette.draw(placement(), &draw));
    let shift_tab = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Tab),
        unmodified: KeyName::Named(NamedKey::Tab),
        state: KeyState::Pressed,
        modifiers: Modifiers::SHIFT,
    });
    drop(palette.input(&shift_tab, &ctx, &draw));
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(
        palette.is_open()
            && palette.scope().is_none()
            && !enter
                .effects
                .iter()
                .any(|e| matches!(e, PaletteEffect::Activate(_))),
        "Enter on the focused ClearScope button clears scope instead of activating a search row"
    );
}

fn collect_roles<'a>(node: &'a SemanticNode, role: Role, out: &mut Vec<&'a SemanticNode>) {
    if node.role == role {
        out.push(node);
    }
    for child in &node.children {
        collect_roles(child, role, out);
    }
}

fn find_filled_rects_window(commands: &[Command], token: ColorToken) -> Vec<Rect> {
    fn walk(commands: &[Command], token: ColorToken, dx: f32, dy: f32, out: &mut Vec<Rect>) {
        for cmd in commands {
            match cmd {
                Command::FillRects { color, rects } if *color == Paint::Token(token) => {
                    out.extend(rects.iter().map(|r| Rect {
                        x: r.x + dx,
                        y: r.y + dy,
                        ..*r
                    }));
                }
                Command::Clip {
                    offset, commands, ..
                } => walk(commands, token, dx + offset.x, dy + offset.y, out),
                Command::FillRects { .. }
                | Command::FillTriangles { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Shadow { .. }
                | Command::Text { .. } => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(commands, token, 0.0, 0.0, &mut out);
    out
}

fn click_point(
    palette: &mut Palette,
    pt: (f32, f32),
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
) -> PaletteResponse {
    drop(palette.input(
        &pointer(PointerAction::Pressed(MouseButton::Primary), pt.0, pt.1),
        ctx,
        draw,
    ));
    palette.input(
        &pointer(PointerAction::Released(MouseButton::Primary), pt.0, pt.1),
        ctx,
        draw,
    )
}

#[test]
fn overflowing_multi_group_row_click_activates_when_group0_overflows() {
    let small_style = PaletteStyle {
        max_height: 220.0,
        ..PaletteStyle::default()
    };
    let cmds: Vec<AppCommand> = (0..8)
        .map(|i| app_cmd(&format!("cmd.g0_{i}"), &format!("Grid Cmd {i}")))
        .collect();
    let adds = vec![
        add_plugin("achart.g1_0", "Grid Add 0", vec![], PanePlace::New),
        add_plugin("achart.g1_1", "Grid Add 1", vec![], PanePlace::New),
    ];
    let sources = Sources {
        app_commands: &cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let mut palette = Palette::with_style(small_style);
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    let scroll = find_role(sem, Role::ScrollArea).expect("RESULTS_SCROLL present");
    let mut lists = Vec::new();
    collect_roles(sem, Role::List, &mut lists);
    assert!(
        lists.len() == 3 && lists[1].rect.height > scroll.rect.height,
        "after Best match, the commands' List overflows RESULTS_SCROLL"
    );
    let row1_pt = label_center(&frame, "Grid Cmd 1");
    assert!(
        row1_pt.1 > scroll.rect.y && row1_pt.1 < scroll.rect.y + scroll.rect.height,
        "Group 0 row 1 is visible inside RESULTS_SCROLL"
    );
    let activated = click_point(&mut palette, row1_pt, &ctx, &draw);
    let expected = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.g0_1"),
        arguments: None,
    });
    assert!(
        activated.effects.contains(&expected) && !palette.is_open(),
        "clicking visible row in overflowing Group 0 List activates: {:?}",
        activated.effects
    );
}

#[test]
fn overflowing_multi_group_row_click_activates_when_group1_overflows() {
    let small_style = PaletteStyle {
        max_height: 280.0,
        ..PaletteStyle::default()
    };
    let cmds = vec![
        app_cmd("cmd.g0_0", "Grid Cmd 0"),
        app_cmd("cmd.g0_1", "Grid Cmd 1"),
    ];
    let adds: Vec<crate::rows::AddPlugin> = (0..6)
        .map(|i| {
            add_plugin(
                &format!("achart.g1_{i}"),
                &format!("Grid Add {i}"),
                vec![],
                PanePlace::New,
            )
        })
        .collect();
    let sources = Sources {
        app_commands: &cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let mut palette = Palette::with_style(small_style);
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    let scroll = find_role(sem, Role::ScrollArea).expect("RESULTS_SCROLL present");
    let mut lists = Vec::new();
    collect_roles(sem, Role::List, &mut lists);
    assert!(
        lists.len() == 3
            && lists[2].rect.y + lists[2].rect.height > scroll.rect.y + scroll.rect.height,
        "after Best match and the commands, the adds' List extends past RESULTS_SCROLL"
    );
    let add0_pt = label_center(&frame, "Grid Add 0");
    assert!(
        add0_pt.1 > scroll.rect.y && add0_pt.1 < scroll.rect.y + scroll.rect.height,
        "Group 1 row 0 is visible inside RESULTS_SCROLL"
    );
    let activated = click_point(&mut palette, add0_pt, &ctx, &draw);
    assert!(
        activated.used
            && matches!(palette.level(), PaletteLevel::Form { state, .. } if state.title() == "Grid Add 0"),
        "clicking visible row in overflowing Group 1 List activates: {:?}",
        palette.level()
    );
}

#[test]
fn multi_group_direct_click_and_arrow_down_cross_group_boundaries() {
    let app_cmds = vec![
        app_cmd("cmd.grid_toggle", "Grid Toggle"),
        app_cmd("cmd.grid_reset", "Grid Reset"),
    ];
    let adds = vec![
        add_plugin("achart.grid_alpha", "Grid Alpha", vec![], PanePlace::New),
        add_plugin("achart.grid_beta", "Grid Beta", vec![], PanePlace::New),
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));

    // Step through Group 0 into Group 1 with ArrowDown, checking PaletteSelectedRow moves to each row.
    for expected in ["Grid Reset", "Grid Toggle", "Grid Alpha", "Grid Beta"] {
        let frame = palette.draw(placement(), &draw);
        assert_eq!(
            palette.selected_row().map(|row| row.title.as_str()),
            Some(expected),
            "selected row matches {expected}"
        );
        let sem = frame.semantic.as_ref().expect("semantic tree present");
        let row_rect = find_label(sem, expected)
            .expect("expected row present")
            .rect;
        let selected_fills =
            find_filled_rects_window(&frame.commands, ColorToken::PaletteSelectedRow);
        assert_eq!(
            selected_fills,
            vec![row_rect],
            "PaletteSelectedRow highlights exact row rect for {expected}"
        );
        drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    }

    // Direct press + release click on a Group 1 row activates it immediately.
    let mut direct = Palette::new();
    direct.open(None, &ctx);
    drop(direct.draw(placement(), &draw));
    drop(commit(&mut direct, "grid", &ctx, &draw));
    let frame = direct.draw(placement(), &draw);
    let beta_pt = label_center(&frame, "Grid Beta");
    let clicked = click_point(&mut direct, beta_pt, &ctx, &draw);
    assert!(
        clicked.used
            && matches!(direct.level(), PaletteLevel::Form { state, .. } if state.title() == "Grid Beta"),
        "direct click on Group 1 row opens Grid Beta form"
    );
}

#[test]
fn box_commands_falls_back_to_rects_for_non_finite_rect_or_radius() {
    let style = PaletteStyle::default();
    let rect_wh = |width, height| Rect {
        x: 10.0,
        y: 20.0,
        width,
        height,
    };
    let bad_cases = [
        (rect_wh(f32::NAN, 100.0), 8.0, "NaN width"),
        (rect_wh(f32::INFINITY, 100.0), 8.0, "Inf width"),
        (rect_wh(100.0, f32::NAN), 8.0, "NaN height"),
        (rect_wh(100.0, f32::INFINITY), 8.0, "Inf height"),
        (rect_wh(100.0, 100.0), f32::NAN, "NaN radius"),
        (rect_wh(100.0, 100.0), f32::INFINITY, "+Inf radius"),
        (rect_wh(100.0, 100.0), f32::NEG_INFINITY, "-Inf radius"),
        (rect_wh(100.0, 100.0), -4.0, "negative radius"),
        (rect_wh(-10.0, 100.0), 8.0, "negative width"),
    ];
    for (rect, radius, label) in bad_cases {
        let [surface, border] = box_commands(style, rect, radius);
        assert!(
            matches!(surface, Command::FillRects { .. })
                && matches!(border, Command::StrokeRects { .. }),
            "{label}: expected FillRects + StrokeRects fallback"
        );
    }
    let [surface, border] = box_commands(style, rect_wh(100.0, 100.0), 8.0);
    assert!(
        matches!(surface, Command::FillTriangles { .. })
            && matches!(border, Command::Polyline { .. }),
        "finite positive rect and radius use rounded geometry"
    );
}

fn touch_event(phase: TouchPhase, finger: u64, x: f32, y: f32) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger,
        point: Point::new(x, y),
    })
}

/// Twelve sensitive commands: none can be the default row, so none moves to Best match and
/// they stay one group, a list that shows 8 rows and scrolls the rest.
fn overflowing_commands() -> Vec<AppCommand> {
    let flags = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    (0..12)
        .map(|i| AppCommand {
            command: command_with(&format!("cmd.{i:02}"), &format!("Grid Cmd {i:02}"), flags),
            shortcut: None,
            toggled_on: None,
        })
        .collect()
}

fn open_grid_palette(
    style: PaletteStyle,
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
) -> (Palette, PaletteFrame) {
    let mut palette = Palette::with_style(style);
    palette.open(None, ctx);
    drop(palette.draw(placement(), draw));
    drop(commit(&mut palette, "grid", ctx, draw));
    let frame = palette.draw(placement(), draw);
    (palette, frame)
}

fn touch_tap(
    palette: &mut Palette,
    start: (f32, f32),
    end: (f32, f32),
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
) -> PaletteResponse {
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, start.0, start.1),
        ctx,
        draw,
    ));
    palette.input(&touch_event(TouchPhase::Ended, 1, end.0, end.1), ctx, draw)
}

#[test]
fn overflowing_single_group_touch_tap_activates_and_drag_off_cancels() {
    let cmds = overflowing_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    assert!(find_label(sem, "Grid Cmd 00").is_some() && find_label(sem, "Grid Cmd 10").is_none());
    let pt2 = label_center(&frame, "Grid Cmd 02");
    let started = palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    );
    assert!(started.used && started.effects.is_empty());
    drop(palette.input(
        &touch_event(TouchPhase::Moved, 1, pt2.0 + 3.0, pt2.1 + 2.0),
        &ctx,
        &draw,
    ));
    let ended = palette.input(
        &touch_event(TouchPhase::Ended, 1, pt2.0 + 3.0, pt2.1 + 2.0),
        &ctx,
        &draw,
    );
    let expected = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.02"),
        arguments: None,
    });
    assert!(ended.used && ended.effects.contains(&expected) && !palette.is_open());

    // Short nudge (<8px) that lifts onto the next row selects without activating.
    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let row1 = find_label(
        frame.semantic.as_ref().expect("semantic tree present"),
        "Grid Cmd 01",
    )
    .expect("Grid Cmd 01 visible")
    .rect;
    let start_y = row1.y + row1.height - 2.0;
    let lifted_off = touch_tap(
        &mut palette,
        (row1.x + 20.0, start_y),
        (row1.x + 20.0, start_y + 5.0),
        &ctx,
        &draw,
    );
    assert!(lifted_off.effects.is_empty() && palette.is_open());
    assert_eq!(
        palette.selected_row().map(|row| row.title.as_str()),
        Some("Grid Cmd 01")
    );
}

#[test]
fn overflowing_single_group_touch_drag_scrolls_without_activating() {
    let cmds = overflowing_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let pt2 = label_center(&frame, "Grid Cmd 02");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 3, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    let dragged = palette.input(
        &touch_event(TouchPhase::Moved, 3, pt2.0, pt2.1 - 48.0),
        &ctx,
        &draw,
    );
    assert!(dragged.used && dragged.redraw && dragged.effects.is_empty());
    let lifted = palette.input(
        &touch_event(TouchPhase::Ended, 3, pt2.0, pt2.1 - 48.0),
        &ctx,
        &draw,
    );
    assert!(lifted.used && lifted.effects.is_empty() && palette.is_open());
    let scrolled = palette.draw(placement(), &draw);
    let sem_after = scrolled.semantic.as_ref().expect("semantic tree present");
    assert!(
        find_label(sem_after, "Grid Cmd 00").is_none()
            && find_label(sem_after, "Grid Cmd 09").is_some()
    );
    let pt9 = label_center(&scrolled, "Grid Cmd 09");
    let tapped9 = touch_tap(&mut palette, pt9, pt9, &ctx, &draw);
    let expected9 = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.09"),
        arguments: None,
    });
    assert!(tapped9.effects.contains(&expected9) && !palette.is_open());
}

fn overflowing_multi_group_sources() -> (Vec<AppCommand>, Vec<crate::rows::AddPlugin>) {
    let cmds = vec![
        app_cmd("cmd.g0_0", "Grid Cmd 0"),
        app_cmd("cmd.g0_1", "Grid Cmd 1"),
    ];
    let adds = (0..6)
        .map(|i| {
            add_plugin(
                &format!("achart.g1_{i}"),
                &format!("Grid Add {i}"),
                vec![],
                PanePlace::New,
            )
        })
        .collect();
    (cmds, adds)
}

#[test]
fn overflowing_multi_group_touch_drag_scrolls_without_activating() {
    let small_style = PaletteStyle {
        max_height: 280.0,
        ..PaletteStyle::default()
    };
    let (cmds, adds) = overflowing_multi_group_sources();
    let sources = Sources {
        app_commands: &cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(small_style, &ctx, &draw);
    let scroll = find_role(
        frame.semantic.as_ref().expect("semantic tree present"),
        Role::ScrollArea,
    )
    .expect("RESULTS_SCROLL present");
    let add0_before = label_center(&frame, "Grid Add 0");
    assert!(add0_before.1 > scroll.rect.y && add0_before.1 < scroll.rect.y + scroll.rect.height);

    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, add0_before.0, add0_before.1),
        &ctx,
        &draw,
    ));
    let dragged = palette.input(
        &touch_event(TouchPhase::Moved, 1, add0_before.0, add0_before.1 - 36.0),
        &ctx,
        &draw,
    );
    assert!(dragged.used && dragged.redraw && dragged.effects.is_empty());
    let lifted = palette.input(
        &touch_event(TouchPhase::Ended, 1, add0_before.0, add0_before.1 - 36.0),
        &ctx,
        &draw,
    );
    assert!(
        lifted.used
            && lifted.effects.is_empty()
            && palette.is_open()
            && matches!(palette.level(), PaletteLevel::Search)
    );
    let after = palette.draw(placement(), &draw);
    let add0_after = label_center(&after, "Grid Add 0");
    assert!((add0_before.1 - add0_after.1 - 36.0).abs() < 0.01);
}

#[test]
fn overflowing_multi_group_touch_taps_activate_both_groups() {
    let small_style = PaletteStyle {
        max_height: 280.0,
        ..PaletteStyle::default()
    };
    let (cmds, adds) = overflowing_multi_group_sources();
    let sources = Sources {
        app_commands: &cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(small_style, &ctx, &draw);
    let add_pt = label_center(&frame, "Grid Add 0");
    let tapped = touch_tap(&mut palette, add_pt, add_pt, &ctx, &draw);
    assert!(
        tapped.used
            && matches!(palette.level(), PaletteLevel::Form { state, .. } if state.title() == "Grid Add 0")
    );

    let (mut p0, f0) = open_grid_palette(small_style, &ctx, &draw);
    let cmd_pt = label_center(&f0, "Grid Cmd 1");
    let tapped0 = touch_tap(&mut p0, cmd_pt, cmd_pt, &ctx, &draw);
    let expected0 = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.g0_1"),
        arguments: None,
    });
    assert!(tapped0.effects.contains(&expected0) && !p0.is_open());
}

#[test]
fn touch_scroll_in_overflowing_palette_keeps_ime_state_in_sync() {
    let cmds = overflowing_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    drop(palette.text(
        &TextEvent::Preedit {
            text: String::from("xyz"),
            cursor: Some((0, 3)),
        },
        &ctx,
        &draw,
    ));
    let composing = palette.draw(placement(), &draw);
    assert!(has_text_with_token(
        &composing.commands,
        "xyz",
        ColorToken::PaletteText
    ));

    let pt2 = label_center(&frame, "Grid Cmd 02");
    let started = palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    );
    assert!(started.used && started.redraw);
    drop(palette.input(
        &touch_event(TouchPhase::Moved, 1, pt2.0, pt2.1 - 48.0),
        &ctx,
        &draw,
    ));
    drop(palette.input(
        &touch_event(TouchPhase::Ended, 1, pt2.0, pt2.1 - 48.0),
        &ctx,
        &draw,
    ));
    let after = palette.draw(placement(), &draw);
    assert!(!has_text_with_token(
        &after.commands,
        "xyz",
        ColorToken::PaletteText
    ));
    assert_eq!(palette.ui.focus(), Some(QUERY_FIELD));
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    assert_ne!(palette.ui.focus(), Some(QUERY_FIELD));
    drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
    assert!(
        palette.is_open() && palette.query().is_empty(),
        "Esc clears the query first"
    );
    drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
    assert!(!palette.is_open(), "then closes");
}

fn touch_tap_as(
    palette: &mut Palette,
    finger: u64,
    pt: (f32, f32),
    ctx: &QueryContext<'_>,
    draw: &DrawContext<'_>,
) -> PaletteResponse {
    drop(palette.input(
        &touch_event(TouchPhase::Started, finger, pt.0, pt.1),
        ctx,
        draw,
    ));
    palette.input(
        &touch_event(TouchPhase::Ended, finger, pt.0, pt.1),
        ctx,
        draw,
    )
}

#[test]
fn second_finger_during_touch_scroll_does_not_wedge_palette() {
    let cmds = overflowing_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let pt2 = label_center(&frame, "Grid Cmd 02");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    drop(palette.input(
        &touch_event(TouchPhase::Moved, 1, pt2.0, pt2.1 - 48.0),
        &ctx,
        &draw,
    ));
    for ev in [
        touch_event(TouchPhase::Started, 2, 2.0, 2.0),
        touch_event(TouchPhase::Moved, 2, pt2.0, pt2.1),
        touch_event(TouchPhase::Cancelled, 2, pt2.0, pt2.1),
        touch_event(TouchPhase::Ended, 2, pt2.0, pt2.1),
    ] {
        let resp = palette.input(&ev, &ctx, &draw);
        assert!(resp.used && resp.effects.is_empty() && palette.is_open());
    }
    let lifted = palette.input(
        &touch_event(TouchPhase::Ended, 1, pt2.0, pt2.1 - 48.0),
        &ctx,
        &draw,
    );
    assert!(lifted.used && lifted.effects.is_empty() && palette.is_open());
    let scrolled = palette.draw(placement(), &draw);
    let pt9 = label_center(&scrolled, "Grid Cmd 09");
    let tapped = touch_tap_as(&mut palette, 3, pt9, &ctx, &draw);
    let expected9 = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.09"),
        arguments: None,
    });
    assert!(tapped.effects.contains(&expected9) && !palette.is_open());
}

#[test]
fn second_finger_during_non_overflowing_row_touch_preserves_activation() {
    let one = vec![app_cmd("cmd.grid", "Grid Toggle")];
    let sources = Sources {
        app_commands: &one,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let row_pt = label_center(&frame, "Grid Toggle");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, row_pt.0, row_pt.1),
        &ctx,
        &draw,
    ));
    let second = touch_tap_as(&mut palette, 2, row_pt, &ctx, &draw);
    assert!(second.used && second.effects.is_empty() && palette.is_open());
    let done = palette.input(
        &touch_event(TouchPhase::Ended, 1, row_pt.0, row_pt.1),
        &ctx,
        &draw,
    );
    assert!(done.effects.contains(&PaletteEffect::Close) && !palette.is_open());
}

#[test]
fn pointer_left_and_query_edit_mid_touch_release_ui_touch_without_activating() {
    let cmds = overflowing_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let expected2 = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.02"),
        arguments: None,
    });

    // PointerAction::Left while finger 1 is held: lift neither selects nor activates, and finger 2
    // still works afterwards.
    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    assert_eq!(
        palette.selected_row().map(|row| row.title.as_str()),
        None,
        "sensitive rows leave no default"
    );
    let pt2 = label_center(&frame, "Grid Cmd 02");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    drop(palette.input(&pointer(PointerAction::Left, pt2.0, pt2.1), &ctx, &draw));
    let lifted = palette.input(
        &touch_event(TouchPhase::Ended, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    );
    assert!(lifted.used && lifted.effects.is_empty() && palette.is_open());
    assert_eq!(
        palette.selected_row().map(|row| row.title.as_str()),
        None,
        "synthetic cancel on lift must not replay pending row selection"
    );
    let tapped = touch_tap_as(&mut palette, 2, pt2, &ctx, &draw);
    assert!(tapped.effects.contains(&expected2) && !palette.is_open());

    // Query edit while finger 1 is held: lift does not activate, and finger 2 works.
    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let pt2 = label_center(&frame, "Grid Cmd 02");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    drop(commit(&mut palette, " cmd 02", &ctx, &draw));
    let lifted = palette.input(
        &touch_event(TouchPhase::Ended, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    );
    assert!(lifted.used && lifted.effects.is_empty() && palette.is_open());
    let filtered = palette.draw(placement(), &draw);
    let filtered_pt = label_center(&filtered, "Grid Cmd 02");
    let tapped = touch_tap_as(&mut palette, 2, filtered_pt, &ctx, &draw);
    assert!(tapped.effects.contains(&expected2) && !palette.is_open());
}

#[test]
fn focus_lost_and_touch_cancelled_clear_active_touch_for_next_finger() {
    let cmds = overflowing_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let expected2 = PaletteEffect::Activate(PaletteAction::RunAppCommand {
        command: String::from("cmd.02"),
        arguments: None,
    });

    // TextEvent::FocusLost clears active_touch so finger 2 works cleanly.
    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let pt2 = label_center(&frame, "Grid Cmd 02");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    drop(palette.text(&TextEvent::FocusLost, &ctx, &draw));
    let tapped = touch_tap_as(&mut palette, 2, pt2, &ctx, &draw);
    assert!(tapped.effects.contains(&expected2) && !palette.is_open());

    // TouchPhase::Cancelled clears active_touch so finger 2 works cleanly.
    let (mut palette, frame) = open_grid_palette(PaletteStyle::default(), &ctx, &draw);
    let pt2 = label_center(&frame, "Grid Cmd 02");
    drop(palette.input(
        &touch_event(TouchPhase::Started, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    drop(palette.input(
        &touch_event(TouchPhase::Cancelled, 1, pt2.0, pt2.1),
        &ctx,
        &draw,
    ));
    let tapped = touch_tap_as(&mut palette, 2, pt2, &ctx, &draw);
    assert!(tapped.effects.contains(&expected2) && !palette.is_open());
}

/// A plugin's toggle command whose state is `on`.
fn plugin_toggle(on: Option<bool>) -> PluginCommand {
    PluginCommand {
        plugin_id: String::from("p.marker"),
        plugin_name: String::from("Marker"),
        manifest: manifest_with("p.marker", vec![]),
        bundled: false,
        installed_at: Timestamp(1),
        command: command_with("show-marks", "Show marks", CommandFlags::TOGGLE),
        shortcut: None,
        toggled_on: on,
    }
}

/// Opens `palette` on "show", or refreshes it if it's open, with the plugin's toggle `on` and
/// the app's toggle off. Returns the plugin row's state and how a screen reader hears the
/// plugin's and the app's rows: checked, unchecked, or not a toggle.
fn toggle_marks(
    palette: &mut Palette,
    on: Option<bool>,
) -> (Option<bool>, Option<bool>, Option<bool>) {
    let app_cmds = vec![AppCommand {
        toggled_on: Some(false),
        ..app_cmd("crosshair", "Show crosshair")
    }];
    let plugin_cmds = vec![plugin_toggle(on)];
    let sources = Sources {
        app_commands: &app_cmds,
        plugin_commands: &plugin_cmds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    if palette.query().is_empty() {
        palette.open(None, &ctx);
        drop(palette.draw(placement(), &draw));
        drop(commit(palette, "show", &ctx, &draw));
    } else {
        palette.refresh(&ctx);
    }
    let row = |id: &RowId| {
        palette
            .rows()
            .iter()
            .find(|row| &row.id == id)
            .expect("the query lists the row")
            .toggled_on
    };
    assert_eq!(
        row(&RowId::app_command("crosshair")),
        Some(false),
        "the app's toggle is off"
    );
    let plugin_row = row(&RowId::plugin_command("p.marker", "show-marks"));
    let frame = palette.draw(placement(), &draw);
    let sem = frame.semantic.as_ref().expect("semantic tree present");
    (
        plugin_row,
        find_label(sem, "Show marks").and_then(|node| node.states.checked),
        find_label(sem, "Show crosshair").and_then(|node| node.states.checked),
    )
}

#[test]
fn an_open_palette_marks_a_plugins_toggle_and_follows_its_state() {
    let mut palette = Palette::new();
    assert_eq!(
        toggle_marks(&mut palette, Some(true)),
        (Some(true), Some(true), Some(false)),
        "on: marked, and the app's toggle reads as off"
    );
    assert_eq!(
        toggle_marks(&mut palette, Some(false)),
        (Some(false), Some(false), Some(false)),
        "turned off while open: the mark goes, and the row reads as off"
    );
    assert_eq!(
        toggle_marks(&mut palette, None),
        (None, None, Some(false)),
        "unknown after the plugin failed: no mark, and no toggle to hear"
    );
    assert_eq!(
        toggle_marks(&mut palette, Some(true)),
        (Some(true), Some(true), Some(false)),
        "reported on again"
    );
}

#[test]
fn the_shadow_has_the_corners_of_the_box() {
    let history = History::new();
    let sources = Sources::default();
    let ctx = qctx(&sources, &history, 100);
    let radius_of = |theme: &Theme, area: Placement| {
        let mut palette = Palette::new();
        palette.open(None, &ctx);
        let frame = palette.draw(area, &draw_ctx(theme));
        match frame.commands.first() {
            Some(Command::Shadow { radius, .. }) => *radius,
            other => panic!("expected the shadow first, got {other:?}"),
        }
    };
    let short = Placement {
        window_width: 800.0,
        window_height: 60.0,
        anchor: None,
    };
    let huge = themed_with("radius.palette = 500\n");
    let Length::Pixels(cut) = radius_of(&huge, short) else {
        panic!("pixels");
    };
    let box_height = {
        let mut palette = Palette::new();
        palette.open(None, &ctx);
        palette.draw(short, &draw_ctx(&huge)).rect.height
    };
    assert!((cut - box_height / 2.0).abs() < 0.01, "cut to half the box");
    let sharp = themed_with("radius.palette = -3\n");
    assert_eq!(
        radius_of(&sharp, placement()),
        Length::Pixels(0.0),
        "square"
    );
    let box_rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 40.0,
    };
    for (radius, corner) in [
        (f32::INFINITY, 0.0),
        (f32::NAN, 0.0),
        (6.0, 6.0),
        (90.0, 20.0),
    ] {
        let Command::Shadow { radius: drawn, .. } = box_shadow(box_rect, radius) else {
            panic!("a shadow");
        };
        assert_eq!(drawn, Length::Pixels(corner), "radius {radius}");
    }
}
