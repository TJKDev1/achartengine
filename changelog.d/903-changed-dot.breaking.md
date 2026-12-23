- **desktop:** `FormEdit::Origin` replaces `FormEdit::Reset`. The app answers it with a card beside
  `anchor`. An app without one can call `Host::set_layer_value` with `None`, which resets the field
  if the layer the form edits holds its value (#903).
