# 0060: A theme is a stack of layers, and tokens can derive from knobs

- Status: accepted, amended by [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md) (several overlays, `color.surface` and `size.text*` renamed, font tokens, and `about.` names in theme files), [ADR 0103](0103-raised-panels-in-light-mode.md) (`mix` below 0) and [ADR 0066](0066-windows-in-workspace-json.md) (the layers are graph settings layers, #458)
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

A `Theme` is a base, an ordered list of `Layer`s and a `Mode`, light or dark. The base is the
engine's built-in values together with the defaults of every loaded plugin's tokens. A layer has
a name the host gives it, such as "Stone", "Your changes" or "Chart 2", and the values it sets,
each for both modes or for one. For each token, the topmost layer that sets it wins, and within a
layer a value for the current mode beats one for both. The base gives every token a value at the
bottom. The engine doesn't know what a layer stands for; the host decides the order.

`Theme::source(token)` names the layer that set the token and returns its value as written, such
as `mix({knob.canvas}, {knob.ink}, 0.06)`. That is what an inspector shows, and resetting a
token in one layer means removing it from that layer.

### Derived values

A value is a literal, a reference, a function call, or several of these multiplied together:

```text
value = term ("*" term)*
term  = literal | "{" token "}" | "below({" token "})" | function "(" value ("," value)* ")"
token = an engine token such as color.up, or a plugin token as "plugin/<plugin>/<token>"
```

A literal is a number or a colour. A colour is hex, `#rrggbb` or `#rrggbbaa`, or OKLCH in the CSS
form, `oklch(0.62 0.15 160)` or `oklch(0.62 0.15 160 / 0.5)`: lightness from 0 to 1, chroma, hue in
degrees and an optional opacity. As in CSS, lightness, chroma and opacity may also be percentages,
where 100% chroma is 0.4, the hue may end in `deg`, and any part may be `none`, which counts as 0.
Both forms work everywhere a colour does, so nobody has to learn OKLCH to write a theme, and a
value keeps the form it was written in. OKLCH is there for those who want lightness and hue as
numbers, such as "the same green, darker". A colour outside the screen's sRGB range keeps its
lightness and hue and loses chroma until it fits, found by halving the step 20 times, so every host
gets the same colour.

OKLCH is the engine's colour space. `Color` converts to and from OKLCH, and that conversion is
the one the mixing, the app's hue checks and its colour picker all use, so they agree on what a
colour's lightness and hue are. Contrast stays WCAG's, which is defined on sRGB.

There are two functions. `mix(a, b, t)` blends colour `a` toward `b` by `t` in OKLab, which is
OKLCH with the hue written as a direction, so a mix between two greys never swings through
another hue, and equal steps look equal to the eye. It blends premultiplied colours, as CSS
`color-mix` does, so a see-through end doesn't pull the colour toward black. Below 0, `t`
moves `a` away from `b` ([ADR 0103](0103-raised-panels-in-light-mode.md)). `alpha(c, t)` multiplies
a colour's opacity by `t`. `*` multiplies numbers, or a length or duration by a number.

Each token has a type: colour, length, duration or number. A value's result has to match it,
except that a number counts as pixels for a length and milliseconds for a duration, so
`radius.small = "2 * {knob.roundness}"` is 2 pixels times the knob. The resolver clamps `t` to 0
to 1, lengths to at least 0, and durations to whole milliseconds from 0 to `u32::MAX`. It works
in floating point and rounds only the final value, halves up, so `alpha(c, 0.5)` gives an
opacity of 128 of 255.

`{token}` resolves against the whole stack. When the base writes
`color.up-fill = "alpha({color.up}, {knob.fill-opacity})"` and the user sets `color.up`, the fill
follows the user's colour. `below({token})` resolves as if the stack ended under the layer that
wrote it, references inside included. A theme for markets where red means up writes
`color.up = "below({color.down})"` and `color.down = "below({color.up})"`, and swaps the colours
of whatever lies under it. Since `below` only ever looks at a shorter stack, it can't close a
cycle. It may not appear in the base, which has nothing under it.

A value that can't resolve doesn't break the theme. The resolver works in rounds:

1. It resolves every token for the current mode.
2. A value that refers to a token that doesn't exist, has the wrong type or gives a value that
   isn't finite is dropped, and the token takes its next value down: the same layer's value for
   both modes if the dropped value was for one mode, then the layers below.
3. If some values lie on a cycle of references, it drops one of them: the one from the topmost
   layer, where a value for one mode counts above the same layer's value for both. A tie goes to
   the token whose name comes last in byte order. Then it starts the next round.

Each round that doesn't finish drops at least one value above the base, and the base's values are
checked to resolve in both modes, so resolution ends and every token has a value.

`Theme::warnings()` lists every value the resolver dropped, with the layer and the token, and
every engine text or mark colour below the WCAG AA contrast that 0039's palettes meet, with a
see-through colour laid over the colour behind it first. Plugin colours have no role to check
against, so they're left out. The engine never refuses a theme for its contrast; the host decides
whether to warn.

### Knobs

Knobs are tokens like any other: theme files set them, and any value can refer to them. The base
writes these tokens in terms of them:

| Knob | Type | Default | What follows it |
|---|---|---|---|
| `knob.canvas` | colour, per mode | the base's background | `color.background`, and one end of every grey |
| `knob.ink` | colour, per mode | the base's text | `color.text`, and the other end of every grey |
| `knob.contrast` | number | 1 | How far `color.surface`, `color.border`, `color.grid` and `color.text-muted` step from canvas toward ink |
| `knob.roundness` | number | 1 | `radius.*` |
| `knob.density` | number | 1 | `space.*` and `size.control` |
| `knob.weight` | number | 1 | `width.line`, `width.thin`, `width.drawing` and `width.icon` |
| `knob.text-scale` | number | 1 | `size.text*` and `size.icon` |
| `knob.motion` | number | 1 | `motion.*` |
| `knob.fill-opacity` | number | 0.25 | `color.up-fill`, `color.down-fill` and `color.area-fill`, and `color.neutral-fill` at twice the knob |

`width.focus` stays out of `knob.weight`, so a theme with hairlines doesn't thin the focus ring.
How warm or cool the greys are comes from the canvas and ink colours, so it needs no knob of its
own: a warm canvas gives warm greys. `color.up`, `color.down` and `color.accent` are tokens a
user changes directly, so they need no knobs either; an app can show them next to the knobs.

The base also writes the tokens that equal another as references, so they follow it:
`color.on-accent` and `color.handle-fill` are `{color.background}`, `color.crosshair` is
`{color.text-muted}`, and `color.drawing-selected` and `color.handle-outline` are
`{color.accent}`. The base picks its mix amounts to land as close to today's greys as OKLab steps
allow, and the contrast test checks the result.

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

A derived value is a string in quotes, as a colour already is. A file is an error only if a line
doesn't parse or a name repeats within a section, and the host leaves out a layer whose file is
an error and says why. A name that isn't `base`, `modes`, an engine token or a plugin token, such
as a typo or a token from a newer engine, is skipped and listed in `Theme::warnings()`. Today's
parser refuses such a file, but themes are shared, and one written for a newer app should still
load on an older one. Types and references are checked when the theme resolves, since a value may
refer to tokens of plugins that aren't loaded yet.

`base` names the theme this one builds on, which the host loads as the layer below. The host
stops at the first theme whose base it can't read or has already loaded in this chain, reports
it, and puts that theme straight on the engine's base. `modes = "dark"` marks a theme that only
has a dark mode, such as a low-light theme, and the host shows it in that mode whatever the user
picked. A theme without `modes` takes its base's.

The engine has one built-in base, `default`, with a light and a dark mode, and one built-in
layer, `color-blind`, which sets the data, drawing and accent colours with values for each mode.
The engine resolves these names, and the host resolves the names of theme files. `base = "light"`
and `base = "dark"` mean `default` with `modes` set to that mode, and `base = "color-blind"`
means `default` with the `color-blind` layer on top, in light mode only. Existing theme files that
name a base keep every colour they had, apart from the greys' shift above. One without `base`
builds on `default` and follows the mode the user picks, where 0039 put it on the dark palette.

### Plugin tokens

A plugin declares tokens in its manifest, each with a short name, a type and a default value.
Short names follow the rule for plugin ids, so they contain no `/`. Theme files and values name
a plugin's token as `"plugin/<plugin>/<token>"`, the form ADR 0056 uses for commands, such as
`"plugin/achart.rsi/overbought" = "#e8805c"`. The quotes are needed because plugin ids contain
dots, which TOML reads as tables.

A default may refer to the engine's tokens and the plugin's own, but not use `below`. The host
checks the defaults when it loads the manifest, and refuses the plugin if one refers to another
token, has the wrong type or is part of a cycle. Checked defaults sit in the base, so a cycle a
theme makes with them always drops the theme's value first.

A plugin draws with the engine's tokens and its own, not another plugin's. `Paint` and `Length`
gain a variant for a plugin token, which holds a number the host gives each token when it loads
the plugin and never gives to another token in the same session, so both types stay `Copy`. A
number the theme doesn't know draws nothing, as a transparent colour or a length of 0, and
appears in `Theme::warnings()`.

Over the ABI, a draw command names the plugin's token by its short name, and the host refuses a
name the plugin didn't declare, as 0048 refuses an unknown engine token. The manifest section and
the ABI version that carries it are settled when they're built.

A theme that sets a token no loaded plugin declares keeps it, and `Theme::warnings()` lists it as
unused, so a theme shared with plugin tokens in it still loads where the plugin isn't installed.

### The desktop host

ADR 0056's single `theme` setting becomes three: `theme`, which names `default` or a theme file;
`overlay`, which is none, `color-blind` or a theme file meant to lie on any theme, such as a red-up
one; and `mode`, which is light, dark or system. Saved preferences with `theme = "light"` or
`"dark"` read as the theme `default` in that mode, and `"color-blind"` as `default` with the
`color-blind` overlay in light mode.

The host builds the stack from the bottom up:

1. the base;
2. the themes the chosen theme builds on, then the theme itself;
3. the overlay;
4. the user's changes, in `theme.toml` next to the preferences file;
5. the workspace's `theme.toml`, in the workspace folder;
6. a layer for each window and pane with overrides, kept with the window and the chart in
   `workspace.json` version 5 (see below).

When the operating system asks for reduced motion, the host sets every duration token, the
engine's and plugins', to 0 after the stack resolves, so no layer can bring animation back. Safe
mode draws with the base, the built-in `color-blind` overlay if the user chose it, and the chosen
mode, and leaves out every file.

### Details settled while building it

A function's name and its number of values are checked when the theme resolves, as references
and types are. A value that calls a function this engine doesn't have, or calls `mix` with two
values, is dropped with a warning, so a theme that uses a function from a newer engine still
loads. A number is written as Rust and TOML write one, such as `2`, `-0.5` or `1e3`; `inf` and
`NaN` aren't numbers. A colour written in OKLCH is brought into sRGB as it's read, without
rounding, and the resolver works in floating point from there: a reference reads the value it
names before rounding, and each token is rounded once, when the stack has resolved.

A base value can fail on top of the layers only because of a layer's value it reads, such as
`2 * {knob.weight}` with the knob at `1e300`, a line too wide for the `f32` it's drawn in. The
token then takes the value the base gives with no layers, which the tests check, and a warning
names the layer and the token it set.
`Theme::warnings()` covers the current mode; values for the other mode are checked when the theme
switches to it. The contrast check lays a see-through colour behind over what it is drawn on, and
counts the background as opaque.

The base's greys are mixes from `knob.canvas` toward `knob.ink` by these amounts times
`knob.contrast`, each within 0.01 in OKLab of 0039's grey:

| Token | Light | Dark |
|---|---|---|
| `color.surface` | 0.04 | 0.07 |
| `color.grid` | 0.05 | 0.07 |
| `color.border` | 0.49 | 0.57 |
| `color.text-muted` | 0.65 | 0.71 |

(Amended by #875: `color.grid` was 0.06 and 0.14, near 0039's grey. It is fainter now so that the line
between two panes stands out from the grid lines of #826. Amended by #919: `color.border` is mixed
from `{surface}`, as [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md) says.)

The `color-blind` layer keeps 0039's colours in light mode. In dark mode its blue is `#3e99dc`, the
light mode's blue at OKLCH lightness 0.66 with the same hue and chroma, which reaches 4.5:1 under
`color.on-accent`; its neutral grey is `#8c8c8c` and its line `{knob.ink}`, as black lines vanish
on a dark background. The vermilion and the bluish green reach 3:1 in both modes as they are.

In theme files, `modes` is `"light"`, `"dark"` or `"light dark"`, CSS's spelling in
`color-scheme`. A value without quotes has to be a number. `base` and `modes` go before the first
section, and a section other than `[light]` and `[dark]`, or one given twice, is an error, as TOML
refuses a table defined twice. As in TOML, a `#` after a closing quote, a number or a section's
`]` starts a comment. A file is at most 64 KiB, and it keeps each name it skips once, the first
100 at most, so a long or repetitive file can't flood `Theme::warnings()`. A quoted plugin token such as
`"plugin/achart.rsi/overbought"` keeps its value in each section, including in shared themes,
overlays and saved chart and window layers. The first 100 distinct plugin names per layer in
byte order warn as unused, once each, even if a name occurs in both modes. The warning limit
doesn't discard overrides.

Until manifests declare tokens (#256), all plugin overrides are unused. The reader checks value
syntax but leaves them out of resolution. Checking manifest defaults, resolving declared tokens
(including reduced motion), sending values to panels and drawing with a plugin's own tokens
over the ABI remain part of #256.

The names ADR 0061 changes, such as `color.surface`, keep today's spelling until its tokens arrive in
#266.

In the desktop host, theme files are `<name>.toml` in a `themes` folder beside the preferences file,
as ADR 0062 keeps presets beside it, and a theme or overlay name follows the rule for plugin ids, so
it can't reach outside the folder. The `theme` setting is text, since it names a file the user adds.
ADR 0061's list of overlays is text too, the names separated by spaces as `modes` separates its
modes, since the settings schema has no list. A chain reads at most 16 bases below the chosen theme,
and the host takes at most 16 overlays and reports the rest, so a file can't make the host read
without end. An overlay, the user's changes and the workspace's are layers alone: their `base` and
`modes` are ignored. A missing `theme.toml` is no problem, as the user has made no changes, and a
workspace kept beside the preferences shares the user's, which is read once. Any other file the
host leaves out, it reports with the reason, such as a missing file, one over 64 KiB or one that
isn't UTF-8. Reduced motion is a layer above all the others, the window's and the chart's
included, that sets every duration to 0, which gives the same theme as setting them after
resolving and shows in `Theme::source` why the durations are 0. The run loop passes winit's mode
to the app, when a window opens and on each switch; reading the system's reduced motion needs
code for each platform, which #373 adds.

A window's layer and a chart's layer (#257's "pane" is one chart of the layout) save in
`workspace.json` version 5: the window's as a `theme` member of the window, a chart's as a `theme`
member of the chart in the window's layout, each with `values`, `light` and `dark` tables of
strings. Both members are optional, so the format version stays 5: an engine from before them reads
past them and only drops the layers. Version 6 (#296) keeps them there too. The host checks the
strings when it builds the theme, as it does a theme file's. A name that isn't a token and a token
whose value doesn't read are skipped with a warning each, and kept as they were for the next save,
so a layer from a newer engine or with a plugin's token (#256) loses nothing. The window's layer
lies on the stack and its charts' on the window's. A window draws with its own theme through
`MultiWindowApp::window_theme`. `ChartView` fills its area with the background token before it
draws, and a chart with a layer of its own resolves its drawing's tokens against its theme
(`Theme::resolve_tokens`) before the window draws it, so its background shows; the other charts keep
their tokens and aren't resolved again.

Theme layers cascade with windows and charts, which #325 made graph state with host edits, so by ADR
0065's rule they belong in the history. Since #458 (ADR 0066, "Theme layers"), a window's and a
chart's theme layers are the graph's settings layers, keyed by the graph's window and chart ids,
and setting one is a host edit that undoes: undoing the close of a window brings its theme back.
`workspace.json` keeps them with the graph's other layers, and a `theme` member of an older file
turns into one as it's read.

## Consequences

- Drawing still looks a token up in a table. The table is rebuilt when a layer or the mode
  changes, which resolves about 45 tokens today.
- OKLCH and OKLab need a cube root, the sRGB transfer curve and trigonometry for the hue, so
  `achart-draw` takes `libm`, which `achart-view` already uses and which is deterministic, as
  the engine's rules require. The user approved the dependency on 2026-12-12.
- The engine's part of the base stays a `match` from token to value, so the compiler still checks
  that every token has a base value, though each one is now a `Value`.
- `Overrides` gives way to `Layer`, `Palette` to the base and a `Mode`, and `Theme::with` adds a
  layer on top. `Paint` and `Length` gain a variant. All of these break callers.
- 0039's rule that a plugin can't define tokens is replaced by the plugin tokens above, and
  0048's tool messages carry them.
- Every role the engine adds later, such as the candle parts and selected states in the app's
  design system, should be written in terms of existing tokens and knobs in the base, so the
  knobs reach it.
- There are no font tokens yet, so `knob.text-scale` changes sizes only.
