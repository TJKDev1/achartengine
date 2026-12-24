# 0024: WebSocket connections through the host

- Status: accepted, amended by [ADR 0106](0106-live-orders-are-the-hosts.md) (at an
  exchange the app supports, a plugin reaches only the public feeds)
- Date: 2026-12-03
- Issue: #97

## Context

A live source holds a connection open and gets messages until it closes, usually a WebSocket
to an exchange's stream API. HTTP requests ([ADR 0022](0022-http-host-calls.md)) answer once:
a pending call gets one `CallResult` in a later Update. A connection needs a way to deliver any
number of messages, to send messages back, and to close.

The checks of ADR 0022 still apply. The `net` grant must name the host, a URL must read the
same way in every parser, and a node that has read rows it may not redistribute must not send
anything out. A browser backend uses the browser's `WebSocket`, which can't set request headers
and offers only subprotocols, the URL and messages.

## Options

How a connection's events reach the plugin:

1. **As a stream of call results.** Connecting answers Pending with an id, and each event
   arrives as a `CallResult` with that id in a later Update, until an event that ends the
   stream. The Update's layout doesn't change.
2. **In a new field of the Update**, a list of connection events beside the call results. One
   more kind of delivery, and a new `ABI_VERSION`.

What a plugin may set when it connects:

1. **The URL and subprotocols.** What a browser allows. A plugin authenticates in the URL or in
   a first message, which the `secrets` calls (#165) can sign.
2. **Headers too**, checked as an HTTP request's are. A browser backend would fail each connect
   that has any.

What the host does when a plugin falls behind, and its connections' unread messages pass a
limit:

1. **Close the connection** and fail its stream with Too large. The plugin decides whether to
   connect again and fetch what it missed.
2. **Drop the oldest messages**, keep the connection, and tell the plugin how many it lost. A
   feed then has a gap the plugin must notice and fill.

## Decision

Option 1 for each. Server-sent events stay open in the same way, and #172 adds them with the
same events.

**The calls.** New calls don't change the other layouts, so `ABI_VERSION` stays 7.

| Call | Encoding | Answer |
|------|----------|--------|
| Connect | `[7, url: str, protocols: [str, ...]]` | Pending; the events follow |
| Send | `[8, id, message]` | Done |

A message is `[0, text: str]` or `[1, bytes: bin]`. Each event is a result's value, a
`SocketEvent`:

| Event | Encoding | Ends the stream |
|-------|----------|-----------------|
| Opened | `[0, protocol: str]`, the subprotocol the server chose, or `""` | no |
| Text | `[1, text: str]` | no |
| Binary | `[2, bytes: bin]` | no |
| Closed | `[3, code, reason: str]`, the close frame's code and reason | yes |

A failed result ends the stream too: the connection couldn't open, broke, or fell behind.
There's no close call. Forget, which already tells the host a plugin no longer wants a call's
results, closes the connection, and the plugin gets nothing more from it.

**The checks.** A connect passes the checks of an HTTP request, with `wss` in place of `https`
and `ws` allowed only to localhost. Its subprotocols must be HTTP tokens, none twice. The host
refuses a connect, and each send, while the node's read licence forbids redistribution, since a
message carries rows out as a request body does. It refuses a send with Malformed until the
node has taken the Opened event in an update, rather than as soon as the backend reports it,
so a plugin's sends don't depend on timing it can't see. It refuses a send with Failed once
the stream has ended, which can happen before the plugin reads the end. The host also fails a
stream whose server chose a subprotocol the plugin didn't offer.

A node may hold `MAX_SOCKETS_PER_NODE` (8) connections open, and a connect past that is
refused with Too large. A source usually needs one, since exchanges send many symbols on one
connection, and each open socket holds a file descriptor and buffers in the app.

**Falling behind.** `MAX_UNREAD_SOCKET_BYTES` (16 MiB) and `MAX_UNREAD_SOCKET_EVENTS` (10,000)
bound what the host holds for a node between two of its updates, over all its connections, so
an Update stays within them however many connections the node holds. 16 MiB matches the
largest HTTP response, so a plugin with `net` budgets the same memory for either. 10,000 events
is 10 seconds of a feed sending 1,000 trades a second, while an app wakes a node whose results
wait at its next frame. An event past either limit fails its stream with Too large, and the
backend learns that the host ended it the next time it reports. Closed is exempt, since it
frees what the stream held. A stream's events count until the node takes them, even after the
stream ended. Once an Update has brought them, they're in the plugin's memory, and the SDK
asks the plugin to read them all in each update.

**The backend.** `NetBackend` gets `connect`, `send` and `close`. `connect` gets a
`SocketEvents` that the backend reports the events through, and returns a `SocketId` that
`send` and `close` use. Each report returns whether the host still wants the stream, so a
backend closes a socket the host ended. A `SocketEvents` dropped before an end fails the
stream, as a dropped `Completion` fails its call, and the host fails a stream whose backend
reports a message before Opened. The services close each open connection when they're
dropped, so a node that's removed or restarted leaves none open. An app that holds the backend
borrowed then keeps the socket open until the backend next reports on it, so an app must not
hold it while it removes nodes. `CannedNet` keeps each
connection as a `CannedSocket` whose events a test reports.

`HttpUrl` becomes `Url`, since it now holds WebSocket URLs too, and `Scheme` gains `Ws` and
`Wss`. A grant names the same host for HTTPS and WSS on port 443.

**The SDK.** `achart_sdk::host::net::connect(url, protocols)` returns a `Connection`. The node
keeps it, reads each event with `next_event` in its updates, and sends with `send_text` and
`send_binary`. Dropping it closes the connection.

The listener test plugin covers the path through wasm: it connects while it's built,
subscribes once the connection opens, and counts messages across updates.

## Consequences

A source keeps a feed open across updates, and a replay doesn't need it, since a plugin with
`net` is journaled (ADR 0021).

A plugin that authenticates with a header can't do so over a WebSocket. Exchanges that need one
take a token in the URL or a signed first message instead.

A plugin that falls behind loses its connection, and refetches what it missed over HTTP. A
backend that queues sends for a slow server keeps its own limit, and fails the stream with
Too large past it.

## Open questions

- **Close codes.** A plugin can't choose the code its close sends; the backend sends 1000.
  Options: leave it; or add a close call with a code and reason. Proposed: leave it until a
  server cares.
- **Reconnecting.** The plugin connects again itself. Options: leave it; or let the host
  reconnect with backoff. Proposed: leave it, since only the plugin knows what it must fetch
  again after a gap.
