# 0078: A toggle command reports its on state to the host

- Status: accepted, amended by #698 (a plugin says whether a command is enabled, disabled or
  hidden) and by [ADR 0095](0095-series-commands.md) (the host keeps the state and availability of
  the commands it derives for series)
- Date: 2026-12-19
- Issue: #509
- Amends: [ADR 0052](0052-commands-and-shared-topics.md) (a command may be a toggle, and a plugin
  says whether it is on with host call 34), [ADR 0064](0064-shell-role.md) (Installed says
  whether each toggle is on), [ADR 0075](0075-command-palette.md) (the palette marks a plugin's
  toggle as it marks the app's)

## Context

Some commands turn something on or off: the crosshair, Red up, the shell's toolbar. The app's
menus, its toolbar rail and the command palette should show whether such a command is on, as a
check mark beside "Crosshair". [ADR 0075](0075-command-palette.md) left this to #509 and marks
only the app's commands, whose state the app knows.

The menus and the rail are the shell's, drawn from the Installed message
([ADR 0064](0064-shell-role.md)), and the palette is the host's. A plugin's command reaches
every node of the plugin that handles commands ([ADR 0052](0052-commands-and-shared-topics.md)),
and the shell's own commands reach the shell. So the host has to learn, for each command that
toggles, whether it is on, and pass that to the shell and the palette.

What constrains it:

- A node runs inside a step, with a fuel budget per request (ADR 0034). The host doesn't call a
  node between steps.
- The palette builds its rows again on every key the user types, and a menu stays open while
  steps run. The mark has to follow a change that happens while either is open, such as a
  chord that turns the crosshair off.
- A plugin may trap, run out of fuel or answer with an error. A mark it reported before that
  must not outlive it, and its failure must not reach the menu or the palette as anything but
  a missing mark.
- Under `ABI_VERSION` 11 layout changes still gather before the ABI is published (DESIGN §6.5).

## Options

How a command says it's a toggle:

1. **A fourth flag, `8` toggle,** in the command's metadata (ADR 0075). The section is read before
   the plugin runs, so the install screen and the settings screen can show a toggle as one.
2. **Any command the plugin reports a state for.** Nothing to declare, but the host can't tell a
   toggle from a command until the plugin runs, and a typo in a report creates a toggle.

How the host learns the state:

1. **The plugin pushes it.** A host call, `[34, command, on: bool]`, which a node makes during a
   step, or the shell during a message, when the state changes. The host keeps the latest
   report of each command and reads it whenever it builds a menu list or a palette row.
2. **The host pulls it** with a new request when it lists commands. The host would call a node
   between steps, or wait for the next step, every time the palette builds rows, which is every
   key typed. Each call spends fuel from a budget set for a step, and N nodes of a plugin give
   N answers. A menu that stays open shows the state from when it opened, unless the host asks
   again every frame.
3. **A topic per toggle on the bus.** The plugin would need `bus` to publish, and the state would
   be a message any subscriber could read, for something only the app shows.

Where the app's own toggles come from:

1. **The app pushes them too,** with `Host::set_app_command_state`, which the host keeps beside
   the plugins' reports and sends the shell when it changes.
2. **The app passes them in each list call.** The app knows them, but the host would need the
   app at every point it builds a list, and would learn of a change only on the next list.

## Decision

Option 1 in each case.

**Declaring.** A command's flags gain `8` toggle. A plugin's section may carry it, alone or with
sensitive, and the app's `Commands` may carry it with any flag. A toggle runs as any command runs:
its invocation carries no state, and the plugin flips what it holds.

**Reporting.** A plugin reports with host call 34, Command state, `[34, command: str, on: bool]`,
which needs no permission. The host answers Done, or refuses it:

| Refusal | When |
|---------|------|
| Malformed | The plugin's section has no command of that id, or the command isn't a toggle |
| Denied | A catalog's or a palette instance's services make it; neither is reached by a command (ADR 0067, ADR 0075) |
| Failed | The app gave the plugin no place to keep reports |

A node may report during Init or an Update, the shell during any of its messages, and a panel
during Init, an Update or an Input. The SDK's `host::command::set_state` makes the call. A plugin
reports when the state changes and once after Init, and the SDK doesn't call it on its own, so
the cost is one host call per change, from the plugin's own fuel.

**What the host keeps.** One state per command of a plugin: the latest report from any of the
plugin's instances, held with a weak link to the instance that made it and the number of times
that instance had failed. The state is unknown, and the host shows no mark, until a report
arrives, and again once that instance is gone or has failed since: a node whose Update or
`OutputsFor` traps, runs out of fuel or answers with an error, the shell after it fails, and any
instance the app removes. A report made during an Update that then fails is gone with it. The
graph runs a node again after a failed update, and a report it makes after that holds. Installing
a plugin's commands again, or removing them, forgets its reports, since the new commands may not
declare the toggles. So a toggle whose nodes have all gone, or whose plugin isn't on a chart,
shows as unknown. Two nodes of one plugin that disagree show the later report.

The journal holds no reports. They change no node's outputs, and a replay runs no plugin of a
journaled node, so a replay reports nothing and the marks stay as they were. A developer
recording notes the call by its kind, as it notes every host call
([ADR 0074](0074-developer-control-channel.md)).

**The app's toggles.** The app marks its own toggles with the toggle flag in its `Commands`, and
sets their state with `Host::set_app_command_state(id, on)`, `None` for unknown. The host keeps
it until the app sets it again; no instance's failure clears it.

**The shell (amends ADR 0064).** Installed's command gains a sixth field, `on: bool or nil`:
whether the toggle is on, or nil for a command that isn't a toggle or whose state is unknown. The
host sends Installed again when a state changes, after the step it changed in or the call that set
an app state, so a menu or the rail that is open shows the change on its next View. A shell that
has failed, or has had no Installed yet, gets none. The shell's own toggles report with call 34
as a node's do, so the palette can mark them; the shell draws its own menus from what it holds.

**The palette (amends ADR 0075).** A plugin's command row carries the plugin's state as an app
command row carries the app's, and the palette marks a toggle that is on: first with `✓` before
its title, and since #676 with a dot at the row's end, which a screen reader hears as checked.
The host reads the states each time it builds rows, so a palette that stays open shows a change
made while it is open.

**ABI.** The toggle flag, call 34 and Installed's sixth field change layouts an older decoder
refuses, which `ABI_VERSION` 11 gathers before the ABI is published (DESIGN §6.5). `ABI_VERSION`
stays 11.

## Consequences

- The menus, the rail and the palette can mark a toggle of the app, a plugin or the shell, and
  the mark follows changes while they are open.
- Listing commands costs no plugin call and no fuel. A plugin pays one host call per change.
- A plugin that forgets to report shows no mark, and one that reports wrong shows a wrong mark
  only beside its own command.
- A toggle has one state per plugin, so a plugin whose nodes differ per chart, such as a marker
  on one chart and not another, can't show which. A state per chart would need the palette and
  the menus to know which chart they act on, which they don't yet.
- Implementation: #509, in `achart-abi`, `achart-sdk`, `achart-host`, `achart-desktop` and
  `achart-palette`.

## Amendment: a command that doesn't apply (#698)

A command can have nothing to act on for a while, such as the app shell's "Toggle tools" while
no tool plugin is installed. The shell's menus and rail, and the palette, still offered it, and
running it did nothing. Its plugin knows when it applies; the host and the shell don't.

**Reporting.** A plugin reports with host call 37, Command availability, `[37, command: str,
availability: 0 enabled, 1 disabled or 2 hidden]`, which the SDK's
`host::command::set_availability` makes. It may name any command in its `achart.commands`
section, a toggle or not, and the host refuses it as call 34 is refused: Malformed for a command
the section doesn't have, Denied from a catalog or a palette instance, and Failed when the app
gave the plugin no place to keep reports. Any instance that may make call 34 may make it, during
the same messages. Call 35 is the clipboard write and 36 the shell's Set chart type call of
#688, so this call takes 37.

**What the host keeps.** The latest report of each command, held as a toggle's state is held:
with a weak link to the instance that made it and its count of failures, forgotten when the
plugin's commands are installed again or removed. A command with no report that holds is
enabled. So a plugin that hides a command while it runs shows it again if it fails or goes,
which keeps a command from staying hidden for no reason anyone can see. The app's own commands
are enabled, since the app can leave a command that doesn't apply out of its
`Commands`. The desktop hides an app command named `tool.use.<plugin>` when that drawing
tool isn't loaded ([ADR 0064](0064-shell-role.md), #736).

**Who honours it.**

- The shell: Installed's command gains an eighth field, its availability, after its toggle
  state, and the host sends Installed again when one changes (amends
  [ADR 0064](0064-shell-role.md)). Its menus and rail show a disabled command greyed and leave
  out a hidden one.
- The palette leaves out every command that isn't enabled (amends
  [ADR 0075](0075-command-palette.md)).
- The host refuses to run a disabled or hidden command for the user: `Bus::invoke` with
  `InvokedBy::User` answers `InvokeError::Unavailable`, a shell's Run command for one gets
  Denied, and a chord for one of the shell's own commands is refused before the shell sees it.

The host can't draw the shell's menus, so greying and hiding there is the shell's to follow;
the refusals make sure a shell that doesn't still can't run the command. The palette leaves a
disabled command out rather than greying it, because it has no row state for a row the user can
pick that does nothing. The app's own invocations still reach a disabled command, so an undo
that runs a toggle again (#512) works after the toggle's plugin disabled it.

Disabled and hidden differ only in the menus and the rail. Both are kept, because a menu often
shows a command it can't run now, so the user learns it exists, while a rail button that does
nothing takes room.

**ABI.** Call 37 and Installed's eighth field change layouts an older decoder refuses, which
`ABI_VERSION` 11 gathers (DESIGN §6.5). `ABI_VERSION` stays 11.

- A plugin pays one host call per change, as for a toggle.
- Availability is one per command of a plugin, as a toggle's state is, so a command that
  applies on one chart and not on another can't say which.
- Implementation: #698, in `achart-abi`, `achart-sdk`, `achart-host` and `achart-desktop`.
