- **abi, host:** `Request` has `InitQuotes`, `HostRequest` has `QuotedEntries` and
  `ReportQuotes`, and `HostCallKind` has a kind for each of the two calls, so a `match` on them
  needs the new variants (#866, ADR 0102).
