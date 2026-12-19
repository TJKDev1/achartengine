- **desktop:** `PaletteProviders` runs the palette's providers and Ask (ADR 0075): it starts
  their instances when the palette opens and stops them when it closes, sends a provider with
  no network the query once it stays unchanged for 150 ms and one with network nothing until
  the user turns on its "search as you type" or picks its "Search <name>" row, sends Ask the
  context each provider's sharing allows, drops a search answer after 1.5 seconds and ends an
  Ask with no answer after 20, and saves each provider's choices in `PALETTE_PROVIDERS`, a
  schema no screen shows. The "Sent to <name>" marker's Turn off saves the choice. (#501)
