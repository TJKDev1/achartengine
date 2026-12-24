# 0022: HTTP requests through the host

- Status: accepted, amended by [ADR 0106](0106-live-orders-are-the-hosts.md) (a plugin reaches only
  the public endpoints of an exchange the app trades on)
- Date: 2026-12-03
- Issue: #169

## Context

The `net: [hosts]` permission gives a plugin outbound network to the listed hosts only
(DESIGN §8). A source fetches bars from an exchange's REST API, and the `secrets` calls (#165)
sign requests on a plugin's behalf, so they need a request to sign. Long-lived connections, such
as WebSockets for live feeds, come with #97. This ADR covers one-off requests.

A plugin can't open sockets, so the host sends the request. The host must check that the request
reaches only a granted host, though the app's HTTP client, not `achart-host`, parses the URL in
the end. Market data licences also limit where rows may go (ADR 0016), and a request can carry
them out of the app in its body, its headers or its URL.

## Options

Which schemes a request may use:

1. **HTTPS only**, with plain `http` allowed to localhost, where a user runs their own
   services.
2. **HTTP to any host.** A plugin could send a user's data, and the keys #165 adds to its
   requests, over plain text.

How the host checks the URL:

1. **Parse it in `achart-host`, accept only URLs that parse one way, and hand the backend the
   parts.** Parsers disagree about URLs such as `https://a.com\@b.com/` or `https://ex%61mple.com/`,
   so a check that reads one host while the client connects to another would let a plugin past
   its grant. Refusing every such URL leaves nothing to disagree about, and needs no dependency.
2. **Use the `url` crate**, which follows the WHATWG standard. A new dependency, and the app's
   client may still follow another standard.

What a request may send while the node has read licensed rows:

1. **Refuse every request while the node's record forbids redistribution**, whatever the
   request carries.
2. **Leave it to #152**, which checks sinks. A plugin with `net` would be a sink that nothing
   checks.

## Decision

Option 1 for each. Raw TCP, for feeds such as FIX, was ruled out too, since no browser backend
could offer it.

**The call.** `[6, method, url: str, headers: [[name: str, value: str], ...], body: bin]`, with
method `0` GET, `1` HEAD, `2` POST, `3` PUT, `4` PATCH and `5` DELETE. The host answers Pending,
and the result's value is an `HttpResponse`: `[status, headers: [[name: str, value: str], ...],
body: bin]`, whatever the status. The result fails only when no response came. A new call
doesn't change the other layouts, so `ABI_VERSION` stays 7.

**The checks.** `HostServices` refuses a request before the backend sees it, and its docs list
each check with the kind of refusal. The reasons behind them:

- The URL may hold only what every parser reads the same way: no user name, fragment, stray
  `%`, or host other than ASCII letters, digits, `-` and `.` or IPv6 in brackets.
- A grant names `host` for the scheme's default port and `host:port` for another, so a grant
  for `api.example.com` doesn't open its port 22.
- The headers the backend sets itself, such as `host` and `content-length`, are refused. A
  plugin that set `host` could reach a server other than its grant's.
- Every request is refused while the node's read licence forbids redistribution, or when the
  services can't tell what the node has read.

The backend gets an `HttpRequest` whose `Url` it can only read, and the URL it sends is
rebuilt from the checked parts.

**The read licence during Init.** A `PluginNode` used to fill the read licence only during
Update, so a source that fetches when it's built would always be refused. During Init the plugin
has read no rows, so the node now lends a licence that allows everything for as long as Init
runs. A node built again by `Graph::restart` starts a new plugin, so this never lets old rows out.

**The backend.** The app implements `NetBackend`, as it does `StorageBackend` (ADR 0021), and
finishes each request's `Completion<HttpResponse>` at once or later. It must follow no
redirects, so the plugin sends a new request to a 3xx's `location` and the host checks it again.
It keeps no cookies, credentials or cache that one plugin could read through another, times out
on its own clock, since the host has none (DESIGN §7), and fails a body past
`MAX_HTTP_RESPONSE_BYTES` (16 MiB) with Too large. `NetBackend`'s docs list the rest.
`CannedNet` answers from responses set beforehand and keeps what it was sent, for tests.

**The SDK.** `achart_sdk::host::net` has `get(url)` and `request(method, url, headers, body)`,
which return a `Token<HttpResponse>`.

## Consequences

A plugin that has read rows whose licence forbids redistribution can't make any request
until the node is replaced or restarted, though it may only want reference data. The record
can't tell what a request carries, so it refuses them all.

A URL with characters outside ASCII must be percent-encoded, and an internationalized host name
must be in its `xn--` form. A manifest's `net` list must be in lower case to match.

A request is at most what fits in a 64 KiB host call, and a response body 16 MiB. A plugin that
uploads more, or downloads more in one response, can't yet. The body reaches the plugin in an
Update and the plugin decodes a copy, so an app gives a plugin with `net` 32 MiB more memory
than it needs otherwise. A plugin out of memory fails its update, and the response is lost.

The fetcher test plugin covers the path through wasm: it sends a request while it's built, and
reads the response in its first update.

## Open questions

- **A bigger upload.** Options: keep the 64 KiB call limit; or let a request stream its body in
  parts. Proposed: keep it until a plugin needs more.
- **Streaming responses.** Server-sent events and chunked feeds stay open like a WebSocket.
  Proposed: they reuse the events of #97's connections ([ADR 0024](0024-websocket-connections.md)),
  in #172. Settled for server-sent events by [ADR 0025](0025-server-sent-events.md).
- **Private addresses.** A granted name may resolve to a private or loopback address, through
  the server's DNS or a rebinding attack. Options: leave it, since the user granted the name;
  or have the backend refuse a private address unless the grant names it. Proposed: leave it
  until the app's backend exists, and decide there. Settled by
  [ADR 0072](0072-desktop-network-backends.md): left, since TLS stops a rebound name.
