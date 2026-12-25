- **core, desktop:** `Graph::connect_view` feeds a panel's input what the app shows now, such as the
  account of the chart in front, and `Graph::disconnect_view` empties it. It makes no undo step, keeps
  what can be redone, and isn't saved, so an app calls it before each step. It goes only
  into a node whose inputs are all optional, with no outputs and no feedback edge into it.
  `Edge::is_users` tells the user's connections from it, and `Graph::user_connections_from` lists
  theirs out of a node (#1147, ADR 0108).
