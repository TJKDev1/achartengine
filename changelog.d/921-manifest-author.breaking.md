- **abi:** `Manifest` and `StaticManifest` have the new fields `author` and `summary`. End a
  literal with `..Manifest::BLANK` or `..StaticManifest::BLANK`. A host built before this refuses
  a plugin that sets either (#921).
- **abi:** a plugin's `name` can't hold any character that Unicode calls default ignorable, such as
  the Hangul filler, or a few others that show as nothing (#921, ADR 0012).
