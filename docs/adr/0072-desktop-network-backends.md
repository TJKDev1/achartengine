# 0072: The desktop host's network: blocking clients on worker threads

- Status: accepted
- Date: 2026-12-13
- Issue: #231, #232, #233
- Settles: the client crates [ADR 0053](0053-desktop-host-layering.md) left to these issues, and
  the private addresses [ADR 0022](0022-http-host-calls.md) left open

## Context

`achart-desktop` answered plugins' storage calls but had no `NetBackend`, so every HTTP request,
WebSocket connection and event stream failed (ADR 0022, ADR 0024, ADR 0025). The backend needs
an HTTP client and a WebSocket client, which are new dependencies (ADR 0053), and a TLS stack
under both.

`HostServices` checks a request against the plugin's `net` grant and puts the user's secrets
into it (ADR 0026) before the backend sees it; the backend sends it as it is. Its results go
back through a `Completion`, a `SocketEvents` or a `ServerEvents`, which hold `Rc`s into the
node's inbox, so only the event loop's thread may touch them. The loop stepped the graph only
on its timer, every `step_every`, so a response would wait up to one interval for its node.

`NetBackend`'s docs set the rules: no redirects, no cookies or credentials shared between
plugins, timeouts of the backend's own choosing, a body cap of `MAX_HTTP_RESPONSE_BYTES`, the
host's limits on what a node hasn't read, and closing a stream the host ended.

## Options

**The clients.**

1. **Blocking clients on worker threads: ureq 3 for HTTP and event streams, tungstenite for
   WebSockets.** Each is a small crate that does its I/O on the calling thread, so the host runs
   no async runtime. A thread holds each open connection.
2. **reqwest and tokio-tungstenite on a tokio runtime.** One runtime serves every connection
   from a few threads, but tokio, hyper and their dependencies more than double the host's
   dependency tree, and ADR 0053 keeps tokio out of it.
3. **hyper with a runtime of our own.** The least code from others and the most of ours.

**TLS.** rustls with ring, or with aws-lc-rs; and certificates from the operating system's
store through rustls-platform-verifier, or from a list built into the binary (webpki-roots).

**Redirects.**

1. **Follow none**, as `NetBackend` says: the plugin gets the 3xx and sends a new request,
   which the host checks against the grant again.
2. **Follow those to hosts the grant allows**, checked in the backend at each hop. The backend
   would need the grant, which `HostServices` keeps to itself, and the check would exist twice.

## Decision

Option 1 for the clients, with rustls on ring and the platform verifier, and no redirects.

**Threads.** HTTP requests run on a pool of 6 worker threads that take requests from one queue
in order. 6 is what browsers open to one host: a source pages through history one request at a
time, an app runs a few sources, and a seventh request waits for a worker rather than starting
a thread that would sit blocked on the network. The workers share one ureq agent for `https`
and another for `http`, which keep idle connections for the next request to the same server;
that holds nothing a plugin can read, since the agents keep no cookies or credentials.

Each plugin gets its share of the pool: at most 6 of its requests are in the pool's queue or
on its workers, and 128 more wait in the network for one of those to finish. Past that a
request fails with Too large: a source pages through history a request at a time, and one that
sends more than 128 at once has a bug. The pool takes requests in order, so a plugin that sends
hundreds of slow requests holds back another plugin's by at most 6, where one shared queue
would have held it back by all of them for minutes.

Each event stream gets a thread of its own for as long as it's open, because a blocking client
holds its thread for the whole connection, and each WebSocket gets two, as "Waiting for the
server and for sends" below explains. The app allows 64 such streams at once, over all plugins:
8 nodes at their `MAX_SOCKETS_PER_NODE`. Past that a connect fails with Too large. A stream the
host closed counts until its threads end, since one of them may still be resolving a name,
connecting or shaking hands, where a close can't reach it; otherwise a plugin that connects and
closes in a loop would start threads without bound.

**Waking the loop.** A worker sends its report down a channel and rings a wake, which sends an
event through winit's `EventLoopProxy`. The loop then steps at once: `Host::step` first passes
the reports on, finishing completions and reporting each stream's events, then wakes the nodes
whose links have results. A source's catalog (ADR 0067) reaches the same network under its
plugin's id, so its requests count against the plugin's share of the pool, and the app runs it
with `Host::step_catalogs` after the step, which passes on the reports too (#430). A wake that is already pending doesn't send another event, so a feed
of 1,000 messages a second costs a step per pass of the loop, not 1,000 events. Such a step
doesn't run the app's `before_step`, so a source the app wakes on a timer keeps its own pace
however fast a feed sends. If a feedback edge holds changes after it, such as a broker's fills
that came over the network, the next step runs at once, as after a step on the timer
(ADR 0042). The timer's steps go on as before.

**Limits.** A request's body is read in 16 KiB pieces and fails with Too large once it passes
`MAX_HTTP_RESPONSE_BYTES`, so the network never holds more than the cap and one piece. A
stream's thread hands the loop at most `MAX_UNREAD_SOCKET_EVENTS` messages or
`MAX_UNREAD_SOCKET_BYTES` bytes it hasn't taken, then waits, so a server that outpaces a busy
loop backs up in its socket instead of in memory. Once the loop has taken them, the host's own
limits apply, and a stream past them ends, which closes it. tungstenite refuses a message
longer than `MAX_UNREAD_SOCKET_BYTES`, which couldn't reach a node anyway, with Too large. A
WebSocket's sends that the server hasn't taken may hold 16 MiB; past it the connection fails
with Too large, as ADR 0024 asks.

**Timeouts.** The host has no clock, so these are the network's (DESIGN §7):

| Wait | Limit | Why |
|------|-------|-----|
| Resolving a name and opening a TCP connection | 10 s | A server that takes longer is down or unreachable. |
| The next bytes of a request or a WebSocket handshake | 30 s | A busy API answers within seconds. |
| A whole request | 2 min | 16 MiB arrives in about 70 s at 2 Mbit/s. |
| The next byte of an event stream | 5 min | Servers send a keep-alive comment every 15 to 60 s. |
| A quiet WebSocket before a ping | 30 s | A dead connection is found within a minute. |
| A pinged WebSocket before it fails | another 30 s | |
| The server's close frame after the WebSocket's own | 0.5 s | A server that is there answers in one round trip. |
| Dropping the network | 1 s | Each stream's thread sends its close frame. |

Name resolution for a WebSocket uses the system's resolver, whose own timeout applies.

**Waiting for the server and for sends.** A blocking read can't also wait for the plugin's
sends. At first a WebSocket's thread read with a 50 ms timeout and wrote what was queued
between reads, so a send waited up to 50 ms while the server was quiet, which a broker paid on
each order, and each open WebSocket woke its thread 20 times a second (#428).

Now a second thread only reads the TCP connection and puts the bytes in an inbox, where the
event loop puts the plugin's sends too. The WebSocket's own thread waits on the inbox with a
condition variable, so either one wakes it, and an idle connection wakes it only to ping. TLS
and tungstenite stay on that thread, above the inbox, so what rustls has decrypted is read
before the thread waits again, and no lock is held during a write.

The reader stops once 64 KiB wait in the inbox, so a server that outpaces the thread still
backs up in its socket. The connection sets `TCP_NODELAY`, since the system could otherwise
hold a small send until the server acknowledged the one before.

When the WebSocket's own thread is done, it shuts the TCP connection down and ends the reader,
which may be blocked on a server that keeps its side open and sends nothing. On macOS and Linux
the shutdown ends that read. On Windows it only refuses later reads, so the thread also cancels
the read with `CancelIoEx`, as the developer channel does for its pipe (ADR 0074). A cancel can
come just before the read it is meant for, so the thread repeats it every 10 ms until the
reader has ended, for half a second at most. If something between the app and Winsock, such as
a VPN's socket layer, ignored every cancel, the reader would stay, and count against the 64
streams, until the server sent something or closed. A read timeout would need no `unsafe` code,
but Windows leaves a socket whose read timed out in an undefined state that should be closed,
so an open connection can't read on after one.

The alternative was a non-blocking socket with `poll` on the socket and a wake pipe, on one
thread. It needs `unsafe` code to wait on Unix and again on Windows, where `WSAPoll` takes only
sockets, so the pipe would be a loopback connection. The second thread costs its stack, and is
the same code on every platform but for the one `CancelIoEx` call.

When the server closes a WebSocket, tungstenite queues the answer to its close frame and leaves
the write to the next read or flush. The WebSocket's thread flushes it before it shuts the
connection down, so the server sees a clean close (#835).

**Redirects.** None are followed, for requests, event streams or WebSocket handshakes. A 3xx
reaches the plugin as a response with its `location`, and the plugin's next request passes the
host's checks like any other, so the grant check sees each hop. An event stream's 3xx fails
in the host, as ADR 0025 says, and a handshake's fails with its status.

**TLS.** One rustls `CryptoProvider` for ring serves every connection. WebSockets share one
`ClientConfig` built on it with the platform verifier; ureq takes the same provider and the
platform verifier and builds its own `ClientConfig` from them, once per agent, since it takes
no config from outside. ring builds without a C toolchain. rustls 0.23.48 marked ring's provider
deprecated because it has no post-quantum key exchange; aws-lc-rs has one but needs CMake and
a C compiler on every platform, so ring stays until a server needs the exchange or ring gains
it. TLS 1.2 stays on, since exchanges' APIs still serve it.

rustls-platform-verifier checks certificates with the system: Security.framework on macOS, the
Windows certificate store, and the system's roots on Linux. On `wasm32` it carries Mozilla's
roots in webpki-root-certs, whose CDLA-Permissive-2.0 licence covers the certificate data;
`deny.toml` allows that licence for that crate alone. The desktop build never links it.

**Proxies.** Requests and event streams use ureq's default: the `ALL_PROXY`, `HTTPS_PROXY` and
`HTTP_PROXY` environment variables, and `NO_PROXY`. An HTTPS request through a proxy is a
`CONNECT` tunnel, so the proxy sees the host name and TLS still ends at the server. Only
`https` goes through a proxy: plain `http` reaches only localhost, and a proxy on another
machine would carry such a request, secrets and all, to its own localhost. WebSockets connect
directly, since tungstenite has no proxy support.

**Private addresses.** A granted name may resolve to a private or loopback address. The
network doesn't refuse one. Every scheme but plain HTTP and WS uses TLS, and a rebinding
attacker's private server would need a certificate for the granted name; plain HTTP and WS
already reach only localhost, which the user named.

**Shutdown.** Closing a stream, when a plugin forgets it or its node goes, sends a WebSocket's
close frame with code 1000, or shuts its event stream's agent down, which breaks off the read
wherever it waits. Dropping the network, when the host goes, closes every stream, breaks off
the requests in flight, and waits up to a second for the streams' threads to end.

On Windows ureq's shutdown leaves a read that already waits, so a closed event stream kept its
thread and its place among the 64 streams until its server sent something or 5 minutes passed
(#859). ureq's maintainer decided against a fix in ureq (algesten/ureq issue 1249 and PR 1252),
because Microsoft doesn't promise that `CancelIoEx` ends a blocking `recv`, above all through
the socket layer of a VPN or a virus scanner. For the host it is worth trying: if every cancel
fails, the stream only waits as it did before.

So on Windows an event stream's agent opens its TCP connection through a `Connector` of ours,
and the rest of the chain is ureq's. Shutting the agent down cancels the read with
`CancelIoEx`, as for a WebSocket, on a thread of its own so the event loop doesn't wait.
`Connector` is in ureq's `unversioned` module, which may change in any release, so updating
ureq may mean changing ours. HTTP requests keep ureq's connection: only quitting breaks them
off, and that doesn't wait for them.

**Response headers.** ureq gives the headers grouped by name, so a name the server sent twice
with another between them reaches the plugin with its two values side by side. Every value
and name is kept, and `NetBackend`'s docs now ask for this order. A plugin may not set
`accept-encoding`, which joins `RESERVED_HEADERS`: the network asks for no encoding, so a
server never sends a body the plugin would get compressed, and a browser sets the header
itself.

## Consequences

The host depends on ureq, tungstenite, rustls with ring and rustls-platform-verifier, which
bring 32 crates into the lock file, some only for other platforms, and runs no async runtime.
Each open stream costs a thread with its stack, and a WebSocket two; 64 WebSockets cost 128
threads.

A WebSocket's write still blocks its thread while the server takes no bytes, for up to 30 s. If
both sides send a large message and the server won't read ours until its own is sent, neither
finishes and the connection fails.

A response reaches its node within a pass of the event loop instead of at the next tick, and
the graph steps once more for each batch of reports.

The network's own logic is tested against servers on `127.0.0.1` in the test's threads,
reporting to sinks of the test's, because only `HostServices` can make a `Completion` or a
`SocketEvents`. WebSockets over TLS are tested against a server whose certificate the test's
settings trust; the platform verifier is tested only at the level of its settings, and no test
reaches the internet. The event-stream format is parsed in
`achart-host` and tested there (ADR 0025).

## Open questions

- **Proxies for WebSockets.** Options: connect directly; or open a CONNECT tunnel through the
  environment's proxy before the handshake. Proposed: directly, until a user behind a proxy
  needs a feed.
- **The system's proxy settings.** ureq reads the environment, not macOS's or Windows' own
  settings. Options: leave it; or read them through a crate per platform. Proposed: leave it.
