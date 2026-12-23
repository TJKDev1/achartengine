# achart-text

AChartEngine shapes native text with
[harfrust](https://crates.io/crates/harfrust) and draws coverage masks
with [zeno](https://crates.io/crates/zeno) (ADR 0007).

`achart-frontend-wgpu` copies the masks into its glyph atlas and `achart-render-cpu` blends them
into a pixmap. Both place glyphs and measure runs through this crate, so a draw list's text lands
on the same pixels in each.

Use `Inter::new()` for bundled Inter Regular, `Inter::medium()` for Inter Medium and
`Inter::semibold()` for Inter SemiBold. For a font file, pass its bytes to
`PreparedFont::from_bytes(bytes, index)` with the face index in a collection or 0 for a single
font. For an owned `skrifa::Font`, including one from `system::Face::load` with the
`system-fonts` feature, call `PreparedFont::new(font)`. Use the same instance for `measure`,
`place` and `draw`. Clones share shaping plans and a `FontId`. Cache masks by
`(font.id(), glyph.key)` across fonts. `Inter::prepared()` gives the bundled instance. Only the
bundled faces are hinted, at 10, 11 and 12 device pixels per em.

`FontRegistry::new()` starts with the family `Inter` as `ui`: Regular at weight 400, Medium at 500
and SemiBold at 600. A theme that asks for another weight gets the closest face by CSS's rules, so
300 draws in Regular and 700 in SemiBold. The bundled faces win over an app's own `Inter` at the
same weight.

Register each prepared font with its family name, weight and
`achart_draw::theme::GenericFamily`. For the font and weight on `Command::Text`, call
`registry.select(theme.families(&font), theme.weight(weight))`. The selection lists unavailable
names in `missing_families()` and keeps the selected instances in `fonts()`, followed by the
closest weight of each registered family in first registration order. Remaining faces come last in
registration order.

Use the same selection for `selection.measure(&run, scale)` and
`selection.place(origin, run.content, device_size)`. Placement returns pairs of
`(&PreparedFont, PlacedGlyph)` in drawing order. Draw each mask with
`font.draw(glyph.key)`. A missing glyph sends its whole cluster to the next font,
so a combining mark stays with its base. When no font covers the cluster, the first
font draws it. The shaper takes one direction for the run.

On native targets with `system-fonts`, call `system::Catalog::discover()` at setup.
Prepare the names and weights the theme uses before sharing the registry:

```rust
let fonts = registry.with_system_fonts(&catalog, [("Charter", 400), ("Charter", 600)]);
let selection = fonts.select(&["Charter".into(), "serif".into()], 600);
```

Only the requested name and weight use the installed match. Generic names and fallback
use registered fonts only. Registered families take precedence even when an installed
weight is closer. Calling `with_system_fonts` again replaces all installed matches.
Reuse the catalog to keep cached faces or discover a new one to pick up file changes.

For a single selection at setup, `select_with_system` consults the supplied catalog
directly. Both setup methods can read font files. `select` never reads files.

## Bundled fonts

The faces are unmodified files from `extras/ttf/` in
[Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1)'s `Inter-4.1.zip` (SHA-256
`9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`). They have the same glyphs,
OpenType features and line metrics.

| File | Bytes | SHA-256 |
|------|-------|---------|
| `Inter-Regular.ttf` | 411,640 | `40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82` |
| `Inter-Medium.ttf` | 417,300 | `97ad806f526e41546d46365bb3a393145f75b7b1568913db74549ad8b8dba872` |
| `Inter-SemiBold.ttf` | 419,744 | `78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3` |

Inter is under the SIL Open Font License 1.1; its license is in `fonts/`.
