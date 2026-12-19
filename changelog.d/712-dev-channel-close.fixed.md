- **desktop:** the developer channel closes a connection's socket once it stops serving it, so
  a client on macOS sees the close after a refused hello. A shutdown alone now and then didn't
  reach a client's read there, which then waited on (#712, #726).
