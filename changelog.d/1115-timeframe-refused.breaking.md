- **desktop:** `ShellEffect` has a new variant, `TimeframeRefused`, so an exhaustive `match` on it
  needs an arm. It tells the app that a shell asked for a timeframe that the chart can't change to.
  `TimeframeRefusal` says why: the source doesn't offer it, it couldn't be loaded, or it couldn't
  be loaded and a part of the change stays made (#1115).
