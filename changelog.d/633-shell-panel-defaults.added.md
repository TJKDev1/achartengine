- **desktop:** `Host::set_preferences` hands the host the preferences file, so a panel a shell
  opens takes the workspace's copy of your defaults in the same undo step, as other adds do. The
  app calls it when it opens the file and after it changes the file outside the host; the host's
  own edits of your defaults keep its copy up to date (#633).
