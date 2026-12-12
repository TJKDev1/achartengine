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
background toward the text, or that a handle's fill is the background: the doc of
`color.handle-fill` asks a theme that changes the background to change the handle fill as well.
A broad control could only be a tool in the app that writes out every token it touches, and
once written, those values stop following the control.

`with` merges, so afterwards nothing knows which layer set a value. The app can't show "you
changed this, the theme has `#7ed3bc`", reset one token to the theme's value, or keep the user's
changes when they switch to another theme.

A theme has one palette, light or dark. The app's themes have both, and the user picks light,
dark or the operating system's setting, so a theme file needs a colour per mode.

A plugin can't add tokens (0039, Consequences). An indicator that draws an overbought line picks
a fixed colour that no theme restyles, where the app's design system wants
`ind.rsi.overbought` with a default that names a role.

## Options

How a broad control changes many tokens:

1. **A theme generator in the app** that writes every token from a few inputs. The values it
   writes don't remember where they came from, so moving a control later overwrites the user's
   edits to the tokens it touches, and the user's adjustments don't carry over to another theme.
2. **Knob tokens that other tokens are written in terms of.** The built-in base writes
   `color.surface` as a mix of `knob.paper` and `knob.ink`, and the radii as multiples of
   `knob.roundness`. A theme or the user sets a knob, and every token that derives from it
   follows, unless a layer sets that token itself.

What a derived value may contain:

1. **References only** (`{color.background}`). These cover the handle fill, but can't say "a
   step from paper toward ink" or "a see-through up".
2. **References, a few colour functions and multiplication.** `mix` and `alpha` cover every
   derived colour in the palettes, and `*` covers every derived length and duration.
3. **A general expression language**, such as ChartScript. `achart-draw` is `no_std` and has no
   dependencies, and a theme file would become a program to review before applying it.

How layers combine:

1. **Merge them into one set of values**, as `with` does. A reference resolves against whatever
   the merge produced, and the source of each value is lost.
2. **Keep the stack** and resolve it whenever a layer or the mode changes, recording for each
   token the layer that set it.

How plugins get tokens of their own:

1. **They don't**, as 0039 has it. A plugin's colours stay fixed `Color`s.
2. **A plugin declares tokens** under its id, each with a type and a default written in terms of
   the engine's tokens, and draw commands carry them by name.

## Decision

Option 2 in each case.

### Layers

A `Theme` is a built-in base, an ordered list of `Layer`s and a `Mode`, light or dark. A layer
has a name the host gives it, such as "Stone", "Your changes" or "Chart 2", and values for the
tokens it sets: values for both modes, then values for light only and dark only. For each token,
the topmost layer that sets it for the current mode wins, and the base gives every token a value
at the bottom. The engine doesn't know what a layer stands for; the host decides the order.

`Theme::source(token)` names the layer that set the token and returns its value as written, such
as `mix({knob.paper}, {knob.ink}, 0.06)`. That is what an inspector shows, and resetting a token
in one layer means removing it from that layer. `Theme::with` becomes adding a layer on top.

### Derived values

A value is a literal, a reference to another token in braces, a function call, or several of
these multiplied together:

```text
value = term ("*" term)*
term  = literal | "{" token "}" | function "(" value ("," value)* ")"
```

There are two functions. `mix(a, b, t)` blends colour `a` toward `b` by `t` from 0 to 1 in OKLab,
where equal steps look equal to the eye, and `alpha(c, t)` multiplies a colour's opacity by `t`.
`*` multiplies a number by a number, a length or a duration. A value's type has to match its
token's: a colour token takes a colour.

A reference resolves against the whole stack, not the layers below the one that wrote it. When
the base writes `color.up-fill = "alpha({color.up}, {knob.fill-opacity})"` and the user sets
`color.up`, the fill follows the user's colour.

A value that can't resolve doesn't break the theme. If a reference names an unknown token, the
types don't match, or references form a cycle, the theme uses the token's value from the next
layer down, as if the failing layer hadn't set it, and records a problem naming the layer and
the token. For a cycle, the value from the topmost layer in the cycle is the one dropped, and
resolution starts again. The base's values are tested to resolve in both modes, so every token
ends up with a value. `Theme::problems()` lists what was dropped, together with any text or mark
colour below the WCAG AA contrast that 0039's palettes meet. The engine never refuses a theme for
its contrast; the host decides whether to warn.

### Knobs

Knobs are tokens like any other: theme files set them, and any value can refer to them. The base
writes the following tokens in terms of them:

| Knob | Kind | Default | What follows it |
|---|---|---|---|
| `knob.paper` | colour, per mode | the base's background | `color.background`, `color.handle-fill`, and one end of every grey |
| `knob.ink` | colour, per mode | the base's text | `color.text`, and the other end of every grey |
| `knob.contrast` | number | 1 | How far `color.surface`, `color.border`, `color.grid` and `color.text-muted` step from paper toward ink |
| `knob.roundness` | number | 1 | `radius.*` |
| `knob.density` | number | 1 | `space.*` |
| `knob.weight` | number | 1 | `width.*` |
| `knob.text-scale` | number | 1 | `size.text*` |
| `knob.motion` | number | 1 | `motion.*`; 0 when the operating system asks for reduced motion |
| `knob.fill-opacity` | number | the base's fill opacity | `color.up-fill`, `color.down-fill`, `color.area-fill` and `color.neutral-fill` |

How warm or cool the greys are comes from the paper and ink colours, so it needs no knob of its
own: a warm paper gives warm greys. `color.up`, `color.down` and `color.accent` are tokens a
user changes directly, so they need no knobs either. The app's Adjust page shows the knobs and
those three tokens together.

A knob earns its place when it moves several tokens that a user would otherwise change one by
one, and a theme written for one engine version keeps working on the next. Adding a knob is
therefore cheap, and renaming or removing one breaks theme files.

### Modes and theme files

A theme file keeps the `name = value` lines of 0039. Lines before any section apply to both
modes, and `[light]` and `[dark]` sections hold values for one mode:

```text
# Stone: warm greys, rounder panels.
base = "default"
knob.roundness = 1.25
color.handle-fill = "{color.surface}"

[light]
knob.paper = "#f5f2ec"
knob.ink = "#2a2620"

[dark]
knob.paper = "#1d1b18"
knob.ink = "#ede7dc"
```

A derived value is a string in quotes, as a colour already is. `base` names the theme this one
builds on, which the host loads as the layer below. The engine has one built-in base, `default`,
with a light and a dark mode. The colour-blind palette becomes a built-in layer that sets the
data and drawing colours for both modes, and the names `light` and `dark` keep working as
`default` limited to that mode, so existing theme files read as before. `modes = "dark"` marks a
theme that only has a dark mode, such as a low-light theme; the host shows it in that mode
whatever the user picked.

### Plugin tokens

A plugin declares tokens under its id in its manifest, each with a kind and a default value
that may refer to the engine's tokens and its own, such as `ind.rsi.overbought`
defaulting to `{color.down}`. Its draw commands carry them by name, as tool plugins already carry
the engine's tokens (ADR 0048), and the host resolves them with the rest of the theme. A theme
file may set them. A name that no installed plugin declares stays in the layer and appears in
`Theme::problems()` as unused, so a theme shared with plugin tokens in it still loads where the
plugin isn't installed. How a manifest encodes the declarations is settled with the panel role
in #200.

### The desktop host

ADR 0056's single `theme` setting splits in two: `theme`, which names a built-in theme or a
theme file, and `mode`, which is light, dark or system. The host builds the stack in this order:
the base, the theme and the themes it builds on, the user's changes in `theme.toml` next to the
preferences file, the workspace's `theme.toml` in the workspace folder, then a layer for each
window and pane that has overrides, kept in `workspace.json` with the pane. Safe mode leaves out
everything above the theme.

## Consequences

- Drawing still looks a token up in a table. The stack resolves when a layer or the mode
  changes, which means about 40 tokens today.
- Mixing in OKLab needs a cube root and the sRGB transfer curve, so `achart-draw` takes `libm`,
  which `achart-view` already uses. The workspace's rules ask before adding it to a crate.
- The base stays a `match` from token to value, so the compiler still checks that every token
  has a base value, which is now a `Value` rather than a `Color`.
- `Overrides` holds values rather than colours, lengths and durations, `Palette` gives way to the
  base and a `Mode`, and `Theme::with` adds a layer. All three break callers.
- 0039's rule that a plugin can't define tokens is replaced by the plugin tokens above.
- Every role the engine adds later, such as the candle parts and selected states in the app's
  design system, should be written in terms of existing tokens and knobs in the base, so the
  knobs reach it.
- There are no font tokens yet, so `knob.text-scale` changes sizes only.
