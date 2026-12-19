- **ui:** plugins that link `achart-ui` no longer link core's float formatting and parsing or
  Unicode's case tables for it. The watchlist test panel, which still formats floats itself,
  goes from 204,612 to 189,858 bytes gzipped. A number field shows and reads the same text as
  before. A text field tells a chord from typing by comparing letters case-insensitively in
  ASCII, Latin-1, Latin Extended-A, Greek and basic Cyrillic; other scripts' letters must match
  exactly (#732).
- **lints:** `clippy.toml` disallows `f32::clamp` and `f64::clamp`, which panic when the limits
  cross and link float formatting into plugins; write `value.max(min).min(max)` (#732).
