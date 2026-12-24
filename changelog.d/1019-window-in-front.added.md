- **host, desktop:** a panel gets no request for an order from a press that may only have brought
  its window to the front: the window has to be active for 0.3 seconds before it. The refusal is
  `OrderRefusal::WindowNotInFront`. An app without the event loop notes each input with
  `Host::with_input` and `Host::note_window_active` (#1019, ADR 0105).
- **desktop:** an app can ask whether the user meant the press it handles, with
  `Host::press_counts` for a dialog and `Host::press_counts_at_once` for the window alone, and
  whether presses count in a window at all, with `Host::presses_in`. `Host::end_presses` ends what
  the user holds down, and an app runs its own commands in
  `Host::without_input`, so the press that picked one is no answer to it (#1019).
