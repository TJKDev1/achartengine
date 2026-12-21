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

fn table_offset(tag: [u8; 4]) -> usize {
    let record = INTER[12..]
        .chunks_exact(16)
        .find(|r| r[..4] == tag)
        .unwrap();
    u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize
}

fn mapped(pairs: &[(char, char)]) -> PreparedFont {
    PreparedFont::new(Font::new(mapped_bytes(pairs), 0).unwrap())
}

// Replace Inter's cmap in memory with one format 12 group per character, in codepoint
// order. Mapping Hebrew letters to Latin outlines lets us see their visual order.
fn mapped_bytes(pairs: &[(char, char)]) -> Vec<u8> {
    let mut bytes = INTER.to_vec();
    let offset = table_offset(*b"cmap");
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
    bytes
}

fn selection(primary: &PreparedFont) -> FontSelection {
    let mut registry = FontRegistry::new().unwrap();
    registry.register("First", 400, GenericFamily::Ui, primary.clone());
    registry.select(&["First".into()], 400)
}

#[test]
fn a_label_missing_entirely_from_the_primary_uses_the_fallback() {
    let fonts = selection(&mapped(&[('H', 'H')]));
    let inter = Inter::new().unwrap();
    let origin = Point::new(0.0, 0.0);
    let placed = fonts.place(origin, "123.45", 20.0);
    assert_eq!(placed.len(), 6);
    assert!(
        placed
            .iter()
            .all(|(font, _)| font.id() == inter.prepared().id())
    );
    assert_eq!(
        fonts.measure(&run("123.45"), 1.0),
        inter.measure(&run("123.45"), 1.0)
    );
}

#[test]
fn fallback_keeps_kerning_ligatures_and_the_pen_across_fonts() {
    let first = mapped(&[('H', 'H')]);
    let fonts = selection(&first);
    let inter = Inter::new().unwrap();
    let origin = Point::new(2.25, 30.0);
    let text = concat!("H", "AV->", "H");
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
    // The pair بت needs the initial form of ب and the final form of ت.
    let initial = mapped(&[('ب', 'B'), ('\u{fe91}', 'H')]);
    let terminal = mapped(&[('ت', 'T'), ('\u{fe96}', 'X')]);
    let mut registry = FontRegistry::new().unwrap();
    registry.register("Initial", 400, GenericFamily::Ui, initial.clone());
    registry.register("Terminal", 400, GenericFamily::Ui, terminal.clone());
    let fonts = registry.select(&["Initial".into(), "Terminal".into()], 400);
    let origin = Point::new(0.0, 0.0);
    let placed = fonts.place(origin, "بت", 20.0);
    let expected = Inter::new().unwrap().place(origin, "XH", 20.0);
    assert_eq!(placed.len(), 2);
    assert_eq!(placed[0].0.id(), terminal.id());
    assert_eq!(placed[1].0.id(), initial.id());
    assert_eq!(placed[0].1.key.glyph, expected[0].key.glyph);
    assert_eq!(placed[1].1.key.glyph, expected[1].key.glyph);
}

#[test]
fn a_partial_fallback_uses_only_the_line_metrics_of_faces_that_draw() {
    fn face(ch: char, ascent: i16, descent: i16) -> PreparedFont {
        let mut bytes = mapped_bytes(&[(ch, ch)]);
        // Set both the horizontal header and the OS/2 typographic metrics.
        for offset in [table_offset(*b"hhea") + 4, table_offset(*b"OS/2") + 68] {
            bytes[offset..offset + 2].copy_from_slice(&ascent.to_be_bytes());
            bytes[offset + 2..offset + 4].copy_from_slice(&(-descent).to_be_bytes());
        }
        PreparedFont::new(Font::new(bytes, 0).unwrap())
    }

    let first = face('A', 1024, 256);
    let second = face('B', 2048, 128);
    let third = face('C', 512, 1024);
    let mut registry = FontRegistry::new().unwrap();
    for (name, font) in [("First", &first), ("Second", &second), ("Third", &third)] {
        registry.register(name, 400, GenericFamily::Ui, font.clone());
    }
    let fonts = registry.select(&["First".into(), "Second".into(), "Third".into()], 400);
    let placed = fonts.place(Point::new(0.0, 0.0), "ABCBA", 20.0);
    assert_eq!(
        placed.iter().map(|(font, _)| font.id()).collect::<Vec<_>>(),
        [first.id(), second.id(), third.id(), second.id(), first.id()]
    );
    // Inter has 2048 units per em. The second face is tallest above the baseline,
    // the third below it. An unused fallback must not enlarge the line.
    for (text, up, down) in [
        ("", 10.0_f32, 2.5_f32),
        ("AB", 20.0, 2.5),
        ("ABCBA", 20.0, 10.0),
    ] {
        let metrics = fonts.measure(&run(text), 2.0);
        assert_eq!(metrics.ascent.to_bits(), up.to_bits(), "{text:?}");
        assert_eq!(metrics.descent.to_bits(), down.to_bits(), "{text:?}");
    }
}
