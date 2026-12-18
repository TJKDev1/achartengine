- **workspace, desktop:** add share files for themes, overlays, presets, defaults, study sets,
  layouts and setups, plus desktop setup-folder reading, import preview, atomic single-undo-group
  import and export (#298, ADR 0062). `achart-workspace` adds a shared `#![no_std]` TOML-dialect
  reader/writer in `achart_workspace::toml` (reused by `achart-desktop`'s `preferences.toml`
  reader) and the format-1 share codec in `achart_workspace::share` with `about.format`,
  `about.kind`, `[needs."<id>"]` version and settings checks, a 1 MiB file cap, unknown-name
  warnings, local-field omission and untrusted theme handling. `achart-desktop` adds
  `read_share_file`, `read_setup_folder` (rejecting path traversal and symlinks, capping at 1,000
  files and 16 MiB, skipping `.wasm` and non-share files with warnings), `Host::preview_share` /
  `Host::preview_setup` (marking nodes upstream of a live broker's `LIVE_ORDERS` input, `str`
  fields on plugins with `net` or `user-hosts`, and permissioned study-set nodes),
  `Host::import_share` / `Host::import_setup`, user-folder copy helpers and export helpers.
