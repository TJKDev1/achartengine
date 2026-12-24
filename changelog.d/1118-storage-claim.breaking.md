- **abi, host:** `HostRequest` has the variant `StorageClaim` and `HostCallKind` too. An app that
  answers claims builds its services with `HostServices::with_claims` and calls `Claims::settle`
  before and after each step (#1118).
