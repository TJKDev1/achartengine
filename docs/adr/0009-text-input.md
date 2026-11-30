# 0009: The plugin owns the text, the host owns the input method

- Status: accepted
- Date: 2026-11-30
- Issue: #8

## Context

Plugins draw on a canvas of primitives (D5). Typing Chinese, Japanese or Korean goes through the
platform's input method (IME), which needs a native text field or an app that talks to it:
where the caret is, what is being composed, and what was committed. A plugin in a sandbox can't
reach the platform.

## Options

1. **The plugin keeps the text and draws it. The host runs the IME.** A focused plugin tells the
   host where its text field and caret are. The host places the IME's candidate window there and
   sends the plugin composition, commit and editing-key events.
2. **Native text fields laid over the canvas.** The platform does all text editing, but the
   fields look different on every frontend, sit outside the draw list's order, and have to follow
   the canvas when it scrolls or zooms.

## Decision

Option 1. The events are:

- **focus**: the plugin's text field gained or lost focus;
- **preedit**: the text being composed, with its cursor range, which the plugin draws underlined;
- **commit**: text to insert at the caret;
- **edit keys**: Backspace, Delete, arrows, Home/End, with modifiers.

While a field has focus, the plugin sends the host the field's and the caret's rectangles each
time they move. `ace-ui` wraps all of this in a `TextField` widget, so most plugin authors never
see the events.

## Consequences

- Text fields look the same on every frontend, and draw-list order holds.
- The frontend has to drive the platform IME: `winit` does this on desktop.
- Selection, clipboard and undo are the plugin's job, or `ace-ui`'s. Clipboard access goes
  through the `clipboard` permission (DESIGN §8).
