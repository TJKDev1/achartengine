# 0046: Versioned service contracts between plugins

- Status: accepted
- Date: 2026-12-09
- Issue: #98

## Context

DESIGN §6.1 lists a `service` role, an API other plugins call over the bus, such as symbol
search or a calendar, and §6.4 says the bus carries request and response as well as publish and
subscribe. [ADR 0029](0029-bus-and-sinks.md) built publish and subscribe and left request and
response for this issue, with a request call whose reply arrives as its result as the proposal.
Nothing let one plugin say it depends on a service another provides, so an app couldn't tell a
user that a plugin won't work, or warn before removing a plugin others rely on.

§6.5 asks for role interfaces with semver versions, and a service's messages change the way a
role's do, so a contract needs a version and a plugin that calls it needs to say which versions
it can talk to.

The manifest's layout is part of the ABI ([ADR 0012](0012-plugin-manifest.md)), so a new field
there raises `ABI_VERSION` and stops every plugin built before it from loading.
[ADR 0040](0040-settings-schemas.md) put the settings schema in a section of its own for that
reason, and [ADR 0043](0043-plugins-derive-output-schemas.md) settled that something new and
optional, which an older plugin can't use and doesn't need, leaves `ABI_VERSION` as it is.

## Options

Where a plugin declares its services:

1. **A custom section, `achart.services`**, written by the SDK at compile time as the settings
   schema is. The host reads it without running the plugin, a module without it provides and
   needs nothing, and every plugin built before it still loads.
2. **Two fields of the manifest.** One section to read, but the manifest's layout changes, so
   `ABI_VERSION` goes to 10 and every plugin must be built again.
3. **A request the SDK answers.** The host would run plugin code before the user approved the
   plugin, which ADR 0012 turned down for the manifest.

How versions and ranges are written:

1. **Strings with Cargo's rules**, `1.2.0` and `^1.2` or `>=1.2, <1.5`, parsed by a small
   parser in `achart-abi` that runs in `const`, so the SDK refuses a bad range at compile time.
   Rust authors already know the syntax.
2. **Three integers and a caret rule.** Less code, but a plugin can't ask for an exact version
   or a range across a major version.
3. **The `semver` crate.** A new dependency, which can't run in `const`, for pre-release rules
   contracts don't need.

How a request travels:

1. **Three host calls.** A call to a service is pending, and its result is the answer. A
   provider's serve call gets a result for each request, and it answers each with a respond
   call. The bus delivers requests and answers after the step, as it does messages.
2. **A pair of topics per service.** Every subscriber would see every request, nothing would
   route a request to one provider, and the `bus` permission would have to name each topic.

Who picks the provider:

1. **The host**, from the services the app installed: the highest version the need's range
   takes.
2. **The caller**, by plugin id. That ties a plugin to another's id, which a contract exists to
   avoid.

## Decision

Option 1 in each case.

**The section.** `achart.services` holds one MessagePack value:

| Value | Encoding |
|-------|----------|
| Services | `[provides: [provided, ...], needs: [needed, ...]]` |
| Provided | `[name: str, version: str]` |
| Needed | `[name: str, range: str]` |

A name follows the id rule of ADR 0012 and appears at most once in each list, a plugin doesn't
need a service it provides, and each list holds at most 64 services, since the host reads the
section from a module the user hasn't approved yet. A version is three numbers, such as `1.2.0`,
with no pre-release or build part: a contract that isn't settled stays below 1.0. A range uses
Cargo's syntax and rules, the pre-1.0 caret included, so `^0.2` takes `0.2.x` and not `0.3.0`;
`VersionRange`'s rustdoc lists the comparators. `achart-abi` has `Version`, `VersionRange` and
`Services`, and the static forms a plugin declares, and the decoder and the SDK's `const` check
apply the same rules.

**The SDK.** `compute_plugin!` and `sink_plugin!` take `services = SERVICES`, after `settings`
and before `permissions`, and `achart_sdk::host::service` has `call`, which returns a token whose
result is the answer, `serve`, which returns a `Serving` whose `next_request` gives each request
with its id, and `respond`.

**Host calls.** New tags don't change the other layouts:

| Call | Encoding | Answer |
|------|----------|--------|
| Call service | `[12, service: str, request: bin]` | Pending, then the answer as a `bin` |
| Serve | `[13, service: str]` | Pending, then a result per request, `[id, request: bin]` |
| Respond | `[14, request: id, response: bin]` | Done |

A call to a service the plugin's section doesn't list as needed, or a serve of one it doesn't
list as provided, is Denied. A call is Failed if no installed plugin meets the need, with a
message that says why. A node serves each service once, and a respond with an id no request
waits for is Malformed. A provider gets each request at the delivery after the step it was
sent in, and the caller gets the answer at the delivery after the step the provider answered
in, so a round trip takes two steps. Requests and answers count against the bus's queue, and a
provider's unread requests count against its unread limit as messages do, past which its serve
call fails. A provider holds at most 10,000 requests it hasn't answered
(`MAX_UNANSWERED_REQUESTS`), and a request past that fails.

**Resolution.** The `Bus` keeps the installed plugins' services. An app installs a plugin's,
from `read_services`, with `Bus::install_services`, which returns the needs of that plugin no
installed plugin meets, and `Bus::unmet_needs` lists every unmet need, each either missing or
incompatible, with the versions on offer. `Bus::remove_services` forgets a plugin's, and
`Bus::dependents` lists, before the app removes a plugin, each need it meets, with the
provider the need would turn to without it. Installing the same id again replaces its services,
as a hot reload does.

A need resolves to the highest version its range takes among the other installed plugins, and
two plugins with that version to the first id in byte order, so the choice doesn't depend on
the order the app installed them in. The bus resolves when the call is made and hands the
request to the first node of that plugin whose serve call still takes requests. A request
whose provider has no such node fails.

**Removal.** A provider whose serve call is forgotten, or whose node is removed, fails the
requests it hadn't answered, so no caller waits for ever.

**Services aren't permissions.** The user doesn't approve them. What a provider can do with a
request is limited by its own grants, and a request and an answer carry the licence of what
their sender held, which joins the receiver's record as a bus message's does (ADR 0029). A
plugin that provides or needs any service is journaled, since its requests and answers come
from outside the graph, and `HostServices::with_services` sets that.

**The `service` role** of §6.1 is a plugin that provides a service, rather than a role tag. A
provider runs as a node, compute or sink, so that it has an inbox and is woken when a request
arrives, and an app adds one without ports to the graph for a plugin that is only a service.
A role tag would change the manifest's layout for no message the host doesn't already have.

`ABI_VERSION` stays 9. The section is optional, and a host that doesn't know the new calls
answers them as unknown, which a plugin built before them never makes. From now on the
section's layout is part of the ABI.

## Consequences

- The test plugins `achart-test-plugin-greeter`, which provides `greeting` 1.2.0, and
  `achart-test-plugin-visitor`, which needs `^1.1` and calls it when it's built, run together
  over wasmtime. The test checks the answer reaches the visitor, that the bus reports the need
  as missing and the call is refused while no greeter is installed, and that the greeter's
  dependents list the visitor.
- A provider installed later takes the calls made after it, since the bus resolves each call
  when it's made. A request already queued still goes to the provider picked for it.
- A caller waits for an answer as long as the provider holds its request. There's no timeout,
  which would need the wall clock (§7). A caller that gives up drops its token, and the answer is
  thrown away.
- A caller's answers don't count against its unread limit, as an HTTP call's response doesn't:
  each is at most 64 KiB, the most a host call carries, and the caller decides how many calls it
  makes.
- Topics still have no versions. A message whose layout must be relied on belongs in a service.
- The bus doesn't stop an app removing a plugin others need. It reports them, and the app
  decides what to tell the user.
