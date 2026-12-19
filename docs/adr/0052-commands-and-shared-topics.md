# 0052: Commands, keybindings, menu entries and the shared topics

- Status: accepted, amended by [ADR 0056](0056-keymap-and-preferences.md) (a chord's modifiers sum holds `16` for the platform's primary modifier, #474), [ADR 0074](0074-developer-control-channel.md) (an invocation says whether a developer tool started it), [ADR 0075](0075-command-palette.md) (a command's aliases, keywords, flags and parameters, and an invocation's arguments) and [ADR 0078](0078-toggle-command-state.md) (a command may be a toggle, whose state a plugin reports with call 34)
- Date: 2026-12-10
- Issue: #117

## Context

DESIGN §6.4 lists what the bus carries: commands, keybindings, context-menu entries, selection,
crosshair sync and services. [ADR 0029](0029-bus-and-sinks.md) built publish and subscribe with
one topic, `alert`, and [ADR 0046](0046-service-contracts.md) built services. Commands,
keybindings, menu entries, selection and crosshair sync have no messages yet. §6.4 also asks for
messages versioned as the roles' are, and topics have no versions.

Two issues wait on this. #60 links the crosshair and the symbol across charts, and
[ADR 0051](0051-chart-layouts-and-link-groups.md) says what its messages carry: a chart's link group
with the crosshair's time, or none when the cursor leaves the chart, and a link group with a symbol.
Charts and panels also need a selection they all read. #61 is a settings screen that lists the
keybindings of the app and of every plugin, and lets the user change them, so the app has to know a
plugin's keybindings, and the commands they run, to list them.

Issue #117 also asks which bus messages the journal records. DESIGN §7 journals what enters the
graph from outside it, so a replay gives the same outputs. A crosshair moves many times a
second and changes no output by itself, while a command can change a plugin's outputs.

## Options

Where a plugin declares its commands, keybindings and menu entries:

1. **A custom section, `achart.commands`**, written by the SDK at compile time as the services
   are (ADR 0046). The host reads it without running the plugin, so the install screen and the
   settings screen list them before the plugin runs, and a module without the section declares
   nothing. Every plugin built before it still loads.
2. **Host calls that register them while the plugin runs.** A plugin could add commands as it
   goes, but the app would know only those of plugins that ran, and a node per plugin would
   register the same commands again.
3. **Fields of the manifest.** `ABI_VERSION` would rise and every plugin would need a rebuild,
   for something optional (ADR 0043).

How an invocation reaches the plugin:

1. **A host call whose results are the invocations**, as a serve call's are the requests
   (ADR 0046), queued on the bus with its messages and delivered after the step.
2. **A topic per plugin**, which the plugin subscribes to. Topic names would have to hold a
   plugin id and more, past their 64 bytes, and the `bus` permission would have to name each.

Who may invoke a command:

1. **The app**, from a keybinding, a menu or the host's command palette.
2. **The app and plugins.** A plugin that runs another's commands needs a permission and a
   way to name commands across plugins, which nothing asks for yet.

How a topic gets a version:

1. **In its name.** The engine's topics end in their major version, `crosshair.1`. A change a
   decoder of the old layout can't read makes a new topic, `crosshair.2`, and an app or plugin
   can publish both while subscribers move over. Subscribers never see two layouts on one
   topic.
2. **A version field in each message.** Two layouts share a topic, so each subscriber decodes
   and drops what it can't read, and a permission to subscribe covers both.
3. **Services for everything.** A service has one provider per call, and a crosshair has many
   readers.

What the journal records of the bus:

1. **What the bus changes in the graph, where it enters, and no message.** A node that receives
   anything from the bus is journaled already. A message, request, answer or invocation reaches
   it through a permission, a declared service or, here, a declared command (ADR 0029, 0046), so
   the journal holds the changes the node returned. The app's reactions, such as adding a node
   when the user runs a command or waking a node a message reached, are host edits, which the
   journal records too. A replay gives the same outputs without a bus, and a crosshair the app
   moves itself costs the journal nothing.
2. **Every message the bus delivers**, which a replay delivers again so that the nodes
   receiving them can run. `achart-core` would have to know the bus, and the journaled nodes
   that publish don't run in a replay, so the replay would mix recorded messages with new
   ones.
3. **Some topics.** Commands recorded and crosshairs not. A plugin's reaction to a crosshair
   can change its outputs too, so the line between the two would be wrong for some plugin.

What a command needs from the user:

1. **No permission.** The install screen shows the commands, keybindings and menu entries from
   the section, as it shows a plugin's services. A plugin with commands is journaled.
2. **A `commands` permission.** The user would approve a list they already see, and a plugin
   denied it would declare keybindings that do nothing.

Whether the selection and the crosshair need finer grants than `bus`:

1. **The `bus` permission.** It already lists the topics a plugin may publish on apart from
   those it may subscribe to, so a panel that follows the crosshair can't move it.
2. **A permission per topic.** It would list the same thing twice.

## Decision

Option 1 in each case.

**Delivery order** stays as ADR 0029 has it. Invocations join the queue that holds messages,
requests and answers, so each delivery hands everything over in the order it was sent, and
each item to its recipients in the order they subscribed or started handling.

**The section.** `achart.commands` holds one MessagePack value:

| Value | Encoding |
|-------|----------|
| Commands | `[commands: [command, ...], keybindings: [keybinding, ...], menu: [entry, ...]]` |
| Command | `[id: str, title: str]` |
| Keybinding | `[chord, command: str]` |
| Chord | `[modifiers, key]`; modifiers a sum of `1` Shift, `2` Control, `4` Alt, `8` Meta, `16` the platform's primary modifier, which comes without `2` and `8` |
| Key | `[0, named]`, a number for each `achart_draw::input::NamedKey` that `achart_abi::commands` lists, or `[1, character: str]` |
| Menu entry | `[context, command: str]`; context `0` a chart's plot, `1` a node of the plugin |

A command's id follows the id rule of ADR 0012 and appears once, and its title is 1 to 64 bytes.
Each list holds at most 64 entries, since the host reads the section from a module the user
hasn't approved yet.

A keybinding or menu entry names a command the plugin declares, a chord appears once, and a
context and command appear together once. A character key is one character as the keyboard
layout types it without Shift, such as `k`: never an upper-case ASCII letter, since Shift is a
modifier, and never a space or a control character, which are named keys or type nothing.
`achart-abi` has `Commands` and the static form a plugin declares, and the decoder and the SDK's
`const` check apply the same rules. A keybinding is the plugin's default: which chord runs a command, and which of two
plugins wins a chord, is the app's to decide and the user's to change (#61).

**Invoking.** `Bus::install_commands` records a plugin's commands, from `read_commands`, and
`Bus::commands` lists every installed plugin's, by plugin id. `Bus::invoke` queues an
invocation for every node of the plugin that handles commands, and `Bus::invoke_node` for one
node, by its `NodeLink`, as a menu entry on that node does. The invocation is
`[command: str, point]`, where the point is `[time, price: f64]` on the chart the user
pointed at, or nil. A plugin handles commands with the host call `[15]`, which is Pending and
gets a result per invocation. It's Denied for a plugin that declares no command, and a node
handles once. `HostServices::with_commands` gives the host the plugin's commands and makes it
journaled. A node holds at most `MAX_UNREAD_INVOCATIONS` (1,000) invocations unread, apart from
the limits its subscriptions and connections share, so a busy topic can't crowd out a command.
One past that fails the call with Too large, and the node calls `[15]` again to handle more
(#242).

**The shared topics.** `achart-abi` has a message type for each, with a `TopicMessage` trait
that names its topic:

| Topic | Message |
|-------|---------|
| `crosshair.1` | `[source: str, group: uint or nil, at]`; at `[time, price: f64 or nil]` or nil when the pointer left |
| `symbol.1` | `[source: str, group: uint or nil, symbol: str]` |
| `selection.1` | `[source: str, selected]`; selected `[0]` nothing or `[1, from, to]` the rows between two times |

`source` names who published it, such as a window's id or a plugin's, so a window can skip its own.
`group` is the number of the chart's `LinkGroup` (ADR 0051), or nil for a chart in no group: a
window that gets a crosshair or a symbol runs the layout's linking functions for its charts in that
group, and a panel may follow any chart. The symbol is a topic of its own rather than a kind of
selection, since it's what a group of charts shows and not something the user picked once: a
watchlist publishes on `symbol.1` with the group it drives. The app publishes on them with
`Bus::publish`, and a plugin with the `bus` permission for the topic. `alert` keeps its name and
layout, and a change to it would go to `alert.2`.

`ABI_VERSION` stays 9. The section is optional, and a host that doesn't know the new call
answers it as unknown, which no plugin built before it makes.

## Consequences

- A test plugin, `achart-test-plugin-marker`, runs all of it over wasmtime, including a replay
  of the journal without a bus.
- A plugin's reaction to the crosshair is journaled as any bus message's is, so a plugin that
  only draws from the crosshair still records its changes. A panel that keeps the crosshair
  out of its outputs records nothing.
- Plugins can't invoke commands (#241), and keybindings are listed but not matched: the app
  compares a `KeyEvent` with each chord, as #61 decides.
- The crosshair and the symbol carry the link group of ADR 0051 from their first version, so
  linked charts in two windows (#131) need no `crosshair.2`. A selection carries none: a list of
  trades follows whichever chart selected rows.
