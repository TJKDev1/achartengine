# 0108: What a panel shows is a view wire, apart from the user's wiring

- Status: accepted
- Date: 2026-12-25
- Issue: #1147
- Amends: [ADR 0045](0045-undo-history-across-reload-and-replay.md) (an edit that the journal has
  and the history doesn't)

## Context

The panels for trading show the account of the chart in front. When the user clicks a chart with
another market, the app connects the panels' inputs to that market's broker. That is a view that
follows the focus, and nothing the user would undo. But each `Graph::connect` is an undo step.

With two charts of two markets, the app's review found:

- Each click on the other chart added steps. After 505 clicks the user's own had fallen out of the
  history, and an undo did nothing any more.
- Every undo lost its redo. It took the panels' wires back too, the app made them anew, and an edit
  drops what could be redone.
- The app's undo toast went at the next step, since the graph's revision had moved on.
- An undo could connect a panel to the account it had shown before. Until the app's next step, the
  panel then showed one account's rows under the name of another.

## Options

1. **The app hands the rows over as data**, with `Host::set_panel_data`
   ([ADR 0102](0102-quotes-from-a-source.md)). That is no edit. But the bytes change with each price,
   so the panel reads all of them again each time, and the licence of the rows no longer comes with
   them by itself.
2. **Edits that leave no undo step.** The history holds edits that take back exactly what was done.
   With a wire that changed behind its back, an undo would fail or bring an old wire back.
3. **A third kind of wire that the history never knows.**
4. **A connection to an account**, over which a panel reads everything that belongs to it. That needs
   the account in the host ([ADR 0107](0107-one-account-for-all-markets.md)), which doesn't exist yet.

## Decision

Option 3. `Graph::connect_view` feeds an input over a **view wire**, or moves the one that is there,
and `Graph::disconnect_view` empties the input. For a node, it is like any forward connection: its
schema has to fit, the source runs first in each step, the licence of what it reads counts, and the
next update is a reset on every input.

**It belongs to the app, and not to the workspace.**

- It makes no undo step, doesn't change `Graph::revision`, and leaves the steps to redo, an open
  group and a repair alone.
- No undo or redo makes, moves or brings back a view wire. It stays as the app set it last while its
  two nodes stay. If one is built again, it stays if it still fits.
- It isn't saved, nor copied with a node, nor kept for a plugin that isn't loaded.
- If it goes, the input is empty until the app connects it. `Graph::take_dropped` doesn't list it.

So an app connects its panels before each step. The same wire again changes nothing. After an undo or
an opened workspace a panel shows what the app connected last, or nothing, and never a source from
before.

**The user's wires win.** One into the same input takes the view wire away, also when an undo, a redo,
an abandoned group or a replay makes it. When it goes again, the input is empty. So no undo can fail
because of a view wire.

**Only a panel can have one.** The rules are for the node that the wire goes into:

| Rule | Why |
|---|---|
| It has no outputs | Nothing runs after it, so no wire of the user's can close a loop through it |
| No feedback edge feeds it | The source of one runs after the panel, and a view wire's before it. Both can be the same broker. A feedback edge made later takes away every view wire into the node |
| All its inputs are optional | A node waits while any required input has no rows, so a panel moved to an account without any would go on showing the one before. With optional inputs it gets an empty reset at once |

`connect_view` refuses anything else with `ConnectError::NotForViews` or `ViewIntoRequired`, and an
input that the user has connected with `InputTaken`. The view wire from before stays then, so the app
calls `disconnect_view`.

**What the user's edits do doesn't depend on what a panel shows.** A restart, `Graph::fed_by`, the
nodes that go with a removed owner, a chart's own copy of a shared source and a plugin's upgrade
follow only the user's wires. What the rows cost does count: a panel's fuel limits how many older rows
its source loads, also over a view wire.

**The journal has it.** `HostEdit::ConnectView` and `HostEdit::DisconnectView` have nothing to take
back, like a wake. Without them a replay would give a panel other rows. A view wire that gives way or no
longer fits has no edit of its own, since a replay of the edit that took it away does the same.

## Consequences

- A panel plugin makes all its inputs optional if an app connects any of them this way.
- `Edge`, `ConnectError` and `HostEdit` have new variants, so a `match` on one needs an arm for them.
- `Graph::connections` lists view wires too. Code that asks what the user wired has to leave them
  out. Code that asks what a node reads or how much, such as the limit for older rows, has to count
  them.
- A panel with optional inputs is called before its source has said anything, with empty tables that
  have the source's columns. It can't tell such a table from one that is really empty, so it needs
  another sign that the source has spoken, such as a row that is always there.
- What a panel shows and where it orders are two calls, a view wire and
  `Host::connect_panel_to_broker` ([ADR 0105](0105-orders-placed-by-hand.md)). An app changes both
  together, with no step and no input between them. If what feeds a panel changes, its connection
  for orders ends, so the app makes the wires first and connects the panel after them. Once a panel
  is connected to an account in the host (option 4), it needs only that.
