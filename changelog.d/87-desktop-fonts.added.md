- **desktop:** `Host::set_fonts` supplies app fonts for layout and drawing in every window.
  The default `system-fonts` feature looks up named families from themes when the app and
  bundled Inter do not provide them. Windows without an override use the app theme before
  the window options. The demo also loads fonts named by individual charts (#87).
