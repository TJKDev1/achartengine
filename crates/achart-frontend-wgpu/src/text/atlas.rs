//! The texture glyphs are drawn from: one byte of coverage per texel.
//!
//! Glyphs are packed in rows, left to right. When a glyph doesn't fit in what's left of a row, a
//! new row starts below the tallest glyph of the last one. Text in a chart uses a few sizes of
//! one font, so the glyphs in a row are close in height and little space goes to waste.

use core::ops::Range;

/// The width and height of a new atlas, in texels.
///
/// A 12 pixel glyph takes about 10 by 12 texels with its padding, so 1024 by 1024 holds about
/// 8,700 of them, far more than the digits and labels of a chart need.
pub(crate) const START_ATLAS_SIZE: u32 = 1024;

/// The largest the atlas grows to, in texels a side. [`largest_size`] lowers it to what the GPU
/// takes.
///
/// The atlas doubles from [`START_ATLAS_SIZE`], so it goes to 2048 and then 4096. At 4096 it takes
/// 16 MiB on the CPU and as much on the GPU, and holds about 140,000 glyphs at 12 pixels. The
/// next size, 8192, would take 64 MiB on each side. wgpu's default limits allow 8192 texels a
/// side, and its downlevel limits for older GPUs and WebGL2 allow 2048.
pub(crate) const MAX_ATLAS_SIZE: u32 = 4096;

/// The most times the atlas can double, from [`START_ATLAS_SIZE`] to [`MAX_ATLAS_SIZE`].
pub(crate) const MAX_GROWTHS: u32 = (MAX_ATLAS_SIZE / START_ATLAS_SIZE).ilog2();

/// Empty texels left after each glyph, so a glyph never picks up a neighbour's coverage.
const PADDING: u32 = 1;

/// The texel at the top left is fully covered. Solid shapes sample it, so they draw with the
/// same pipeline as text.
pub(crate) const SOLID_TEXEL: [u32; 2] = [0, 0];

/// The top of the row below the solid texel's, where glyphs too wide to sit beside it go.
const SECOND_ROW_TOP: u32 = 1 + PADDING;

/// The largest the atlas may grow to on a GPU whose textures are at most `device_limit` texels
/// a side: [`MAX_ATLAS_SIZE`], or less on a GPU that takes less.
pub(crate) fn largest_size(device_limit: u32) -> u32 {
    device_limit.min(MAX_ATLAS_SIZE)
}

/// Where a glyph sits in the atlas, in texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AtlasRect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The coverage texture and the space left in it.
///
/// When it fills up it grows to twice its size, keeping every glyph where it is, until it
/// reaches `max_size`. Growing a single texture keeps one texture binding, one draw call and a
/// shader that samples one texture. Pages of fixed size would need a texture array or a draw call
/// per page, and a page index in every vertex, to save the copy that growing makes, which happens
/// at most twice.
#[derive(Debug)]
pub(crate) struct Atlas {
    /// The width and height in texels: `START_ATLAS_SIZE` doubled as often as it has grown,
    /// capped at `max_size`. Not a power of two when `max_size` isn't one.
    size: u32,
    /// The largest `size` may grow to.
    max_size: u32,
    /// `size` rows of `size` bytes each, top row first.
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
    /// An atlas holding only the solid texel, which may grow to `max_size` texels a side. All
    /// of it needs copying to the GPU.
    pub(crate) fn new(max_size: u32) -> Self {
        let size = START_ATLAS_SIZE.min(max_size);
        let mut atlas = Self {
            size,
            max_size,
            coverage: vec![0; texel_count(size, size)],
            cursor_x: 0,
            row_top: 0,
            row_height: 0,
            changed_rows: None,
        };
        atlas.clear();
        atlas
    }

    /// The width and height of the atlas, in texels.
    pub(crate) const fn size(&self) -> u32 {
        self.size
    }

    /// Removes every glyph and keeps the solid texel. The atlas keeps its size.
    pub(crate) fn clear(&mut self) {
        self.coverage.fill(0);
        let [x, y] = SOLID_TEXEL;
        let solid = self.texel_index(x, y);
        if let Some(texel) = self.coverage.get_mut(solid) {
            *texel = u8::MAX;
        }
        self.cursor_x = x + 1 + PADDING;
        self.row_top = y;
        self.row_height = 1;
        self.changed_rows = Some(0..self.size);
    }

    /// Doubles the width and height, keeping every glyph at the same texels. `false` when the
    /// atlas is already as large as it may grow.
    ///
    /// The texels a glyph's quad samples are a fraction of the size, so quads laid out before
    /// growing point at the wrong place and have to be laid out again. All of the atlas needs
    /// copying to the GPU, into a new texture of the new size.
    pub(crate) fn grow(&mut self) -> bool {
        let size = self.size.saturating_mul(2).min(self.max_size);
        if size <= self.size {
            return false;
        }
        let mut coverage = vec![0; texel_count(size, size)];
        let old_rows = self.coverage.chunks_exact(self.size as usize);
        for (new_row, old_row) in coverage.chunks_exact_mut(size as usize).zip(old_rows) {
            if let Some(start) = new_row.get_mut(..old_row.len()) {
                start.copy_from_slice(old_row);
            }
        }
        self.coverage = coverage;
        self.size = size;
        self.changed_rows = Some(0..size);
        true
    }

    /// Whether a glyph of `width` by `height` texels fits in an empty atlas grown as large as
    /// it may. A glyph too wide for the row beside the solid texel goes in the row below it.
    pub(crate) const fn can_hold(&self, width: u32, height: u32) -> bool {
        width <= self.max_size && SECOND_ROW_TOP + height <= self.max_size
    }

    /// Copies a glyph's coverage, `width` texels per row, into free space. `None` when the
    /// atlas is full at its current size, or `coverage` holds fewer than `width` by `height`
    /// bytes.
    pub(crate) fn insert(&mut self, width: u32, height: u32, coverage: &[u8]) -> Option<AtlasRect> {
        if coverage.len() < texel_count(width, height) {
            return None;
        }
        let rect = self.allocate(width, height)?;
        let rows = coverage.chunks_exact(width as usize);
        for (row, source) in (rect.y..).zip(rows).take(height as usize) {
            let start = self.texel_index(rect.x, row);
            self.coverage
                .get_mut(start..start + width as usize)?
                .copy_from_slice(source);
        }
        self.mark_changed(rect.y..rect.y + height);
        Some(rect)
    }

    /// Every texel, [`Self::size`] bytes per row.
    pub(crate) fn coverage(&self) -> &[u8] {
        &self.coverage
    }

    /// The rows changed since the last call, which the GPU's copy needs again.
    pub(crate) const fn take_changed_rows(&mut self) -> Option<Range<u32>> {
        self.changed_rows.take()
    }

    /// Reserves space for a glyph, in the current row or a new one below it.
    ///
    /// A glyph that doesn't fit leaves the rows as they were, so after the atlas grows the
    /// current row carries on into the new space on its right, and the rows above it keep the
    /// space they had.
    fn allocate(&mut self, width: u32, height: u32) -> Option<AtlasRect> {
        if width > self.size {
            return None;
        }
        let (x, top, row_height) = if self.cursor_x + width > self.size {
            (0, self.row_top + self.row_height + PADDING, 0)
        } else {
            (self.cursor_x, self.row_top, self.row_height)
        };
        if top + height > self.size {
            return None;
        }
        self.cursor_x = x + width + PADDING;
        self.row_top = top;
        self.row_height = row_height.max(height);
        Some(AtlasRect {
            x,
            y: top,
            width,
            height,
        })
    }

    /// Adds `rows` to the rows the GPU's copy needs again.
    fn mark_changed(&mut self, rows: Range<u32>) {
        self.changed_rows = Some(match self.changed_rows.take() {
            Some(changed) => changed.start.min(rows.start)..changed.end.max(rows.end),
            None => rows,
        });
    }

    /// The index of the texel at column `x` of row `y`.
    const fn texel_index(&self, x: u32, y: u32) -> usize {
        y as usize * self.size as usize + x as usize
    }
}

/// The number of texels in `width` by `height`.
const fn texel_count(width: u32, height: u32) -> usize {
    width as usize * height as usize
}

#[cfg(test)]
mod tests {
    use super::{
        Atlas, AtlasRect, MAX_ATLAS_SIZE, MAX_GROWTHS, PADDING, SECOND_ROW_TOP, SOLID_TEXEL,
        START_ATLAS_SIZE, largest_size,
    };

    fn texel(atlas: &Atlas, x: u32, y: u32) -> u8 {
        atlas.coverage()[(y * atlas.size() + x) as usize]
    }

    /// Fills an atlas that starts at 1024 texels with six glyphs of 400 by 300: two across a
    /// row and three rows down. The next one doesn't fit beside the third row's two, and a fourth
    /// row at 903 would be too short for it.
    fn fill(atlas: &mut Atlas) -> Vec<u8> {
        let glyph = vec![7; 400 * 300];
        for n in 0..6 {
            assert!(atlas.insert(400, 300, &glyph).is_some(), "glyph {n} fits");
        }
        assert_eq!(atlas.insert(400, 300, &glyph), None, "no room left");
        glyph
    }

    #[test]
    fn a_new_atlas_holds_the_solid_texel_and_needs_copying() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        assert_eq!(atlas.size(), START_ATLAS_SIZE, "starts small");
        let [x, y] = SOLID_TEXEL;
        assert_eq!(texel(&atlas, x, y), 255, "fully covered");
        assert_eq!(texel(&atlas, x + 1, y), 0, "nothing else is");
        assert_eq!(
            atlas.take_changed_rows(),
            Some(0..START_ATLAS_SIZE),
            "every row"
        );
        assert_eq!(atlas.take_changed_rows(), None, "copied once");
    }

    #[test]
    fn the_largest_size_is_4096_or_what_the_device_takes() {
        assert_eq!(largest_size(8192), 4096, "wgpu's default limit");
        assert_eq!(largest_size(4096), 4096, "exactly the largest");
        assert_eq!(largest_size(2048), 2048, "wgpu's downlevel limit");
    }

    #[test]
    fn the_atlas_doubles_twice_at_most() {
        assert_eq!(MAX_GROWTHS, 2, "1024 to 2048 to 4096");
    }

    #[test]
    fn the_atlas_doubles_up_to_its_largest_size() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        assert!(atlas.grow(), "to 2048");
        assert_eq!(atlas.size(), 2048);
        assert!(atlas.grow(), "to 4096");
        assert_eq!(atlas.size(), 4096);
        assert!(!atlas.grow(), "no further");
        assert_eq!(atlas.size(), 4096, "unchanged");
        assert_eq!(atlas.coverage().len(), 4096 * 4096, "a byte per texel");
    }

    #[test]
    fn growth_stops_at_the_device_limit() {
        let mut atlas = Atlas::new(largest_size(2048));
        assert!(atlas.grow(), "to 2048");
        assert!(!atlas.grow(), "the device takes no more");
        assert_eq!(atlas.size(), 2048);
        assert!(!atlas.can_hold(1, 2048 - 1), "too tall for the device");

        let mut small = Atlas::new(largest_size(512));
        assert_eq!(small.size(), 512, "smaller than the usual start");
        assert!(!small.grow(), "already as large as it may be");
    }

    #[test]
    fn a_full_atlas_grows_keeping_its_glyphs() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        fill(&mut atlas);
        atlas.take_changed_rows();
        assert!(atlas.grow());
        assert_eq!(atlas.take_changed_rows(), Some(0..2048), "all of it");
        let [x, y] = SOLID_TEXEL;
        assert_eq!(texel(&atlas, x, y), 255, "the solid texel stays");
        assert_eq!(texel(&atlas, 2, 0), 7, "the first glyph stays");
        assert_eq!(
            texel(&atlas, 800, 901),
            7,
            "the last glyph's last texel too"
        );
        assert_eq!(texel(&atlas, 801, 901), 0, "and no further");
        assert_eq!(texel(&atlas, 1024, 0), 0, "the new space is empty");
        assert_eq!(texel(&atlas, 0, 903), 0, "the refused glyph started no row");
    }

    #[test]
    fn the_current_row_carries_on_into_new_space() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        let wide = START_ATLAS_SIZE - 2 - PADDING - 10;
        atlas.insert(wide, 5, &vec![1; (wide * 5) as usize]);
        atlas.grow();
        let rect = atlas.insert(20, 5, &[2; 100]);
        assert_eq!(
            rect.map(|rect| (rect.x, rect.y)),
            Some((2 + wide + PADDING, 0)),
            "beside the first glyph, past the old edge"
        );
    }

    #[test]
    fn a_glyph_that_didnt_fit_takes_the_current_row_once_grown() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        let glyph = fill(&mut atlas);
        assert!(atlas.grow());
        assert_eq!(
            atlas.insert(400, 300, &glyph),
            Some(AtlasRect {
                x: 2 * (400 + PADDING),
                y: 2 * (300 + PADDING),
                width: 400,
                height: 300,
            }),
            "beside the third row's two glyphs, where the refused one didn't fit before"
        );
        assert_eq!(texel(&atlas, 802, 602), 7, "copied at the new size");
    }

    #[test]
    fn clearing_keeps_the_size() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        atlas.insert(3, 3, &[9; 9]);
        atlas.grow();
        atlas.clear();
        assert_eq!(atlas.size(), 2048);
        assert_eq!(atlas.take_changed_rows(), Some(0..2048), "every row");
        assert_eq!(texel(&atlas, 2, 0), 0, "the glyph is gone");
        assert_eq!(texel(&atlas, 0, 0), 255, "the solid texel isn't");
    }

    #[test]
    fn glyphs_fill_a_row_then_start_the_next() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        let wide = START_ATLAS_SIZE / 2;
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
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        let first = atlas.insert(3, 2, &[1; 6]).unwrap();
        let second = atlas.insert(3, 2, &[2; 6]).unwrap();
        assert_eq!(second.x, first.x + 3 + PADDING, "one empty texel between");
        assert_eq!(second.y, first.y, "in the same row");
    }

    #[test]
    fn a_glyph_can_reach_the_bottom_edge() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        let tall = START_ATLAS_SIZE - SECOND_ROW_TOP;
        let rect = atlas.insert(
            START_ATLAS_SIZE,
            tall,
            &vec![1; (START_ATLAS_SIZE * tall) as usize],
        );
        assert_eq!(
            rect.map(|rect| rect.y + rect.height),
            Some(START_ATLAS_SIZE)
        );
    }

    #[test]
    fn coverage_goes_row_by_row() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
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
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        atlas.take_changed_rows();
        let wide = START_ATLAS_SIZE - 2;
        atlas.insert(wide, 3, &vec![1; (wide * 3) as usize]);
        atlas.insert(wide, 5, &vec![1; (wide * 5) as usize]);
        assert_eq!(atlas.take_changed_rows(), Some(0..9), "both rows of glyphs");
        assert_eq!(atlas.take_changed_rows(), None, "nothing new");
    }

    #[test]
    fn a_full_atlas_refuses_glyphs_until_cleared() {
        let mut atlas = Atlas::new(START_ATLAS_SIZE);
        let glyph = fill(&mut atlas);
        assert!(!atlas.grow(), "may not grow");
        assert_eq!(
            texel(&atlas, 0, START_ATLAS_SIZE - 1),
            0,
            "nothing of the refused glyph was copied"
        );
        atlas.clear();
        assert_eq!(texel(&atlas, 2, 0), 0, "the old glyphs are gone");
        assert!(atlas.insert(400, 300, &glyph).is_some(), "room again");
    }

    #[test]
    fn glyphs_larger_than_the_largest_atlas_never_fit() {
        let mut atlas = Atlas::new(START_ATLAS_SIZE);
        assert!(
            atlas.can_hold(START_ATLAS_SIZE, 1),
            "as wide as the atlas, in the second row"
        );
        assert!(
            !atlas.can_hold(START_ATLAS_SIZE + 1, 1),
            "wider than the atlas"
        );
        assert!(
            atlas.can_hold(1, START_ATLAS_SIZE - SECOND_ROW_TOP),
            "as tall as the second row"
        );
        assert!(
            !atlas.can_hold(1, START_ATLAS_SIZE - SECOND_ROW_TOP + 1),
            "too tall for the second row"
        );
        assert!(
            Atlas::new(MAX_ATLAS_SIZE).can_hold(START_ATLAS_SIZE + 1, START_ATLAS_SIZE),
            "fits once grown"
        );
        let wide = START_ATLAS_SIZE + 1;
        assert_eq!(
            atlas.insert(wide, 1, &vec![1; wide as usize]),
            None,
            "refused"
        );
        let full_width = atlas.insert(START_ATLAS_SIZE, 1, &vec![1; START_ATLAS_SIZE as usize]);
        assert_eq!(
            full_width.map(|rect| (rect.x, rect.y)),
            Some((0, SECOND_ROW_TOP)),
            "in the second row, the refused glyph took no row"
        );
    }

    #[test]
    fn coverage_shorter_than_the_glyph_is_refused() {
        let mut atlas = Atlas::new(MAX_ATLAS_SIZE);
        assert_eq!(atlas.insert(2, 2, &[1, 2, 3]), None, "three of four bytes");
    }
}
