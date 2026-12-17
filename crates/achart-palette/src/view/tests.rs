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
use crate::history::{History, RowId};
use crate::plan::{PlanEnvironment, PlanPlugin};
use crate::query::NoIntents;
use crate::routing::AskSharing;
use crate::rows::{
    AppCommand, PaletteAction, PluginCommand, ProviderStatus, QueryContext, SearchProvider, Sources,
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

fn count_accent_fills(commands: &[Command]) -> usize {
    commands
        .iter()
        .map(|cmd| match cmd {
            Command::FillRects { color, rects } if *color == Paint::Token(ColorToken::Accent) => {
                rects.len()
            }
            Command::Clip { commands, .. } => count_accent_fills(commands),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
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
    let node = find_label(frame.semantic.as_ref().expect("sem"), label).expect("label present");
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
    let p_center = Placement {
        window_width: 1200.0,
        window_height: 800.0,
        anchor: None,
    };
    let c = palette_rect(p_center, style.width, style.max_height, 16.0);
    assert!(
        (c.x - 320.0).abs() < 0.01 && (c.y - 16.0).abs() < 0.01,
        "exact centred"
    );
    assert!(
        (c.width - 560.0).abs() < 0.01 && (c.height - 440.0).abs() < 0.01,
        "size"
    );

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
    let a = palette_rect(p_anchor, style.width, style.max_height, 10.0);
    assert!(
        (a.y - 73.0).abs() < 0.01 && (a.x - 100.0).abs() < 0.01,
        "anchored gap"
    );
}

#[test]
fn palette_rect_clamps_small_and_tiny_windows() {
    let style = PaletteStyle::default();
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
    let clamped = palette_rect(p_small, style.width, style.max_height, 16.0);
    assert!(
        (clamped.width - 368.0).abs() < 0.01 && (clamped.height - 268.0).abs() < 0.01,
        "margin"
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
    let draw = DrawContext {
        theme: &theme,
        measure: &HalfEm,
    };

    let mut palette = Palette::new();
    assert!(
        !palette.is_open() && palette.draw(placement(), &draw).commands.is_empty(),
        "closed"
    );
    palette.open(None, &ctx);
    let frame = palette.draw(placement(), &draw);
    assert!(
        !frame.commands.is_empty() && frame.text_area.is_some(),
        "open draws"
    );
    assert!(
        find_role(frame.semantic.as_ref().expect("sem"), Role::TextField).is_some(),
        "TextField"
    );
    assert!(
        palette
            .input(&named_key(NamedKey::Enter), &ctx, &draw)
            .effects
            .is_empty(),
        "empty Enter"
    );

    let prefix = commit(&mut palette, ">", &ctx, &draw);
    assert_eq!(
        palette.scope(),
        Some(Scope::Commands),
        "`>` selects Commands"
    );
    assert_eq!(palette.query(), "", "prefix stripped");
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

#[test]
fn pointer_click_guard_turn_off_banner_and_row_activation() {
    let app_cmds = vec![app_cmd("view.reset", "Reset View")];
    let providers = vec![SearchProvider {
        plugin_id: String::from("net.search"),
        name: String::from("WebLookup"),
        manifest: manifest_with("net.search", vec![Permission::UserHosts]),
        bundled: false,
        installed_at: Timestamp(10),
        commands: vec![],
        search_as_you_type: true,
        status: ProviderStatus::Idle,
    }];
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
    let row = find_label(frame.semantic.as_ref().expect("sem"), "Reset View").expect("row");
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
        "activates"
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
        "waits"
    );
    assert!(palette.is_waiting_for_catalogs(), "waiting active");
    assert!(
        palette
            .catalog_answered("cat.slow", &ctx0)
            .contains(&PaletteEffect::Close),
        "answer"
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
        "cancels"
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
        "Escape"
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
        "t1"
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
        "same"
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
        "x"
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
        "abandons"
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
                false,
                Timestamp(100 + i)
            ),
            "rec"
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
        "Up"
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
        find_label(sens_f.semantic.as_ref().expect("sem"), "Sensitive command").is_some(),
        "footer"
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
        "wait"
    );
    let wf = palette.draw(placement(), &draw);
    assert!(
        find_label(wf.semantic.as_ref().expect("sem"), "Waiting for sources").is_some(),
        "footer"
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

#[test]
fn multi_group_buttons_headings_accent_and_secondary_click() {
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
    let sem = frame.semantic.as_ref().expect("sem");
    let has_toggle = find_label(sem, "✓ Grid Toggle [G]").is_some();
    let has_hint = find_label(sem, "Grid Ind — Configure inputs").is_some();
    assert!(has_toggle && has_hint, "formatted toggle, shortcut, hint");
    let counts = (count_label(sem, "Commands"), count_label(sem, "Add"));
    assert_eq!(counts, (1, 1), "each group heading appears once");
    assert_eq!(count_accent_fills(&frame.commands), 1, "one Accent fill");
    let h = find_role(sem, Role::ScrollArea)
        .expect("ScrollArea")
        .rect
        .height;
    assert!(h > 200.0 && h < 400.0, "search_tree scroll height");

    let r = frame.rect;
    let sec = pointer(
        PointerAction::Pressed(MouseButton::Secondary),
        r.x + 10.0,
        r.y + 10.0,
    );
    assert!(
        palette.input(&sec, &ctx, &draw).used && palette.is_open(),
        "sec"
    );
    let btn = click_label(&mut palette, placement(), &ctx, &draw, "Grid Toggle");
    let act = PaletteAction::RunAppCommand {
        command: String::from("cmd.grid"),
        arguments: None,
    };
    assert!(
        btn.effects.contains(&PaletteEffect::Activate(act)),
        "activates"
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
    let sem2 = f2.semantic.as_ref().expect("sem");
    assert!(
        find_role(sem2, Role::List).is_some(),
        "single group renders List"
    );
    let r2 = find_label(sem2, "Grid Toggle").expect("row");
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
        "touch"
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
    let sc = find_role(f3.semantic.as_ref().expect("sem"), Role::ScrollArea).expect("scroll");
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
        "title"
    );
    let ff = palette.draw(placement(), &draw);
    let sc = find_role(ff.semantic.as_ref().expect("sem"), Role::ScrollArea).expect("scroll");
    assert!(sc.rect.height > 200.0, "form scroll height");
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
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    assert!(
        matches!(palette.level(), PaletteLevel::Form { state, .. } if state.title() == "Plug Execute"),
        "title"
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
    let updated = matches!(palette.level(), PaletteLevel::Ask(s) if s.plan.as_ref().expect("p").steps[0].title.contains("price pane"));
    assert!(updated, "edited Add step updates title");
}
