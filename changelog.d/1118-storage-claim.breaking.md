- **abi, host:** `HostRequest` and `HostCallKind` have a new variant, `StorageClaim`. An app with a
  host of its own answers claims by building its services with `HostServices::with_claims` and
  calling `Claims::settle` before and after each step. Without that, a claim fails (#1118).
