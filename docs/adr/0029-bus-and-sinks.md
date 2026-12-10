# 0029: The bus, sink plugins and hosts the user names

- Status: accepted
- Date: 2026-12-05
- Issue: #20, #117

## Context

T9 (DESIGN §10) is an alert `sink` that writes to a log or posts to a webhook, behind the `net`
permission. Three pieces were missing:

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

How much of the bus to build:

1. **Publish and subscribe**, which T9 uses. Request and response come with the service
   contracts of #98, the first thing that needs them.
2. **Both now**, with nothing to test requests on.

What the bus does with licensed rows (ADR 0016), which a plugin can publish and another can
send out of the app:

1. **Each message carries its publisher's read licence**, which joins the read record of each
   plugin it reaches. The app can still show an alert built from licensed rows.
2. **Refuse the publish** while the publisher's licence forbids redistribution, as for network
   calls. An alert built from licensed rows couldn't reach the app either.
3. **Nothing**, leaving it to #152. A plugin that subscribes and posts would carry the rows out.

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

**Topics and calls.** `achart-host` has a `Bus`, which the app makes once and gives every
plugin's `HostServices` with `with_bus`. A topic is named like a plugin id: 1 to 64 bytes of
`a-z`, `0-9`, `.`, `-` and `_`. A message is MessagePack bytes, at most what fits in a host
call. New tags don't change the other layouts, so `ABI_VERSION` stays 8.

| Call | Encoding | Answer |
|------|----------|--------|
| Publish | `[10, topic: str, message: bin]` | Done |
| Subscribe | `[11, topic: str]` | Pending, then a result per message, whose value is the message as a `bin` |

`Forget` with a subscribe call's id ends the subscription. The app publishes with
`Bus::publish` and reads a topic with `Bus::listen`.

**Delivery.** After each step the app calls `Bus::deliver`, which hands every queued message, in
publish order, to every subscriber of its topic, in the order they subscribed. The app then
wakes the nodes whose link has results.

**Limits.**

| What | Limit | Past it |
|------|-------|---------|
| The bus's queue between deliveries | 10,000 messages, 16 MiB | the publish is refused, Too large |
| A node's unread messages | counted with its connections' events (ADR 0024) | the subscription fails, Too large |
| A node's subscriptions | 16 | the subscribe is refused, Too large |
| An app's `Listener` | 10,000 messages, 16 MiB | it drops its oldest and counts them |

**Licences.** A message carries the licence of what its publisher held: the rows it had read
and the messages it had received. When the bus hands a message to a plugin, that licence joins
the plugin's received record, which only gets stricter, so the checks of ADR 0022 refuse its
network calls as they would the publisher's. A new plugin instance, from replacing or
restarting the node, starts with an empty record. The app's own messages allow everything, and
the app gets each message's licence with it.

**The first topic** is `alert`, whose message is `[time, text: str]`: the time of the row that
fired it, in nanoseconds, and what to tell the user. `achart-abi` has its type, `Alert`, until
#98 gives topics versioned contracts.

**The permission.** `bus { publish: [topics], subscribe: [topics] }`, tag 8 in the manifest,
as `[8, publish: [str, ...], subscribe: [str, ...]]`. The user may approve some topics of
each list. Like any permission it makes the node journaled (ADR 0021), so a replay neither
publishes again nor reacts to messages it didn't record.

**The sink role.** Tag 1 in the manifest. `PluginNode::new` takes the role it builds the node
for, and fails a sink whose Init answers with outputs. `achart_sdk::sink_plugin!` exports one.

**Hosts the user names.** `user-hosts`, tag 9, with no fields. A manifest that asks for it gets
one `net` grant of every host in the user's `net` approval, in place of its own `net`. The
grant is still `net`, so the checks of ADR 0022 apply unchanged.

**The alert plugin.** `plugins/alert`, `achart.alert`, a sink with one input: any dataset keyed
by time. Each row appended to it fires one alert, and resets and revisions fire none, so
connecting it to a chart's history doesn't replay old alerts. Its settings are `text`, with
`{column}` replaced by the row's value and `{{` and `}}` by braces, and `webhook`, a URL or
empty. An alert logs its text,
publishes it on `alert`, and posts `{"time": ..., "text": ...}` as JSON to the webhook. It asks
for `user-hosts` and `bus { publish: [alert] }`.

## Consequences

T9's test runs MA-cross orders into the alert plugin on wasmtime and checks the log, the
messages on `alert` and the requests the webhook got, and that a user who grants no host gets
the log and the bus but no request. Another test feeds it licensed rows: the alert reaches the
app with their licence, and the webhook is refused.

The graph's record of what a node has read doesn't see bus messages, so a plugin that turns a
licensed message into its outputs passes them on as if they were free, and an export of those
outputs isn't refused. #152 decides how a sink's and a node's received licence reach the graph.

Messages between steps reach no one until the next `deliver`, so an app that forgets to call
it after a step leaves its subscribers waiting. The test harness's `TestHost` holds a bus,
and the plugin tests call it after each step.

## Open questions

- **Request and response.** Options: a request call whose reply arrives as its result; or a
  pair of topics per service. Proposed: the first, with #98. Settled so by
  [ADR 0046](0046-service-contracts.md).
- **Topics the engine defines.** `alert` is the only one. Commands, keybindings, selection and
  crosshair sync come with the frontend's input (#113) and #98. Settled by
  [ADR 0052](0052-commands-and-shared-topics.md).
