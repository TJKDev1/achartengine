- **draw:** `Font` gains `Resolved`, and `Font` and `text::Run` lose `Copy`. Pass a reference
  to `Theme::families`. `Resolved::Font` holds a shared vector of names (#383).
