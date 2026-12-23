- **abi:** `Manifest` and `StaticManifest` have the new fields `author` and `summary`. End a
  literal with `..Manifest::BLANK` or `..StaticManifest::BLANK`. A host built before this refuses
  a plugin that sets either (#921).
