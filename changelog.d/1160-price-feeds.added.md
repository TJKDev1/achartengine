- **core:** `Graph::stop_recording` is for a graph that nobody replays: it drops the journal and
  records none from then on (#1160, ADR 0107).
- **host:** `Logs::name_feed` names a price feed of the shared account in a log's lines, and the
  developer channel's `logs.read` gives its number as `feed`. Nothing starts a feed yet (#1160,
  ADR 0107).
