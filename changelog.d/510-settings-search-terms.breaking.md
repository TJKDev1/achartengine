- **abi, core:** `achart_abi::settings_schema::Field` gains `aliases` and `keywords`, and
  `achart_core::settings::StaticField` gains the same as `&'static` slices, so code that builds
  either with a struct literal adds both (#510). A field with terms encodes as 9 values instead
  of 7. One without encodes as before, so no plugin needs a rebuild.
