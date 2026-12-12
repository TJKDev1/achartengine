# 0048: Tool plugins speak three new messages, and keep ABI version 9

- Status: accepted, amended by [ADR 0060](0060-theme-layers-and-knobs.md) (a plugin's own tokens, carried by name) and [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md) (raised and surface paints, fonts, weights and dashes), and by [ADR 0065](0065-series-plugins.md) (the frame moves to `achart-view` and gains the session-time scale)
- Date: 2026-12-10
- Issue: #198

## Context

[ADR 0038](0038-drawings-and-tools.md) made a tool three stateless calls, `create`, `drag` and
`draw`, each a function of a drawing's state and a `Frame`, and left their ABI messages for
later. A plugin could export only the `compute` and `sink` roles, so every tool had to be native.

Four things weren't settled. Draw commands and hit shapes had no encoding, and
[ADR 0039](0039-theme-tokens.md) left open what a host does with a theme token it doesn't know.
The manifest's role list had no `tool`, and the manifest's layout is part of the ABI. And
`achart-abi` depended on `achart-core` alone, while the values a tool takes and returns live in
`achart-draw`, `achart-view` and `achart-tools`.

[ADR 0043](0043-plugins-derive-output-schemas.md) settled that an addition an older plugin
never gets, or may refuse harmlessly, doesn't raise `ABI_VERSION`, since raising it stops every
plugin built before it from loading.

## Options

How the version changes:

1. **New request and response tags and a new role tag, with `ABI_VERSION` at 9.** A compute or
   sink plugin is never sent a tool message, so nothing it answers changes. A host from before
   this change can't read a manifest with role 2 and refuses the plugin, which it couldn't run
   anyway.
2. **`ABI_VERSION` 10.** Every plugin must be built again for messages none of them receive.

Where the encodings live:

1. **In `achart-abi`, which then depends on `achart-draw`, `achart-view` and `achart-tools`.**
   The messages carry the tools crate's own `Frame`, `Drag`, `Created` and `Drawn`, so the host
   and the SDK convert nothing, and a change to those types shows up in the encoder.
2. **Wire types of their own in `achart-abi`**, converted on each side. The layering stays as
   it was, at the cost of a second copy of every type and two conversions that must agree.

A theme token the decoder doesn't know, from a plugin built against a newer engine:

1. **Refuse the answer.** The drawing isn't drawn, and the editor reports it as failed.
2. **Draw it with a stand-in token.** No stand-in fits every use: a text size drawn as a line
   width is unreadable, and a drawing in the wrong colour may pass for another.

## Decision

Option 1 in each case.

**Messages.** The tool role adds three requests and three responses, numbered after the
compute ones:

| Message | Encoding |
|---------|----------|
| Create request | `[3, at: point, frame]` |
| Drag request | `[4, state: bin, drag, frame]` |
| Draw request | `[5, state: bin, frame, look]` |
| Created response | `[4, state: bin, dragging: part]` |
| Dragged response | `[5, state: bin]` |
| Drawn response | `[6, commands: [command, ...], parts: [[part, shape], ...]]` |

A frame is its two scales as their constructors take them: the time scale as
`[start, end, pixels]`, and the y scale as `[0 or 1, domain, pixels]` for linear or log, each
span an array of two `f64`s. The decoder builds the scales with their constructors, so a
frame that breaks a scale's invariants, such as a log domain that isn't positive, doesn't
decode. Points, rectangles and radii are `f32`, as draw commands hold them, so a draw list
crosses without rounding. A part is `[0]` for the body or `[1, handle]`, and a look `0` or `1`.

Each command is an array of a tag and its fields, in the order `achart_draw::Command` lists
them: fill rects `0`, fill triangles `1`, segments `2`, polyline `3` and text `4`. A hit shape
is a disc `0`, a segment `1` or a rect `2`. A paint is `[0, 0xRRGGBBAA]` for a colour or
`[1, name]` for a token, and a length `[0, pixels]` or `[1, name]`, with the names theme files
use, such as `color.drawing` and `width.drawing`. `achart-abi`'s crate docs hold the full table.

A tool's errors cross as an Error response with the `ToolError`'s message, and the host returns
`ToolError::Plugin` with it. The editor only reports a tool's errors, so a structured error
would carry nothing it reads.

**The role.** `Role::Tool` is tag 2 in the manifest. `PluginNode::new` refuses it, and a
compute plugin's SDK answers the tool messages with an error, as a tool plugin's answers Init,
Update and `OutputsFor`.

**Versioning.** `ABI_VERSION` stays 9. A new role's messages leave it alone when a plugin of
another role never gets them, which extends the rule of ADR 0043. A tool plugin gets no Init,
so its ABI version is checked from its manifest alone, when the host reads it.

**Unknown tokens.** The decoder refuses a token name it doesn't know, so the drawing fails to
draw on that host, as a plugin built for a newer ABI does. A new token stays an engine change
(ADR 0039), and a plugin that wants to draw on older hosts uses a `Color` or pixels.

**The SDK.** `tool_plugin!(TOOL, id = "...")` exports a tool. It takes no settings, services
or permissions: each call depends only on the state and the frame, and a host call's result
could only arrive in an Update, which a tool never gets. A tool keeps nothing between calls, so
the `call` export answers each request with `answer_tool` and no plugin is kept. The SDK
re-exports `achart-draw`, `achart-tools` and `achart-view` as `draw`, `tools` and `view`.

**The host.** `PluginTool` runs a plugin as a `Tool` the editor calls as it calls a native one.
Its kind is the plugin's id, which the app passes, so two plugins' drawings never share a kind.
Each call sets the same fuel, as a `PluginNode`'s requests do, so a tool that loops stops at the
same point every time. A plugin's error leaves the tool working, and so does an answer that
doesn't decode, such as one with an unknown token, since the plugin finished its call. A
failed call (a trap or running out of fuel) may leave the plugin's memory half changed, so the
tool fails every later call with it, and the app loads the plugin again.

**Layering.** `achart-abi` may depend on `achart-draw`, `achart-view` and `achart-tools`,
`achart-host` on `achart-draw` and `achart-tools`, and `achart-sdk` on all three. The view and
tools crates are `no_std` and build for every target the ABI does. The new plugin
`achart-plugin-trendline` depends on `achart-tools` and `achart-sdk`, as the SMA plugin depends
on `achart-indicators`.

## Consequences

- The trendline is also a plugin, `plugins/trendline`, which exports `achart_tools::Trendline`.
  Its test runs it on wasmtime beside the native tool and checks that create and drag give the
  same states, and draw the same commands and shapes to the bit, on linear and log frames.
- `achart-abi`, `achart-host` and the SDK now build the view and the tools crate. Each is a few
  thousand lines with `libm` and `rmp`, which the engine already builds.
- A third-party tool that needs settings, such as a default colour, has none until the role gets
  them. A colour per drawing goes in the drawing's state, as the trendline's does.
- A tool plugin's drawings are drawn only while its plugin is installed, as ADR 0038 says of any
  tool the app doesn't have.
- New draw commands or shapes are new tags. A host that doesn't know one refuses the Drawn
  answer, so a plugin that uses one needs a host that knows it.
