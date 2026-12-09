# 0020: The user's grants, and typed refusals of host calls

- Status: accepted
- Date: 2026-12-02
- Issue: #163

## Context

A plugin's manifest lists the permissions it asks for (DESIGN §8, [ADR 0012](0012-plugin-manifest.md)),
and the user approves them when installing it (#59). The host must refuse a host call that needs
a permission the plugin doesn't have. Storage (#164) is the first call that needs one, so the
check has to exist before it.

Two things weren't settled. The user may approve only some of what a plugin asks for, and the
plugin must then either not run or run without the rest. And [ADR 0014](0014-host-calls.md) left
open whether a refusal says why in a form the plugin can act on, or only in text.

## Options

When the user approves part of a manifest:

1. **The plugin runs**, and a call that needs a missing permission is refused. An indicator that
   caches its results in storage still draws without storage.
2. **All or nothing.** The plugin runs only with every permission it asks for. The host is
   simpler, but no plugin can do without a permission.

How a refusal says why:

1. **A string**, as ADR 0014 left it. A plugin can't tell "denied" from "the disk is full"
   without parsing English.
2. **A kind from a fixed list, and a string.** `[2, kind, message]`. A new kind needs a new
   ABI version.
3. **Kinds per call.** Each call defines its own errors. More precise, but every call adds an
   enum, and most of its kinds would repeat the others'.

## Decision

Option 1 for both questions: the plugin runs with what the user approved, and a refusal
carries a kind from a fixed list.

`achart-host`'s `Grants` holds what a plugin instance may do, and `HostServices` takes one.
`Grants::new(manifest, approved)` keeps each permission that both the manifest and the user's
approvals have, narrowed to what both allow:

- `net` hosts and `secrets` names are the ones in both lists, in the manifest's order. A list
  with nothing in both grants nothing.
- `orders` is live only if both say live, and paper otherwise. A user can let a plugin that asks
  for live orders trade on paper, but neither the plugin nor the user may mistake a paper order
  for a live one: each order's result names the mode it ran in, and the app shows "paper only"
  where the user approves the plugin and wherever its orders appear.
- A permission the manifest doesn't ask for is never granted, whatever the user approved, so the
  manifest the user reviewed bounds what the plugin can do.

`Grants::allows(needed)` checks a call's need, such as `net` with the one host it connects to,
and is true if the grants cover all of it. The default `Grants` allows nothing.

The kinds, in `achart-abi`'s `ErrorKind`:

| Tag | Kind | When |
|-----|------|------|
| 0 | Denied | The call needs a permission the plugin wasn't granted |
| 1 | Unknown call | The host doesn't know the call's tag |
| 2 | Too large | The call, or what it asks for, is past a host limit |
| 3 | Malformed | The call is empty, outside plugin memory, or doesn't decode |
| 4 | Failed | The host tried, and the I/O behind the call failed |

The Error answer becomes `[2, kind, message: str]`, and a failed call result in an Update
becomes `[id, 1, kind, message: str]`. Both changed layout, so `ABI_VERSION` is now 7.

## Consequences

A plugin can check for `Denied` and carry on without the permission, and the SDK can return the
kind to it when the first call that can be denied arrives (#164). The app must build a `Grants`
for each plugin instance from the manifest and what the user approved, and keep the approvals
itself (#59). `achart-host-wasmtime`'s test harness grants a plugin everything its manifest asks
for.

Unknown call is now told apart from malformed: a host that's older than the plugin's SDK
answers a new call with Unknown call.

The order calls don't exist yet. Whoever designs them (#166) must carry the mode in each
order's result, so a strategy never reports a paper fill as a real trade. They must also let a
plugin read its granted mode before its first order, so one built only for live trading can stop,
and give the app that mode to label the approval screen and the plugin's orders.
[ADR 0031](0031-order-ports-and-arming.md) does this with port tags and orders as datasets
instead of calls: a paper strategy can't be wired into a live broker, the `live` column of the
fills names the mode, Init carries the grant, and `Grants::orders` gives it to the app.

Adding a kind needs a new ABI version, as adding a precision or unit does (ADR 0016). Storage
(#164) needs no new kind: its quota is Too large, and a failed write is Failed.
