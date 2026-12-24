- **abi:** a shell's `Item::Charts` has a `header_width`, the width of what the shell draws above the
  legend. The last-price line starts right of the header or the legend, whichever is wider. A shell
  that is rebuilt has to set the field, to `None` without a header (#968, ADR 0064).
