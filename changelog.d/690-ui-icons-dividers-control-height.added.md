- **ui:** `Widget::Icon` draws a `Picture`, an `Icon` `size.icon` square in a text style's
  colour, and `Widget::icon_button` makes a quiet square button showing one. `Icon` gains a
  window's chrome and drawing tools (`PLUS`, `CLOSE`, `SUN`, `MOON`, `CHEVRON_DOWN`,
  `CHEVRON_RIGHT`, `MORE`, `EYE`, `STAR`, `CURSOR`, `TREND_LINE`, `HORIZONTAL_LINE`,
  `FIBONACCI`, `RECTANGLE`, `TEXT`, `BRUSH`, `RULER`, `MAGNET`) and `Icon::ALL`. A plugin
  links only the icons it names (#690).
- **ui:** `Widget::Divider` in a row stands upright, as tall as the row less `space.small`
  above and below, between its groups (#691).
- **draw:** the length tokens `size.control` (28 times `knob.density`), `size.icon` (16 times
  `knob.text-scale`) and `width.icon` (1.5 times `knob.weight`) (#690, #692).
