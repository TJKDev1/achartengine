//! The texture glyphs are drawn from: one byte of coverage per texel.
//!
//! Glyphs are packed in rows, left to right. When a glyph doesn't fit in what's left of a row, a
//! new row starts below the tallest glyph of the last one. Text in a chart uses a few sizes of
//! one font, so the glyphs in a row are close in height and little space goes to waste.

use core::ops::Range;

/// The width and height of the atlas, in texels.
///
/// A 12 pixel glyph takes about 10 by 12 texels with its padding, so 1024 by 1024 holds about
/// 8,700 of them, far more than the digits and labels of a chart need. Every GPU wgpu runs
/// on takes textures of at least 2048 texels a side.
pub(crate) const ATLAS_SIZE: u32 = 1024;

/// Empty texels left after each glyph, so a glyph never picks up a neighbour's coverage.
const PADDING: u32 = 1;

/// The texel at the top left is fully covered. Solid shapes sample it, so they draw with the
/// same pipeline as text.
pub(crate) const SOLID_TEXEL: [u32; 2] = [0, 0];

/// The top of the row below the solid texel's, where glyphs too wide to sit beside it go.
const SECOND_ROW_TOP: u32 = 1 + PADDING;

/// Where a glyph sits in the atlas, in texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AtlasRect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The coverage texture and the space left in it.
#[derive(Debug)]
pub(crate) struct Atlas {
    /// `ATLAS_SIZE` rows of `ATLAS_SIZE` bytes each, top row first.
    coverage: Vec<u8>,
    /// Where the next glyph in the current row goes.
    cursor_x: u32,
    /// The top of the current row.
    row_top: u32,
    /// The height of the tallest glyph in the current row.
    row_height: u32,
    /// The rows changed since the GPU last copied the atlas, if any.
    changed_rows: Option<Range<u32>>,
}

impl Atlas {
    /// An atlas holding only the solid texel. All of it needs copying to the GPU.
    pub(crate) fn new() -> Self {
        let mut atlas = Self {
            coverage: vec![0; texel_count(ATLAS_SIZE, ATLAS_SIZE)],
            cursor_x: 0,
            row_top: 0,
            row_height: 0,
            changed_rows: None,
        };
        atlas.clear();
        atlas
    }

    /// Removes every glyph and keeps the solid texel.
    pub(crate) fn clear(&mut self) {
        self.coverage.fill(0);
        let [x, y] = SOLID_TEXEL;
        if let Some(texel) = self.coverage.get_mut(texel_index(x, y)) {
            *texel = u8::MAX;
        }
        self.cursor_x = x + 1 + PADDING;
        self.row_top = y;
        self.row_height = 1;
        self.changed_rows = Some(0..ATLAS_SIZE);
    }

    /// Whether a glyph of `width` by `height` texels fits in an empty atlas. A glyph too wide
    /// for the row beside the solid texel goes in the row below it.
    pub(crate) const fn can_hold(width: u32, height: u32) -> bool {
        width <= ATLAS_SIZE && SECOND_ROW_TOP + height <= ATLAS_SIZE
    }

    /// Copies a glyph's coverage, `width` texels per row, into free space. `None` when the
    /// atlas is full, or `coverage` holds fewer than `width` by `height` bytes.
    pub(crate) fn insert(&mut self, width: u32, height: u32, coverage: &[u8]) -> Option<AtlasRect> {
        if coverage.len() < texel_count(width, height) {
            return None;
        }
        let rect = self.allocate(width, height)?;
        let rows = coverage.chunks_exact(width as usize);
        for (row, source) in (rect.y..).zip(rows).take(height as usize) {
            let start = texel_index(rect.x, row);
            self.coverage
                .get_mut(start..start + width as usize)?
                .copy_from_slice(source);
        }
        self.mark_changed(rect.y..rect.y + height);
        Some(rect)
    }

    /// Every texel, `ATLAS_SIZE` bytes per row.
    pub(crate) fn coverage(&self) -> &[u8] {
        &self.coverage
    }

    /// The rows changed since the last call, which the GPU's copy needs again.
    pub(crate) const fn take_changed_rows(&mut self) -> Option<Range<u32>> {
        self.changed_rows.take()
    }

    /// Reserves space for a glyph, in the current row or a new one below it.
    fn allocate(&mut self, width: u32, height: u32) -> Option<AtlasRect> {
        if !Self::can_hold(width, height) {
            return None;
        }
        if self.cursor_x + width > ATLAS_SIZE {
            self.row_top += self.row_height + PADDING;
            self.cursor_x = 0;
            self.row_height = 0;
        }
        if self.row_top + height > ATLAS_SIZE {
            return None;
        }
        let rect = AtlasRect {
            x: self.cursor_x,
            y: self.row_top,
            width,
            height,
        };
        self.cursor_x += width + PADDING;
        self.row_height = self.row_height.max(height);
        Some(rect)
    }

    /// Adds `rows` to the rows the GPU's copy needs again.
    fn mark_changed(&mut self, rows: Range<u32>) {
        self.changed_rows = Some(match self.changed_rows.take() {
            Some(changed) => changed.start.min(rows.start)..changed.end.max(rows.end),
            None => rows,
        });
    }
}

/// The index of the texel at column `x` of row `y`.
const fn texel_index(x: u32, y: u32) -> usize {
    y as usize * ATLAS_SIZE as usize + x as usize
}

/// The number of texels in `width` by `height`.
const fn texel_count(width: u32, height: u32) -> usize {
    width as usize * height as usize
}

#[cfg(test)]
mod tests {
    use super::{ATLAS_SIZE, Atlas, AtlasRect, PADDING, SECOND_ROW_TOP, SOLID_TEXEL};

    fn texel(atlas: &Atlas, x: u32, y: u32) -> u8 {
        atlas.coverage()[(y * ATLAS_SIZE + x) as usize]
    }

    #[test]
    fn a_new_atlas_holds_the_solid_texel_and_needs_copying() {
        let mut atlas = Atlas::new();
        let [x, y] = SOLID_TEXEL;
        assert_eq!(texel(&atlas, x, y), 255, "fully covered");
        assert_eq!(texel(&atlas, x + 1, y), 0, "nothing else is");
        assert_eq!(atlas.take_changed_rows(), Some(0..ATLAS_SIZE), "every row");
        assert_eq!(atlas.take_changed_rows(), None, "copied once");
    }

    #[test]
    fn glyphs_fill_a_row_then_start_the_next() {
        let mut atlas = Atlas::new();
        let wide = ATLAS_SIZE / 2;
        let first = atlas.insert(wide, 10, &vec![1; (wide * 10) as usize]);
        let second = atlas.insert(wide, 4, &vec![2; (wide * 4) as usize]);
        assert_eq!(
            first,
            Some(AtlasRect {
                x: 1 + PADDING,
                y: 0,
                width: wide,
                height: 10,
            }),
            "after the solid texel"
        );
        assert_eq!(
            second,
            Some(AtlasRect {
                x: 0,
                y: 10 + PADDING,
                width: wide,
                height: 4,
            }),
            "below the tallest glyph of the full row"
        );
        assert_eq!(texel(&atlas, 2, 0), 1, "the first glyph's coverage");
        assert_eq!(texel(&atlas, 0, 11), 2, "the second glyph's coverage");
        assert_eq!(texel(&atlas, 0, 10), 0, "the padding between rows");
    }

    #[test]
    fn glyphs_in_a_row_are_padded_apart() {
        let mut atlas = Atlas::new();
        let first = atlas.insert(3, 2, &[1; 6]).unwrap();
        let second = atlas.insert(3, 2, &[2; 6]).unwrap();
        assert_eq!(second.x, first.x + 3 + PADDING, "one empty texel between");
        assert_eq!(second.y, first.y, "in the same row");
    }

    #[test]
    fn a_glyph_can_reach_the_bottom_edge() {
        let mut atlas = Atlas::new();
        let tall = ATLAS_SIZE - SECOND_ROW_TOP;
        let rect = atlas.insert(ATLAS_SIZE, tall, &vec![1; (ATLAS_SIZE * tall) as usize]);
        assert_eq!(rect.map(|rect| rect.y + rect.height), Some(ATLAS_SIZE));
    }

    #[test]
    fn coverage_goes_row_by_row() {
        let mut atlas = Atlas::new();
        let rect = atlas.insert(2, 2, &[1, 2, 3, 4]).unwrap();
        let copied = [
            texel(&atlas, rect.x, rect.y),
            texel(&atlas, rect.x + 1, rect.y),
            texel(&atlas, rect.x, rect.y + 1),
            texel(&atlas, rect.x + 1, rect.y + 1),
        ];
        assert_eq!(copied, [1, 2, 3, 4], "left to right, top to bottom");
    }

    #[test]
    fn changed_rows_cover_every_insert_since_the_last_copy() {
        let mut atlas = Atlas::new();
        atlas.take_changed_rows();
        let wide = ATLAS_SIZE - 2;
        atlas.insert(wide, 3, &vec![1; (wide * 3) as usize]);
        atlas.insert(wide, 5, &vec![1; (wide * 5) as usize]);
        assert_eq!(atlas.take_changed_rows(), Some(0..9), "both rows of glyphs");
        assert_eq!(atlas.take_changed_rows(), None, "nothing new");
    }

    #[test]
    fn a_full_atlas_refuses_glyphs_until_cleared() {
        let mut atlas = Atlas::new();
        let (width, height) = (400, 300);
        let glyph = vec![7; (width * height) as usize];
        // Two glyphs fit across a row and three rows fit down the atlas.
        for n in 0..6 {
            assert!(
                atlas.insert(width, height, &glyph).is_some(),
                "glyph {n} fits"
            );
        }
        assert_eq!(atlas.insert(width, height, &glyph), None, "no room left");
        assert_eq!(
            texel(&atlas, 0, ATLAS_SIZE - 1),
            0,
            "nothing of it was copied"
        );
        atlas.clear();
        assert_eq!(texel(&atlas, 2, 0), 0, "the old glyphs are gone");
        assert!(atlas.insert(width, height, &glyph).is_some(), "room again");
    }

    #[test]
    fn glyphs_larger_than_the_atlas_never_fit() {
        assert!(
            Atlas::can_hold(ATLAS_SIZE, 1),
            "as wide as the atlas, in the second row"
        );
        assert!(!Atlas::can_hold(ATLAS_SIZE + 1, 1), "wider than the atlas");
        assert!(
            !Atlas::can_hold(1, ATLAS_SIZE - 1),
            "too tall for the second row"
        );
        let mut atlas = Atlas::new();
        let wide = ATLAS_SIZE + 1;
        assert_eq!(
            atlas.insert(wide, 1, &vec![1; wide as usize]),
            None,
            "refused"
        );
        let full_width = atlas.insert(ATLAS_SIZE, 1, &vec![1; ATLAS_SIZE as usize]);
        assert_eq!(
            full_width.map(|rect| (rect.x, rect.y)),
            Some((0, SECOND_ROW_TOP)),
            "in the second row"
        );
    }

    #[test]
    fn coverage_shorter_than_the_glyph_is_refused() {
        let mut atlas = Atlas::new();
        assert_eq!(atlas.insert(2, 2, &[1, 2, 3]), None, "three of four bytes");
    }
}
