# 0022: HTTP requests through the host

- Status: accepted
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

Which protocols the host offers:

1. **HTTPS and WSS only**, with plain `http` and `ws` allowed to localhost. A browser backend
   can send these with `fetch` and `WebSocket`.
2. **HTTP and WS on any scheme.** A plugin could send a user's data over plain text.
3. **Raw TCP as well**, for feeds such as FIX. No browser backend could offer it.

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

Option 1 for each. The user chose HTTPS-only.

**The call.** `[6, method, url: str, headers: [[name: str, value: str], ...], body: bin]`, with
method `0` GET, `1` HEAD, `2` POST, `3` PUT, `4` PATCH and `5` DELETE. The host answers Pending,
and the result's value is an `HttpResponse`: `[status, headers: [[name: str, value: str], ...],
body: bin]`, whatever the status. The result fails only when no response came. A new call
doesn't change the other layouts, so `ABI_VERSION` stays 7.

**The checks.** `HostServices` refuses, before the backend sees the request:

- With Malformed, a URL that isn't `https://` or `http://`, a host and an optional port, path
  and query in the characters RFC 3986 allows. It may not hold a user name, a fragment, a `%`
  that doesn't start an escape, or a host other than ASCII letters, digits, `-` and `.`, or an
  IPv6 address in brackets. The host is lower-cased.
- With Denied, plain `http` to anywhere but `localhost`, `127.0.0.1` and `[::1]`.
- With Denied, a URL whose host the `net` grant doesn't name. A grant names `host` for the
  scheme's default port and `host:port` for another, so a grant for `api.example.com` doesn't
  open its port 22.
- With Malformed, a header name that isn't an HTTP token, a value with a control character
  other than tab, and the headers the backend sets itself: `host`, `content-length`,
  `transfer-encoding`, `connection` and the rest of `RESERVED_HEADERS`. A plugin that set `host`
  could reach a server other than its grant's.
- With Malformed, a `GET` or `HEAD` with a body.
- With Denied, any request while the node's read licence forbids redistribution, or when the
  services can't tell what the node has read.

The backend gets an `HttpRequest` whose `HttpUrl` it can only read, and it shows the URL rebuilt
from the checked parts.

**The read licence during Init.** A `PluginNode` used to fill the read licence only during
Update, so a source that fetches when it's built would always be refused. During Init the plugin
has read no rows, so the node now lends a licence that allows everything for as long as Init
runs. A node built again by `Graph::restart` starts a new plugin, so this never lets old rows out.

**The backend.** The app implements `NetBackend`, as it does `StorageBackend` (ADR 0021), and
finishes each request's `Completion<HttpResponse>` at once or later. It must follow no
redirects, so the plugin sends a new request to a 3xx's `location` and the host checks it again.
It keeps no cookies, credentials or cache that one plugin could read through another, times out
on its own clock, since the host has none (DESIGN §7), gives header names in lower case, and
fails a body past `MAX_HTTP_RESPONSE_BYTES` (16 MiB) with Too large. `CannedNet` answers from
responses set beforehand and keeps what it was sent, for tests.

**The SDK.** `achart_sdk::host::net` has `get(url)` and `request(method, url, headers, body)`,
which return a `Token<HttpResponse>`.

## Consequences

A source fetches a page of bars with one call and one token, and the host has checked where it
goes. A plugin that has read rows whose licence forbids redistribution can't make any request
until the node is replaced or restarted, though it may only want reference data. The record
can't tell what a request carries, so it refuses them all.

A URL with characters outside ASCII must be percent-encoded, and an internationalized host name
must be in its `xn--` form. A manifest's `net` list must be in lower case to match.

A request is at most what fits in a 64 KiB host call, and a response body 16 MiB. A plugin that
uploads more, or downloads more in one response, can't yet.

The fetcher test plugin covers the path through wasm: it sends a request while it's built, and
reads the response in its first update.

## Open questions

- **A bigger upload.** Options: keep the 64 KiB call limit; or let a request stream its body in
  parts. Proposed: keep it until a plugin needs more.
- **Streaming responses.** Server-sent events and chunked feeds stay open like a WebSocket.
  Proposed: #97's connections cover them.
