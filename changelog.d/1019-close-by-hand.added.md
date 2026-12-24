- **desktop:** an app can close a whole position at a broker on paper with `HandOrder::Close`, whose
  size the host takes when the order goes out, and remove a stop with `Host::remove_stop` once the
  user has said so. `Host::has_unknown_hand_order` says whether the outcome of an earlier order is
  unknown (#1019, ADR 0105).
