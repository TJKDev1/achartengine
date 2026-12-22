- **desktop:** on Linux and macOS a SIGTERM, such as a session manager sends, gives the app its last
  call, `exiting`, so it can save. The app gets that call only once however the loop ends (#396,
  ADR 0099).
