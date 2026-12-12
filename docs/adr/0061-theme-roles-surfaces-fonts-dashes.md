# 0061: The engine's theme roles, a ladder of surfaces, fonts and dashes

- Status: accepted
- Date: 2026-12-12
- Issue: #258

## Context

[ADR 0060](0060-theme-layers-and-knobs.md) settles how a theme is built. It doesn't settle which
tokens there are. The engine has 21 colour, 12 length and 3 duration tokens. The app's design
system lists about 80 under its own names (`bg`, `divider`, `surface-raised`), and its prototype
themes are written against those. Four gaps show up when the two lists are compared.

The two lists don't agree on names. A plugin reads the engine's names, and a theme sets the app's,
so nothing connects `bg` to `color.background`. Some of the app's tokens belong to every app on
the engine: a third-party indicator should draw in the theme's series colours and dash patterns
in any app. Others describe AChart's own interface, such as the rule under a section heading or
the colour that marks live trading, and another app has no use for them. The engine should name
the first kind and stay out of the second ([ADR 0023](0023-open-app-and-desktop-host.md)).

A selected or hovered control has no colour that works on every surface. The app's Stone theme
draws a selected chip in `surface-raised`, so the chip disappears inside a panel that is already
raised, such as the command palette. A token holds one colour, and the colour that stands out
depends on the surface under the control.

Text has no font. `Command::Text` carries a size and a colour, and the wgpu frontend draws every
text in Inter Regular (#87). The app's Terminal theme sets a mono face for everything, Paper a
serif price readout and Swiss mono axis labels.

Lines have no dash pattern. Paper tells lines apart by dashes instead of hue, which also helps
users who can't tell the hues apart, and the app's design system leaves `drawing-dash` as an open
question.

## Options

Where a token that only the app uses lives:

1. **In the engine with the rest.** The engine grows tokens it never draws, and every app on it
   carries AChart's interface vocabulary.
2. **In the app, declared through 0060's mechanism for plugin tokens.** The app declares
   `app/<token>` as a plugin declares its own, and themes set them the same way. Plugins can't
   draw with them, since a plugin draws only with the engine's tokens and its own.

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

Option 2 in each case.

### Which tokens the engine names

The engine names every token a plugin may draw with, and the app names the rest. The test is
whether a second app on the engine would draw the same thing: a candle body, a series line, a
selected list row and the axis labels are in every charting app, so they are the engine's. A rule
under section headings or the marker for live trading is how AChart looks, so it is the app's.

The app declares its tokens as `app/<token>`, with a type and a default, as 0060 has plugins
declare theirs. The host checks the defaults the same way, theme files name them in quotes as
`"app/live"`, and `Theme::warnings()` lists an app token that no app declared as unused. A plugin
can't draw with an app token, so the host-only colours of the app's design system need no rule of
their own.

### The ladder of surfaces

There are five surfaces. `color.background` is step 0, behind the chart. `color.surface-1` holds
panels, `color.surface-2` menus and popovers, and `color.surface-3` dialogs above those.
`color.surface-4` is never drawn under a control; it exists so that a control on step 3 has a
step above it. `color.surface` becomes `color.surface-1`. The base writes step `n` as
`mix({knob.canvas}, {knob.ink}, n * 0.04 * {knob.contrast})`, so every step is a little further
from the canvas, and a theme may set any step itself. In light mode that makes raised surfaces a
shade darker, where many apps make them white with a shadow; a light theme that wants white
panels sets `color.surface-1` to white.

A value may refer to `{surface}` or `{surface+n}`, the surface the control sits on and the step
`n` above it. A token whose value uses either, in whatever layer, is **surface-relative**: the
theme resolves it once for each of steps 0 to 3, and a reference above step 4 means step 4.
Other tokens resolve once, and a reference to a surface-relative token from one of them means its
value on step 0.

`Theme::color_on(token, step)` gives a surface-relative token's colour on a step, and
`Theme::color(token)` its colour on step 0. A draw command asks for the step with
`Paint::OnSurface(token, step)`, and `Paint::Token(token)` means step 0. Across the plugin ABI the
step travels with the token's name.

### Selected and hovered controls

Two kinds of control show selection differently, so each has its own tokens. A **row** is an item
in a list or table. An **option** is one choice in a group, such as a segmented control or a
toolbar toggle. The main action of a view is neither and stays a solid `color.accent`.

| Token | Default | What it sets |
|---|---|---|
| `color.hover` | `alpha({color.text}, 0.06)` | The fill under the pointer |
| `color.track` | `{surface+1}` | Behind a segmented control's options |
| `color.selected-row` | `{surface+1}` | A selected row's fill |
| `color.selected-row-text` | `{color.text}` | A selected row's text |
| `width.selected-row-mark` | 2 | The bar at the start of a selected row; 0 hides it |
| `color.selected-option` | `{surface+2}` | A selected option's fill |
| `color.selected-option-text` | `{color.text}` | A selected option's text |
| `color.selected-option-edge` | transparent | A selected option's outline |
| `width.selected-option-underline` | 0 | A line under a selected option's label |
| `weight.selected` | `{weight.strong}` | The text weight of a selected row or option |

Stone's chip becomes `color.selected-option = "{surface+1}"` with an edge, and stays visible on
every panel. Swiss gives rows a solid `{color.accent}` with `{color.on-accent}` text and options
an underline, so eight options in its settings no longer look like eight main buttons.

### The rest of the roles

The other tokens of the app's design system map onto the engine as follows. New tokens have a
default in the base written in terms of existing ones, so a theme that sets none of them looks as
it does now.

| The app's name | The engine's token | Default |
|---|---|---|
| `bg`, `surface`, `surface-raised` | `color.background`, `color.surface-1`, `color.surface-2` | The ladder |
| `divider` | `color.divider` (new) | `mix({knob.canvas}, {knob.ink}, 0.12 * {knob.contrast})` |
| `control-border` | `color.border` | As now; 3:1 against the surface |
| `scrim` | `color.scrim` (new) | `alpha({knob.ink}, 0.5)` in light mode, `alpha(#000000, 0.6)` in dark |
| `text-faint` | `color.text-faint` (new) | `mix({color.text-muted}, {knob.canvas}, 0.25)` |
| `accent-hover` | `color.accent-hover` (new) | `mix({color.accent}, {knob.canvas}, 0.15)` |
| `focus` | `color.focus` (new) | `{color.accent}` |
| `unchanged` | `color.neutral` | As now |
| `candle-up-body`, `-border`, `-wick`, and down | `color.candle-up-body` and the other five (new) | `{color.up}` and `{color.down}` |
| `volume-up`, `volume-down` | `color.volume-up`, `color.volume-down` (new) | `alpha({color.up}, 0.5)`, `alpha({color.down}, 0.5)` |
| `axis-text` | `color.axis-text` (new) | `{color.text-muted}` |
| `last-price` | `color.last-price`, `color.last-price-up`, `color.last-price-down` (new) | `{color.text}`, then `{color.last-price}` for both |
| `watermark` | `color.watermark` (new) | `alpha({color.text}, 0.06)` |
| `series-1` to `series-8` | `color.series-1` to `color.series-8` (new) | The base's eight; `color.line` becomes `{color.series-1}` |
| `warning`, `danger`, `info` | `color.warning`, `color.danger`, `color.info` (new) | The base's |
| `text-xs` to `text-xl` | `size.text-xs` to `size.text-xl`, replacing the three `size.text*` | 11, 12, 13, 15, 18 times `{knob.text-scale}` |
| `radius-control`, `-panel`, `-popover` | `radius.small`, `radius.medium`, `radius.large` (new) | 2, 4, 8 times `{knob.roundness}` |
| `line-hairline`, `line-series`, `line-drawing` | `width.thin`, `width.line`, `width.drawing` | As now |
| `candle-width` | `ratio.candle-body` (new number) | 0.7 |

`color.last-price-up` and `-down` let a theme colour the last-price tag by the last bar's
direction, as Paper does, and every other theme leaves them following `color.last-price`. A
candle body of `#00000000` draws a hollow candle.

These stay the app's: `chrome` (the title bar), `list-rule`, `heading-rule` and
`heading-rule-color`, the host-only `live` and `paper`, the trust mark, and `price-readout` and
`price-readout-weight`, which size the app's corner readout. `selection` gives way to the selected
tokens above, and `shadow-raised` waits until draw commands can draw a shadow.

### Fonts

Two new types join colour, length, duration and number. A **font** is a list of family names in
order of preference, ending with one of the generic families `ui`, `mono` or `serif`:
`font.ui = "Inter, ui"`. A **weight** is a number from 100 to 900.

| Token | Default |
|---|---|
| `font.ui` | `"Inter, ui"` |
| `font.mono` | `"mono"` |
| `font.readout` | `"{font.ui}"` |
| `font.axis` | `"{font.ui}"` |
| `weight.text` | 400 |
| `weight.strong` | 600 |
| `weight.readout` | 300 |

`Command::Text` gains a font and a weight, each a token or, for the weight, a number; a plugin
can't name a family, so it never depends on a font being installed. The frontend takes the first
family in the list that the app registered with it, as #87 builds, and falls back per character
through the rest of the list. A generic family is always there: the wgpu frontend bundles Inter
for `ui` and a mono face for `mono`, and maps `serif` to a serif the app registers, or to `ui`
when it registered none. A family nobody registered is skipped, and `Theme::warnings()` names it.
Whether the frontend also finds fonts installed on the system is #87's question.

### Dashes

A **dash** is `"none"` for a solid line, or up to four pairs of drawn and skipped lengths in
pixels, such as `"4 3"` or `"6 2 1 2"`. Up to four pairs keeps it a fixed size, so a `Stroke`
that holds one stays `Copy`. `Stroke` gains a dash, which is a token or a pattern; a plugin uses a
pattern where the user picked a line style.

| Token | Default |
|---|---|
| `dash.grid` | `"none"` |
| `dash.crosshair` | `"4 3"` |
| `dash.drawing` | `"none"` |
| `dash.series-1` to `dash.series-8` | `"none"` |

An indicator that draws its second line in `color.series-2` draws it with `dash.series-2`, so a
theme like Paper tells the lines apart by dash where another theme uses hue.

### Overlays

0060 gives the desktop host one overlay. With knob presets such as the app's Projector, which
raises contrast, line weight and text size, a user wants several at once: a red-up overlay and a
projector preset on the same theme. `overlay` becomes `overlays`, a list the host stacks in
order, and safe mode keeps the built-in ones.

### Theme files say who made them

A theme file may start with an `[about]` section, before `[light]` and `[dark]`, with `name`,
`author`, `version`, `license` as an SPDX expression and `description`, all text. The theme reads
them into `Theme::about` for a theme picker or a gallery. They change nothing about how the theme
draws.

## Consequences

- The engine has about 110 tokens instead of 45, and the base gives each one a value in terms of the knobs, which the contrast test checks in both modes.
- `Paint` gains `OnSurface`, `Command::Text` a font and a weight, and `Stroke` a dash. They break
  every caller that builds them, and the plugin ABI carries the new fields, in the same new
  version as 0060's plugin tokens.
- `color.surface` and the three `size.text*` tokens are renamed. Theme files that set them get a
  warning for an unknown name under 0060's rules instead of failing.
- The app's prototype themes move to theme files with the engine's names and `app/` tokens.
- A token whose value refers to `{surface}` resolves four times instead of once. The base has
  four such tokens.
- #87 builds the font registry and the fallback; this ADR only says what a theme names.
