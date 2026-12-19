- **dev-channel:** New `achart-dev-channel` crate with what both ends of the developer control
  channel share: the hello, request, answer and error types as JSON lines, reading
  `channel.json`, and a blocking `Client` that checks the host runs as the same user before it
  sends the token, and refuses an answer line over 16 MiB (#515, ADR 0074).
