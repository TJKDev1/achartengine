- **dev-channel:** the client always says that the app closed the connection when it did. It could
  report an I/O error, and on macOS it could lose an answer sent just before the close (#1008).
