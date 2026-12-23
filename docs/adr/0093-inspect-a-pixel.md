# 0093: Inspect finds what drew a pixel in a second draw that records parts

- Status: accepted
- Date: 2026-12-19
- Issue: #618
- Amended by: #650 (panels, the shell, drawings, the lines between a window's charts and
  keyboard Inspect)
- Amends: [ADR 0060](0060-theme-layers-and-knobs.md) (an inspector reads a token's layer from
  the theme a chart drew with), [ADR 0062](0062-layered-settings-presets-and-sharing.md) (an
  inspector finds a setting by its value)

## Context

The app's Inspect (achart-app `docs/SETTINGS.md` §7, VISION §4) points at a pixel and names what
drew it: the series, the setting that chose its colour or dashes, the theme token behind it and
the layer that set each. #337 lists it among what ADR 0062 doesn't give.

Draw commands carry tokens (ADR 0039, ADR 0061), and the theme records which layer set each token
(`Theme::source`, ADR 0060). The settings stack records which layer set each field
(`Resolved::source` and `setters`, ADR 0062). What's missing is the link from a command to the
series or chart part that emitted it, and from a command's paint to the setting that named it.
`achart-view`'s hit-testing (ADR 0033) doesn't give it: it finds rows and drawings from shapes
the series emit beside their commands, not the commands themselves, and the background, the
axes, the dividers and the legend emit no shapes.

The chart draws on every pointer move and every frame of a pan, within ADR 0070's 4 ms for 1,000
rows in view. Inspect runs on a right-click, a few times a session. Whatever it records must
cost nothing when nobody inspects, and a plugin series must be attributed without trusting it:
it may draw any token, and it mustn't be able to claim another series' pixels.

## Options

1. **An id on every command.** `Command` gains a field naming its emitter, which the host fills
   in. Every list carries it, every frontend and the ABI's command codec change, and a candle list
   of 150 KB (ADR 0065) grows with it on every frame although nobody inspects it.
2. **A side table on every draw.** The chart keeps, beside each list it draws, which range of
   commands each part emitted. The commands stay as they are, but each frame allocates and fills
   the table for nothing.
3. **A side table filled only by an inspect draw.** The chart draws the frame again when asked to
   inspect, this time recording which range of top-level commands each part emitted. A normal
   draw passes no table, so it records nothing and allocates nothing. The series aren't run
   again: the inspect draw has the same frame, rows and settings, so the chart reuses each
   series' last list (ADR 0065).
4. **Series tag their own commands with the setting.** The ABI would let a series say "this
   command's colour is setting `up_body`". Exact, but every series and the SDK change, and a
   plugin could name a setting that didn't choose the colour.

## Decision

Option 3, with settings found by value instead of option 4's tags.

**Recording.** `ChartView::inspect` draws the chart as `draw_in_measured` would, in the same
area and theme, with a table of marks: each mark is the index of the first top-level command a
part emitted, and the part. The parts are the background, a series (its clipped list), the value
labels of a pane, the dividers between panes, the time labels and the legend line of a series.
(Amended by #826 and #827: the grid behind the series, the last-price line and each series' value
tag are parts too.)
The marks are pushed only when a table is passed, so `draw` and its variants keep their cost.
The inspect draw leaves out the crosshair: it follows the pointer, so it lies under every point a
user right-clicks and would hide what they point at. The inspect draw also moves the view's
caches on by a frame, as any draw would. While an axis gutter is shrinking, the inspected frame
can then be a gutter step narrower than the one on screen.

**Attributing a plugin's commands.** The host already wraps each series' list in a clip to its
pane (ADR 0065), and the chart emits that clip, so its mark names the series whatever the list
holds. A series can only draw inside its own clip and its own mark, so it can't be taken for
another series. Commands of a drawing tool (ADR 0038) and of panels (ADR 0063) are left to later
work; the chart's own parts and its series are what Inspect needs first. (Amended by #650: see
the amendment below.)

**Finding the command under a point.** `achart_draw::inspect::topmost` walks a list from its last
command to its first, so the first command that covers the point is the topmost one drawn, and
goes into each clip with its offset and only where its rectangle holds the point. Each kind
covers what it paints: a filled rectangle or triangle its inside, a segment or polyline the
points within half its width (resolved from the theme), a rectangle's outline the band of its
width inside the edge, and text the box of its advance, ascent and descent from `text::Measure`.
A stroke also takes a tolerance in pixels, since a one-pixel line is hard to point at, and its
dashes' gaps count as the line, since a user pointing at a dashed line means it. The walk is
linear in the list, which holds a bounded number of marks per pixel column (DESIGN §5).

**The token and its layer.** The command's tokens, colour first and then its width, dashes,
size, font and weight, each resolve to their layer with `Theme::source` on the theme the chart
drew with: the chart's own layer over the window's over the app's (ADR 0060). A colour the series
gave as a literal has no token, and Inspect names the setting alone.

**The setting and its layer.** A series reads a colour or dash setting as a string,
`"{color.candle-up-body}"` or `"#26a69a"`, and turns it into the command's `Paint` or `Dash` with
`Paint::from_setting` and `Dash::from_setting`. Inspect resolves the series' settings stack and
names every field whose value reads as the command's paint or dash, in the settings' name order,
with the layer that set it (`Resolved::source`) and every layer that holds one
(`Resolved::setters`), as stack targets a form can open on. This needs nothing from the series,
so a plugin series is attributed as a native one would be. (Amended by #652: the desktop host
first kept settings stacks only for plugin kinds, so a native series' pixels named no setting.
Native kinds now get a stack from the schema `Series::settings` declares, so they are attributed
the same way.) Matching by value
finds nothing when a series computes a colour, such as a setting's colour at half its alpha, and
names every field that holds the same value, such as an up body and border both set to `#26a69a`.
The card then shows each candidate. A solid line names no line-style setting, since most strokes
are solid whatever a style setting holds, and every `"solid"` field would match. Option 4 can
follow for series that compute colours, as an addition the SDK writes.

**The host's answer.** The desktop's `Windows::inspect` finds the chart under a window point,
runs its inspect draw, and returns the chart, the part, the series if a series or its legend drew
the pixel, the command's tokens with their theme layers, and the matching settings with their
layers. A point on no command of a chart, such as the line between two charts, returns nothing.

## Consequences

- Drawing costs what it did. A test checks that a normal draw records no marks, and that an
  inspect draw leaves the next normal draw's list as it was.
- An inspect costs one chart draw with the series' lists reused, and a linear walk of its list,
  about the cost of a crosshair move, within ADR 0070's 4 ms.
- Every part the chart adds to its list needs a mark, or Inspect gives the part before it. The
  chart's tests inspect each part.
- Inspect costs nothing while off, which CI's instruction counts of the frame benchmarks
  (ADR 0070) show on this change. The inspect draw itself has a benchmark and a 4 ms budget
  (ADR 0070's amendment, #651).
- Panels, the shell, drawing tools, the lines between a window's charts and keyboard Inspect
  (Shift+F10 on a focused object) are follow-up issues. (Amended by #650.)

## Amendment: panels, the shell and the lines between charts (#650)

A point over a panel gave the chart behind it, and a point on the line between two charts gave
nothing. `Windows::inspect` now names the object of the window that drew the point: a chart's
part, as before, the lines between the charts, a panel by its node and plugin, or a drawing of
the shell by the shell's plugin.

The window isn't drawn again for this, and drawing records nothing. A window composes its list
from lists it already keeps: each panel's last View (ADR 0063) and the shell's last items
(ADR 0064). It resolves their tokens to colours before the renderer gets them, so the drawn list
has no tokens left to name. Inspect reads the same kept lists before they are resolved. It asks
no panel or shell for a View, since a View is a plugin call that may change what the plugin
shows next.

Inspect walks those lists in the order `draw_window` composes them, from the top: the focused
panel's popover, then the shell's items in their order or the panels over the charts, then the
lines between the charts, then the charts. The first list with a command under the point names
its object. `topmost` probes each list with the theme it is drawn with: the app's for the shell,
whose lengths it laid its drawings out with, and the window's layer over the app's for the
charts and the panels. The charts stand in this walk as a fill over each chart's area, which the
chart's own background covers, and a point there goes on to the chart's inspect draw as before.
The plain window's bar and its open dropdown, which the host draws over the content, name
nothing.

A panel's list is drawn on a step of the ladder of surfaces (ADR 0061), so its `Paint::Surface`
names the surface that many steps above the panel's: `achart_draw::inspect::tokens_on` takes the
step, and `tokens` stays the step-0 case the charts use.

A panel's settings are attributed as a series' are: by value, with the node's settings stack
(`Subject::Node`). A panel's schema has no style groups, since its looks come from its plugin
tokens, so this finds a setting only where a panel paints with a colour field of its inputs,
such as a swatch. The shell has no settings stack, and the lines between charts no settings, so
both name their tokens alone. The host's own controls drawn over the shell's title bar, the
Shells button and the marks of hidden panels, aren't plugin content and name nothing.

**Drawings.** The editor of ADR 0038 draws a pane's drawings into a layer that a host draws over
the chart's series, so `Editor::inspect` finds them as the chart finds its parts: it draws the
pane's drawings again, noting the index of each drawing's first command, and names the drawing
whose commands hold the command on top, or the new drawing being placed. `Editor::draw` passes no
table and records nothing. A host that draws the layer asks it before the chart, since the
drawings lie over the series. The desktop doesn't draw drawings yet, so `Windows::inspect` has
nothing to ask until it does.

A drawing has no settings stack: its looks are its tool's, from the drawing tokens of ADR 0039,
and a colour of its own lives in its state, which only the tool reads (ADR 0038's amendment for
#212). The editor can't read the state, so it names the colour by what the command draws with: a
command in a literal colour drew with the one the user picked, which tools use only for that, and
a command with a token drew in the theme's. A tool that draws a literal colour of its own would
be named as if the user picked it; option 4's tags would tell the two apart, if a tool needs it.

**Keyboard Inspect.** Shift+F10 or Menu inspects what has the window's keyboard (achart-app
`docs/SETTINGS.md` §7). Both are host-reserved (ADR 0064) through `ReservedChords::inspect`, so a
panel or the shell with the keyboard can't take it: a panel takes every key it is sent, used or
not, and the app's keymap would never see it. The window reports it as a `ShellEffect::Reserved`
and the app calls `Windows::inspect_focused`, which picks a point on the object with the
keyboard and inspects it as a right-click would: the middle of a focused text field of a panel or
the shell, else one pixel inside a focused panel's top left corner. A chart has no keyboard
cursor to aim with, so the chart with the keyboard is inspected one pixel inside its own top left
corner, where its background lies, and the card names the chart, its background token and its
layer. That point goes to the chart's inspect draw alone, since the line between two charts
lies on their shared edge, within a pixel of it. The shell with the keyboard and no text
field gives nothing: its drawings have no focus a host can see.

**Menu (#664).** The default Inspect chord also reserves the unmodified Menu key at the same
priority. Changing or clearing `ReservedChords::inspect` also frees Menu. The app can then
bind Menu with the chord text `menu`.

Menu has tag 30 in command chords and input events. ABI 11 plugins built before #664 reject an
event with that tag. Their manifests give the host no way to tell them apart from newer builds,
so it sends `Key::Other` for Menu in both key fields of panel and shell input under ABI 11.
The host also omits Menu chords and their labels from the installed commands it sends to
shells. Plugins targeting older ABI 11 hosts should avoid suggesting Menu shortcuts because
those hosts reject a commands section containing tag 30.
