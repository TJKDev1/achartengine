# 0009: The plugin owns the text, the host owns the input method

- Status: accepted
- Date: 2026-11-30
- Issue: #8

## Context

Plugins draw on a canvas of primitives (D5). Typing Chinese, Japanese or Korean goes through the
platform's input method (IME). The IME needs to know where the caret is, and it reports what is
being composed and what was committed. A native text field does this itself. A plugin in a
sandbox can't reach the platform.

## Options

1. **The plugin keeps the text and draws it. The host runs the IME** and sends the plugin focus,
   preedit, commit and edit-key events.
2. **Native text fields laid over the canvas.** The platform does all text editing, but the
   fields look different on every frontend, sit outside the draw list's order, and have to follow
   the canvas when it scrolls or zooms.

## Decision

Option 1, because it keeps text fields inside the draw list, so they look and stack the same on
every frontend. The events are:

- **focus**: the plugin's text field gained or lost focus;
- **preedit**: the text being composed, with its cursor range, which the plugin draws underlined;
- **commit**: text to insert at the caret;
- **edit keys**: Backspace, Delete, arrows, Home/End, with modifiers.

While a field has focus, the plugin sends the host the field's and the caret's rectangles each
time they move, and the host places the IME's candidate window there. The host does text shaping
(DESIGN §4.2), so the plugin gets caret positions and hit-testing for its text from a host
text-measure call and needs no font data. `achart-ui` wraps all of this in a `TextField` widget, so
most plugin authors never see the events.

## Consequences

- Text fields look the same on every frontend, and draw-list order holds.
- The frontend has to drive the platform IME: `winit` does this on desktop.
- The plugin ABI needs the text-measure call.
- Selection, clipboard and undo are the plugin's job, or `achart-ui`'s. Clipboard access goes
  through the `clipboard` permission (DESIGN §8).
