# 0061: The engine names the shared theme roles, and adds a ladder of surfaces, fonts and dashes

- Status: accepted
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
shell. So the engine never holds a name only one app uses, and the app's opinions live in its
plugins' tokens and in its theme values.

Some engine tokens are **host-only**: the colours that mark live and paper trading, and the title
bar. The engine's host draws them, on the trust screens, the window frame and the title bar, and a
plugin's draw command that names one is refused as an unknown token, so no plugin can fake those
marks.

### The ladder of surfaces

There are five surfaces. `color.background` is step 0, behind the chart. `color.surface-1` holds
panels, `color.surface-2` menus and popovers, and `color.surface-3` dialogs above those.
`color.surface-4` is never drawn under a control; it exists so that a control on step 3 has a
step above it. The base writes each step as a mix from `knob.canvas` toward `knob.ink`, a fixed
amount further per step times `knob.contrast`, with an amount for each mode fitted to today's
surface colour in that mode. A theme may set any step itself. In light mode the ladder makes
raised surfaces a shade darker, where many apps make them white with a shadow; a light theme that
wants white panels sets `color.surface-1` to white.

A colour value may refer to `{surface}`, the surface the control sits on, or `{surface+n}` for
`n` from 1 to 4, a step above it; past step 4 it means step 4. Other value types can't, and
`below()` can't wrap it. A token is **surface-relative** if its value depends on `{surface}`,
directly or through any chain of references and `below()`, once the resolver has picked the values
that win. The theme resolves a surface-relative token once for each of steps 0 to 3, and every
other token once. The five ladder tokens can't be surface-relative: a ladder value that depends on
`{surface}` is dropped with a warning, as a value of the wrong type is. A cycle counts as a cycle
if it exists on any step.

A draw list has a step, which the host gives when it draws the list: the step of the surface the
host placed the panel or chart on. `Paint::Token(token)` resolves a surface-relative token on
that step, so the same panel draws correctly in a docked pane and in a popover.
`Paint::Raised(token, n)` resolves it `n` steps higher, for a part of the list that is itself
raised, such as a menu a panel draws over its own content; the step stops at 3. Plugin tokens may
be surface-relative too, and their `Paint` variant carries `n` the same way.
`Theme::paint(paint, step)` resolves a paint on a step, and over the plugin ABI a raised token is
`[2, name, n]` next to 0048's `[0, rgba]` and `[1, name]`.

### Selected and hovered controls

Two kinds of control show selection differently, so each has its own tokens. A **row** is an item
in a list or table. An **option** is one choice in a group, such as a segmented control or a
toolbar toggle. The main action of a view is neither and stays a solid `color.accent`.

| Token | Default | What it sets |
|---|---|---|
| `color.hover` | `alpha({color.text}, 0.06)` | The fill under the pointer, on any surface |
| `color.track` | `{surface+1}` | Behind a segmented control's options |
| `color.selected-row` | `{surface+1}` | A selected row's fill |
| `color.selected-row-text` | `{color.text}` | A selected row's text |
| `color.selected-row-up`, `color.selected-row-down` | `{color.up}`, `{color.down}` | Prices on a selected row |
| `color.selected-row-mark` | `{color.accent}` | The bar at the start of a selected row |
| `width.selected-row-mark` | 2 | Its width; 0 hides it |
| `color.selected-option` | `{surface}` | A selected option's fill, cut out of the track |
| `color.selected-option-edge` | `{color.border}` | A selected option's outline |
| `color.selected-option-text` | `{color.text}` | A selected option's text |
| `width.selected-option-underline` | 0 | A line under a selected option's label |
| `weight.selected` | `{weight.strong}` | The text weight of a selected row or option |

Steps of the ladder sit close together, so a selected option stands out by its outline and its
weight as well as its fill, and a selected row by its mark. Stone draws its chips as
`color.selected-option = "{surface+1}"` with the default outline, and they stay visible on every
panel. Swiss fills a selected row with `{color.accent}` and `{color.on-accent}` text, sets the
selected row's up and down colours to ones readable on the accent, and marks a selected option
with an underline and no fill or outline. Its settings show eight options at once, and eight
accent fills looked like eight main buttons.

### The rest of the roles

The other tokens of the app's design system map onto the engine as follows. Each new token follows
existing ones in the base, so a theme that sets none of them looks as it does now. The colours
whose exact amounts the base fits, rather than the ADR, are marked "fitted"; the contrast test
checks the result (see Consequences).

| The app's name | The engine's token | In the base |
|---|---|---|
| `bg`, `surface`, `surface-raised` | `color.background`, `color.surface-1`, `color.surface-2` | The ladder |
| `divider` | `color.divider` (new) | Fitted between canvas and ink, distinct from every step |
| `control-border` | `color.border` | As now; 3:1 on steps 0 to 3 |
| `scrim` | `color.scrim` (new) | `alpha(#000000, 0.4)` in light mode, `alpha(#000000, 0.6)` in dark |
| `text-faint` | `color.text-faint` (new) | Fitted between `color.text-muted` and the canvas; 4.5:1 on steps 0 to 3 |
| `accent-hover` | `color.accent-hover` (new) | Fitted from `color.accent` toward the canvas; `color.on-accent` 4.5:1 on it |
| `focus` | `color.focus` (new) | `{color.accent}` |
| `unchanged` | `color.neutral` | As now |
| `candle-up-body`, `candle-up-border`, `candle-up-wick`, the same for down | `color.candle-up-body` and the other five, the same names (new) | `{color.up}` for the three up tokens, `{color.down}` for the three down ones |
| `volume-up`, `volume-down` | `color.volume-up`, `color.volume-down` (new) | `{color.neutral}`, as volume bars are drawn now |
| `axis-text` | `color.axis-text` (new) | `{color.text-muted}` |
| `last-price` | `color.last-price`, `color.last-price-up`, `color.last-price-down` (new) | `{color.text}`; the up and down tokens `{color.last-price}` |
| `watermark` | `color.watermark` (new) | `alpha({color.text}, 0.06)` |
| `series-1` to `series-8` | `color.series-1` to `color.series-8` (new) | `color.series-1` is today's `color.line`, which becomes `{color.series-1}`; the other seven are fitted at 3:1 on steps 0 to 3, and the `color-blind` layer sets all eight from Okabe and Ito's palette |
| `warning`, `danger`, `info` | `color.warning`, `color.danger`, `color.info` (new) | Fitted at 3:1 on steps 0 to 3 |
| `list-rule` | `color.list-rule` (new) | Transparent |
| `heading-rule`, `heading-rule-color` | `width.heading-rule`, `color.heading-rule` (new) | 0, `{color.divider}` |
| `chrome` | `color.chrome` (new, host-only) | `{color.surface-1}` |
| `live`, `paper` | `color.live`, `color.paper` (new, host-only) | A blue that no other role shares, and `{color.text-muted}` |
| `text-xs` to `text-xl` | `size.text-xs` to `size.text-xl` (new names) | 10, 11, 12, 14 and 16 times `{knob.text-scale}` |
| `radius-control`, `radius-panel`, `radius-popover` | `radius.small`, `radius.medium`, `radius.large` (new) | 2, 4 and 8 times `{knob.roundness}` |
| `line-hairline`, `line-series`, `line-drawing` | `width.thin`, `width.line`, `width.drawing` | As now |

The five text sizes keep today's three where they were: `size.text-small` becomes
`size.text-xs`, `size.text` becomes `size.text-md` and `size.text-large` becomes `size.text-xl`,
at 10, 12 and 16 pixels. The app sets its own five. `color.surface` becomes `color.surface-1`.
Theme files may use the old names for now: the parser reads them as the new ones and warns.

`color.last-price-up` and `-down` let a theme colour the last-price tag by the last bar's
direction, and every other theme leaves them following `color.last-price`. A candle body of
`#00000000` draws a hollow candle, so the candle series draws its wick in two parts, above and
below the body, and the border as an outline.

Two of the app's tokens leave the theme. `candle-width` decides where the series puts its bodies,
and 0039 keeps such lengths in the series' styles so that a theme change never runs a node; it
becomes a setting of the candle series. `price-readout` and its font and weight belong to the
app's shell plugin. `selection` gives way to the selected tokens above, and `shadow-raised` waits
until draw commands can draw a shadow.

### Fonts

Two new types join colour, length, duration and number. A **font** is a list of family names in
order of preference that ends with one of the generic families `ui`, `mono` or `serif`, written as
one quoted string: `font.ui = "Inter, ui"`. A list may splice in another font token,
`"Charter, {font.ui}"`. A list without a generic family at the end gets `ui` added. A **weight**
is a number from 100 to 900; a derived weight rounds to the nearest 100.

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
any registered font, and then as the missing glyph. A family that nobody registered is skipped,
and the frontend, which knows what was registered, reports it. Digits are drawn with tabular
figures wherever the font has them, so prices line up in columns. Whether the frontend also finds
fonts installed on the system is #87's question.

### Dashes

A **dash** is `"none"` for a solid line, or up to four pairs of drawn and skipped lengths, in
multiples of the line's width, so that dashes keep their shape when `knob.weight` thickens the
line: `"4 3"`, `"6 2 0 2"`. A list of odd length repeats once to become even, as in SVG. A drawn
length of 0 is a dot as wide as the line. Up to four pairs keeps a dash a fixed size, so a
`Stroke` that holds one stays `Copy`. `Stroke` gains a dash, which is a token or a pattern; a
plugin uses a pattern where the user picked a line style, and may declare dash tokens of its own.
Across the ABI a dash is `[0, pattern]` or `[1, name]`.

The pattern starts at the first point of a `Polyline` and runs on through its corners, and starts
again at the first point of each segment of `Segments`.

| Token | Default |
|---|---|
| `dash.grid` | `"none"` |
| `dash.crosshair` | `"none"` |
| `dash.drawing` | `"none"` |
| `dash.series-1` to `dash.series-8` | `"none"` |

An indicator that draws its second line in `color.series-2` draws it with `dash.series-2`, so a
theme like Print tells the lines apart by dash where another theme uses hue.

### Several overlays

`overlay` in the desktop host becomes `overlays`, a list the host stacks in order, so a user can
put a projector preset on a red-up overlay. Safe mode keeps the built-in `color-blind` overlay if
the list has it, and drops the rest.

### Who made a theme

A theme file may give `about.name`, `about.author`, `about.version`, `about.description` and
`about.license`, the last an SPDX expression such as `CC0-1.0`. They are lines like any other,
usually at the top, and `about.` joins `base` and `modes` among the names that aren't tokens. The
theme keeps them in `Theme::about` for a theme picker or a gallery, and they change nothing about
how it draws.

## Consequences

- The engine has about 110 tokens instead of 45. The base writes each new one in terms of the
  knobs and existing tokens, and the contrast test checks these pairs in both modes, on each of
  steps 0 to 3: every text colour at 4.5:1, `color.on-accent` on `color.accent` and
  `color.accent-hover`, each selected text on its selected fill, and `color.border`, the
  series, status and market colours at 3:1.
- `Paint` gains `Raised`, `Command::Text` a font and a weight, and `Stroke` a dash. They break
  every caller that builds them, and the plugin ABI carries them in the same new version as
  0060's plugin tokens, which tool plugins (0048) that name a renamed token need anyway.
- The candle series draws hollow-capable candles and takes its body width as a setting.
- A surface-relative token resolves four times instead of once. The base has three.
- #87 builds the font registry, the generic families and the fallback; this ADR only says what a
  theme names.
- The app's prototype themes move to theme files with the engine's names, and the readout tokens
  move to its shell plugin.
