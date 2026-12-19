- **desktop:** `Windows::inspect` names what drew a point anywhere in a window: a panel by its
  node and plugin with the setting that painted it, a drawing of the shell by the shell's plugin,
  and the lines between the charts, each with its tokens and their theme layers (#650, ADR 0093).
- **draw:** `inspect::tokens_on` lists a command's tokens on a step of the ladder of surfaces, as
  a panel's list is drawn (#650).
