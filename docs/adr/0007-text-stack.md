# 0007: Shape text with harfrust and draw it from a glyph atlas, in Inter

- Status: accepted, amended below (fallback, #87, and more faces, #956 and #984)
- Date: 2026-11-29
- Issue: #84
- Names: the crates were `ace-*` then and are `achart-*` now ([ADR 0011](0011-crate-names.md))

## Context

Draw lists carry `Command::Text`: a string, an origin on the baseline, a size and a colour.
The wgpu frontend (DESIGN §4.5) skipped it, so charts had no labels. Drawing text needs four
things: a font, a shaper that turns a string into positioned glyphs (kerning, ligatures,
right-to-left scripts), a rasteriser that turns a glyph outline into coverage, and a way to get
that coverage to the GPU.

The engine has to stay deterministic and permissively licensed (`deny.toml`), and the frontend
shouldn't depend on what fonts the user's system has.

## Options

1. **A ready-made text renderer** such as `glyphon` (on `cosmic-text`). It does layout, font
   fallback and the atlas, but brings its own wgpu pipeline, a font database that reads system
   fonts, and many dependencies. Its wgpu version has to match ours.
2. **`ttf-parser` and `rustybuzz`** for parsing and shaping. `ttf-parser` is unmaintained
   (`cargo deny` reports it), so this starts with a known problem.
3. **The fontations crates**: `skrifa` reads fonts and scales outlines, `harfrust` (HarfBuzz
   ported to Rust on the same font reader) shapes, `zeno` rasterises, and we write the atlas and
   the quads into our existing pipeline. This means writing more of it ourselves.

For the font, the choice is between system fonts (different on every machine, and a font
database to find them) and one font built into the frontend.

## Decision

Option 3, with Inter Regular built in.

- `skrifa`, `harfrust` and `zeno` share one `read-fonts`, so there's one font parser in the build.
  `swash` would rasterise as well, but it pins an older `skrifa` and would add a second
  `read-fonts`.
- Text goes through the same pipeline and draw call as shapes, so the draw list's order holds.
  Solid shapes sample a fully covered texel in the atlas, and glyphs sample their masks.
- Glyphs are drawn at four subpixel steps and cached per font, glyph, size and step in a coverage
  atlas that starts at 1024×1024. Glyph quads sit on whole pixels and read their masks texel
  for texel.
- At exactly 10, 11 and 12 device pixels per em, both native renderers use skrifa’s automatic
  hinter for Inter with linear metrics preserved (#88). All other sizes, including fractional
  sizes, stay unhinted. HarfRust supplies the advances for both measurement and placement.
- Inter is licensed under the SIL Open Font License 1.1, which allows embedding and
  redistribution as long as the font isn't sold on its own and keeps its license. The license
  ships next to the font in `crates/ace-frontend-wgpu/fonts/`, and `deny.toml` allows `OFL-1.1`.

## Consequences

- `ace-frontend-wgpu` is licensed `(MIT OR Apache-2.0) AND OFL-1.1`, and the binary grows by
  the font's 400 KB.
- Every machine draws text the same way. Fonts the app brings and fallback for scripts Inter
  lacks are left for later issues.
- Comparing labels on light and dark backgrounds at all four steps showed sharper digits at
  10 and 12 pixels and a clearer minus sign at 11. The TrueType interpreter weakened periods
  and colons at 10 and 11 pixels.
- When one frame's glyphs don't fit the atlas, it doubles, up to 4096 texels a side or the
  device's largest texture, and the frame is laid out again (#89). Once it can't grow, it's
  emptied and the frame laid out again; glyphs that still don't fit are left out of that frame.
  One growing texture keeps one binding and one draw call, where pages would need a texture
  array or a draw call per page.

## Amendment: fallback in a prepared selection (#87)

`achart-text` uses the fonts in [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md)'s
order for both measurement and placement. It shapes the whole run with the first font.
If any glyph in a HarfRust cluster is missing, the next font tries that cluster, including
its marks. Neighbouring missing clusters go together so the next face can form ligatures.
Clusters no face covers stay with the first font.

The shaper groups neighbours that use the same face and shapes each group with the text
on either side as joining context. Each group keeps the run's direction and the original
byte offsets. In a right-to-left run the last group goes on the left. This uses one
direction per run as before. Ascent and descent take the largest of each across the
faces used, or the first face's metrics for empty text. This means a label can grow taller
when its text needs a different face. Unused fallback fonts do not affect its height.

Placement pairs each glyph with the prepared font that draws it. A renderer caching masks
across fonts needs both the font id and the glyph key.

## Amendment: Inter SemiBold for strong text (#956)

With one face built in, `weight.strong` and `weight.selected` (600 by default,
[ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md)) drew headings and selected rows like body
text. `achart-text` now also embeds Inter SemiBold, from the same Inter 4.1 release as Regular,
and `FontRegistry::new` registers it as `Inter` at 600. Measuring and drawing already select by
weight, so both use it. The closest face by CSS's rules serves any other weight.

Both faces have the same line metrics, so strong text is wider but its line is no taller. SemiBold
is hinted at the same sizes as Regular, so a strong label is as sharp as the text beside it and
sits on the same baseline.

The file adds 420 KB to everything that links `achart-text`: the desktop host's binary and the
Python wheel. The lite web build doesn't link it, since the browser draws its text
([ADR 0068](0068-lite-web-build.md)).

A variable Inter would replace both files and cover every weight. At about 880 KB it is some 50 KB
larger than the two together, and no built-in theme asks for another weight.

## Amendment: Inter Medium for names and labels (#984)

The designs write names and labels at 500, which drew in Regular like the text beside them.
`achart-text` now embeds Inter Medium too, from the same release, and `FontRegistry::new` registers
it as `Inter` at 500. It has the same line metrics, glyphs and features as the other two, and is
hinted at the same sizes.

An app's own `Inter` at 500 now loses to the built-in face, as its 400 and 600 do. An app that wants
its own registers it under another family name.

The file adds 417 KB to everything that links `achart-text`. The three files are 1,249 KB together,
so a variable Inter of about 880 KB would now be some 370 KB smaller. Moving to one means setting a
variation for each weight and hinting it again, so it is a change of its own.
