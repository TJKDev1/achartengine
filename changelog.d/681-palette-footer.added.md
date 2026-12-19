- **palette:** Esc clears the query, then leaves the scope, then closes; `?` or `help` lists the
  scopes; → at the end of the query opens a command's or an Add's inputs; Mod+Enter runs a
  command, a symbol or an Add and keeps the box open. The footer shows each key, in a box, only
  when it does something. `Palette::set_primary_key` names Mod, which the desktop host sets
  from the platform. (#681)
- **ui:** `Widget::KeyHint`, with the `row-parts` feature, draws keys in boxes with a label,
  and `Ui::caret` reads where a text field's caret stands. (#681)
