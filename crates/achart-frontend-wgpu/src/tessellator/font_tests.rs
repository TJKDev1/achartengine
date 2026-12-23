use std::rc::Rc;
use std::sync::Arc;

use achart_draw::text::{Measure, Run};
use achart_draw::theme::{
    ColorToken, FontToken, GenericFamily, Layer, Theme, Token, Value, WeightToken,
};
use achart_draw::{Command, Point, Weight};
use achart_text::{FontRegistry, Inter, PreparedFont};

use super::Tessellator;
use crate::TextMeasurer;

// Replace Inter SemiBold's cmap with a single format 12 group: 'i' draws as 'W'. A second
// letter needs fallback and the advance shows which face supplied the first. SemiBold is the
// built-in face the fallback picks at weight 700.
fn wide_i() -> PreparedFont {
    let mut bytes = include_bytes!("../../../achart-text/fonts/Inter-SemiBold.ttf").to_vec();
    let record = bytes[12..]
        .chunks_exact(16)
        .find(|r| &r[..4] == b"cmap")
        .unwrap();
    let offset = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
    let wide = Inter::semibold()
        .unwrap()
        .place(Point::new(0.0, 0.0), "W", 20.0)[0]
        .key
        .glyph;
    let i = u32::from('i');
    let cmap = [1, 0x0003_000a, 12, 0x000c_0000, 28, 0, 1, i, i, wide];
    for (word, dest) in cmap.into_iter().zip(bytes[offset..].chunks_exact_mut(4)) {
        dest.copy_from_slice(&word.to_be_bytes());
    }
    PreparedFont::from_bytes(bytes, 0).unwrap()
}

fn fonts() -> Arc<FontRegistry> {
    let mut fonts = FontRegistry::new().unwrap();
    let regular = Inter::new().unwrap().prepared().clone();
    fonts.register("Display", 400, GenericFamily::Serif, regular);
    fonts.register("Display", 700, GenericFamily::Serif, wide_i());
    Arc::new(fonts)
}

fn theme() -> Theme {
    let mut layer = Layer::new("chart");
    for (token, value) in [
        (Token::Font(FontToken::Axis), "Absent, Display, ui"),
        (Token::Weight(WeightToken::Text), "700"),
    ] {
        layer.set(token, Value::parse_for(token.kind(), value).unwrap());
    }
    Theme::default().with(layer)
}

fn run(content: &str) -> Run<'_> {
    Run {
        content,
        size: 10.0,
        font: FontToken::Axis.into(),
        weight: WeightToken::Text.into(),
    }
}

/// `run` at the default theme's 600, which bundled Inter draws in SemiBold.
fn strong(content: &str) -> Run<'_> {
    Run {
        weight: WeightToken::Strong.into(),
        ..run(content)
    }
}

fn draw(tess: &mut Tessellator, theme: &Theme, run: &Run<'_>) -> Vec<u8> {
    let label = Command::Text {
        origin: Point::new(5.0, 15.0),
        content: run.content.into(),
        size: run.size.into(),
        color: ColorToken::Text.into(),
        font: run.font.clone(),
        weight: run.weight,
    };
    tess.vertex_bytes(theme, &[label.clone(), label], 100, 50)
}

#[test]
fn the_same_faces_supply_metrics_and_masks_for_tokens_and_resolved_runs() {
    let registry = fonts();
    let measure = TextMeasurer::with_scale_factor(2.0).unwrap();
    measure.set_fonts(Arc::clone(&registry));
    let mut tess = Tessellator::new().unwrap();
    tess.set_scale_factor(2.0);
    tess.set_fonts(registry);
    let mut reference = Tessellator::new().unwrap();
    reference.set_scale_factor(2.0);
    let base = Theme::default();
    // wide_i maps i to W and has no H, so the built-in SemiBold, the closest to 700, supplies
    // H by fallback. Both metrics and masks for iH should therefore match SemiBold's WH.
    let expected = draw(&mut reference, &base, &strong("WH"));
    let metrics = Inter::semibold().unwrap().measure(&run("WH"), 2.0);
    let chart = theme();
    let resolved = Run {
        font: chart.font(FontToken::Axis),
        weight: Weight::Number(700),
        ..run("iH")
    };
    for (case, theme, label) in [("resolved", base, resolved), ("tokens", chart, run("iH"))] {
        measure.set_theme(theme.clone());
        assert_eq!(measure.measure(&label), metrics, "{case}");
        assert_eq!(draw(&mut tess, &theme, &label), expected, "{case}");
        assert_eq!(tess.missing_families(), ["Absent"], "{case}");
        assert_eq!(measure.measure(&label), metrics, "{case}");
        // Repeated measurements accumulate one warning; the first read drains it.
        assert_eq!(measure.take_missing_families(), ["Absent"], "{case}");
        assert!(measure.take_missing_families().is_empty(), "{case}");
    }
    // Frame diagnostics expire even when the next frame has no labels to select.
    tess.vertex_bytes(&Theme::default(), &[], 100, 50);
    assert!(tess.missing_families().is_empty());
}

#[test]
fn the_fallback_face_rasterises_its_own_glyph() {
    // At 10px only bundled Inter hints the zero. Drawing its glyph id with
    // the app face would give different coverage even with identical outlines.
    let mut tess = Tessellator::new().unwrap();
    tess.set_fonts(fonts());
    let mut reference = Tessellator::new().unwrap();
    draw(&mut tess, &theme(), &run("0"));
    draw(&mut reference, &Theme::default(), &strong("0"));
    assert_eq!(tess.atlas().coverage(), reference.atlas().coverage());
}

#[test]
fn shared_measurer_invalidates_layout_only_when_font_selection_changes() {
    let measure = Rc::new(TextMeasurer::new().unwrap());
    // Desktop keeps the concrete handle after handing a clone to the layout cache.
    let layout: Rc<dyn Measure> = Rc::<TextMeasurer>::clone(&measure);
    let chart = theme();
    measure.set_theme(chart.clone());
    measure.set_theme(chart.clone());
    assert_eq!(layout.generation(), 1);
    let narrow = layout.measure(&run("iH"));

    let registry = fonts();
    measure.set_fonts(Arc::clone(&registry));
    assert_eq!(layout.generation(), 2);
    assert!(
        measure.take_missing_families().is_empty(),
        "old registry warnings cleared"
    );
    assert!(layout.measure(&run("iH")).advance > narrow.advance);

    // Another handle to the same allocation preserves cached metrics and warnings.
    measure.set_fonts(registry);
    assert_eq!(layout.generation(), 2);
    let mut colors = Layer::new("colors");
    let text = Token::Color(ColorToken::Text);
    colors.set(text, Value::parse_for(text.kind(), "#ababab").unwrap());
    measure.set_theme(chart.clone().with(colors));
    assert_eq!(layout.generation(), 2, "colors do not affect shaping");
    assert_eq!(measure.take_missing_families(), ["Absent"]);

    let mut regular = Layer::new("regular");
    let weight = Token::Weight(WeightToken::Text);
    regular.set(weight, Value::parse_for(weight.kind(), "400").unwrap());
    measure.set_theme(chart.with(regular));
    assert_eq!(layout.generation(), 3, "weight alone changes shaping");
    let expected = Inter::new().unwrap().measure(&run("iH"), 1.0);
    assert_eq!(layout.measure(&run("iH")), expected);
}

#[test]
fn replacing_the_registry_requires_a_full_atlas_upload() {
    let registry = fonts();
    let chart = theme();
    let mut tess = Tessellator::new().unwrap();
    tess.set_fonts(Arc::clone(&registry));
    draw(&mut tess, &chart, &run("iH"));
    // Drain the first upload. The same Arc leaves the GPU copy current, while
    // a different allocation clears the atlas and marks every row for upload.
    let _ = tess.atlas_mut().take_changed_rows();
    tess.set_fonts(registry);
    assert_eq!(tess.atlas_mut().take_changed_rows(), None);
    tess.set_fonts(Arc::new(FontRegistry::new().unwrap()));
    assert!(tess.missing_families().is_empty());
    assert_eq!(
        tess.atlas_mut().take_changed_rows(),
        Some(0..tess.atlas().size())
    );
    let mut fresh = Tessellator::new().unwrap();
    assert_eq!(
        draw(&mut tess, &chart, &run("iH")),
        draw(&mut fresh, &chart, &run("iH"))
    );
    assert_eq!(tess.atlas().coverage(), fresh.atlas().coverage());
}
