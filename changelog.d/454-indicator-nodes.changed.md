- **indicators:** the SMA and EMA nodes run `achart-indicator-maths`. A NaN or infinite input
  counts as missing, so an EMA carries on after one, and a result too large for an `f64` is
  missing. Other values keep their bits (#454, ADR 0094).
- **indicators:** the SMA costs a plugin less fuel: about 70% less to work out 200-bar averages of
  10,000 bars again, and about 65% less for a tick of a 10,000-bar average (#454).
