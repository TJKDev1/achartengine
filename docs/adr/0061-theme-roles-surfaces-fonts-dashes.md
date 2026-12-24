# 0061: The engine names the shared theme roles, and adds a ladder of surfaces, font tokens and dash tokens

- Status: accepted, amended by [ADR 0103](0103-raised-panels-in-light-mode.md) (the light ladder of
  surfaces, `color.track` and `color.selected-row`), and below for a shadow (#677), the border (#919)
  and `weight.label` (#984)
- Date: 2026-12-12
- Issue: #258

## Context

[ADR 0060](0060-theme-layers-and-knobs.md) settles how a theme is built. It doesn't settle which
tokens there are. The engine has 21 colour, 12 length and 3 duration tokens, 45 with 0060's nine
knobs. The app's design system lists about 80 under its own names (`bg`, `divider`,
`surface-raised`), and its prototype themes are written against those. Comparing the two lists
shows four gaps, and two smaller ones in 0060.

The two lists don't agree on names. A plugin reads the engine's names, and the app's prototype
themes set the app's, so nothing connects `bg` to `color.background`. Some of the app's tokens
are drawn in every app on the engine: a third-party indicator should use the theme's series
colours and dash patterns wherever it runs, and the engine's own screens, such as the permission
prompt and order confirmation, draw rows, buttons and the live-trading marker. Others describe
only AChart's layout, such as the size of the large price in the chart's corner. The rule of
[ADR 0023](0023-open-app-and-desktop-host.md) decides which side each one goes on, but a token
needs somewhere to live on the app's side.

A selected or hovered control has no colour that works on every surface. The app's Stone theme
draws a selected chip in `surface-raised`, so the chip disappears inside a panel that is already
raised, such as the command palette. A token holds one colour, and the colour that stands out
depends on the surface under the control.

Text has no font. `Command::Text` carries a size and a colour, and the wgpu frontend draws every
text in Inter Regular (#87). The app's Terminal theme sets a mono face for everything, and its
Swiss theme mono axis labels.

Lines have no dash pattern. The app's Print theme tells lines apart by dashes instead of hue,
which also helps users who can't tell the hues apart.

In 0060 the desktop host stacks one overlay, so a preset that only sets knobs, such as one for
projectors, can't sit on a red-up overlay. And a theme file can't say who made it, which a theme
gallery needs.

## Options

Where a token that only one app draws lives:

1. **In the engine with the rest.** The engine grows names for every app's layout.
2. **A namespace for the app**, `app/<token>`. The app's interface is drawn by its plugins (the
   shell and the panels), so either plugins may draw `app/` tokens, which makes them engine
   tokens under another name, or nothing can draw them.
3. **As tokens of the plugin that draws them**, through 0060's plugin tokens. The app's shell
   declares the size of its price readout as its own token, as an indicator declares its
   overbought line. Nothing new is needed.

How a control's colour depends on the surface under it:

1. **One token per surface**, such as `color.selected-on-raised`. The list multiplies by the
   number of surfaces, and each theme has to set every copy.
2. **A ladder of surfaces and a reference relative to the current one.** Surfaces are numbered
   from the background up, and a value may say `{surface+1}`, one step above whatever surface the
   control sits on. The theme resolves such tokens once per step.

How fonts reach the theme:

1. **The app picks fonts in code**, outside the theme. A theme can't make a Terminal look, and a
   plugin's labels can't follow the interface's font.
2. **Font tokens** that hold a list of families, which the frontend matches against the fonts the
   app registered (#87).

## Decision

Option 3 for where app tokens live, and option 2 for the other two.

### Which tokens the engine names

ADR 0023's test decides: a token is the engine's if a second app on the engine would draw the
same thing. That includes every token the engine's own code draws, from the chart to the trust
screens, and every role a third-party plugin should share with the rest of the interface. Any
other token belongs to the plugin that draws it, declared under 0060's rules: the size of
AChart's corner price readout is `"plugin/shell.default/readout-size"`, declared by the app's
shell.

Two engine tokens are **host-only**: `color.live` and `color.paper`, which mark real-money and
paper trading. The host draws them outside every plugin's area, on the trust screens, the window
frame and the title bar, and that placement is what makes the marks trustworthy; a plugin can
still draw a blue of its own inside its panel. To keep the marks meaning what they say:

- a plugin's draw command that names a host-only token is refused as an unknown token;
- no value outside the two may refer to them, in any layer or plugin default, so they can't leak
  into a colour a plugin draws; such a value is dropped with a warning;
- only trusted layers may set them: the base, the built-in layers, themes and overlays the app marks
  as its own bundled ones, and the user's changes. The workspace and pane layers come from files a user may
  have been sent, so they don't count, and neither does a theme from a gallery. Their values for
  the two are dropped with a warning;
- after resolving, the host checks the pair: `color.live` and `color.paper` must each lie at least
  0.1 in OKLab from each other and from every other colour role, and `color.live` at least 30° of
  hue from every colourful role. If the check fails, both fall back to the trusted values below
  the failing layer, and if the base's own values fail against a theme's colours, the host keeps
  them and warns: the label and the frame's shape still tell the marks apart.

### The ladder of surfaces

There are five surfaces. `color.background` is step 0, behind the chart. `color.surface-1` holds
panels and `color.surface-2` everything that floats (ADR 0103). No draw list is on
`color.surface-4`: it is what `{surface+1}` gives on step 3. In dark mode the base writes step `n` as
`mix({knob.canvas}, {knob.ink}, n * 0.07 * {knob.contrast})`, so that step 1 is today's surface
colour. In light mode step 1 is 0.04 of the way to the ink, and the steps above it follow ADR 0103.

A theme may set any step itself. What matters is that neighbours differ, and `Theme::warnings()`
reports two neighbouring steps less than 0.01 apart in OKLab.

A colour value may refer to the surface under the control:

```text
term = ... | "{surface}" | "{surface+" ("1" | "2" | "3" | "4") "}"
```

`{surface}` is the surface the control sits on, and `{surface+n}` the step `n` above it; past
step 4 it means step 4. Any other form, such as `{surface+5}` or `{surface + 1}`, is an unknown
reference. A length, font, weight or dash value can't use it, and `below()` can't
wrap it.

A token is **surface-relative** if its value depends on `{surface}`, directly or through any
chain of references and `below()`, once the resolver has picked the values that win. The theme
resolves a surface-relative token once for each of steps 0 to 4, and every other token once.
Code outside a draw list, such as layout reading the theme, gets a surface-relative token's value
on step 0.

The five ladder tokens can't depend on `{surface}`. Before it looks for cycles, the resolver
finds every chain by which a ladder value comes to depend on `{surface}` and drops the value on
that chain from the topmost layer, with a warning, as it drops a value of the wrong type. If a
theme sets `knob.canvas = "{color.divider}"`, that is the theme's knob, not the base's ladder. A step's value then never depends on a step, so no cycle runs
through `{surface}`, and 0060's cycle rule applies unchanged.

A draw list has a step: the host fills the surface it placed the panel or chart on and draws the
list on that step. The title bar's content is drawn on step 1 over `color.chrome`. `Paint::Token(token)` resolves a surface-relative
token on the list's step, so the same panel draws correctly in a docked pane and in a popover.
`Paint::Raised(token, n)` resolves it `n` steps higher, for a part of the list that is itself
raised, such as a menu a panel draws over its own content. `Paint::Surface(n)` is the surface
itself, `n` steps above the list's, which is how a panel fills such a menu. It stops at step 3,
so a menu a panel draws in a dialog shares the dialog's surface and stands apart by its border. Plugin tokens may be surface-relative too, and their `Paint` variant carries `n` the
same way.

`Theme::paint(paint, step)` resolves a paint on a step. Over the plugin ABI a raised token is
`[2, name, n]` and a surface `[3, n]`, next to 0048's `[0, rgba]` and `[1, name]`.

### Selected and hovered controls

Two kinds of control show selection differently, so each has its own tokens. A **row** is an item
in a list or table. An **option** is one choice in a group, such as a segmented control or a
toolbar toggle. The main action of a view is neither and stays a solid `color.accent`.

| Token | Default | What it sets |
|---|---|---|
| `color.hover` | `alpha({color.text}, 0.06)` | The fill under the pointer, on any surface |
| `color.track` | `{surface+1}` in dark mode, a wash of ink in light | Behind a segmented control's options |
| `color.selected-row` | `{surface+1}` in dark mode, a wash of ink in light | A selected row's fill |
| `color.selected-row-text` | `{color.text}` | A selected row's text |
| `color.selected-row-up`, `color.selected-row-down` | Fitted from `color.up-text` and `color.down-text` toward `color.selected-row-text` | Prices on a selected row, 4.5:1 on its fill |
| `color.selected-row-mark` | `{color.accent}` | The bar at the start of a selected row |
| `width.selected-row-mark` | 2 | Its width; 0 hides it |
| `color.selected-option` | `{surface}` | A selected option's fill, cut out of the track |
| `color.selected-option-edge` | `{color.border}` | A selected option's outline |
| `color.selected-option-text` | `{color.text}` | A selected option's text |
| `width.selected-option-underline` | 0 | A line under a selected option's label |
| `color.selected-option-underline` | `{color.text}` | Its colour |
| `weight.selected` | `{weight.strong}` | The text weight of a selected row or option |

Steps of the ladder sit close together, so a selected option stands out by its outline and its
weight as well as its fill, and a selected row by its mark. Stone sets `color.track` to
`{surface}` and `color.selected-option` to `{surface+1}`, so its chips are raised on a flat group
and stay visible on every panel. Swiss fills a selected row with `{color.accent}` and
`{color.on-accent}` text, sets the selected row's up and down colours to ones readable on the
accent, and marks a selected option with an underline and no fill or outline. Its settings show
eight options at once, and eight accent fills looked like eight main buttons.

### The rest of the roles

The other tokens of the app's design system map onto the engine as follows. Each new token follows
existing ones in the base, so a theme that sets none of them looks as it does now. Where the table
says "fitted", the base picks the amount, and the contrast test checks the result (see
Consequences).

| The app's name | The engine's token | In the base |
|---|---|---|
| `bg`, `surface`, `surface-raised` | `color.background`, `color.surface-1`, `color.surface-2` | The ladder |
| `divider` | `color.divider` (new, surface-relative) | `mix({surface}, {color.text}, d)`, with `d` fitted to 1.2:1 against the surface |
| `control-border` | `color.border` | Surface-relative and 3:1 on steps 0 to 4 (amended below) |
| `text-muted` | `color.text-muted` | Refitted to reach 4.5:1 on steps 0 to 4 |
| `scrim` | `color.scrim` (new) | `alpha(#000000, 0.4)` in light mode, `alpha(#000000, 0.6)` in dark |
| `text-faint` | `color.text-faint` (new) | Fitted between `color.text-muted` and the canvas; for disabled controls only, 3:1 on steps 0 to 4 |
| `accent-hover` | `color.accent-hover` (new) | Fitted from `color.accent` away from `color.on-accent` |
| `focus` | `color.focus` (new) | `{color.accent}` |
| `unchanged` | `color.neutral` | As now |
| (none) | `color.up-text`, `color.down-text` (new) | Fitted from `color.up` and `color.down` toward `color.text`, 4.5:1 on steps 0 to 3; for prices and changes written in the market colours |
| `candle-up-body`, `candle-up-border`, `candle-up-wick`, the same for down | `color.candle-up-body` and the other five, the same names (new) | `{color.up}` for the three up tokens, `{color.down}` for the three down ones |
| `volume-up`, `volume-down` | `color.volume-up`, `color.volume-down` (new) | `{color.neutral}`, as volume bars are drawn now |
| `axis-text` | `color.axis-text` (new) | `{color.text-muted}` |
| `last-price` | `color.last-price`, `color.last-price-up`, `color.last-price-down` (new) | `{color.text}`; the up and down tokens `{color.last-price}` |
| `watermark` | `color.watermark` (new) | `alpha({color.text}, 0.06)` |
| `series-1` to `series-8` | `color.series-1` to `color.series-8` (new) | `color.series-1` is today's `color.line`, which becomes `{color.series-1}`; the other seven are fitted at 3:1 on steps 0 to 4 with hues at least 30° apart |
| `warning`, `danger`, `info` | `color.warning`, `color.danger`, `color.info` (new) | Amber, red and cyan, fitted at 3:1 on steps 0 to 4 |
| `list-rule` | `color.list-rule` (new) | Transparent |
| `heading-rule`, `heading-rule-color` | `width.heading-rule`, `color.heading-rule` (new) | 0, `{color.divider}` |
| `chrome` | `color.chrome` (new) | `{color.surface-1}` |
| `live`, `paper` | `color.live`, `color.paper` (new, host-only) | A blue at least 30° of hue from the accent and every series colour, and a grey for each mode, both literals |
| `text-xs` to `text-xl` | `size.text-xs` to `size.text-xl` (new names) | 10, 11, 12, 14 and 16 times `{knob.text-scale}` |
| `radius-control`, `radius-panel`, `radius-popover` | `radius.small`, `radius.medium`, `radius.large` (new) | 2, 4 and 8 times `{knob.roundness}` |
| `line-hairline`, `line-series`, `line-drawing` | `width.thin`, `width.line`, `width.drawing` | As now |
| `ctl` | `size.control` (new, #692) | `28 * {knob.density}`; buttons, fields, dropdowns, switches and segmented controls never get shorter than their text |
| (none) | `size.icon`, `width.icon` (new, #690) | `16 * {knob.text-scale}` and `1.5 * {knob.weight}`, the mock's 16-pixel icons in 1.5-pixel lines; #925 made it `1 * {knob.weight}`, since 1.5 rounds to 2 device pixels at scale 1 |

Refitting `color.text-muted` and `color.border` so they pass on dialogs makes both stronger than
today in both modes, and muted text in dark mode noticeably so. `color.up` and `color.down` are
colours for marks, such as candles, at 3:1; text in the market colours uses `color.up-text` and
`color.down-text`. `color.text-faint` is only for disabled controls, which WCAG
exempts from its text contrast; 3:1 keeps them readable anyway.

The five text sizes keep today's three where they were: `size.text-small` becomes
`size.text-xs`, `size.text` becomes `size.text-md` and `size.text-large` becomes `size.text-xl`,
at 10, 12 and 16 pixels. The app sets its own five. `color.surface` becomes `color.surface-1`.
For the two engine releases after the renames ship, theme files may use the old names: the parser
reads them as the new ones and warns.

`color.last-price-up` and `-down` let a theme colour the last-price line and tag by the last bar's
direction; Print sets them to `{color.up}` and `{color.down}`, and other themes leave them
following `color.last-price`. A theme sets no colour for the text on the tag: `Theme::ink_on` picks
one that reads on the fill, since a tag may be filled with any series colour (#827).

The candle series always draws a candle's wick in two parts, above and below the body, and its
border as an outline inside the body's edge, `width.thin` wide. A body of `#00000000` then draws
a hollow candle without the series knowing the colour, which 0039 keeps out of a series' output,
and a filled body looks as it does now. The series sends its outlines as rectangles in a
`StrokeRects` command, and the frontend moves each line in by half its width once it has resolved
the width's token to pixels (#389).

Four of the app's tokens leave the theme. `candle-width` decides where the series puts its bodies,
and 0039 keeps such lengths in the series' styles so that a theme change never runs a node; it
stays the candle series' `body_fraction` setting. `price-readout` and its font and weight belong
to the app's shell plugin. `selection` gives way to the selected tokens above, and
`shadow-raised` waits until draw commands can draw a shadow.

### Fonts and weights

Three new types join colour, length, duration and number: font, weight and dash. A theme file's
value is read by the type of its token; a value for a plugin's token stays text until the plugin
loads and says its type.

A **font** is a list of family names in order of preference that ends with one of the generic
families `ui`, `mono` or `serif`, written as one quoted string: `font.ui = "Inter, ui"`. A list
may splice in another font token, `"Charter, {font.ui}"`. A list without a generic family at the
end gets `ui` added. A **weight** is a number from 100 to 900, and every weight, literal or
derived, rounds to the nearest 100 and is clamped to that range.

| Token | Default |
|---|---|
| `font.ui` | `"Inter, ui"` |
| `font.mono` | `"mono"` |
| `font.axis` | `"{font.ui}"` |
| `weight.text` | 400 |
| `weight.strong` | 600 |

`Command::Text` gains a font, which is a font token, and a weight, which is a weight token or a
number. A plugin can't name a family, so it never depends on a font being installed; plugins may
declare font and weight tokens of their own, with defaults that refer to these. Across the ABI a
font is `[1, name]` and a weight `[0, number]` or `[1, name]`.

The frontend matches the list against the fonts the app registered with it, as #87 builds. The app
registers each font for one of the generic families, which is how the frontend knows which font is
a serif. The frontend draws each character in the first family in the list that has it, then in
the registered families in the order the app first registered them. Each family contributes
its closest CSS weight. If none covers the character, the frontend tries the remaining faces
in registration order before drawing the missing glyph. A
family the frontend can't find is skipped, and native frontends list it so the app can show it
next to the theme's warnings. Digits are drawn with tabular figures wherever the font has
them, so prices line up in columns.

The wgpu renderers and the CPU renderer's `Image` have a `missing_families` list for the text
they drew (#87). `Host::missing_families` on the desktop host checks the themes in use instead,
so the app learns of a missing family before any text needs it. It leaves out the generic names,
because the app provides those. A page can't give such a list: Canvas2D doesn't report which
family it drew with, and `document.fonts.check` returns true for a family that doesn't exist.

For each named family, app fonts and bundled Inter take priority over installed fonts.
The desktop host enables `system-fonts` by default. It discovers installed fonts on the first
unregistered name, then reuses that catalog. Discovery and loading run synchronously on the
event loop before layout, so a new family can delay that frame. When the app or a window or chart changes fonts,
the host prepares each unregistered name at the weights in that theme. A literal weight outside
that set uses registered faces and the remaining fallbacks. Generic families use registrations
alone. Standalone CPU and GPU renderers opt in by taking a prepared registry, so a headless
render can keep the same fonts across machines.

The native `system-fonts` feature of `achart-text` provides discovery and explicit loading (#87).
The catalog uses fontdb's `fs` feature to scan standard system and user
directories on Windows, macOS and Linux. On macOS, Core Text also supplies file URLs for registered
fonts outside those directories, including PingFang. We compare device and inode numbers so
fontdb reads each additional file once, including all faces of a collection. Fonts without a
readable file and fonts in custom Fontconfig paths can be missed. We leave memory mapping off
because another process can replace or truncate a font. Discovery keeps metadata, and the host
loads selected faces before measuring or drawing.

### Dashes

A **dash** is `"none"` for a solid line, or a list of drawn and skipped lengths, in multiples of
the line's width, so that dashes keep their shape when `knob.weight` thickens the line: `"4 3"`,
`"6 2 0 2"`. A list of odd length repeats once to become even, as in SVG, and the result may hold
at most eight lengths, so an odd list has at most three. A list longer than that, with a negative
length or with a total of 0, is a value of the wrong type. A dash's ends are square-cut, and a
drawn length of 0 is a round dot as wide as the line. The limit keeps a dash a fixed size, so a
`Stroke` that holds one stays `Copy`.

`Stroke` gains a dash, which is a token or a pattern; a plugin uses a pattern where the user
picked a line style, and may declare dash tokens of its own. Across the ABI a dash is
`[0, pattern]` or `[1, name]`.

The pattern starts at the first point of a `Polyline` and runs on through its corners, starts
again at the first point of each segment of `Segments`, and starts at the top-left corner of each
rectangle of `StrokeRects`, running clockwise. A series line's first point is the first
bar in view, so its dashes shift while the user pans. Fixing them to the data would need the
line's length from a bar out of view, which the series doesn't draw, and other charting apps
shift theirs too.

| Token | Default |
|---|---|
| `dash.grid` | `"none"` |
| `dash.crosshair` | `"4 4"`, so that it doesn't read as a line of the chart (#1036) |
| `dash.drawing` | `"none"` |
| `dash.series-1` to `dash.series-8` | `"none"` |

An indicator that draws its second line in `color.series-2` draws it with `dash.series-2`, so a
theme like Print tells the lines apart by dash where another theme uses hue. The `color-blind`
layer sets the eight series colours for each mode, keeping the hues of Okabe and Ito's palette at
lightnesses that reach 3:1: blue, orange, bluish green, vermilion, sky blue, reddish purple and
yellow, then `{knob.ink}` in place of their black. It sets `dash.series-5` to `dash.series-8` to
four different patterns, so the sky blue stays apart from the blue and the lines stay apart where
hues run out.

### Several overlays

`overlay` in the desktop host becomes `overlays`, a list the host stacks in order, so a user can
put a projector preset on a red-up overlay. Safe mode keeps the built-in `color-blind` overlay if
the list has it, and drops the rest.

### Who made a theme

A theme file may give `about.name`, `about.author`, `about.version`, `about.description` and
`about.license`, the last an SPDX expression such as `CC0-1.0`. They go before any `[light]` or
`[dark]` section, and `about.` joins `base` and `modes` among the names that aren't tokens; any
other `about.` name is skipped with a warning. The theme keeps them in `Theme::about` for a theme
picker or a gallery, and they change nothing about how it draws.

## Consequences

- The engine has 118 tokens instead of 45: 71 colours, 18 lengths, 3 durations, 9 knobs,
  3 fonts, 3 weights and 11 dashes. The base writes each new one in terms of the knobs and
  existing tokens.
- The contrast test checks these pairs in both modes:
  - on steps 0 to 4, since a selected row or a track in a dialog lies on step 4: `color.text`,
    `color.text-muted` and `color.axis-text` at 4.5:1, `color.text-faint` at 3:1, and
    `color.border` and `color.focus` at 3:1;
  - on steps 0 to 3: `color.up-text` and `color.down-text` at 4.5:1, and the market, series and
    status colours, `color.selected-row-mark` and `color.live` at 3:1, and `color.divider` at
    1.2:1;
  - each selected text and selected row price on its own fill at 4.5:1, `color.on-accent` on
    `color.accent` and `color.accent-hover` at 4.5:1, and `color.text` and `color.text-muted` on
    `color.chrome` at 4.5:1.
- `Paint` gains `Raised` and `Surface`, `Command::Text` a font and a weight, and `Stroke` a dash.
  They break every caller that builds them. The plugin ABI carries them in the same new version
  as 0060's plugin tokens. Tool plugins (0048) that name a renamed token need that version
  anyway, since the host reads the old names only in theme files.
- The candle series always splits its wicks and draws its border inside the body.
- A surface-relative token resolves four times instead of once. The base has five: `color.track`,
  `color.selected-row`, `color.selected-option`, `color.divider` and `color.heading-rule`.
- #87 builds the font registry, the generic families and the fallback; this ADR only says what a
  theme names.
- The app's prototype themes move to theme files with the engine's names, and the readout tokens
  move to its shell plugin.

## Amendment: a shadow under raised surfaces (#677)

The command palette mock floats its box on a soft shadow, and popovers will too. A plugin can't
draw one from the other commands: a blur needs many fills whose alphas depend on the theme's
colour, which the host resolves after the plugin has drawn.

- `achart-draw` gains `Command::Shadow { rect, radius, color, offset, blur }`: the rounded
  rectangle moved down by `offset` and blurred by `blur`, drawn before the surface that casts it.
  Its colour is a `Paint` and its lengths are `Length`s, so a theme restyles it.
- Every frontend draws it as the same bands from `achart_draw::shadow::bands`: up to 32 nested
  rounded shapes, one per pixel of blur, filled from the widest in. Where they overlap they add
  up to a smooth step across twice the blur, close to a Gaussian blur with σ half the blur. The
  bands are plain triangle fills, so the shadow needs no blur pass or offscreen image, costs
  about what its surface does, and has the same pixels in the wgpu, canvas and CPU renderers.
  Their f32 arithmetic is the same on every platform.
- The theme gains `color.shadow` (the shadow at full strength: 16 % of the ink in light mode,
  70 % black in dark mode) and the lengths `shadow.offset` (12) and `shadow.blur` (32), from the
  mock's `--shadow-raised`. The mock's 1 px ring stays the surface's `color.divider` outline.
- The plugin ABI carries it as tag 7 under version 11, which isn't published yet. A draw list a
  plugin sends may hold at most 32 shadows, clips included (`MAX_SHADOWS`): each costs up to 32
  fills for a few dozen bytes, so a list of thousands would stall the frame. The limit was 16 until
  a popover drew its shadow in up to six pieces around its control
  ([ADR 0103](0103-raised-panels-in-light-mode.md)).
- Inspect never finds a shadow: a user pointing at one means the surface above it or what lies
  under it.

## Amendment: the border depends on the surface (#919)

`color.border` was one colour at 3:1 on step 4, where the least contrast is left. On the lower steps
it was much stronger than that: 6.2:1 on the plugin manager's card in AChart's dark theme, where the
outlines of the buttons stood out more than the names beside them.

- `color.border` is now `mix({surface}, {color.text}, b * {knob.contrast})`, as `color.divider` is.
  `b` is 0.52 in light mode, which gives the designs' 4:1, and 0.55 in dark mode, the least that
  reaches 3:1 on step 4 with the base's dim ink. A theme with a brighter ink can go lower.
- The contrast check measures the border of each step, 0 to 4, on that step. For something drawn on
  a selected row or a track of step 3, `Paint::Raised` reaches step 4. `Paint::Surface` and a draw
  list still stop at step 3.
- A host that draws a raised panel of its own into the window's draw list, such as a trust screen or
  a dialog, raises the panel's commands to its step with `achart_draw::raise`. Every
  surface-relative colour in it follows, so a segmented control's track shows there too.
- A disabled control's outline is `color.divider`. It was `color.text-faint`, which is now stronger
  than the border of an enabled one.
- `color.paper` may lie closer than 0.1 in OKLab to `color.border` and `color.selected-option-edge`.
  The borders of a dark theme's five steps take up the greys between its surfaces and its text, so
  no grey is left that is 0.1 from all of them. A control's thin outline doesn't look like the
  filled mark with its label. `color.live` still keeps its distance from both.

## Amendment: a weight for names and labels (#984)

The app's designs use three weights: 400 for text, 500 for names and labels, and 600 for what is
strong or selected. The theme had no token for the second.

- The theme gains `weight.label`, 500 by default. It doesn't follow `weight.text` or
  `weight.strong`: a theme that makes its text heavier decides about its labels too.
- The names in the chart's legend, the command palette's rows and the labels over its groups, a
  form's primary fields and a view's main button are in `weight.label`.
- A selected row of the palette stays in `weight.label`, where a list draws its selected row in
  `weight.selected`. The palette's rows have a hint right after the name, which would move with
  each step through the list. `Roles` in `achart-ui` holds the weights of rows, of selected rows and
  of plain buttons, beside the colours the palette already sets there.
- "All sources" and, outside the Ask scope, an Ask row are muted and in `weight.text`, because they
  offer the query to someone else instead of naming a result.
- A plugin's name in the plugin manager (`ButtonKind::Name`) is in `weight.label`, and a destructive
  confirmation (`ButtonKind::Danger`) in `weight.strong`, as its design has them.

The designs disagree about plain buttons. The palette and the plugin manager have them at 400 and
only the main button at 500. The settings prototype has every button at 500. A plain button is in
`weight.text`, because only the app's settings page needs the other: the engine's settings form
draws no buttons. That page sets `Roles::button_weight` to `weight.label`.

### Older plugins, hosts and themes

`ABI_VERSION` stays 11, because no message changes its layout.

- A plugin built before the token never names it, so it draws as it did.
- A host built before the token refuses a draw list that names it, as ADR 0048 says of any token a
  host doesn't know. A plugin built with the new `achart-ui` names it in every main button.
- A theme file without the token gives it 500. An engine built before the token skips the line in a
  theme file that has it, with a warning.
