- **ui:** the icons are redrawn to stay sharp and open at 16 pixels on a screen of scale 1, in lines
  one pixel wide: `width.icon` is 1 instead of 1.5. `Icon::SETTING` is now two sliders and
  `Icon::BRUSH` a pencil. Icons in list rows and search fields are `size.icon` square instead of a
  line of text high, and every icon, and the palette and dialogs they are in, starts on whole
  layout pixels (#925).
