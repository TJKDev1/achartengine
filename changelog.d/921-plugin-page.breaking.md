- **desktop:** `RowState::Ready` has the fields `author`, `summary` and `network`, and
  `ManagerRequest` has `Copy`, with the log for the clipboard. Installed plugins have one line in the
  plugin manager's list, and their permissions and Review are on the plugin's page. An app calls
  `read_log` after an input that asks for a redraw and after each step while the manager is open,
  and puts `Copy`'s text on the clipboard (#921).
- **ui:** `TextStyle` has the variants `Title`, `Code` and `DangerTag`, so a `match` over it needs an arm for each
  (#921).
