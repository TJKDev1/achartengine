# 0029: The bus, sink plugins and hosts the user names

- Status: accepted
- Date: 2026-12-05
- Issue: #20, #117

## Context

T9 (DESIGN §10) is an alert `sink` that writes to a log or posts to a webhook, behind the `net`
permission, and it is meant to prove permissions and the bus. Three pieces were missing:

- **The bus.** DESIGN §6.4 says plugins and the app talk over a bus, by request and response
  and by publish and subscribe, but nothing said how a message gets to a plugin, when, or who
  may send one. §8 lists no permission for it, though its licence paragraph counts the bus with
  `storage` and `read-graph` as a way in that a permission covers.
- **The sink role.** A manifest could only say `compute`, so the app couldn't tell a sink from
  an indicator before running it.
- **The webhook's host.** A `net` grant is the manifest's list of hosts narrowed to the ones the
  user approves, and the list is fixed when the plugin is built. A webhook sink posts to a
  host the user picks: their own server, or a chat service's.

## Options

Who may use the bus:

1. **A `bus` permission with two lists of topics**, those the plugin may publish and those it may
   subscribe to. The install screen shows both, and the host refuses other topics.
2. **One list of topics** for both. A plugin that only listens to `selection` could also publish
   fake selections.
3. **No permission.** Any plugin may use the bus, and §8's licence paragraph needs rewording.

When a published message reaches a subscriber:

1. **After the step, in publish order.** The bus queues what's published, and the app delivers
   the queue after the step. Each message reaches each subscriber as a result of its subscribe
   call, and the app wakes the subscriber, as it does for I/O results (ADR 0014).
2. **At once.** A subscriber later in the step's order would see the message in the same step
   and one earlier in the next, so what a node sees would depend on where the graph put it.

What this ADR builds of the bus:

1. **Publish and subscribe**, which T9 uses. Request and response come with the service
   contracts of #98, the first thing that needs them.
2. **Both now**, with nothing to test requests on.

How a sink says what it is:

1. **A `sink` role.** It uses the compute messages (Init and Update), and the host refuses a
   sink that declares outputs.
2. **A compute plugin with no outputs.** No manifest change, and no way to tell before running
   it.

How a plugin gets a host the user picks:

1. **A permission for hosts the user names.** At install the user types the hosts, and those
   are granted as `net` hosts.
2. **Fixed hosts**, such as `discord.com` and `hooks.slack.com`, in the plugin's manifest. A
   user with their own server can't use it.

## Decision

Option 1 for each.

**The bus.** `achart-host` has a `Bus`, which the app makes once and gives every plugin's
`HostServices` with `with_bus`. A topic is named like a plugin id: 1 to 64 bytes of `a-z`,
`0-9`, `.`, `-` and `_`. A message is MessagePack bytes, at most what fits in a host call.

| Call | Encoding | Answer |
|------|----------|--------|
| Publish | `[10, topic: str, message: bin]` | Done |
| Subscribe | `[11, topic: str]` | Pending, then a result per message, whose value is the message as a `bin` |

`Forget` with a subscribe call's id ends the subscription. The app publishes with
`Bus::publish` and reads a topic with `Bus::listen`. After each step it calls `Bus::deliver`,
which hands every queued message to every subscriber in the order they subscribed, and then
wakes the nodes whose link has results. The bus holds at most 10,000 messages and 16 MiB
between deliveries, and refuses a publish past that as Too large. A subscription's messages
count against the node's unread limits together with its connections' events (ADR 0024), and
one that takes them past those limits fails with Too large. A node holds at most 16
subscriptions. New tags don't change the other layouts, so `ABI_VERSION` stays 8.

The first topic is `alert`, whose message is `[time, text: str]`: the time of the row that
fired it, in nanoseconds, and what to tell the user. `achart-abi` has its type, `Alert`, until #98 gives topics
versioned contracts.

**The permission.** `bus { publish: [topics], subscribe: [topics] }`, tag 8 in the manifest,
as `[8, publish: [str, ...], subscribe: [str, ...]]`. The user may approve some topics of
each list. Like any permission it makes the node journaled (ADR 0021), so a replay neither
publishes again nor reacts to messages it didn't record.

**The sink role.** Tag 1 in the manifest. `PluginNode::new` takes the role it builds the node
for, and fails a sink whose Init answers with outputs. `achart_sdk::sink_plugin!` exports one.

**Hosts the user names.** `user-hosts`, tag 9, with no fields. When the manifest asks for it,
`Grants::new` grants every host in the user's `net` approval, beside the manifest's own hosts
the user approved. The grant is still `net`, so the checks of ADR 0022 apply unchanged.

**The alert plugin.** `plugins/alert`, `achart.alert`, a sink with one input: any dataset keyed
by time. Each row appended to it fires one alert, and resets and revisions fire none, so
connecting it to a chart's history doesn't replay old alerts. Its settings are `text`, with
`{column}` replaced by the row's value, and `webhook`, a URL or empty. An alert logs its text,
publishes it on `alert`, and posts `{"time": ..., "text": ...}` as JSON to the webhook. It asks
for `user-hosts` and `bus { publish: [alert] }`.

## Consequences

T9's test runs MA-cross orders into the alert plugin on wasmtime and checks the log, the
messages on `alert` and the requests the webhook got, and that a user who grants no host gets
the log and the bus but no request.

A sink's webhook is a request like any other, so the read licence check of ADR 0022 refuses it
while the sink has read rows whose licence forbids redistribution. Publishing on the bus isn't
checked: the app shows messages inside the app, and the `bus` permission covers what another
plugin reads from it, as §8 says. A plugin that subscribes to `alert` and posts what it reads
can carry licensed text out, and #152 decides whether the bus carries a licence.

Messages between steps reach no one until the next `deliver`, so an app that forgets to call
it after a step leaves its subscribers waiting. The test harness's `TestHost` holds a bus,
and the plugin tests call it after each step.

## Open questions

- **Request and response.** Options: a request call whose reply arrives as its result; or a
  pair of topics per service. Proposed: the first, with #98.
- **Topics the engine defines.** `alert` is the only one. Commands, keybindings, selection and
  crosshair sync come with the frontend's input (#113) and #98.
