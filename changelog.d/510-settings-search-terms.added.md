- **abi, sdk, palette:** a settings field may list up to 4 aliases and 8 keywords of 1 to 32
  bytes, set with `StaticField::with_aliases` and `with_keywords`. The palette then finds a field
  labelled "Length" for `period`, and `period 21` sets it (#510, ADR 0077). Keywords rank below
  every label and alias hit, and so does an alias that equals another entry's title or, from a
  plugin, a symbol. A schema over a cap is refused with its plugin.
