- **wasm:** `scripts/check-wasm-size.sh` and `scripts/build-web.sh` build with
  `--remap-path-prefix` (`scripts/wasm-paths.sh`), so a panic's file path no longer carries the
  build machine's home directory into a `.wasm`, and both fail if one does. The size check adds
  the shell test plugin, at 84,000 bytes gzipped, beside the watchlist panel, now at 192,000, so
  growth in the shell ABI's decoding or in achart-ui's widgets fails the engine's CI. The plugin
  guide gains a section on release profile settings, with #732's measurements (#732).
