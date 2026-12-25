- **core:** `Edge` has the variant `View`, `HostEdit` has `ConnectView` and `DisconnectView`, and
  `ConnectError` has `NotForViews` and `ViewIntoRequired`. A `match` on one of them needs arms for
  them (#1147, ADR 0108).
