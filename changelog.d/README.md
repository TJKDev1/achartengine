# Changelog fragments

Add one file here per pull request that adds a feature, fixes a user-visible bug or breaks a
public API, instead of editing `CHANGELOG.md` directly. Parallel pull requests then merge without
conflicts on `CHANGELOG.md`.

## Naming

Name each fragment `<slug>.<section>.md`:

- `<slug>` is lowercase ASCII letters, digits, `-` or `_`, starting with a letter or digit
  (usually `<issue>-<short-name>`, such as `505-palette-history`; leading issue numbers sort
  descending when assembled).
- `<section>` is one of:
  - `breaking` -> `### Breaking changes`
  - `added` -> `### Added`
  - `changed` -> `### Changed`
  - `fixed` -> `### Fixed`
  - `build` -> `### Build`

If one pull request belongs in two sections, add one fragment per section.

## Format

Write one or more Markdown bullets matching `CHANGELOG.md`'s style (`- **area:** ... (#N)`),
with continuation lines indented by two spaces and no `#` headings. Fragments are checked by
`scripts/check-prose.sh` and `typos`.

```markdown
- **desktop:** `PaletteHistoryFile` persists recent command-palette picks beside
  `preferences.toml` (#505, ADR 0075).
```

## Commands

- Validate all fragments: `bash scripts/changelog.sh check` (runs in CI's `hygiene` job and the
  `pre-commit` hook).
- Preview folding fragments into `CHANGELOG.md`: `bash scripts/changelog.sh assemble --dry-run`
- Fold fragments into `CHANGELOG.md` and remove them: `bash scripts/changelog.sh assemble`
