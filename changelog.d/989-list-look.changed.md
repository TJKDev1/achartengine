- **ui:** the open list of a `Dropdown` or a `Menu` has round corners, a shadow and a faint edge, as
  cards and dialogs do. Its rows have space around them and round fills, and a long option is cut at
  its row's padding (#989).
- **ui:** lists and cards open 6 px from their control instead of touching it, so its focus ring
  stays whole, and their shadow doesn't darken it (#989).
- **ui:** the chosen option of an open `Dropdown` has a tick. The list grows past its field if an
  option needs the room (#989).
- **ui:** the shadow of a `Popover` reaches past its `rect`, so a host that clips one has to leave
  room for it (#989).
