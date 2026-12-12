# 0060: A theme is a stack of layers, and tokens can derive from knobs

- Status: accepted
- Date: 2026-12-12
- Issue: #252

## Context

[ADR 0039](0039-theme-tokens.md) makes a `Theme` a built-in `Palette` plus one set of
`Overrides`, and `Theme::with` merges a chart's overrides into it. The app wants customization at
several depths (the app's VISION §4): pick a theme, move a few broad controls such as how round
the corners are or how dense the panels, set any single token, and keep any of it to one
workspace, chart or panel. Four things in the current model stand in the way.

Every token holds a fixed value. Nothing records that the surface colour is a step from the
background toward the text, or that a handle's fill is the background: the doc comment on
`color.handle-fill` asks a theme that changes the background to change the handle fill as well.
A broad control could only be a tool in the app that writes out every token it touches, and
once written, those values stop following the control.

`with` merges, so afterwards nothing knows which layer set a value. The app can't show "you
changed this, the theme has `#7ed3bc`", reset one token to the theme's value, or keep the user's
changes when they switch to another theme.

A theme has one palette, light or dark. The app's themes have both, and the user picks light,
dark or the operating system's setting, so a theme file needs a colour per mode.

A plugin can't add tokens (0039, Consequences), and [ADR 0048](0048-tool-plugins.md) has the
host refuse a draw command with a token name it doesn't know. An indicator that draws an
overbought line picks a fixed colour that no theme restyles. The app's design system wants a
token such as the RSI plugin's `overbought` instead, with a default that names a role.

## Options

How a broad control changes many tokens:

1. **A theme generator in the app** that writes every token from a few inputs. The values it
   writes don't remember where they came from, so moving a control later overwrites the user's
   edits to the tokens it touches, and the user's adjustments don't carry over to another theme.
2. **Knob tokens that other tokens are written in terms of.** The built-in base writes
   `color.surface` as a mix of `knob.canvas` and `knob.ink`, and the radii as multiples of
   `knob.roundness`. A theme or the user sets a knob, and every token that derives from it
   follows, unless a layer sets that token itself.

What a derived value may contain:

1. **References only** (`{color.background}`). These cover the handle fill, but can't say "a
   step from canvas toward ink" or "`color.up` at a quarter opacity".
2. **References, a few colour functions and multiplication.** `mix` and `alpha` cover every
   derived colour in the palettes, and `*` covers every derived length and duration.
3. **A general expression language**, such as ChartScript. `achart-draw` is `no_std` with no
   dependencies, so it would have to take a parser and an interpreter, and a theme file would
   become a program to review before applying it.

How layers combine:

1. **Merge them into one set of values**, as `with` does. A reference resolves against whatever
   the merge produced, and the source of each value is lost.
2. **Keep the stack** and resolve it whenever a layer or the mode changes, recording for each
   token the layer that set it.

How plugins get tokens of their own:

1. **They don't**, as 0039 has it. A plugin's colours stay fixed `Color`s.
2. **A plugin declares tokens** in its manifest, each with a type and a default written in terms
   of the engine's tokens, and its draw commands carry them by name.

## Decision

Option 2 in each case.

### Layers

A `Theme` is a built-in base, an ordered list of `Layer`s and a `Mode`, light or dark. A layer
has a name the host gives it, such as "Stone", "Your changes" or "Chart 2", and the values it
sets, each for both modes or for one. For each token, the topmost layer that sets it wins, and
within a layer a value for the current mode beats one for both. The base gives every token a
value at the bottom. The engine doesn't know what a layer stands for; the host decides the
order.

`Theme::source(token)` names the layer that set the token and returns its value as written, such
as `mix({knob.canvas}, {knob.ink}, 0.06)`. That is what an inspector shows, and resetting a
token in one layer means removing it from that layer.

### Derived values

A value is a literal, a reference, a function call, or several of these multiplied together:

```text
value = term ("*" term)*
term  = literal | "{" token "}" | "below(" token ")" | function "(" value ("," value)* ")"
```

A literal is a number or a colour, `#rrggbb` or `#rrggbbaa`. There are two functions.
`mix(a, b, t)` blends colour `a` toward `b` by `t` in OKLab, where equal steps look equal to the
eye, and blends the opacity in a straight line. `alpha(c, t)` multiplies a colour's opacity by
`t`. `*` multiplies numbers, or a length or duration by a number.

Each token has a type: colour, length, duration or number. A value's result has to match it,
except that a number counts as pixels for a length and milliseconds for a duration, so
`radius.small = "2 * {knob.roundness}"` is 2 pixels times the knob. The resolver clamps `t` to 0
to 1, lengths to finite values of at least 0, and durations to whole milliseconds of at least 0.
It rounds halves up when it turns a result into a whole number, such as an opacity of 0.25 into
64 of 255.

`{token}` resolves against the whole stack, not the layers below the one that wrote it. When the
base writes `color.up-fill = "alpha({color.up}, {knob.fill-opacity})"` and the user sets
`color.up`, the fill follows the user's colour. `below(token)` is the value that the layers under
this one give the token. A theme for markets where red means up writes
`color.up = "below(color.down)"` and `color.down = "below(color.up)"`, and swaps the colours of
whatever theme it lies on. A `below` reference only looks down, so it can't be part of a cycle.

A value that can't resolve doesn't break the theme. If a reference names a token that doesn't
exist or the types don't match, the theme uses the token's next value down: the same layer's value
for both modes if the failing value was for one mode, then the layers below. A cycle of
references drops the value from the topmost layer in the cycle, a value for one mode counting
above the same layer's value for both. When the cycle has several values at that level, it drops
the one whose token name comes last in byte order. Then resolution starts again. Each round drops
one value above the base, and the base's values are tested to resolve in both modes, so
resolution ends and every token has a value.

`Theme::warnings()` lists every value it dropped, with the layer and the token, and every text or
mark colour below the WCAG AA contrast that 0039's palettes meet. The engine never refuses a theme
for its contrast; the host decides whether to warn.

### Knobs

Knobs are tokens like any other: theme files set them, and any value can refer to them. The base
writes these tokens in terms of them:

| Knob | Type | Default | What follows it |
|---|---|---|---|
| `knob.canvas` | colour, per mode | the base's background | `color.background`, and one end of every grey |
| `knob.ink` | colour, per mode | the base's text | `color.text`, and the other end of every grey |
| `knob.contrast` | number | 1 | How far `color.surface`, `color.border`, `color.grid` and `color.text-muted` step from canvas toward ink |
| `knob.roundness` | number | 1 | `radius.*` |
| `knob.density` | number | 1 | `space.*` |
| `knob.weight` | number | 1 | `width.line`, `width.thin` and `width.drawing` |
| `knob.text-scale` | number | 1 | `size.text*` |
| `knob.motion` | number | 1 | `motion.*` |
| `knob.fill-opacity` | number | 0.25 | `color.up-fill`, `color.down-fill` and `color.area-fill`, and `color.neutral-fill` at twice it |

`width.focus` stays out of `knob.weight`, so a theme with hairlines doesn't thin the focus ring.
How warm or cool the greys are comes from the canvas and ink colours, so it needs no knob of its
own: a warm canvas gives warm greys. `color.up`, `color.down` and `color.accent` are tokens a
user changes directly, so they need no knobs either; an app can show them next to the knobs.

The base also writes the tokens that equal another as references, so they follow it:
`color.on-accent` and `color.handle-fill` are `{color.background}`, `color.crosshair` is
`{color.text-muted}`, and `color.drawing-selected` and `color.handle-outline` are
`{color.accent}`. Mixing in OKLab moves the base's greys slightly from today's values, and the
contrast test checks the new ones.

Theme files name knobs, so adding a knob is cheap, since older files don't set it, but renaming
or removing one breaks every file that sets it. A knob earns its place when it moves several
tokens that a user would otherwise change one by one.

### Modes and theme files

A theme file keeps the `name = value` lines of 0039. Lines before any section apply to both
modes, and `[light]` and `[dark]` sections hold values for one mode, which may set a name the
first part already set:

```text
# Stone: warm greys, rounder panels.
base = "default"
knob.roundness = 1.25
color.handle-fill = "{color.surface}"

[light]
knob.canvas = "#f5f2ec"
knob.ink = "#2a2620"

[dark]
knob.canvas = "#1d1b18"
knob.ink = "#ede7dc"
```

A derived value is a string in quotes, as a colour already is. The file is an error, as today, if
a line doesn't parse, a name repeats within a section, or a name under an engine prefix
(`color.`, `width.`, `size.`, `space.`, `radius.`, `motion.`, `knob.`) isn't a token. Types and
references are checked when the theme resolves, since a value may refer to tokens of plugins
that aren't loaded yet. A host leaves out a layer whose file is an error and says why.

`base` names the theme this one builds on, which the host loads as the layer below. A cycle of
`base` names is an error in the theme that closes it. `modes = "dark"` marks a theme that only has
a dark mode, such as a low-light theme, and the host shows it in that mode whatever the user
picked. A theme without `modes` takes its base's.

The engine has one built-in base, `default`, with a light and a dark mode, and one built-in
layer, `color-blind`, which sets the data and drawing colours with values for each mode. The
engine resolves these names, and the host resolves the names of theme files. So that existing
files read as before, `base = "light"` and `base = "dark"` mean `default` with `modes` set to that
mode, and `base = "color-blind"` means `default` and the `color-blind` layer, in light mode only.

### Plugin tokens

A plugin declares tokens in its manifest, each with a short name, a type and a default value
that may refer to the engine's tokens and its own. A theme file names one as
`"plugin/<plugin>/<token>"`, in quotes, as ADR 0056 names a plugin's command, since plugin ids
contain dots: `"plugin/achart.rsi/overbought" = "#e8805c"`.

The host checks the defaults when it loads the manifest, and refuses the plugin if one refers to
an unknown token, has the wrong type or is part of a cycle. Once checked, the defaults sit in the
base, so a cycle a theme makes with them always drops the theme's value first.

A plugin draws with the engine's tokens and its own, not another plugin's. `Paint` and `Length`
gain a variant for a declared token, which holds a number the host gives each declared token when
it loads the plugin, so both types stay `Copy`. Over the ABI, a draw command names the plugin's
token by its short name, and the host refuses a name the plugin didn't declare, as 0048 refuses
an unknown engine token. A theme that sets a token no loaded plugin declares keeps it, and
`Theme::warnings()` lists it as unused, so a theme shared with plugin tokens in it still loads
where the plugin isn't installed. The manifest section and the ABI version that carries it are
settled when they're built.

### The desktop host

ADR 0056's single `theme` setting splits in two: `theme`, which names a built-in theme or a
theme file, and `mode`, which is light, dark or system. Saved preferences with `theme = "light"`
or `"dark"` read as the theme `default` in that mode, and `"color-blind"` as the theme
`color-blind` in light mode.

The host builds the stack from the bottom up:

1. the base;
2. the themes the chosen theme builds on, then the theme itself;
3. the user's changes, in `theme.toml` next to the preferences file;
4. the workspace's `theme.toml`, in the workspace folder;
5. a layer for each window and pane with overrides, kept with the pane in `workspace.json`,
   which takes a new format version.

When the operating system asks for reduced motion, the host sets every `motion.*` to 0 after the
stack resolves, so no layer can bring animation back. Safe mode draws with the base alone, in the
chosen mode.

## Consequences

- Drawing still looks a token up in a table. The table is rebuilt when a layer or the mode
  changes, which resolves about 45 tokens today.
- Mixing in OKLab needs a cube root and the sRGB transfer curve, so `achart-draw` takes `libm`,
  which `achart-view` already uses. CLAUDE.md asks for approval before adding a dependency, so
  this needs it.
- The base stays a `match` from token to value, so the compiler still checks that every token
  has a base value, though each one is now a `Value`.
- `Overrides` gives way to `Layer`, `Palette` to the base and a `Mode`, and `Theme::with` adds a
  layer on top. `Paint` and `Length` gain a variant. All of these break callers.
- 0039's rule that a plugin can't define tokens is replaced by the plugin tokens above, and
  0048's tool messages carry them.
- Every role the engine adds later, such as the candle parts and selected states in the app's
  design system, should be written in terms of existing tokens and knobs in the base, so the
  knobs reach it.
- There are no font tokens yet, so `knob.text-scale` changes sizes only.
