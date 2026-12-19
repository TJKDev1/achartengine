- **dev-channel:** `Client` gives up on a host that doesn't answer. The hello waits 5 seconds and
  each request 10 by default (`Client::set_timeout`). A request that runs out fails with
  `ClientError::Timeout`, and the client then closes the connection, so a late answer is never
  read as the next request's (#609, ADR 0074).
