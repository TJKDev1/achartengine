- **draw:** `WeightToken` gains `Label`, so a match on it needs another arm, and `WeightToken::ALL`
  has 4 tokens (#984).
- **ui:** `Roles` gains `row_weight`, `selected_row_weight` and `button_weight`, and `TextStyle` gains
  `Label` and `GroupLabel`. `Roles::default()` gives the weights lists and plain buttons had (#984).
