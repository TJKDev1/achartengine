# 0103: Raised panels are lighter than the window in light mode

- Status: accepted, amended below: one surface for every floating panel in dark mode too (#993), and
  the lists of dropdowns and menus (#989)
- Date: 2026-12-23
- Issue: #920
- Amends: [ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md) (the light ladder of surfaces),
  [ADR 0060](0060-theme-layers-and-knobs.md) (`mix` below 0) and
  [ADR 0075](0075-command-palette.md) (the palette's surface)

## Context

The approved designs show the plugin manager, dialogs, the command palette and popovers in white
over a window that is a shade darker, `#ffffff` on `#f3f9fa`, with a soft shadow. In dark mode they
are lighter than the window too. The engine's ladder of surfaces moved every step toward the ink, so
in light mode a trust screen was a shade darker than the window (`#e9eff0`) and a dialog darker
still (`#d4dadb`), and both looked sunken.

Docked panels, the title bar and the toolbar stay a shade darker than the chart in the designs, and
those are on step 1. So the change can't be to the whole ladder.

A theme may set its own surfaces, or set a dark canvas and light ink for both modes. Its text has to
stay readable on whatever surface raised panels get.

## Options

1. **A token for each kind of panel**, such as one for trust screens beside `color.palette-surface`.
   A theme can then colour each on its own. But `color.border`, `color.divider` and other colours
   drawn on a panel are mixed from the surface of a step of the ladder, and such a token isn't one,
   so they would be mixed from another surface than the one they lie on unless the resolver learned
   to resolve every colour once more for each such token. Every light theme would have to set each
   token, and one that sets a token to a surface of its own gets no contrast check of what is drawn
   on it.
2. **Turn the light ladder back at step 2.** `color.surface-2` is already the surface of menus and
   popovers, and the designs' `--surface-raised`. Step 1 stays the docked panels', and steps 3 and 4
   go from step 2 toward the ink. Trust screens and dialogs, on steps 1 and 3 in dark mode, go to
   step 2 in light mode. The resolver and the contrast check already cover every step.
3. **Let each theme do it.** ADR 0061 said how: a theme sets the four surfaces itself. Trust screens
   would still share the docked panels' step, so they couldn't be white alone.

## Decision

Option 2. In light mode every raised panel uses `color.surface-2`, so a theme that sets it to white
has white menus, popovers, trust screens and dialogs, and everything drawn on them follows.
`Theme::raised_step` gives a host the step for the mode:

| Panel | Dark | Light |
|---|---|---|
| Docked panels, the title bar | 1 | 1 |
| Trust screens, the settings panel, the command palette | 1 | 2 |
| Menus and popovers | 2 | 2 |
| Dialogs | 3 | 2 |

`color.palette-surface` is `{color.surface-2}` in light mode and `{color.surface-1}` in dark mode, as
before.

In light mode the base writes

- `color.surface-2` as `mix({knob.canvas}, {knob.ink}, -0.04 * {knob.contrast})`;
- `color.surface-3` and `color.surface-4` as mixes from `{color.surface-2}` toward the ink, by 0.06
  and 0.1 times `{knob.contrast}`;
- `color.selected-row` and `color.track` as 8 % and 7 % washes of `{color.text}`. They were
  `{surface+1}`, which on a docked panel is now lighter than the panel. A wash is a little darker
  than whatever it lies on. Dark mode keeps `{surface+1}`.

`mix(a, b, t)` takes `t` down to -1. Below 0 it moves `a` away from `b`, and cuts the result off at
what sRGB can show. Step 2 is then lighter than the canvas under dark ink and darker than it under
light ink, so text on it has at least the contrast it has on the canvas in any theme, which a
literal white wouldn't give. AChart's canvas `#f3f9fa` gives `#ffffff`, and a warm canvas such as
`#f5f2ec` gives a warm near-white, `#fefbf5`.

Every raised panel has the plugin manager's look, which is the designs': corners of `radius.large`,
a shadow and an edge in `color.divider`. Trust screens, dialogs and the settings panel had square
corners and an edge in `color.border`.

## Consequences

- Dark mode keeps its surfaces.
- The contrast check measures text, borders and marks on steps 0 to 4, so it covers the new
  surfaces. It lays a see-through fill, such as a selected row's, over the surface it is drawn on:
  that of its step, or the palette's own for the palette's selected row. Before, it laid every fill
  over the window.
- A light theme that sets all four surfaces keeps them, and its trust screens, palette and dialogs
  are on its step 2. A theme that made step 1 white and step 2 darker, as ADR 0061 advised, should
  drop its surfaces, or make step 2 the white one.
- The base's own canvas is `#ffffff`, so there a raised panel is as light as the window, and its
  shadow and its edge set it apart. Making that canvas darker would change every chart drawn
  without a theme.
- An app that draws its own dialogs into a window does the same, with `Theme::raised_step` and
  `achart_draw::raise`.

## Amendment: one floating surface in dark mode too (#993)

Dark mode kept trust screens, the settings panel and the palette on step 1, menus on step 2 and
dialogs on step 3. Side by side in one app those were three greys. The approved designs have one
fill for everything that floats, `#172629`, over docked panels in `#0e1d20`. A theme couldn't say
that, because its step 1 coloured both the docked panels and the trust screens.

Every floating panel is now on step 2 in both modes: menus, popovers, trust screens, the settings
panel, the command palette and dialogs. Docked panels stay on step 1. A theme picks one colour for
each. Steps 3 and 4 are for what stands out on a floating panel, such as a selected row in dark mode.

The step no longer depends on the mode or on the kind of panel, so the constant `Theme::RAISED_STEP`
replaces `Theme::raised_step`, and `color.palette-surface` is `{color.surface-2}` in both modes. The
table under Decision describes light mode only.

A list opened from a floating panel has the panel's own fill, in dark mode as in light mode. Its
shadow and its edge set it apart. The same goes for a `Card`, such as the colour picker over the
settings panel. A card raises itself to step 2 from the step its view is drawn on, which
`Card::set_view_step` says, so one that opens from a docked panel isn't a step higher.

## Amendment: the lists of dropdowns and menus (#989)

The open list of a `Dropdown` or a `Menu` has the same look: corners of `radius.large`, the shadow
and an edge in `color.divider`. `space.small` separates its edge from its rows, so no row reaches a
round corner, and the hover and the selected row are filled with corners of `radius.small`. A press on
that space does nothing: it neither picks a row nor closes the list.

A list or a card opens one and a half times `space.small`, 6 px, from its control, so it doesn't cover the
control's focus ring. That gap belongs to neither: the pointer crosses it without closing the list,
and a press in it is a press outside. The shadow reaches further than the gap, 20 px above a panel
and 44 below it, and would make the control look disabled. So it leaves out the control and its
focus ring. A draw list can only clip to rectangles, so the shadow is drawn once in each of up to six
pieces around the control.

The chosen option of a `Dropdown` has a tick, in a column that every row keeps, since the selected
fill and the hover are close in many themes. The list is wider than its field when an option needs
it. The rows of a `Menu` are commands, none of which is chosen, so they have no such column.

`Popover::rect` is the list without its shadow. A host that clips a popover has to leave room for
the shadow, and it still decides by `rect` whether a press is on the list.
