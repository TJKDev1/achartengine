# achart-text

AChartEngine shapes native text with
[harfrust](https://crates.io/crates/harfrust) and draws coverage masks
with [zeno](https://crates.io/crates/zeno) (ADR 0007).

`achart-frontend-wgpu` copies the masks into its glyph atlas and `achart-render-cpu` blends them
into a pixmap. Both place glyphs and measure runs through this crate, so a draw list's text lands
on the same pixels in each.

Use `Inter::new()` for bundled Inter Regular. For an owned `skrifa::Font`, including one
from `system::Face::load` with the `system-fonts` feature, call `PreparedFont::new(font)`.
Use the same instance for `measure`, `place` and `draw`. Clones share shaping plans and
a `FontId`. Cache masks by `(font.id(), glyph.key)` across fonts. `Inter::prepared()` gives
the bundled instance, the only one hinted at 10, 11 and 12 device pixels per em.

Inter is under the SIL Open Font License 1.1; its license is in `fonts/`.
