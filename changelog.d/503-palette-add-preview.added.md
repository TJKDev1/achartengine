- **desktop:** The palette's Add rows add a plugin's node to the chart, through
  `PaletteLayer::apply_add`. A contained plugin's form previews the node while its values
  change, and Add makes it one undo step. Leaving the form, closing the palette, the undo chord
  or an edit from elsewhere abandon the preview; the app calls
  `PaletteLayer::before_outside_edit` before such an edit (#503)
