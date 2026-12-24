# 0063: A panel is a graph node that also draws and takes input, and `achart-ui` gives panels their widgets

- Status: accepted, amended by [ADR 0102](0102-quotes-from-a-source.md) (App data, a message with
  bytes the app sets for a panel, sent before a View or an Input when they changed) and [ADR 0105](0105-orders-placed-by-hand.md)
  (a panel asks the host for an order)
- Date: 2026-12-12
- Issue: #268
- Depends on: #267 ([ADR 0062](0062-layered-settings-presets-and-sharing.md), PR #312)
- Amends: [ADR 0014](0014-host-calls.md) (a value answer and the text-measure call), [ADR 0059](0059-plugin-installs-and-grants.md) (the trust screens measure their text)

## Context

DESIGN §6.1 lists a `panel` role, "a UI surface (canvas, optionally `achart-ui`)", and D5 makes a
canvas of draw commands the base layer with a widget library drawn on top. T7 (#18) proves both
layers with a watchlist built from widgets and a panel that draws its canvas directly. The ABI's
`Role` has `Compute`, `Sink` and `Tool` (`crates/achart-abi/src/manifest.rs`), and nothing in the
engine says what a panel receives, how it draws or how input reaches it. The app's watchlist,
order ticket and settings pages wait on this (achart-app milestone A1).

What a panel does decides most of the design. A watchlist shows prices from sources and publishes
the symbol the user clicks on `symbol.1` ([ADR 0052](0052-commands-and-shared-topics.md)). An
order ticket sends orders, which pass from strategy to broker as datasets on a wire with the
`orders` tag and the live broker's gate ([ADR 0027](0027-orders-as-datasets.md),
[ADR 0031](0031-order-ports-and-arming.md)). A replay panel moves the clock. So a panel reads data,
may write data the graph journals, and answers the user between steps.

Several earlier records constrain it:

- [ADR 0009](0009-text-input.md): the plugin keeps and draws its text, the host runs the input
  method and sends focus, preedit, commit and edit-key events, and the plugin measures its text
  through a host call. That call doesn't exist yet.
- [ADR 0033](0033-input-events-and-hit-testing.md): input events are `achart_draw::input`, in the
  pixels of draw commands.
- [ADR 0039](0039-theme-tokens.md), [ADR 0060](0060-theme-layers-and-knobs.md) and
  [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md): draw commands name theme tokens and the
  host resolves them, a plugin may declare tokens of its own, and a draw list sits on a step of the
  ladder of surfaces. Colours never reach the plugin, but a panel that lays out controls needs
  gaps, radii, text sizes and durations before it emits commands (#200).
- DESIGN §7: a node that something outside the graph reaches is journaled, so a replay feeds back
  what it returned.
- #132: the widget library emits a semantic tree beside the draw list for screen readers.

The settings a panel takes come from the layered settings of
[ADR 0062](0062-layered-settings-presets-and-sharing.md) (#267), which this record depends on. It
needs two things from 0062: a node's resolved settings in the map of
[ADR 0008](0008-settings-replace-the-node.md), which Init already carries, and a description of the
form to draw for them.

`ABI_VERSION` is 10. The ADRs of 2026-12-12 change the plugin interface in several places (plugin
tokens, the settings layout, the series, panel and shell roles, a clip command), and they all ship
in ABI version 11, tracked in #314, so plugins rebuild once.

## Options

What a panel is at run time:

1. **A graph node that also answers panel messages.** It speaks the compute messages, so it can
   have input ports that a watchlist's prices arrive on and output ports such as a ticket's
   orders, with tags, grants, licences and the order gate as any node has them. Between steps the
   host sends the same plugin instance draw and input messages. Opening a panel adds a node, and
   closing it removes one.
2. **A plugin instance beside the graph,** as a tool is. It would need `read-graph` for every
   price it shows, a second path for host-call results, and a way to send orders that bypasses
   the wire the order gate sits on.
3. **A node that only draws, with input applied in the next step.** Input would wait for the
   step: 250 ms in the app today, too slow for a text field or a hover.

How a panel draws:

1. **It returns a draw list when the host asks**, for a size and a surface step, and the host
   draws it inside a clip to the panel's area. The host asks again after a step that updated the
   panel, an input it said changed it, a resize or a theme change, and otherwise draws the list it
   has.
2. **It draws into a buffer the host composites.** A texture per panel costs memory and gives up
   theme tokens, since the colours would be baked in.

Where the input goes:

1. **The host routes each event to one target**: the pointer to the panel under it, or the one
   that captured it with a press, and keys to the panel with keyboard focus. The panel does its
   own hit-testing, as `achart-ui` does for its widgets, and says whether it handled the event.
2. **Every event goes to every panel.** Each panel would see what the user types in another.

How a panel gets the theme's lengths and durations (#200):

1. **A theme message** with the resolved value of every length and duration token, by the names
   theme files use, sent before the first draw and again when a value changes. The plugin's own
   tokens of those types are among them, by short name.
2. **A host call per token.** A call for each gap of each layout, and the plugin would ask for
   values while drawing that the host knows before it asks.
3. **In Init.** A theme change would replace the node and run its data again, which #200 rules
   out.

Where the widget library lives and what it depends on:

1. **A new crate, `achart-ui`, on `achart-draw` alone,** `no_std` and `alloc`. It builds widgets
   into draw commands, and turns input events into the panel's messages. A native host can draw
   its own screens with it as well. The types that cross the ABI (a text measurer, a table of
   theme lengths, a semantic-tree node) live in `achart-draw`, so `achart-abi` needs no
   `achart-ui`.
2. **A module of `achart-sdk`.** Native hosts couldn't use it without linking the plugin SDK, and
   a panel that draws its canvas directly would build it anyway.
3. **`achart-ui` on `achart-view` too,** to hit-test controls with `hit_test` and its `Control`
   target. Widgets hit-test rectangles in a tree they laid out themselves, which needs no search
   over shapes, and the view would pull `achart-core` into every panel.

How widgets keep their state:

1. **Declarative: the panel builds the tree from its state each time,** and `achart-ui` keeps what
   only the widgets care about (focus, hover, scroll, the caret) by each widget's key. Input comes
   back as the panel's own messages, which it applies to its state. DESIGN §4.3 already says
   "declarative widget tree".
2. **Retained widgets the panel edits.** The panel and the widgets would each hold a copy of
   what a row shows, and keeping them equal is the panel author's job.

## Decision

Option 1 in each case.

### The role

`Role::Panel` is tag 4 in the manifest. A panel is a graph node: its description names the plugin
and the panel role, and its settings are the node's settings, resolved from
[ADR 0062](0062-layered-settings-presets-and-sharing.md)'s layers and checked against its schema
before Init as any node's are. It answers Init, Update and OutputsFor as a compute plugin does, with
whatever ports it declares, none included, as a service without ports already does
([ADR 0046](0046-service-contracts.md)).

A panel is always journaled, because the user reaches it between steps. Journaling is what keeps a
replay exact: a replay feeds back the changes the panel returned in each step and never sends it
panel messages, so nothing the user did in the panel has to happen again.

Opening a panel adds its node and closing it removes the node. These are host edits like any other,
so the journal records them and an undo reopens a panel the user closed, with its settings and
wires. Which window a panel is in is its node's owner, the record
[ADR 0062](0062-layered-settings-presets-and-sharing.md) keeps for each node (#326), and nothing
else records it. The owner is set with the add and journaled with it, so an undo of a close puts the
node back with the owner it had, in the window it was closed from, and removing a window removes the
panels it owns in the same group. Whether a panel is shown or hidden, such as one the shell shows
only when asked ([ADR 0064](0064-shell-role.md)), is view state outside the graph; hiding keeps its
node and state.

A settings edit replaces the node (ADR 0008), so the panel starts again from Init and loses what it
held in memory, such as a scroll position or a half-typed field. That is acceptable because a
settings edit is something the user does in the settings form, away from the panel, and two rules
keep it cheap: a panel's look comes from theme tokens, its own declared under ADR 0060 for anything
the engine doesn't name, and never from settings, so restyling a panel replaces nothing (the decoder
refuses a panel's settings schema that has style groups,
[ADR 0062](0062-layered-settings-presets-and-sharing.md)); and whatever UI state should outlast a
replace, a restart or a reopen, such as a watchlist's symbols, its column widths or its sort, goes
in the plugin's store, which saves with the workspace
([ADR 0055](0055-desktop-workspaces-and-node-links.md)).

### The messages

Between steps the host sends a panel three requests, which only panels and shells get. They ship
in ABI version 11 with the others (#314).

| Request | Tag | Fields | Response | Tag |
|---------|-----|--------|----------|-----|
| Theme | 9 | the resolved length tokens, each a name and pixels, and the duration tokens, each a name and milliseconds | done | 10 |
| View | 10 | the panel's size in pixels, its surface step, and whether it has keyboard focus | the draw list, a title, the text area or nil, and a popover or nil | 11 |
| Input | 11 | `[11, window or nil, event]`, the window nil for a panel | `[12, handled, redraw, wake, cursor]` | 12 |

**Theme** carries every engine length and duration token and the plugin's own tokens of those
types, after the stack for the panel resolves, so a panel's overrides reach it. The host sends it
before the first View and again whenever one of those values changes, then asks for a View: the
panel lays out again from the data it has. The SDK keeps the values in an
`achart_draw::theme::Lengths` table for the panel and `achart-ui`. A name the SDK doesn't know,
from a newer engine, is skipped, and a token it expects and doesn't get, from an older host, takes
the base value the SDK was built with, so neither side refuses the other.

**View** answers with draw commands in the panel's own pixels, (0, 0) at its top left, on the
surface step it was given ([ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md)), plus a short
title the shell shows on the panel's tab or header, and the text area: the focused text field's
rectangle and its caret's, or nil when no field has focus. The host fills the panel's surface and
draws the list inside a clip and translate command around the panel's area (#290). A panel may send
clips of its own, which nest inside the host's, so nothing it draws lands outside its area. The
host places the input method's candidate window by the text area (ADR 0009).

A panel may also answer with one **popover**, such as an open menu or a dropdown: a rectangle in
the panel's pixels and a draw list for it, drawn on surface step 2 above every panel and the
shell's items, below the host's layer, and clipped to the window rather than to the panel. The host
draws it only while the panel holds keyboard focus. While it is open, pointer events inside its
rectangle go to the panel. A press outside it goes to whatever is under it and moves focus there,
which closes the popover, and the panel learns of it from the focus-lost event.

The host asks for a View only when it has to draw and the panel's last list may be stale: after a
step that updated the node, an Input answered with redraw, a resize, a focus change or a Theme.
Otherwise it draws the list it has. A View gets the same fuel as any message and a deadline of
16 ms of wall time (2 s since the amendment for #843); a View that runs past either fails the
panel as a trap does. A View may make
only the log and measure host calls, and ask whether it can order (ADR 0105), since the host
asks for one whenever it needs a frame.

**Input** carries one event, in the panel's pixels:

- a pointer, wheel, key or touch event (ADR 0033);
- a text event of ADR 0009: focus gained or lost, the preedit with its cursor range, or committed
  text;
- an accessibility action on a node of the semantic tree, such as activating a button, once #132
  defines them.

The answer says whether the panel handled the event, whether it needs a View, whether to wake its
node, and which cursor to show: the arrow, a hand, a text beam, or a resize arrow left-right or
up-down. During an Input a panel may make any host call its grants allow, as during an Update,
such as publishing the symbol the user clicked; results arrive in its next Update as they always
do. A wake is `Graph::wake`, a host edit the journal records, so an order ticket whose Buy button
was pressed returns the order in the next step's Update, where the gate sees it.

**Text measuring** is host call 16: a string, a size, a font token and a weight, answered at once
with the advance, the ascent and descent, and the x of each grapheme boundary, for carets and
hit-testing in text. It is answered with a new form, value, `[3, value: bin]`, beside ADR 0014's
done, pending and error. The host answers it during a View or an Input, and during the shell's
messages. It refuses it with a denied error during an Update or an OutputsFor, so a compute node's
outputs can't come to depend on the fonts of the machine; for a panel, which is journaled, this is
hygiene rather than what keeps the replay exact.

### Failures

A panel's errors and failures work as a `PluginNode`'s: each message gets the same fuel, a trap or
running out of fuel fails the node, and the host then draws a notice in the panel's area with the
plugin's id, why it stopped, and two buttons, restart, which is `Graph::restart` of its node, and
close. The plugin's own error answer fails only that message. For a View it means the host draws the
panel's last list with an error mark in its corner, and asks again at the next redraw.

### Focus and routing

Each window has one keyboard target: a chart, a panel or the shell. A press focuses what it lands
on, as charts already are (ADR 0058), and the shell can move focus (ADR 0064). A press in a panel
captures the pointer, so the panel gets the moves and the release outside its area, and a panel
the pointer leaves gets `PointerAction::Left`. A key goes first to the chords the host reserves,
such as the panic key (achart-app VISION §3), then to the focused panel, and a key the panel
doesn't handle goes to the `Keymap` ([ADR 0056](0056-keymap-and-preferences.md)). So a text field
takes the letters a command is bound to, and Ctrl+S still saves from a list. Tab moves focus within
the panel; moving it between panels is the shell's.

### `achart-ui`

`achart-ui` is a `no_std` crate on `achart-draw` alone. A panel builds a tree of widgets from its
state, `achart-ui` lays it out with the `Lengths` table and the measurer, and returns the draw
list, the text area, the popover and the semantic tree. For an input event it returns the panel's
messages that the widgets produced. It keeps focus, hover, scroll and carets itself, by the key the
panel gives each widget, so a list row keeps its hover when rows above it change.

The first widgets are those #18 and the app's A1 screens need: text, a button, a text field (ADR
0009's events, selection, and the clipboard through its permission), a checkbox, a segmented
control, a list that lays out only its visible rows, a table with sortable and resizable columns,
a menu and a dropdown drawn as the popover, a scroll area, and rows, columns and stacks to lay them
out. They draw with ADR 0061's roles: the selected-row and selected-option tokens, `color.hover`,
`color.focus` with `width.focus` for the focus ring, and the surface ladder for popovers, so a
theme restyles every panel built with them alike. Focus moves in tree order with Tab and
Shift+Tab. Moving the caret by grapheme uses the measure call's boundaries; moving by word may need
a segmentation crate, which is a new dependency the user has to approve, so the first text field
moves by grapheme and by whitespace.

`achart_draw::text::Measure` measures a run of text. The SDK implements it with the host call, and
`achart-frontend-wgpu` with its shaper, so `achart-ui` works the same in a plugin and in a native
host. `achart-desktop` may depend on `achart-ui`, and draws its trust screens and settings forms
with it. The trust screens then measure their text, in place of ADR 0059's estimate of 0.6 font
sizes a character; their rules about what they show don't change.

A panel draws no settings form. The host draws it from
[ADR 0062](0062-layered-settings-presets-and-sharing.md)'s form description with these widgets, so
every plugin's settings look and behave alike.

Each widget emits an `achart_draw::semantic::Node`: a role such as button, list, row, text field,
table or cell, a name, a value, its states (focused, selected, disabled) and its rectangle. The
tree crosses as a trailing field of View's answer, which #132 encodes; a host reads it when it is
there, so panels built before it still load.

### Layering

`achart-ui` may depend on `achart-draw`, and joins the engine crates that may not pull in a
windowing, GPU or runtime crate. `achart-desktop` may add `achart-ui`. The SDK and `achart-abi`
need no `achart-ui`, since the measurer, the lengths table and the semantic node are
`achart-draw`'s, and a panel that uses widgets depends on `achart-ui` and `achart-sdk`. The panel
messages' types live in a `panel` module of `achart-abi`, which already depends on `achart-draw`.

## Consequences

- A panel reuses what every node has: ports and tags, grants, the licence record, the order gate,
  the store and journaling. What it needs besides is written above:
  [ADR 0062](0062-layered-settings-presets-and-sharing.md)'s owner record for its window, and what a
  settings edit costs it.
- `achart-ui` is linked into each panel, so a panel built with an older version keeps its
  behaviour and takes the current theme's look. A fix to a widget reaches a panel when it is built
  again.
- A shell places panels and gives each its area and surface step (ADR 0064). An app without a
  shell, and the tests, place them through the same model in `achart-desktop`.
- Implementation issues:
  - #300: the panel role in `achart-abi` and `achart-host`: `Role::Panel`, the Theme, View and
    Input messages with the popover, the value answer and the text-measure call. Blocked on #314.
  - #301: `panel_plugin!` in the SDK, `answer_panel` for native tests, and the harness that runs a
    panel on wasmtime.
  - #302: `achart_draw::text::Measure`, `theme::Lengths` and `semantic::Node`, and the frontend's
    measurer. The clip command is #290.
  - #303: the `achart-ui` crate with the widgets above, focus and the input method's events.
  - #304: panels in `achart-desktop` windows: routing, focus, capture, the popover, the cursor,
    the text area, cached views with their budget, theme lengths and failures, with each panel's
    window read from its owner (#326).
  - #305: the trust screens and settings forms drawn with `achart-ui`, with measured text.
  - #200 sends the theme lengths and durations through the Theme message.
  - #132 encodes the semantic tree and the accessibility actions.
  - #18, T7, builds the watchlist with `achart-ui` and a raw-canvas panel on these.

## Amendment: the Theme message, the calls a panel may make, and an Input's licence (#300)

Implementing the role settled three things the decision above left open.

**Theme is four lists.** The request is `[9, lengths, durations, plugin lengths, plugin
durations]`, each list `[[name, value], ...]`, lengths in pixels as `f32` and durations in
milliseconds as integers. The engine's tokens go by the names theme files use and the plugin's by
their short names, in lists apart, because a short name follows the rule for plugin ids and can
be the same as an engine token's name: a plugin token called `space.medium` must not replace the
engine's, which `achart_draw::theme::Lengths` keeps apart too. The shell reuses this message
([ADR 0064](0064-shell-role.md)). The panel messages are types of their own in `achart-abi`,
`PanelRequest` and `PanelResponse`, beside the compute messages rather than variants of them, so
a plugin of another role doesn't link their codec.

**Which calls a panel may make when.** A Theme is limited as a View is, to the log and measure
calls: like a View it comes when the host needs a layout, not from the user. Both may also ask
whether the panel can order, host call 44 of [ADR 0105](0105-orders-placed-by-hand.md), which the
host answers at once as it does a measure. The measure call is
answered during a Theme, a View and an Input, and refused as denied during Init, an Update and an
`OutputsFor`, and from a plugin that isn't answering a panel message. A size that isn't a positive
number is malformed, and text past 4096 bytes too large.

**An Input carries the licence of what the node read.** During an Input the host lends the
panel's host calls the licence of the rows its node read by its last Update, or, before one, the
licence Init lends, which allows everything since nothing has been read. This is a security
rule, not a convenience: without it a panel could read licensed rows in an Update and send them
out of the app from an Input, past the licence checks of [ADR 0016](0016-column-metadata.md) on
the requests that may carry the user's secrets ([ADR 0026](0026-secrets.md)), as a pass-through
output could carry a tag past its grant if [ADR 0043](0043-plugins-derive-output-schemas.md)
didn't keep the declared tags. Outside a message the licence is unknown, and network calls are
refused.

## Amendment: what the first `achart-ui` settles (#303)

Building the crate settled the shape of its interface and the points below, which the decision
above left open.

**A panel keeps one `Ui` and builds its tree for each View and each Input.** `Ui::view` takes the
tree, the panel's area from the View request, the `Lengths` table and the measurer, and returns
the draw list, the text area, the popover and, when the panel asks for it, the semantic tree.
`Ui::input` takes the tree and an `achart_draw::input::Input`, and `Ui::text` a `TextEvent`;
both return the panel's messages, whether a widget used the event, whether the panel needs
drawing again, and the cursor. An Input request carries no size, so `Ui` keeps the area of the
last View and lays the tree out at it. `achart-ui` has cursor, text-area and popover types of its
own, because it doesn't depend on `achart-abi`; a panel copies them into the View and Input
answers field by field.

**A tree borrows the panel's state.** Its text is borrowed where the panel keeps it, a widget's
handler may borrow too, such as the name of the setting a form's field edits, and a list reads its
rows through a `Rows` trait only as far as it shows them, so building the tree for a watchlist of
5,000 symbols copies none of them. A row's key comes from `Rows::key`, such as its symbol, so its
hover and its semantic node follow it when rows above it change.

**Measuring stays inside the budgets.** In a plugin each measure is a host call, and a form that
measured every label on every event made over a thousand calls per pointer move. `Ui` keeps the
runs it measured, by text, size and weight, works out each widget's width once per layout, from
its children up, and measures the line height once. The first View of a tree measures each
distinct run once; a later View, and any event over a tree whose text didn't change, measures
nothing, so a pointer move costs layout arithmetic and no host call. That keeps a panel's work
for a pointer move far below ADR 0070's 4 ms crosshair frame, and a View below 16 ms, past
which it is late.

The same run can measure differently with the same lengths, after the theme's fonts or weights or
the display's scale changed, so `achart_draw::text::Measure` has a `generation` that changes when
that may have happened, and `Ui` forgets every run when it changes, as it does when the lengths
change. The host sends a Theme message when a font or weight token changes as well as when a
length or duration does, and the SDK's measurer moves its generation on with each Theme message,
so a plugin's panel measures again without doing anything. A native host moves its measurer's
generation on when it changes the fonts or the scale its frontend shapes with (#304). A View
keeps only the runs it used, and the host asks for a View after each event that changed
something, so the cache holds about one frame's text.

**The host's focus events are the panel's.** The host sends `TextEvent::FocusGained` and
`FocusLost` when the panel gains or loses keyboard focus, as it does for a popover above. `Ui`
keeps which widget has focus through a loss, so it comes back with the panel, and draws no focus
ring, caret or popover while the last View said the panel hasn't got focus. The tree sits
`width.focus` inside the panel, and a scroll area's content as far inside the area, so the ring
around a widget at an edge is never clipped.

**A focused field keeps the keys that type.** The host's keymap may bind a bare letter, and a key
a panel doesn't use goes to it, so a text or number field with focus marks as used every key that
types, Space, Enter and every key while the input method composes, Tab included, and Control or
Command with Z or Y, until fields have their own undo (#463), so they don't undo the graph. A key
types if Command isn't held and it gives text: plainly, with Shift, with `AltGr`, which arrives as
Control and Alt together (ADR 0056) and types `@` on a German layout or `ą` on a Polish one, or
with Alt alone when Alt gave another character than the key's own, as Option+O gives `ø`. Alt or
Control with the key's own letter is a menu mnemonic or a chord, and goes on, as do Escape and
the chords such as Control+S. Tab moves focus only without Control, Alt or Command. A held key
repeats moving and editing, but not a button's, a checkbox's or a dropdown's action, nor a text
field's submit. A focused list keeps its moving keys, the arrows, Page Up and Down, Home and End,
at either end, as a segmented control does.

**A number field keeps what the user types until they leave it.** The settings forms of
[ADR 0062](0062-layered-settings-presets-and-sharing.md) have integer and `f64` fields with
limits and a step, and a settings edit replaces the node, so a field that sent each keystroke
would rebuild the node on every digit. The number field sends its value when the user presses
Enter, moves focus away, clicks a step button or presses an arrow; while an arrow is held it shows
the steps and sends the value when the key comes up. It clamps the value to the limits, rounds it
to the step's decimals, sends nothing when the value equals the one it holds, and drops text that
isn't a number. With `sends_shown` set, Enter sends that value too, so a settings form can set it in a
layer that doesn't hold it. A colour setting gets a swatch that names its token, and opening a picker is the
message its press sends.

**The clipboard stays with the host.** Copy and cut return the selected text with the response,
which the panel writes to the clipboard with host call 35. A paste isn't an edit key, so the host
takes it and sends the clipboard's text as committed text. ADR 0009's amendment (#461) has the
permission rules for both. A table and a menu, which the decision lists among the first widgets,
wait for the watchlist (#18) in #460, and dragging a list with a finger in #464.

## Amendment: what a panel's messages cost (#455)

ADR 0034's meter records the fuel and time of a node's latest update, and a panel's Theme, View
and Input messages run on the same instance with the same fuel, so they are metered too, apart
from the updates. A View runs once per redraw and an Input once per event, so one usage per
kind, as an update keeps, would show only the last. For each kind the meter keeps how many ran
since the app last took them, their fuel and time together, and the slowest. A message that
runs out of fuel counts the whole tank. The meter also counts every update, which tells a host
whether a step updated the panel's node.

#455 asked whether a View past [ADR 0070](0070-performance-budgets.md)'s 1 ms budget should mark
the panel. It doesn't. ADR 0034 marks no node for a slow update either: it records wall time as a
diagnostic, because it differs from machine to machine and run to run, and leaves showing it to
the app. So an app or a profiler compares the slowest View with the budget and shows it, and the
16 ms deadline above is the only limit that stops a View (2 s since the amendment for #843).

## Amendment: panels in desktop windows (#304)

Putting panels in `achart-desktop`'s windows settled these points.

**A placement says where each panel goes.** `Windows::place` gives a window a `Placement`: where
its chart layout goes, or the whole window, and the panels it shows, each with its node, its area
in the window's pixels and its step of the ladder of surfaces, drawn in order over the charts. A
shell will give one with each View answer (ADR 0064); an app without a shell, and the tests, set
it themselves. A placement is view state, outside the graph and the workspace: a panel the window
owns that it doesn't list is hidden and keeps running, and one it lists that the window doesn't
own is left out, so a placement that outlives an undo never shows a panel in the wrong window.
Saving it waits for the shell's state (#309).

**Each window has one keyboard target**, a panel or its charts. A press or a touch on a panel
gives it the target, one on the charts takes it back, and `Windows::focus_panel` moves it, as a
shell does. A placement that hides the focused panel gives the target to the charts. When another
window or app takes the keyboard, the window keeps its target, but its panel gets
`TextEvent::FocusLost` and draws as a panel without focus, with no caret, focus ring or popover,
and the input method is off; it gets `FocusGained` when the window has the keyboard again. A key
goes to the panel with the target, and a key it doesn't use goes on to the keymap and not to a
chart, so the focused chart moves only while the charts have the target.

**A press captures the pointer for what it lands on**, a panel or the charts, until the release,
so a drag on a chart that crosses a panel stays with the chart. A finger that touches captures
what it lands on until it ends. A capture by a panel the placement no longer shows ends.

The amendment for #843 raised the deadline below from one tick to 125, or 2 s; the rest still
holds.

**The 16 ms deadline is a watch on a thread.** wasmtime stops a call when its epoch moves past the
call's deadline, and the epoch moves only when something ticks it. A thread that ticked it every
millisecond would wake an idle app a thousand times a second, so the host starts one thread that
sleeps until a View starts, then ticks every 16 ms until the View ends. Each of the View's export
calls stops at the first tick after it starts, so the deadline restarts with each call, and a
View of N calls can run up to N times 16 ms; nearly all of a View's time is in its one `call`.
The tick happens under the lock that ending the View takes, so a tick meant for one View never
lands on the next. A tick moves the epoch of every instance the runtime runs, which costs nothing
while Views are the only calls with a deadline in ticks.

**A change of the measurer's generation sends a Theme too.** The SDK's measurer moves its
generation on with each Theme message, so when the host's measurer moves on, after a window moved
to a display with another scale factor or the app theme's fonts changed, every panel gets a Theme
before its next View, even if no length changed.

**A window keeps what it resolved.** It keeps the Theme it sends its panels until the window's
theme layers or mode or the measurer change, and each panel's list resolved for its step until
the panel answers another View, the theme changes, or it moves, so a frame without changes
resolves nothing.

**The host draws a failed panel's notice itself**, with plain draw commands and the frontend's
measurer, until the desktop draws its own screens with `achart-ui` (#305). The plugin tokens of
the Theme message stay empty until theme files can carry a plugin's tokens.

## Amendment: the trust screens and settings forms on `achart-ui` (#305)

Drawing the desktop's own screens with the widgets settled the points below.

**`achart-ui` wraps instead of letting text out.** A word wider than its line, such as a long
host name, breaks at the measurer's boundaries. A checkbox's label wraps beside its mark. A row
too narrow for its widgets takes the width it lacks from its texts and checkboxes, the widest
first, and a grid from its columns that hold only them, so a long label wraps and a control
keeps its width. What still doesn't fit, such as a row of buttons, overflows as before. Text the
user should stop and read has its own style, `TextStyle::Warning`, in `color.down-text`.

**A trust screen lays out each row as its own tree.** ADR 0059 draws a row only while all of it
is in view, so a click never lands on a control the user sees part of. One tree in a scroll area
would clip a row instead, so the screen lays out each row with `Ui::view` at the column's width,
reads its height and its controls' rectangles from the semantic tree, and places it as before.
The screens hit-test their own controls on a press, as ADR 0059 says, and take no keys but
Escape, so Enter and Space can't approve through a focused button. The screens' rules don't
change: a row or a button that doesn't fit at any scroll still leaves only the note asking for a
larger window. `Host::measurer` gives the renderer's shaper, or the old estimate of 0.6 font
sizes a character, with a boundary after each, if its font didn't load.

**The settings form is a `SettingsScreen` the app keeps beside the form the host builds.** It
holds focus, the advanced switch and the text the user typed but hasn't sent, and takes the
`SettingsForm` with each draw and event, so it shows what the stack resolves to. An integer or
`f64` field is a number field, a bool a switch, a choice a dropdown, a line style a segmented
control, a column a dropdown of the input's columns or a text field without an input, text a
text field, and a colour a swatch, whose press asks the app for a picker, beside a text field
for its digits. Text goes to the app when the user presses Enter or leaves the field, and only
if it fits the field; otherwise the field keeps it and says why below. A field shows a reset
when the target holds a value of its own, the target below that gave its value, and the layer
above that overrides it. A field that doesn't apply, or a target the host can't edit, is drawn
disabled. The app makes each `FormEdit` with `Host::set_layer_value` and builds the form again.

(Amended by #899.) `draw` puts the form in a panel with its title, the layer picker and the
advanced switch. An app with a settings page of its own calls `draw_in`, which draws only the
sections. The app then draws the title, the picker and the switch itself, and passes the switch's
state to `set_advanced`.

(Amended by #900.) A `Grid` column can be set to a theme length, a number of text sizes or a share
of the width left, and its rows can have a least height. Each section of a settings form is a grid
of its own, so columns as wide as their content moved the controls from section to section. Every
section now sets the same columns.

(Amended by #901.) A colour is one button: a square of it, its name and an arrow. `colour_label`
gives the name, so a user never reads a token. The button asks the app for a picker, which is now
the only place to type a hex value.

(Amended by #903.) A field whose value a layer set has a dot before its label, where it had a reset
or the layer's name after its control. Pressing it asks the app for a card that says where the value
was set and resets it, since only the app knows what else to offer, such as a move to every chart.

(Amended by #905.) The primary fields of every section come first, with larger labels and no
section name, since they are what a user opens the form for. Each section's other fields follow
under its name, with a line between sections. Two to four short options are a segmented control; more,
or longer ones, are a dropdown. A column shows as `Close` where the input has `close`.

(Amended by #902.) The form opens the colour picker itself, in place of asking the app. The picker
is a `Card`, a small `Ui` of its own that the form draws last. The card takes every event while it
is open, so focus stays inside it without `Ui` having to know about layers, and an app can open the
same card beside a dot. The picker offers the field's default, the theme's series colours and a hex
value. A colour picked from the theme is stored as its token, so it follows the theme. An app
opens the same picker beside a colour of its own with `ColourPicker` (#954).

## Amendment: what the watchlist settles (#18)

The watchlist and the sparkline of T7 are test plugins, `achart-test-plugin-watchlist` and
`achart-test-plugin-sparkline`, and building them settled how a panel gets the prices of a list
the user edits.

**A row's bars arrive on the port of its row.** A node's ports are fixed when it is built, and a
node waits while any input is unconnected, so the watchlist can't add a port when the user adds a
symbol, and a port for every symbol it might hold would keep it waiting forever. Its setting
`ports` says how many ports it has, and port `i` feeds row `i`. A row without a port shows its
symbol with no price, and a port past the last row is read and not shown.

The symbols live in the store, one per line, because a settings edit replaces the node. The store
answers a read only in an update after Init, so a new node shows no symbols until its first
update. Its field keeps what the user types until then, since a list stored before would drop
the stored symbols. When the user adds a symbol, the app or the shell:

1. adds a source for it;
2. raises `ports` by one, which replaces the node;
3. wires the source to the new port.

Until every port has a wire the node doesn't update, so it doesn't read the store either.

**What a click publishes and writes.** A click on a row publishes `symbol.1` with the watchlist's
plugin id as the source and the link group of its setting `group`, where 0 is none, and wakes the
node, whose next update writes the symbol on its one output. The output is what a replay sees:
the panel's Inputs never run in a replay, and the journal gives back the symbol each update wrote.
The sparkline writes how far back its line ends in the same way, after a drag that moved it.

## Amendment: a late View is logged, and only a hung one is stopped (#843)

One View past 16 ms failed the panel or the shell until the user restarted it. Wall time also
counts the time the thread waits for a processor, so a busy machine alone could stop a correct
plugin. Three limits now do what the one deadline did:

- **Fuel** bounds what a View computes, as before, and doesn't depend on the machine. A test
  shell that burns the whole tank of 100 million in a View ends in 9 ms on an M1 Max.
- **A View still running after 16 ms is late.** It runs to its end, and the host draws its list.
  The host logs a warning in the plugin's log with the time it took, rounded down to a tick, for
  the 1st, 2nd, 4th, 8th late View of the instance and so on, so a plugin that is late on every
  frame shows up without filling the log. An app reads the log with `Host::logs`, and a developer
  with the developer channel's `logs.read`, which gives the lines since the channel opened. Any
  number of late Views in a row leave the plugin running.
- **A View whose call is still running after 2 s is hung.** The host stops it, which fails the
  plugin as a trap does, and logs an error that names the deadline.

**Why 2 s.** The window is frozen while a View runs, so the limit is how long a user should
look at a frozen window: Windows marks a window as not responding after 5 s, and this stays
well below that. It is also 125 frames, far past the time a correct View waits for a processor
even at the load of about 150 where the shell was seen to stop.

Fuel ends nearly every runaway View first. The deadline is for one that spends its time in host
calls, which cost little fuel: a test View that only measures text took 1.1 s to run out of
fuel in a debug build on a busy machine.

**The host counts ticks.** The watch still ticks every 16 ms while a View runs, and a View's
deadline is 125 ticks in place of one. When the whole app stands still, as while the computer
sleeps, the watch's thread stands still too, and that time counts as one tick. Each tick comes
at least 16 ms after the one before, so on a busy machine the limit is somewhat longer than 2
s. Views are still the only calls with a deadline in ticks, so the ticks stop nothing else. As
before, the deadline restarts with each of a View's export calls.

**Why a late View isn't stopped and asked again later.** A trap leaves the instance as it was
in the middle of the call: its stack pointer isn't put back, and what it had half changed or
borrowed stays so. wasmtime would run the next call, on memory no Rust code expects, so a
stopped instance can't be used again. Rebuilding it would lose what a panel keeps outside its
settings and store, and a shell what it changed since its last Save, and on a machine that
stays busy the next View would be late too. wasmtime's epoch callback can extend a deadline
without a trap, but a deadline that is long from the start does the same with no callback.

**Why not processor time.** It would tell a slow plugin from a busy machine, but each platform
has its own call for it, behind `unsafe` code, and a View that waits without computing would
freeze the window and never reach the limit.
