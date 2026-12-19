- **plugins:** two test panels for T7 (DESIGN §10). `achart-test-plugin-watchlist` is a table of
  symbols, last closes and changes built with `achart-ui`. It reads each row's bars on its own
  input port, keeps its symbols in its store, and publishes the clicked symbol on `symbol.1` with
  its link group. `achart-test-plugin-sparkline` draws a line of closes with draw commands alone
  and pans it on a drag, after which it writes how far back the line ends. Both answer to the bit natively and on wasmtime (#18, ADR 0063).
