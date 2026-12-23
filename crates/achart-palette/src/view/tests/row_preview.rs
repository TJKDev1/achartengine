//! The preview of the selected Add row: when it starts, and every way it ends (#849).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::manifest::Permission;
use achart_abi::palette::{PanePlace, Scope};
use achart_draw::input::NamedKey;

use super::{commit, draw_ctx, named_key, placement, qctx};
use crate::history::History;
use crate::rows::{AddPlugin, PaletteAction, QueryContext, Sources};
use crate::test_support::{add_plugin, dark_theme};
use crate::view::{DrawContext, PREVIEW_REST_NANOS, Palette, PaletteEffect, PaletteLevel};

/// When the tests' events happen.
const NOW: i64 = 1_000_000_000;
/// When a selection made at [`NOW`] has rested.
const RESTED: i64 = NOW + PREVIEW_REST_NANOS;

fn plugins() -> Vec<AddPlugin> {
    vec![
        add_plugin("achart.rsi", "RSI", vec![], PanePlace::New),
        add_plugin("achart.rsx", "RSX", vec![], PanePlace::New),
    ]
}

fn at<'a>(ctx: &QueryContext<'a>, now: i64) -> QueryContext<'a> {
    QueryContext {
        now: achart_core::Timestamp(now),
        ..*ctx
    }
}

/// The palette after `rs` in the Add scope, whose first row, RSI, is selected at [`NOW`].
fn searching(ctx: &QueryContext<'_>, draw: &DrawContext<'_>) -> Palette {
    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), ctx);
    drop(palette.draw(placement(), draw));
    let typed = commit(&mut palette, "rs", ctx, draw);
    assert!(previews(&typed.effects).is_empty(), "not at once");
    palette
}

/// The plugins `effects` preview, with `-` for each preview taken back, in order.
fn previews(effects: &[PaletteEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            PaletteEffect::PreviewRow { plugin, .. } => Some(plugin.clone()),
            PaletteEffect::UpdatePreview { plugin, .. } => Some(alloc::format!("form {plugin}")),
            PaletteEffect::AbandonPreview => Some(String::from("-")),
            PaletteEffect::Close
            | PaletteEffect::Activate(_)
            | PaletteEffect::QueryChanged { .. }
            | PaletteEffect::DisableSearchAsYouType { .. }
            | PaletteEffect::RunPlan { .. }
            | PaletteEffect::SubmitAsk { .. }
            | PaletteEffect::SymbolSearchChanged(_)
            | PaletteEffect::Rebind(_)
            | PaletteEffect::TogglePin { .. } => None,
        })
        .collect()
}

/// Runs `body` with a palette whose RSI row is previewed.
fn with_preview(body: impl FnOnce(Palette, &QueryContext<'_>, &DrawContext<'_>)) {
    let adds = plugins();
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, NOW), draw_ctx(&theme));
    let mut palette = searching(&ctx, &draw);
    let shown = palette.tick(&at(&ctx, RESTED));
    assert_eq!(previews(&shown), ["achart.rsi"], "the selection rested");
    body(palette, &at(&ctx, RESTED), &draw);
}

#[test]
fn a_preview_starts_once_the_selection_has_rested() {
    let adds = plugins();
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, NOW), draw_ctx(&theme));
    let mut palette = searching(&ctx, &draw);
    assert!(palette.tick(&at(&ctx, RESTED - 1)).is_empty(), "too soon");
    // Moving on starts the rest again, so passing a row previews nothing.
    let moved = palette.input(
        &named_key(NamedKey::ArrowDown),
        &at(&ctx, RESTED - 1),
        &draw,
    );
    assert!(previews(&moved.effects).is_empty(), "RSI was only passed");
    assert!(palette.tick(&at(&ctx, RESTED)).is_empty());
    let later = RESTED - 1 + PREVIEW_REST_NANOS;
    assert_eq!(previews(&palette.tick(&at(&ctx, later))), ["achart.rsx"]);
    assert!(palette.tick(&at(&ctx, later + 1)).is_empty(), "only once");
}

#[test]
fn moving_the_selection_takes_the_preview_back() {
    with_preview(|mut palette, ctx, draw| {
        let moved = palette.input(&named_key(NamedKey::ArrowDown), ctx, draw);
        assert_eq!(previews(&moved.effects), ["-"]);
        let next = palette.tick(&at(ctx, RESTED + PREVIEW_REST_NANOS));
        assert_eq!(previews(&next), ["achart.rsx"], "then the next row's");
    });
}

#[test]
fn typing_escape_closing_and_a_vanished_row_take_the_preview_back() {
    with_preview(|mut palette, ctx, draw| {
        let typed = commit(&mut palette, "zzz", ctx, draw);
        assert_eq!(previews(&typed.effects), ["-"], "no row matches");
    });
    with_preview(|mut palette, ctx, draw| {
        let escaped = palette.input(&named_key(NamedKey::Escape), ctx, draw);
        assert_eq!(previews(&escaped.effects), ["-"], "Escape clears the query");
    });
    with_preview(|mut palette, _, _| {
        assert_eq!(
            palette.close(),
            [PaletteEffect::AbandonPreview, PaletteEffect::Close]
        );
    });
    with_preview(|mut palette, ctx, _| {
        let nothing = Sources::default();
        let without = QueryContext {
            sources: &nothing,
            ..*ctx
        };
        palette.refresh(&without);
        assert_eq!(previews(&palette.tick(&without)), ["-"], "uninstalled");
    });
}

#[test]
fn undo_and_an_outside_edit_take_it_back_until_the_selection_moves() {
    let ends: [fn(&mut Palette) -> Vec<PaletteEffect>; 2] =
        [Palette::undo_pressed, Palette::before_external_edit];
    for end in ends {
        with_preview(|mut palette, ctx, draw| {
            assert_eq!(end(&mut palette), [PaletteEffect::AbandonPreview]);
            assert!(end(&mut palette).is_empty(), "once");
            let later = at(ctx, RESTED + 2 * PREVIEW_REST_NANOS);
            assert!(palette.tick(&later).is_empty(), "the row stays without it");
            drop(palette.input(&named_key(NamedKey::ArrowDown), &later, draw));
            drop(palette.input(&named_key(NamedKey::ArrowUp), &later, draw));
            let again = palette.tick(&at(ctx, RESTED + 3 * PREVIEW_REST_NANOS));
            assert_eq!(previews(&again), ["achart.rsi"], "moving back asks again");
        });
    }
}

#[test]
fn opening_the_form_keeps_the_preview_and_leaving_it_takes_it_back() {
    with_preview(|mut palette, ctx, draw| {
        let opened = palette.input(&named_key(NamedKey::Enter), ctx, draw);
        assert!(matches!(palette.level(), PaletteLevel::Form { .. }));
        let [
            PaletteEffect::UpdatePreview {
                plugin,
                inputs,
                place,
            },
        ] = opened.effects.as_slice()
        else {
            panic!("the form takes the preview over: {:?}", opened.effects);
        };
        assert_eq!((plugin.as_str(), *place), ("achart.rsi", PanePlace::New));
        assert!(!inputs.is_empty(), "with the values the row had");
        drop(palette.draw(placement(), draw));
        let left = palette.input(&named_key(NamedKey::Escape), ctx, draw);
        assert_eq!(previews(&left.effects), ["-"]);
    });
}

#[test]
fn picking_the_row_adds_it_without_taking_the_preview_back() {
    let adds = plugins();
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, NOW), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "rsi 21", &ctx, &draw));
    let rested = at(&ctx, RESTED);
    let shown = palette.tick(&rested);
    let [PaletteEffect::PreviewRow { inputs, .. }] = shown.as_slice() else {
        panic!("a preview: {shown:?}");
    };
    let picked = palette.input(&named_key(NamedKey::Enter), &rested, &draw);
    let add = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: String::from("achart.rsi"),
        inputs: inputs.clone(),
        place: PanePlace::New,
    });
    assert_eq!(picked.effects, [add, PaletteEffect::Close]);
}

#[test]
fn a_plugin_that_could_reach_outside_the_graph_waits_for_a_pick() {
    let subscribe = Permission::Bus {
        publish: vec![],
        subscribe: vec![String::from("symbol.1")],
    };
    let publish = Permission::Bus {
        publish: vec![String::from("symbol.1")],
        subscribe: vec![],
    };
    for (permission, previewed) in [
        (subscribe, true),
        (publish, false),
        (Permission::Storage, false),
        (Permission::Net(vec![String::from("a.example")]), false),
        (Permission::Notify, false),
        (Permission::UserHosts, false),
    ] {
        let adds = vec![add_plugin(
            "achart.rsi",
            "RSI",
            vec![permission.clone()],
            PanePlace::New,
        )];
        let sources = Sources {
            add_plugins: &adds,
            ..Sources::default()
        };
        let (history, theme) = (History::new(), dark_theme());
        let (ctx, draw) = (qctx(&sources, &history, NOW), draw_ctx(&theme));
        let mut palette = searching(&ctx, &draw);
        let shown = palette.tick(&at(&ctx, RESTED));
        assert_eq!(!shown.is_empty(), previewed, "{permission:?}");
    }
}

#[test]
fn an_open_form_starts_no_row_preview() {
    let adds = plugins();
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, NOW), draw_ctx(&theme));
    let mut palette = searching(&ctx, &draw);
    // Before the row has rested.
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    assert!(matches!(palette.level(), PaletteLevel::Form { .. }));
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    let later = palette.tick(&at(&ctx, RESTED + PREVIEW_REST_NANOS));
    assert!(previews(&later).is_empty(), "the form previews: {later:?}");
}

#[test]
fn another_action_ends_the_preview_of_a_row_that_stays_selected() {
    with_preview(|mut palette, ctx, _| {
        let before = palette.state.row_preview.clone();
        let other = PaletteEffect::Activate(PaletteAction::AddPlugin {
            plugin: String::from("achart.rsx"),
            inputs: achart_core::Settings::new(),
            place: PanePlace::New,
        });
        let effects = palette.follow_selection(before, vec![other.clone()], ctx);
        assert_eq!(effects, [PaletteEffect::AbandonPreview, other]);
        assert!(palette.undo_pressed().is_empty(), "it is over");
        assert!(
            palette
                .tick(&at(ctx, RESTED + PREVIEW_REST_NANOS))
                .is_empty()
        );
    });
}
