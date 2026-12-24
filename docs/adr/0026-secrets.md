# 0026: Secrets in a plugin's requests

- Status: accepted, amended by [ADR 0104](0104-where-a-plugins-keys-go.md) (the Sign use no longer gives the key form, and the host checks each call against the servers and kind the plugin declared and the user approved for it)
  and by [ADR 0106](0106-live-orders-are-the-hosts.md) (no plugin signs, so the Sign use is removed)
- Date: 2026-12-03
- Issue: #165

## Context

A plugin lists the names of the secrets it needs in its manifest's `secrets` permission, and the
host then signs or authenticates its requests, so the plugin never sees a raw key (DESIGN §8). The requests are the HTTP requests, WebSocket connections and
event streams of ADR 0022, 0024 and 0025.

Exchanges and data vendors authenticate in a few ways. Many send a token as it is, in a header
(`authorization: Bearer ...`, `x-mbx-apikey`) or the query (`?apikey=`). Exchanges also sign
each private request with an HMAC: Binance signs the query with HMAC-SHA256 and sends it in
hex, Coinbase signs time, method, path and body and sends it in base64, and Kraken signs with
HMAC-SHA512 under a key given in base64. A WebSocket can't carry headers from a browser, so
OKX, Bybit and Coinbase log in with a first message holding the key and a signature inside
JSON.

A plugin builds its own request, so it can put a key wherever the host lets it, and a plugin
granted two hosts could send one host's key to the other. A server may also echo what it was
sent, such as an error that repeats the query, and the echo reaches the plugin.

## Options

How a plugin says where a secret goes:

1. **A list of uses on each call.** A use puts a token in a header, a query parameter or a
   marker in the body, or signs a message built from bytes and tokens with an HMAC and puts the
   signature there. The plugin sees neither.
2. **Placeholders in the strings**, such as `{secret:name}` in a header value, which the host
   replaces. A small template language with its own escaping rules.
3. **A signing call** that returns the HMAC of a message to the plugin, which builds the
   request itself. The plugin could then sign any message and send the signature anywhere it
   may reach.

Where a secret may go:

1. **Only to the hosts the user entered it for.** The app stores each secret with its hosts,
   and the host refuses a use aimed anywhere else.
2. **To any host in the `net` grant.**

Whose secrets they are:

1. **The user's, shared by name.** A source and a broker for one exchange both use
   `binance-key`, entered once, and the install grant decides which plugin may.
2. **Each plugin's own.** The same key is entered once per plugin.

Who computes signatures:

1. **The host, with RustCrypto's `hmac` and `sha2`** (`no_std`). Every app gives the same
   signatures, tested once in the engine.
2. **The app's backend**, behind a `mac` method. No new dependency, but every app implements the
   algorithms, and the engine can't test them.

What a secret may be used for:

1. **A token or a signing key.** A token may be sent as it is, or be part of a signed message.
   A signing key is only ever an HMAC key. An echo can then reveal only tokens.
2. **Anything.** A signing key sent as it is to one of its hosts could come back in an echo.

Where a value goes in a body or a WebSocket message:

1. **In place of a marker** the plugin wrote, such as `$SIG`, which must occur once.
2. **At a byte offset.** The plugin counts bytes, and an edit to its template breaks them.

How the uses reach the wire:

1. **A new last field on the four calls**, empty for none, with `ABI_VERSION` 8.
2. **A wrapper call** `[10, uses, call]`. A request then has two shapes, and a wrapper inside a
   wrapper must be refused.

## Decision

Option 1 for each.

**The uses.** The HTTP, connect, send and event stream calls each end with
`secrets: [use, ...]`, so `ABI_VERSION` is 8. The uses run in order.

| Field | Encoding |
|-------|----------|
| Insert a token | `[0, secret: str, place]` |
| Sign | `[1, key: str, key form, algorithm, message: [part, ...], encoding, place]` |
| Key form | `0` the key's UTF-8 bytes, `1` the bytes its base64 holds |
| Algorithm | `0` HMAC-SHA256, `1` HMAC-SHA512 |
| Message part | `[0, bytes: bin]` or `[1, token: str]` |
| Encoding | `0` lower-case hex, `1` upper-case hex, `2` base64 with padding |
| Place | `[0, header: str]`, `[1, query parameter: str]` or `[2, marker: str]` |

A message holds the plugin's bytes and the values of tokens, such as Bybit's API key, which its
signature covers. A hash inside a message, such as Kraken's SHA-256 of nonce and body, covers
only what the plugin knows, so the plugin computes it and passes the result as bytes.

**Places.** A header is added after the plugin's headers, and its name is checked as theirs
are; a header already set, by the plugin or another use, is refused.
A query parameter is appended to the URL's query, its value percent-encoded, and its name must
be letters, digits, `-`, `.`, `_` and `~`. A marker must occur in the plugin's body or message
exactly once, and the markers of two uses must not overlap. The value replaces its marker as
it is, without escaping for the body's format. A request takes all three, an event stream a
header or query parameter, a connect a query parameter, and a send a marker.

**The checks.** On top of the call's own checks, a use is refused if:

- the plugin's `secrets` grant doesn't name a secret it uses (Denied).
- the secret's hosts don't include the request's host, named as a `net` grant names it. A send
  goes to its connection's host (Denied).
- it sends a signing key as it is, puts one in a message, or signs with a token (Denied).
- its place doesn't fit the call, or a name or marker breaks the rules above (Malformed).
- the app has no secret by that name, a key form of base64 doesn't decode, or a token holds a
  control character, which a header can't carry (Failed).

**Failures.** A backend's error may quote the URL or the message it failed to send. The host
remembers the values it put into each call, both as they are and percent-encoded, and replaces
each in the call's failures with `<secret>` before the plugin reads them.

**The backend.** The app implements `SecretBackend`, whose `secret(name)` returns a `Secret`:
its value, whether it's a token or a signing key, and its hosts. It answers at once, since the
host builds the request during the call; an app that keeps keys in the OS keychain unlocks them
before plugins run. `Secret`'s `Debug` doesn't show the value. `CannedSecrets` holds secrets
set beforehand, for tests.

**Names.** A secret's name in a manifest follows the plugin id's rule: 1 to 64 bytes of `a-z`,
`0-9`, `.`, `-` and `_`. `StaticManifest::check` and the decoder refuse any other.

**The SDK.** `achart_sdk::host::net` gains `request_with_secrets`, `connect_with_secrets`,
`event_stream_with_secrets`, and `Connection::send_text_with_secrets` and
`send_binary_with_secrets`, which take a list of `SecretUse`s. The functions without secrets
send an empty list.

## Consequences

A source can read a vendor's API with a token, and a broker can sign orders, without either
holding a key. A browser backend can authenticate a WebSocket, which takes no headers.

A server that echoes a request can give a plugin a token, which the user entered for that
server.

It can also give back a signature of a message the plugin chose, which the plugin could then
send to another host it was granted. The exchange's own limits on a key, such as no withdrawals
and an IP allow list, are the defence there, and the app's trust screen should say so.

Signing schemes outside HMAC, such as Coinbase's ES256 JWTs or Ed25519 keys, need another
algorithm and a new `ABI_VERSION`. A token that must be transformed before it's sent, such as
HTTP Basic's base64 of `user:password`, needs the app to store the result as the token.

Every plugin built for ABI version 7 must be rebuilt.

## Open questions

- **Clearing keys from memory.** A key's bytes stay in freed memory until reused. Options: leave
  it; or zero them with the `zeroize` crate. Proposed: leave it until the app's backend exists,
  since the request the host builds holds tokens anyway.
- **Asymmetric signatures.** Options: wait; or add ES256 and Ed25519 algorithms. Proposed: wait
  for a source or broker that needs them.
