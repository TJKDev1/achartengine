- **desktop:** `Host::choose_share` shows the system's dialogs to open a `.achart` share file,
  open a setup folder or save a share file under a suggested name. A worker thread reads what
  the user opened with `read_share_file` or `read_setup_folder`, and the answer reaches the new
  `App::share_chosen` and `MultiWindowApp::share_chosen`. Share and folder dialogs share one
  queue, so `DialogBusy` covers both and its message now says "file dialog" (#599).
