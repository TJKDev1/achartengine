# 0099: The app's last call when the session ends

- Status: accepted
- Date: 2026-12-22
- Issue: #396

## Context

When the event loop ends with windows still open, `App::exiting` and `MultiWindowApp::exiting`
give the app its last call with the host, where it saves. winit ends the loop when the user logs
off or shuts down on macOS. On Windows it passes the session's messages to the system's default
handling, so the process ends without the call, and on Linux a SIGTERM ends the process at once.
Either way the app's unsaved work was lost.

Windows asks each top-level window whether the session may end (`WM_QUERYENDSESSION`), then says
whether it does (`WM_ENDSESSION`). It *sends* both, so they reach only the window's procedure:
winit's message hook sees only *posted* messages. The process may end as soon as every window has
answered `WM_ENDSESSION`, so the save has to finish inside the window procedure, while winit owns
the app.

## Options

**Giving the call on Windows.**

1. **Pass `WM_CLOSE` down to winit from inside `WM_ENDSESSION`.** A subclass of each window marks
   the session as over and hands winit's own procedure a `WM_CLOSE`. winit calls the app's
   handler with `CloseRequested` before it returns, and the loop gives the last call for it in
   place of asking the app to close the window. winit already holds the app, so this needs no
   second pointer to it. winit also keeps a panic of the handler until the loop is back in
   control, so none crosses the window procedure; a `WM_NULL` posted after the call wakes the
   loop, which resumes the panic.
2. **Keep a pointer to the app for the window procedure.** It would alias the borrow winit holds.
3. **Post an event to the loop.** The process can end before the loop reads it.

**SIGTERM.** Leave it, as before, or catch it and end the loop.

## Decision

Option 1 on Windows, and SIGTERM is caught on Linux and macOS.

**One last call.** The loop gives the last call once, however it ends. Windows tells each
window that the session ends, and only the first gives the call. The loop then ends if the
process is still there, without another step of the graph or a second call. When a Wayland
compositor or an X server goes away, winit ends the loop too, and the app gets the call.

**A session end the user cancels.** The host leaves `WM_QUERYENDSESSION` to the system, which
answers yes at once, as Windows asks of apps. If another app or the user stops the session's end,
Windows sends `WM_ENDSESSION` with false, nothing has happened, and the app runs on. Saving
already at the question would cost the user a wait for an end that may not come.

**A save that takes longer.** Windows gives an app 5 s to answer `WM_ENDSESSION`, then shows the
user which apps hold the session's end up and lets them end it anyway or cancel. While the last
call runs, the window has the block reason "Saving your work", so that screen says why. If the
user ends the session anyway, the save is cut off, which is what an app must allow for on a power
cut too: `Host::save_workspace` writes every file beside the old one before it renames any
(ADR 0055), and a save cut off before that leaves the folder as it was. If the user cancels
there, the app has saved and closes all the same, because its last call with the host is over.

**When the app is busy.** winit can't call a handler that is already running. If Windows sends
`WM_ENDSESSION` while the app's handler is itself waiting in a system call that takes sent
messages, winit keeps the event until the handler returns, and the process may end first. The
host makes no such call for long: its file dialogs run on a thread of their own.

**SIGTERM.** A Linux session manager or `systemctl` ends a program with SIGTERM and kills it
some time later, 90 s by systemd's default. The first SIGTERM ends the event loop, so the app
gets its last call and `run_windows` returns. A second one ends the process at once, so a save
that hangs can still be stopped. The signal handler only writes a byte to a pipe, and a thread
that reads the pipe wakes the loop, because a handler may not take locks or allocate. An app
that handles SIGTERM itself keeps its handler, and one started with SIGTERM ignored goes on
ignoring it. The default comes back when the loop has ended, unless the app has set a handler
of its own by then. macOS gets the same, for a `kill` from a terminal or a script. SIGINT and
SIGHUP still end the process: they come from a terminal, where a developer wants the program
gone.

## Consequences

An app saves in one place, `exiting`, for a quit, a failure, a logoff, a shutdown and a SIGTERM.
The call must not ask the user anything, since nobody may be there to answer, and it should take
well under 5 s.

The Windows half needs three features of `windows-sys` that `achart-desktop` doesn't turn on yet:
`Win32_System_Shutdown`, `Win32_UI_Shell` and `Win32_UI_WindowsAndMessaging`. Until it lands,
logging off Windows still ends the app without its last call.
