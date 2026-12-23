- **sdk:** the plugin macros take an optional `author` and `summary` after the `name`: who made
  the plugin, and what it does in one line of up to 120 bytes. The host reads them as
  `Manifest::author` and `Manifest::summary`, which are the plugin's own claims (#921, ADR 0012).
- **abi:** `Manifest::BLANK` and `StaticManifest::BLANK` fill in the rest of a literal, so a field
  that the manifest gains later doesn't break it (#921).
