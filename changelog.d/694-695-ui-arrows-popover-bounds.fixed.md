- **ui:** Right on a segmented control with no option chosen picks the first option instead of
  the last; Left still picks the last (#694).
- **ui:** `Ui::set_popover_bounds` lets a dropdown's or a menu's popover open past the area the
  `Ui` views. A menu in a strip one control tall, such as a shell's top bar, then opens below
  its button instead of over it. It flips above only when there's no room below (#695).
