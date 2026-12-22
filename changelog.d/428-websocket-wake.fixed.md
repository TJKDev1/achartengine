- **desktop:** a plugin's WebSocket message goes out as soon as it's queued instead of up to
  50 ms later, and an idle WebSocket no longer wakes its thread 20 times a second (#428,
  ADR 0072).
