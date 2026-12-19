# achart-text

The text of AChartEngine's native frontends: Inter Regular, built in, shaped with
[harfrust](https://crates.io/crates/harfrust), measured for layout and drawn into coverage masks
with [zeno](https://crates.io/crates/zeno) (ADR 0007).

`achart-frontend-wgpu` copies the masks into its glyph atlas and `achart-render-cpu` blends them
into a pixmap. Both place glyphs and measure runs through this crate, so a draw list's text lands
on the same pixels in each.

Inter is under the SIL Open Font License 1.1; its license is in `fonts/`.
