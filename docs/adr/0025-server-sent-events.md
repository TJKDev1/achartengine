# 0025: Server-sent events through the host

- Status: accepted, amended by [ADR 0106](0106-live-orders-are-the-hosts.md) (at an
  exchange the app supports, a plugin reaches only the public streams)
- Date: 2026-12-03
- Issue: #172

## Context

Some feeds stream server-sent events (SSE) instead of opening a WebSocket: a `GET` whose
response stays open and carries `text/event-stream`. Each event has a type, data and an id,
and a client that reconnects sends the last id it saw in `Last-Event-ID` so the server can
resume from there. An HTTP request ([ADR 0022](0022-http-host-calls.md)) answers once, after
the whole body has come, so it can't follow such a feed. A WebSocket connection
([ADR 0024](0024-websocket-connections.md)) already delivers any number of events to a plugin,
and ADR 0022 proposed that event streams reuse them.

A browser's `EventSource` sends no headers of the caller's, but `fetch` with a streamed body
can, and many SSE APIs authenticate with a header.

## Options

How a message reaches the plugin:

1. **A new event**, `[4, event: str, data: str, id: str]`, beside Opened and Closed. The
   plugin can tell event types apart, and has the id to resume from.
2. **As Text**, with the data alone. The event type and id are lost.

Whether the request may carry headers:

1. **Yes**, checked as an HTTP request's are. A browser backend reads the stream with `fetch`.
2. **No**, as `EventSource` and WebSockets.

Who reconnects after the stream ends:

1. **The plugin**, as for WebSockets, sending the last id in a header if it wants to.
2. **The host**, with the server's `retry` delay and `Last-Event-ID`, as `EventSource` does.

Who parses the stream into events:

1. **The host.** The backend reports the bytes of the body as they come, and one parser in
   `achart-host` turns them into events, so every backend gives a plugin the same events.
2. **The backend**, which gives the host whole events. A browser backend could then use
   `EventSource`, but each backend would need its own parser with the same edge cases.

## Decision

Option 1 for each: a new event, headers checked as a request's, the plugin reconnecting, and
the host parsing.

**The call.** A new call doesn't change the other layouts, so `ABI_VERSION` stays 7.

| Call | Encoding | Answer |
|------|----------|--------|
| Event stream | `[9, url: str, headers: [[name: str, value: str], ...]]` | Pending; the events follow |

It sends a `GET`, and the call's results are the `SocketEvent`s of a connection: Opened with
the protocol `""` once the response has come, then a new event for each message, then Closed
with code 1000 and the reason `""` when the server ends the response, or a failed result.

| Event | Encoding | Ends the stream |
|-------|----------|-----------------|
| Server event | `[4, event: str, data: str, id: str]` | no |

`event` is the event's type, `message` if the server named none. `id` is the last id the
stream has set, or else the request's `last-event-id` header, `""` if neither, as
`EventSource`'s `lastEventId` is. A plugin that resumes keeps its place until the server sets
a new id. Forget closes the stream,
and a send on it is refused with Malformed, since an event stream carries nothing back.

**The checks.** An event stream passes the checks of a `GET` request, with `https`, or `http`
to localhost, and is refused while the node's read licence forbids redistribution. The plugin
may not set `accept`, which the backend sets to `text/event-stream`. It counts against
`MAX_SOCKETS_PER_NODE` with the node's WebSockets, and its events against the same unread
limits.

**Parsing.** The host parses the body as the HTML standard's event-stream format: lines end
in CR, LF or CRLF, a leading byte order mark is dropped, a line starting with `:` is a comment,
`data` lines join with line feeds, and a blank line ends an event. An event with no data is
dropped, an `id` holding NUL is ignored, and so is `retry`, since the plugin reconnects. Bytes
that aren't UTF-8 become U+FFFD. The part of an event that hasn't ended may hold at most
`MAX_UNREAD_SOCKET_BYTES`, since a longer event couldn't reach the node, so a server that never
sends a blank line fails the stream with Too large instead of filling the host's memory. That
part counts the stream's last id, since the event will carry it. An event left unfinished when
the response ends is dropped, and a response that ends before the backend reported it fails
the stream.

**The response.** The host fails the stream with Failed unless the response's status is 200
and its content type is `text/event-stream`, as `EventSource` does. A redirect fails it too,
since the backend follows none.

**The backend.** `NetBackend` gets `open_event_stream`, which takes the checked `HttpRequest`
and a `ServerEvents` and returns a `SocketId`. The backend reports the response's status and
content type, the body's bytes as they come, and the response's end through `ServerEvents`.
`close` closes an event stream as it closes a WebSocket. The rules for HTTP requests and
WebSockets hold: no redirects, no cookies, and the host's `StreamEnded` means close it.
`CannedNet` keeps each event stream as a `CannedEventStream`.

**The SDK.** `achart_sdk::host::net::event_stream(url, headers)` returns an `EventStream`,
whose `next_event` reads events as `Connection`'s does. Dropping it closes the stream.

## Consequences

A source can follow an SSE feed that needs an auth header, which `EventSource` couldn't. A
browser backend reads it with `fetch` and passes the bytes on.

The plugin sees the same events on every backend, and the parser is tested once, in the host.

A plugin that loses its stream connects again and sends `Last-Event-ID` itself. The server's
`retry` delay doesn't reach it; a plugin chooses its own.

An error response's body doesn't reach the plugin, only its status in the failure's message.
A plugin that needs the body sends an HTTP request.

## Open questions

- **Other methods.** Some APIs stream events in answer to a `POST`. Options: `GET` only; or
  add the method and body to the call. Proposed: `GET` only until a source needs more.
