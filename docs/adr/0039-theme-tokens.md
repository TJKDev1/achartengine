# 0039: Draw commands name theme tokens, and the host resolves them

- Status: accepted, amended for drawings (#212) and by [ADR 0060](0060-theme-layers-and-knobs.md) (a stack of layers, derived values, modes and plugin tokens) and [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md) (renamed and new tokens)
- Date: 2026-12-09
- Issue: #100

## Context

DESIGN §4.3 gives the widget library theming tokens, and §9 asks for themes, colour-blind-safe
themes among them. Every series picks its own colours today: `CandleStyle::default()` writes
teal and red as RGB, the area series a blue, the histogram a grey-blue. A theme can't reach
them, and a third-party plugin would pick colours of its own.

Plugins need a shared set of named tokens (colours, type sizes, spacing, radii, line widths and
durations) so that one theme restyles every plugin, and a host needs to change them for one chart
or panel. Three things aren't settled: how a plugin gets a token's value, where the tokens live
while `achart-ui` doesn't exist, and what a theme file looks like.

A plugin that draws has to stay deterministic (§7). If a plugin reads colours from the theme,
the theme becomes an input to the plugin, and changing it means running the plugin again.

## Options

How a plugin gets a token's value:

1. **A host call** (`theme_color("color.up")`). The plugin draws with the value it got, so a
   theme change runs every plugin again, and the theme becomes something a replay has to
   record.
2. **The theme in Init or the settings.** The same cost as a host call without the round trip:
   the theme is an input, and a change rebuilds every node that draws.
3. **Tokens in the draw list.** A command's colour or line width is a value or a token, and the
   host resolves the tokens against the theme when it draws. The plugin's output doesn't depend
   on the theme, so it stays deterministic, and a theme change only draws the same commands
   again. Layout can't wait for the host this way: a panel that places its controls needs the
   gaps and font sizes before it emits commands.

Where the tokens live:

1. **A new crate, `achart-ui`, as DESIGN §11 lists.** The widget library doesn't exist yet, and
   `achart-draw` would need the token types to carry them in commands, so the crate would depend
   on `achart-draw` and `achart-draw` couldn't name its tokens.
2. **A `theme` module in `achart-draw`.** Every frontend, series and plugin that draws already
   links it, and it is `no_std`. The layering doesn't change.

The theme file format:

1. **JSON, like `workspace.json` (ADR 0035).** That parser isn't merged yet and lives in
   `achart-workspace`, which `achart-draw` can't depend on.
2. **One `name = value` per line**, a subset of TOML that needs a few dozen lines to read and
   that editors already highlight.

## Decision

Draw commands carry tokens (option 3), and the tokens live in `achart-draw::theme`.

A colour in a command is a `Paint`, either a `Color` or a `ColorToken`, and a stroke width or a
font size is a `Length`, either pixels or a `LengthToken`. Tokens are enums with names for theme
files (`color.up`, `width.line`, `space.medium`, `motion.fast`), so a plugin can't misspell
one, and adding a token is a new variant every palette must give a value, which the compiler
checks. A frontend resolves the tokens with a `Theme` as it draws: the wgpu renderer takes the
theme with the draw list and clears to its `color.background`.

A `Theme` is a built-in `Palette` (light, dark and colour-blind) plus `Overrides`, maps from
token to value. A theme file holds the palette under `base` and the overrides, one per line, and
the same format without `base` holds the overrides a host keeps for one chart or panel, which
`Theme::with` puts on top. Each palette meets WCAG AA: text tokens have a contrast ratio of at
least 4.5 on the background and surface colours, and the colours of data and controls at least 3,
which a test computes. The colour-blind palette uses blue and vermilion for up and down.

The built-in series default to tokens: candles and OHLC bars to `color.up` and `color.down` with
`width.thin` wicks, the area series to `color.line` over `color.area-fill`, and so on. A style
still takes a fixed `Color` where the user picked one.

Code that lays things out reads lengths and durations from a `Theme` directly. For a plugin in
WASM, the host will pass the theme's values when the panel role arrives (T7, #200), and send
them again when the theme changes. The panel then lays itself out again without touching its
data.

## Consequences

- A theme change redraws without running a node. The journal doesn't record the theme, as it
  doesn't record the viewport (§4.1).
- Draw lists from different plugins agree on what "up" looks like, including third-party ones
  that use the tokens.
- A plugin can't define tokens of its own; one that needs a colour no token covers uses a
  `Color`, which no theme restyles. New tokens are engine changes.
- Lengths that decide where things go, such as the size of a marker's label, stay numbers in
  the series' styles, since the series places the label below its marker by that size.
- When `achart-ui` arrives it uses these tokens and re-exports them; the token types stay in
  `achart-draw` because commands carry them.
- Once the plugin ABI carries draw lists, a token crosses it by name. What the host does with a
  name it doesn't know, from a plugin built against a newer engine, is decided with that ABI
  change (#200).

## Amendment: tokens for drawings (#212)

The first trendline (ADR 0038) drew a fixed orange line, because no token was meant for
drawings, so a theme couldn't restyle it and the colour-blind palette couldn't choose its
colour. Five tokens cover drawings: `color.drawing` for a drawing's line,
`color.drawing-selected` for the selected drawing, `color.handle-fill` and
`color.handle-outline` for its handles, and `width.drawing`, 2 pixels.

A selected drawing is drawn in `color.drawing-selected` whatever its own colour, so the user
can see which one the editor will drag or delete. Each palette uses its accent for the selected
colour and the handle outline. The accent is also the colour of series lines in the light and
dark palettes and of up candles in the colour-blind one, so the handles, not the colour alone,
tell a selected drawing from the data. The handle fill is the background colour, so a handle is an
outlined square with the chart showing through.

| Palette | `color.drawing` | Why |
|---------|-----------------|-----|
| dark | `#ff9800`, orange | |
| light | `#b26a00`, dark amber | `#ff9800` has a contrast of 2.2 on white, and redder oranges look like `color.down` |
| colour-blind | `#009e73`, Okabe and Ito's bluish green | its data is blue and vermilion |

The contrast test treats the drawing, selected and handle outline colours as marks, at least 3
to 1 on the background and surface colours. The handle fill is drawn inside its outline, so it
needs 3 to 1 against the outline instead of the background.

A drawing may also store a colour the user picked, a fixed `Color` that overrides
`color.drawing` and that no theme changes, as a style does for a series. The trendline keeps it
in its state (ADR 0038). The handle's size and border stay numbers in the tool, because the
fill's size is the handle's less twice the border, and a theme could leave no fill.
