//! Shape with small character maps over the outlines and layout tables of bundled Inter.

use super::*;
use achart_draw::theme::{FontToken, GenericFamily, WeightToken};

fn run(content: &str) -> Run<'_> {
    Run {
        content,
        size: 20.0,
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    }
}

// Replace Inter's cmap in memory with one format 12 group per character, in codepoint
// order. Mapping Hebrew letters to Latin outlines lets us see their visual order.
fn mapped(pairs: &[(char, char)]) -> PreparedFont {
    let mut bytes = INTER.to_vec();
    let record = bytes[12..]
        .chunks_exact(16)
        .find(|r| &r[..4] == b"cmap")
        .unwrap();
    let offset = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
    let count = u32::try_from(pairs.len()).unwrap();
    let mut cmap = vec![
        0x0000_0001_u32,
        0x0003_000a,
        12,
        0x000c_0000,
        16 + 12 * count,
        0,
        count,
    ];
    let inter = Inter::new().unwrap().prepared().face.font().charmap();
    for &(ch, outline) in pairs {
        cmap.extend([
            u32::from(ch),
            u32::from(ch),
            inter.map_unicode(outline).unwrap().to_u32(),
        ]);
    }
    for (word, dest) in cmap.into_iter().zip(bytes[offset..].chunks_exact_mut(4)) {
        dest.copy_from_slice(&word.to_be_bytes());
    }
    PreparedFont::new(Font::new(bytes, 0).unwrap())
}

fn selection(primary: &PreparedFont) -> FontSelection {
    let mut registry = FontRegistry::new().unwrap();
    registry.register("First", 400, GenericFamily::Ui, primary.clone());
    registry.select(&["First".into()], 400)
}

#[test]
fn fallback_keeps_kerning_ligatures_and_the_pen_across_fonts() {
    let first = mapped(&[('H', 'H')]);
    let fonts = selection(&first);
    let inter = Inter::new().unwrap();
    let origin = Point::new(2.25, 30.0);
    let text = "HAV->H";
    for scale in [1.0_f32, 1.5, 2.0] {
        let placed = fonts.place(origin, text, 20.0 * scale);
        let id = inter.prepared().id();
        assert_eq!(
            placed.iter().map(|(f, _)| f.id()).collect::<Vec<_>>(),
            [first.id(), id, id, id, first.id()]
        );
        assert_eq!(
            placed.iter().map(|(_, g)| *g).collect::<Vec<_>>(),
            inter.place(origin, text, 20.0 * scale)
        );
        let metrics = fonts.measure(&run(text), f64::from(scale));
        assert_eq!(metrics, inter.measure(&run(text), f64::from(scale)));
        assert_eq!(
            metrics
                .boundaries
                .iter()
                .map(|b| b.offset)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 5, 6]
        );
    }
}

#[test]
fn a_missing_mark_moves_the_whole_cluster_to_the_first_complete_face() {
    let primary = mapped(&[('B', 'B'), ('H', 'H')]);
    let fonts = selection(&primary);
    let text = "BH\u{301}B";
    let placed = fonts.place(Point::new(0.0, 0.0), text, 20.0);
    let inter = Inter::new().unwrap().prepared();
    assert_eq!(
        placed.iter().map(|(f, _)| f.id()).collect::<Vec<_>>(),
        [primary.id(), inter.id(), inter.id(), primary.id()]
    );
    assert_eq!(
        fonts.measure(&run(text), 1.0),
        inter.measure(&run(text), 1.0)
    );
}

#[test]
fn rtl_fallback_reverses_spans_and_keeps_original_byte_offsets() {
    let primary = mapped(&[('א', 'H'), ('ב', 'B')]);
    let fonts = selection(&primary);
    let text = "אAVב";
    let placed = fonts.place(Point::new(0.0, 0.0), text, 20.0);
    let inter = Inter::new().unwrap().prepared();
    let expected =
        ["B", "V", "A", "H"].map(|s| inter.place(Point::new(0.0, 0.0), s, 20.0)[0].key.glyph);
    assert_eq!(
        placed.iter().map(|(_, g)| g.key.glyph).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        placed.iter().map(|(f, _)| f.id()).collect::<Vec<_>>(),
        [primary.id(), inter.id(), inter.id(), primary.id()]
    );
    let metrics = fonts.measure(&run(text), 1.0);
    assert_eq!(
        metrics
            .boundaries
            .iter()
            .map(|b| b.offset)
            .collect::<Vec<_>>(),
        [0, 2, 3, 4, 6]
    );
    for (caret, (_, glyph)) in metrics.boundaries.iter().skip(1).zip(placed.iter().rev()) {
        assert_eq!(caret.x.floor().to_bits(), glyph.x.to_bits());
        assert_eq!(subpixel_step(caret.x.fract()), glyph.key.step);
    }
}

#[test]
fn missing_everywhere_and_limits_match_the_primary_face() {
    let first = mapped(&[('H', 'H')]);
    let fonts = selection(&first);
    for text in ["", "H", "HאH"] {
        assert_eq!(
            fonts.measure(&run(text), 1.0),
            first.measure(&run(text), 1.0)
        );
        let placed = fonts.place(Point::new(0.0, 0.0), text, 20.0);
        assert!(placed.iter().all(|(font, _)| font.id() == first.id()));
    }
    assert!(fonts.place(Point::new(f32::NAN, 0.0), "A", 20.0).is_empty());
    assert!(
        fonts
            .place(Point::new(0.0, 0.0), "A", MAX_SIZE + 1.0)
            .is_empty()
    );
    assert_eq!(fonts.measure(&run("A"), 100.0), Metrics::default());
}

#[test]
fn arabic_letters_join_across_a_change_of_font() {
    // HarfRust can use Unicode presentation forms in a font without Arabic GSUB.
    // Beh starts the pair, teh ends it. Neither should take its isolated form.
    let beh = mapped(&[('ب', 'B'), ('\u{fe91}', 'H')]);
    let teh = mapped(&[('ت', 'T'), ('\u{fe96}', 'X')]);
    let mut registry = FontRegistry::new().unwrap();
    registry.register("Beh", 400, GenericFamily::Ui, beh.clone());
    registry.register("Teh", 400, GenericFamily::Ui, teh.clone());
    let fonts = registry.select(&["Beh".into(), "Teh".into()], 400);
    let origin = Point::new(0.0, 0.0);
    let placed = fonts.place(origin, "بت", 20.0);
    let expected = Inter::new().unwrap().place(origin, "XH", 20.0);
    assert_eq!(placed.len(), 2);
    assert_eq!(placed[0].0.id(), teh.id());
    assert_eq!(placed[1].0.id(), beh.id());
    assert_eq!(placed[0].1.key.glyph, expected[0].key.glyph);
    assert_eq!(placed[1].1.key.glyph, expected[1].key.glyph);
}
