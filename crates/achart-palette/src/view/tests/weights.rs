//! Which texts of the palette are names and labels, in `weight.label`, and what its form calls the
//! line styles (#984).

use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::{PanePlace, Scope};
use achart_draw::input::NamedKey;
use achart_draw::theme::{ColorToken, WeightToken};
use achart_draw::{Command, Paint, Point, Weight};

use super::symbols::{entry, source};
use super::{commit, draw_ctx, named_key, placement, qctx};
use crate::history::History;
use crate::routing::AskSharing;
use crate::rows::Sources;
use crate::test_support::{add_plugin, app_cmd, ask_provider, dark_theme, plugin_token_schema};
use crate::view::Palette;

const LABEL: Weight = Weight::Token(WeightToken::Label);
const TEXT: Weight = Weight::Token(WeightToken::Text);

/// Where, in which colour and at which weight `commands` draw the text `wanted`.
fn drawn(commands: &[Command], wanted: &str) -> Vec<(Point, Paint, Weight)> {
    let mut found = Vec::new();
    for command in commands {
        match command {
            Command::Text {
                content,
                origin,
                color,
                weight,
                ..
            } if content == wanted => found.push((*origin, *color, *weight)),
            Command::Clip { commands, .. } => found.extend(drawn(commands, wanted)),
            Command::Text { .. }
            | Command::Segments { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Polyline { .. } => {}
        }
    }
    found
}

#[test]
fn rows_and_group_labels_are_labels_and_a_selected_row_stays_as_it_is() {
    let commands = vec![app_cmd("grid", "Grid"), app_cmd("grid.reset", "Grid reset")];
    let adds = vec![add_plugin("p.grid", "Grid lines", vec![], PanePlace::Price)];
    let sources = Sources {
        app_commands: &commands,
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 1_000), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "grid", &ctx, &draw));

    let first = palette.draw(placement(), &draw).commands;
    assert_eq!(palette.selected_index(), Some(0));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let second = palette.draw(placement(), &draw).commands;
    assert_eq!(palette.selected_index(), Some(1));
    for name in ["Grid", "Grid reset", "Grid lines"] {
        let row = drawn(&first, name);
        assert_eq!(row.len(), 1, "{name}");
        assert_eq!(row[0].2, LABEL, "{name}");
        assert_eq!(drawn(&second, name), row, "{name}: selected or not");
    }
    let heading = drawn(&first, "Best match");
    assert_eq!(heading.len(), 1);
    assert_eq!(
        (heading[0].1, heading[0].2),
        (ColorToken::TextMuted.into(), LABEL)
    );
}

#[test]
fn all_sources_is_a_muted_text_among_the_names() {
    let entries = vec![entry("cur", "BTCUSD"), entry("other", "BTCEUR")];
    let symbol_tabs = vec![source("cur", true), source("other", false)];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "btc", &ctx, &draw));
    let commands = palette.draw(placement(), &draw).commands;
    let looks = |name| -> Vec<_> {
        let texts = drawn(&commands, name);
        texts.iter().map(|text| (text.1, text.2)).collect()
    };
    assert_eq!(looks("All sources"), [(ColorToken::TextMuted.into(), TEXT)]);
    assert_eq!(looks("BTCUSD"), [(ColorToken::PaletteText.into(), LABEL)]);
}

#[test]
fn ask_is_muted_until_it_is_what_the_user_searches_in() {
    let asks = vec![ask_provider(
        "ex.ask",
        "Helper",
        vec![],
        AskSharing::QuestionOnly,
    )];
    let sources = Sources {
        ask_providers: &asks,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let look = |scope| {
        let mut palette = Palette::new();
        palette.open(scope, &ctx);
        drop(palette.draw(placement(), &draw));
        drop(commit(&mut palette, "why", &ctx, &draw));
        let texts = drawn(
            &palette.draw(placement(), &draw).commands,
            "Ask Helper: why",
        );
        assert_eq!(texts.len(), 1, "{scope:?}");
        (palette.selected_index(), texts[0].1, texts[0].2)
    };
    assert_eq!(look(None), (None, ColorToken::TextMuted.into(), TEXT));
    let (_, color, weight) = look(Some(Scope::Ask));
    assert_eq!((color, weight), (ColorToken::PaletteText.into(), LABEL));
}

#[test]
fn only_a_forms_main_button_is_in_the_label_weight() {
    let adds = vec![add_plugin("p.rsi", "RSI", vec![], PanePlace::New)];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "rsi", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    let commands = palette.draw(placement(), &draw).commands;
    let weights =
        |name| -> Vec<Weight> { drawn(&commands, name).iter().map(|text| text.2).collect() };
    assert_eq!(weights("Add"), [LABEL], "the main button");
    assert_eq!(weights("Back"), [TEXT], "a quiet one");
    assert_eq!(weights("Period"), [TEXT], "a field's label");
}

#[test]
fn a_forms_line_styles_are_called_as_in_the_settings_form() {
    let mut add = add_plugin("p.lines", "Lines", vec![], PanePlace::New);
    add.schema = plugin_token_schema("p.lines");
    let adds = vec![add];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "lines", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    let commands = palette.draw(placement(), &draw).commands;
    for style in ["Solid", "Dashed", "Dotted"] {
        assert_eq!(drawn(&commands, style).len(), 1, "{style}");
    }
}
