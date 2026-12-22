- **desktop:** on Windows, closing an event stream ends its thread at once even if the server is
  silent. The thread used to stay for up to 5 minutes and count against the 64 open streams
  (#859, ADR 0072).
