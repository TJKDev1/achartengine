- **desktop:** `Host::set_your_defaults` edits your defaults in the preferences file and the
  workspace's copy as one undo step, and `Host::undo_with_preferences` and
  `redo_with_preferences` restore both together, leaving a field set again elsewhere as it is
  (#615, ADR 0062).
