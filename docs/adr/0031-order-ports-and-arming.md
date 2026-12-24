# 0031: Port tags for orders, and arming a live broker

- Status: accepted, amended by [ADR 0037](0037-history-never-arrives-as-an-append.md),
  [ADR 0105](0105-orders-placed-by-hand.md) (orders placed by hand have tags and a gate of
  their own, and a paper broker's strategy has a switch)
  and [ADR 0106](0106-live-orders-are-the-hosts.md) (a live broker is the host's, never a plugin, and
  what the end of arming cancels)
- Date: 2026-12-06
- Issue: #166, #127

## Context

[ADR 0027](0027-orders-as-datasets.md) passes orders from a strategy to a broker as a dataset on
a wire, and left three things to #166. Nothing marks a port as carrying orders, so the host
can't refuse to wire a plugin without the `orders` grant into a broker. A plugin can't read its
granted mode before its first order, which [ADR 0020](0020-grants-and-typed-refusals.md) asks
for. And DESIGN §8 says `live` asks for an extra confirmation, without saying when.

Any output with a `quantity` column satisfies a broker's orders input, since ports match by
columns (DESIGN §6.2). `achart-host` never sees the graph either: the app owns it, and the host
only builds plugin nodes. A check the app has to remember to call is a check an app can skip.

## Options

How the graph learns which ports carry orders:

1. **Tags on ports.** A schema gets a list of strings that the core doesn't interpret. On an
   output they're what it carries, on an input what it needs, and `Graph::connect` refuses an
   output that lacks a tag the input needs. The host sets a plugin's tags from its grants.
2. **A check in the host** that the app calls before `Graph::connect`, comparing the source
   plugin's grants with the broker's role. The core doesn't change, but the app can forget it.

How often the user confirms live orders:

1. **Once, until something changes.** The user arms a live broker, and orders pass until it's
   disarmed. Building the node again, or a reset of its orders input, disarms it.
2. **Every order.** The host holds each order until the app confirms it. A strategy that trades
   every few seconds can't work this way.
3. **A setting**, with every order as the default. Two paths to build and test, for a choice the
   first option already covers by letting the user disarm.

## Decision

Option 1 for both.

**Port tags.** `Schema` gets `tags: Vec<String>`. An input's tags are what it needs, and an
output satisfies it only if it has every one, so `SchemaMismatch` gets a `MissingTag`. The core
gives tags no meaning, so markets stay out of it (DESIGN §1, principle 3). The ABI writes them
as a third element of a schema: `[columns, key, tags: [str, ...]]`.

There are two tags so far, both in `achart_abi::tags`:

| Tag | On an output | On an input |
|-----|--------------|-------------|
| `orders` | the plugin was granted `orders`, paper or live | a broker's orders, paper or live |
| `orders-live` | the plugin was granted `orders: live` | a live broker's orders |

A strategy granted live tags its orders output with both, so it can feed a paper broker as well
as a live one. A strategy granted paper tags it `orders` only, and the graph won't wire it into
a live broker, so a paper order can't end as a live fill.

**What a plugin may declare.** A plugin declares its tags in its Ports response, and
`PluginNode::new` checks them against its grants. It drops an output tag the plugin wasn't
granted, so a strategy without the grant still runs, as ADR 0020 asks, but can't reach a
broker. A tag the host doesn't know fails the node, on an input as well as an output, so the
list stays closed until an ABI version adds to it. Native nodes are the app's own code and set
their tags directly: `achart-trading`'s `MaCross` tags its output `orders`, and
`BacktestBroker`'s orders input needs it.

**The granted mode.** Init carries it as a fourth element, `nil` without the permission or a
bool that's `true` for live, as the manifest writes it, so a plugin built only for live trading
can refuse to start. The SDK keeps it for the node's constructor, in `achart_sdk::host::orders()`.
Init's layout changed, so `ABI_VERSION` is now 9.

**Arming.** An input that needs `orders-live` passes through a gate in the plugin's node. Each
order row passes once, when the gate first sees it, and only if the broker is armed then. A row
the gate has seen never passes later, so arming doesn't send orders that queued up while it was
disarmed, and a strategy's later version of a row it already sent, from an update or a revise,
doesn't reach the broker either. An order at a live exchange can't be taken back by changing
the dataset.

The gate tells new rows by the last time it saw. A row an append adds at that time is a second
order on the same bar, and is new. An update or a revise passes none of its rows, whatever
their times, since the graph sends history on as a revise (ADR 0037). The time only moves
forward, even across a reset whose history ends earlier, so an order dated before the latest
one the gate saw never passes. In live trading each new decision comes after the last, and
dropping a backdated order is safer than sending one twice.

The broker's copy of the input holds the orders that passed since its last reset. A reset
reaches the broker as an empty reset, and its rows never pass, since they're the strategy's
history. Every reset but the input's first disarms the broker, since it means the wire, the
strategy or its data changed. The first is the input's start, which the user may have armed
the new node for. An optional input ([ADR 0105](0105-orders-placed-by-hand.md)) starts with the
empty dataset it reads while no strategy feeds it, so every reset after that disarms. Anything that
makes the broker start over disarms it, on any of its inputs. So does the first dataset of a strategy
that had none, even if the user armed the broker after connecting it. That errs on the safe side,
and the app has to show that the broker is disarmed. A new node starts disarmed, so replacing,
restarting or rebuilding it on reload asks the user again.

The app arms and disarms through the node's `NodeLink` with `arm` and `disarm`, and reads the
state with `arm_state`. Arming fails on a node that has no gate. One link serves one node, and
a node built on it takes over its arming. A node with a gate is journaled, since what passes
depends on when the user armed it.

**Journaling.** `orders` no longer makes a plugin journaled on its own. A strategy's orders
follow from its inputs, as `MaCross`'s do, so a replay can run it again (ADR 0027). Any other
permission still makes it journaled.

## Consequences

Each piece is tested where it lives. The graph refuses an output without the tag an input
needs. A plugin node keeps only the output tags its grant allows, and tells the plugin its
grant in Init. A gated input drops orders until the link is armed, never passes a reset's rows,
and is disarmed by a later reset or a new node. No test on wasmtime wires a strategy plugin to
a broker plugin yet, because no broker plugin trades for real.

Every `Schema` literal gains `tags`, and every plugin is built for ABI version 9.

The host can't tell from outside that a broker trades for real, so it doesn't wait for the
broker to say so. A plugin granted `net` may reach an exchange, so an input of its that needs
`orders` needs `orders-live` too, whatever it declares, and gets a gate. A paper broker that
talks to an exchange's test network is treated as live: the user arms it, and only a strategy
granted live can feed it. A broker without `net` can't reach an exchange, and keeps the tags it
declares.

Strategies still can't see their fills (#177). Limit orders, which the gate's "pass once" rule
would have to cover for cancels, come with #177 as well. [ADR 0042](0042-feedback-edges.md)
lets a strategy read its fills and adds limit orders that live one bar, so they need no
cancel; resting orders and cancels are #201.
