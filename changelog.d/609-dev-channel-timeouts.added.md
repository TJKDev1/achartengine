- **dev-channel:** `Client` gives up on a host that doesn't answer: the hello waits 5 seconds and
  each request 10 by default (`Client::set_timeout`), then fails with `ClientError::Timeout` and
  closes the connection, so a late answer is never read as the next request's (#609, ADR 0074).
