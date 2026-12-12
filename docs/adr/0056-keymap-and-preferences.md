# 0056: Keybindings, preferences and the theme in the desktop host

- Status: accepted, amended by [ADR 0060](0060-theme-layers-and-knobs.md) (the theme setting splits into a theme, overlays and a mode, and a `ThemeStack` builds the theme), [ADR 0062](0062-layered-settings-presets-and-sharing.md) (a plugin's preferences become the user's defaults, one layer of its settings) and [ADR 0064](0064-shell-role.md) (the host reserves chords, and keys reach a focused panel or shell before the keymap)
- Date: 2026-12-10
- Issue: #61

## Context

Issue #61 asks for settings, themes and keybindings. [ADR 0023](0023-open-app-and-desktop-host.md)
splits it: the mechanism goes in `achart-desktop`, and the screens that show it go in the app.
The pieces exist. A plugin declares commands and the chords it suggests for them in its
`achart.commands` section, and `Bus::commands` lists them by plugin, but nothing matches a key
press to a chord, and [ADR 0052](0052-commands-and-shared-topics.md) leaves to #61 which binding
wins a chord two of them claim. A plugin's settings schema describes its node's settings, and
`SettingsForm` describes a form for them ([ADR 0040](0040-settings-schemas.md)), but the app has no
settings of its own and nowhere to keep any. `achart-draw` has light, dark and colour-blind
palettes ([ADR 0039](0039-theme-tokens.md)), and the window draws with the one theme the app
passed to `run`.

Five things aren't settled: which binding wins a contested chord, which key press a chord's
character matches, what the user's change to a binding records, what a plugin's preferences are
when its settings belong to each node, and what file holds all of it.

## Options

Which binding wins a chord that two of them claim:

1. **The user's change, then the app, then plugins in the byte order of their ids.** The app's
   keys stay where its manual says whatever the user installs, and the order between plugins
   doesn't depend on the order a workspace loads them in. The losers are listed, so a settings
   screen can show the conflict.
2. **The plugin loaded last.** Installing a plugin can take a key the user relies on, and the
   same workspace binds differently when its plugins load in another order.
3. **Nobody, until the user picks.** Every new conflict turns a working key off until the user
   visits the settings screen.

Which key press a chord's character matches, when Shift changes what a key types:

1. **The character the layout gives the key with no modifier held.** ADR 0052 already has a
   chord hold this character, `k` never `K`, so Shift+1 on a US layout, which types `!`, is
   `shift+1`. It holds on every layout: on a French one, where Shift and the `&` key type `1`,
   that press is `shift+&`. winit reports the key without modifiers on Windows, macOS, X11 and
   Wayland, but `KeyEvent` carries the typed key only, so it needs a new field.
2. **The character typed.** Needs nothing new, but Shift+1 is then `shift+!`, which contradicts
   ADR 0052, and a chord written `!` can never match on a US layout, where `!` needs Shift.
3. **The key's position, winit's physical key.** Doesn't depend on the layout, but names keys by
   their place on a US keyboard, so the chord `q` is the key that types `a` on a French layout.

What the user's change records:

1. **A command, or nothing, for a chord.** Each chord runs at most one command, so a change
   never makes a new conflict, and unbinding a key a plugin wants is one entry. Moving a
   command to a new chord is two entries: the new chord, and the old one unbound.
2. **A list of chords for a command.** Closer to how a settings screen lists commands, but two
   commands can then claim one chord again, and the rule above has to run on the user's own
   changes.

What a plugin's preferences are:

1. **The settings each new node of the plugin starts with.** A node keeps its own settings in its
   description, which a workspace saves (ADR 0008), so the preferences don't change running
   nodes and replays don't depend on them.
2. **Settings every node of the plugin shares.** A change would rebuild every node of the
   plugin, and two SMAs of different periods would need a second mechanism.

The file:

1. **A subset of TOML**, as theme files are (ADR 0039): `version = 1`, then an `[app]` section
   with the app's settings, a `[keys]` section with the user's changes, and a
   `[plugin."<id>"]` section for each plugin. The user can read and edit it, and its
   reader and writer take about 400 lines.
2. **The store file format of `FileStorage`** with MessagePack values. Its code exists, but the
   user can't read the file, and a keybinding file is one users edit by hand.
3. **JSON, as `workspace.json` is.** The parser is in `achart-workspace`, which ADR 0053 keeps
   out of the host until workspaces (#56).

## Decision

Option 1 in each case.

**Keybindings.** The app declares its commands as a `Commands`, the type a plugin's section
decodes to, so its keys and the plugins' are listed and matched alike. `Keymap::new` takes the
app's commands, `Bus::commands` and the user's `KeyOverrides`, and gives the chord of each
binding, with who bound it, and the declared bindings that lost their chord. A chord the user
bound to a command that is gone, as when its plugin was removed, runs nothing rather than going
back to the declared binding the user replaced. The app builds the keymap again when it loads or
removes a plugin or the user changes a key.

`Keymap::press` matches a key going down, not a repeat or a release, so holding a key runs its
command once. The modifiers must be the chord's exactly, and a chord's character matches
`KeyEvent::unmodified`, the key the layout gives with no modifier held, which the input
translator reads from winit's `key_without_modifiers`. A platform winit doesn't report it on
gives the typed key there, so a character matches in either case, for Shift+`K` and Caps Lock.
On a match, a plugin's command goes to `Bus::invoke` with no point, and the app's command is
returned for the app to run.

**Preferences.** `Preferences` holds the app's settings, the settings a new node of each plugin
starts with, and the key overrides. The app describes its settings with a `SettingsSchema`, as a
plugin does, and `Preferences::pages` gives the app's `SettingsForm` followed by each plugin's, by
id, for one settings screen. Reading a value checks it against the schema the app or plugin has
now: a saved setting that no longer fits, such as a period past a range a newer plugin narrowed,
gives the default, and one the schema dropped is left out, so what the host passes to a node
always passes `check_settings`. Saving checks the settings first and refuses those that don't
fit.

Each change writes the whole file to one beside it, flushes it to disk and renames it over the
old one, as `FileStorage` does, so a crash leaves the old preferences or the new ones. Saving
also refuses a chord or id the file can't hold, so what is saved reads back.

The user edits the file by hand, so a mistake costs the line it's on. `Preferences::open` leaves
out each line that doesn't read, such as a typo, a key given twice or bytes that aren't UTF-8,
reads the rest, and lists the lines it left out with what each should have been. A section
header that doesn't read costs the lines under it. The app shows the list, since the next save
writes the file without those lines. Only three things refuse the whole file and leave it
alone: an error reading it, a file over 1 MiB, and a version line other than `version = 1`,
which another version of the app wrote and this one can't know the meaning of. An app that
carries on then starts from `Preferences::empty`, whose first save replaces the file.

In `[keys]`, each name is a chord written as `control+shift+k`: the modifiers in the order
`control`, `alt`, `shift`, `meta`, then a named key such as `page-up` or the character. Each value
names the command, `app/<command>` or `plugin/<plugin>/<command>`, or is `""` for nothing. Ids
can't hold a `/`, so the value reads one way only.

**The theme** is an app setting. `APPEARANCE` is a settings group with a `theme` choice of the
palettes by name, which the app puts in its schema, so the theme is saved and shown like any
other setting, and `palette` reads it. `App::theme` gives the window the theme to draw with,
read before each frame, so a switch takes effect on the next frame without running a node, as
ADR 0039 has it. Passing the theme's lengths to panel plugins (#200) waits for the panel role.

## Consequences

- The app still has to build the screens: the settings pages, a list of commands with their
  chords and the conflicts from `Keymap::shadowed`, and the dialog that records a chord.
- A plugin can't learn which chord runs its command, since the user may change it. A menu shows
  the chord from the keymap.
- The file holds no workspace state. Which panes, charts and nodes a workspace has, and each
  node's settings, are in `workspace.json` (#56).
- `achart-draw`'s `KeyEvent` has an `unmodified` field, which breaks code that builds one.
- A chord names a key by what it types on the user's layout, so a plugin's suggested chord such
  as `shift+/` is a different key on a German layout, or none. The user rebinds it.
- AltGr is Control+Alt on Windows, so `@` on a German layout, AltGr+Q, is `control+alt+q`.
- A key the keymap matches runs its command only. An app that wants the key to reach a chart too
  passes it on itself.
- `achart-desktop` uses `achart-abi`'s `Settings`, which `achart-host` doesn't re-export, as it
  uses its `HostError` (ADR 0053).
