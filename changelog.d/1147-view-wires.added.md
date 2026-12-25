- **core, desktop:** `Graph::connect_view` feeds a panel's input what the app shows now, such as the
  account of the chart in front, and `Graph::disconnect_view` empties it. It makes no undo step, keeps
  what can be redone, and isn't saved, so an app calls it before each step. It takes only an optional
  input of a node with no outputs and no feedback edge into it. `Edge::is_users` tells the user's
  connections from it (#1147, ADR 0108).
