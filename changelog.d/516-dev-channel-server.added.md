- **desktop:** `Host::open_dev_channel` opens the developer control channel: a Unix socket or
  named pipe that only the user's processes on this computer reach, a token-checked hello, at
  most 4 connections, requests answered on the event loop between steps, and an instance lock on
  `channel.lock` that gives a second host `AlreadyOpen`. Dropping the returned `DevChannel`
  closes it (#516, #517, ADR 0074).
- **dev-channel:** the crate re-exports `achart_json::Json` (#516).
