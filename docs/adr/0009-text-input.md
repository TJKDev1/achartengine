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
- Selection, clipboard and undo are the plugin's job, or `achart-ui`'s. Writing the clipboard
  goes through the `clipboard` permission (DESIGN §8), and a paste arrives as committed text (see
  the amendment below).

## Amendment: copy and paste through the host (#461)

A sandboxed plugin can't reach the system clipboard, so the host carries both directions, and
the two need different rules.

**Copy and cut write through a host call.** A panel puts text on the clipboard with host call
35, `[35, text: str]`, which the SDK wraps as `host::write_clipboard`. `achart-ui` already hands
the panel the selected text in `Response::copied`, so a panel passes that on.

The host takes the call only while the panel handles an Input. Without that check, a panel
granted `clipboard` could replace what the user copied elsewhere at any time. It refuses the call
as Denied without the `clipboard` permission, during an Update, a Theme or a View, from the
shell, which can't copy out (ADR 0064), and from a palette instance, whose grants drop
`clipboard` (ADR 0075). The clipboard is one of the places a licence's `export` rule covers
(ADR 0016), so the host also refuses the call while the rows the panel's node has read forbid
export, as it refuses network calls while they forbid redistribution.

**Paste needs no permission, so `clipboard` guards writing alone.** On the platform's paste
chord, the primary modifier and V, while the panel's last View reported a text area, the host
reads the clipboard and sends its text as a commit, which the field inserts as typed text. It
does the same for the shell's text field. The plugin gets no host call that reads the clipboard.
It sees the text only because the user pressed the chord with its field focused, and gets it the
way the input method commits typed text, so a grant would guard nothing that typing doesn't
already hand over. A panel without a text area gets the chord as a key, and the host doesn't
read the clipboard. So does a panel when the clipboard holds no text, or more than the 64 KiB
`MAX_PASTE_BYTES`, past which a commit could run a panel out of fuel or memory. The text goes as
it is, line breaks included, since only the field knows whether it holds one line. The
`achart-ui` single-line field turns each line break (including a CRLF pair) and tab into
a space and drops other control characters (#673).

The desktop host's clipboard sits behind `achart_host::Clipboard`, a trait with a read and a
write of text. The app's is `arboard`'s, which connects on its first use, so a host that never
copies or pastes opens no connection to the display server. On Windows `arboard` uses
`clipboard-win` and `error-code`, which are under the Boost Software License 1.0. It is as
permissive as MIT and asks for no notice in a binary, so `deny.toml` allows it for those two
crates alone, as it allows `webpki-root-certs`' licence. Tests use `MemoryClipboard`, which
`Host::set_clipboard` and the wasmtime test harness give, and never touch the machine's.
