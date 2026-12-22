# 0095: The host derives a series' commands from its settings schema

- Status: accepted
- Date: 2026-12-22
- Issue: #467
- Amends: [ADR 0065](0065-series-plugins.md) (a series still declares no commands, and the host
  makes some for it; `Host::show_chart_type` is now `Host::set_command_chart`),
  [ADR 0075](0075-command-palette.md) (a series' setting row writes the own layer that wins),
  [ADR 0078](0078-toggle-command-state.md) (the host keeps the state and availability of these app
  commands)

## Context

The app wants every action on a plugin to be a command in the palette, with a chord the user can
change (achart-app #47). For the bundled series that means actions such as switching candles between
hollow and filled. [ADR 0065](0065-series-plugins.md) gives a series no commands and refuses every
host call it makes, so a command can't reach one as it reaches a node.

A series is a function of its settings, its rows and the frame. It keeps no other state, so anything
a user does to one is an edit of its settings. The palette already lists those settings for each
series on the chart and sets them with `Host::set_layer_value` (#652, #710). A setting row can't be
bound to a chord, though: it names one series by id, and a chord has to mean the same thing on every
chart.

## Options

1. **The series declares commands in its `achart.commands` section**, each with the setting it
   changes. The author picks the titles and default chords. The section needs a new field for the
   edit, which raises or extends the ABI, and it repeats what the schema says, so the two can
   disagree. A native series has no section and would need another way.
2. **The host derives commands from the settings schema**: a toggle for each bool, and a step to the
   next option for each choice or line style. It covers native series and every plugin already built, with no
   change to the ABI. The author can't pick a title or a default chord.
3. **Series actions stay with the app.** The app would write a command for each setting of the series
   it knows, and a series the user installs would have none.

## Decision

Option 2. A series' settings are all a command could change, and the schema already has the label,
the options and the search terms ([ADR 0077](0077-search-terms-for-settings.md)). `ABI_VERSION` stays
11, and neither the manifest nor `series_plugin!` changes.

**Which commands.** `Host::series_commands` goes through the settings of each loaded series kind and
lists an app command for each one with a next value: a bool, a choice of at least two options, or a
line style. A colour, a number, a text or a column has no next value, so it stays a setting row.

The id is `series.<kind>.<setting>`, such as `series.chart.candles.hollow`, and the title is the
kind's name and the setting's label, such as "Candles: Hollow up candles". A stepping command's
title ends in "(next)". Every command is undoable, and a bool's is a toggle. The app adds the list to its own
`Commands`, as it adds `Host::chart_type_commands`, so the palette, the shell's menus and the keymap
treat them as any app command. None has a default chord; the user binds one, or the app ships one.

A command whose id or title is longer than ADR 0052's 64 bytes is left out, and so is the second of
two settings that spell the same id. Their setting rows still work.

**Which series.** The app names the chart the user works in with `Host::set_command_chart`, and the
series the user selected or last clicked with `Host::set_command_series`. A command acts on that
series if it is of the command's kind and on the chart, and otherwise on the first series of the
kind there, in the graph's order. That is the rule that picks a chart's price series in ADR 0065. A
command changes one series, never all of the kind, because a user who set one of three lines dashed
wants the other two left alone. To change them all, the user edits the chart's layer in the settings
form.

`Host::show_chart_type` becomes `Host::set_command_chart`, since the chart-type marks and these
commands follow the same chart.

**The edit.** `Host::run_series_command` gives the setting its next value in the series' own layer
([ADR 0062](0062-layered-settings-presets-and-sharing.md)) with `set_layer_value`, so it is one undo
step and a reset in the form takes it out again. The next value follows the one the series shows,
whichever layer that came from. If the series' own layer for the chart's symbol or timeframe sets
the field, the edit goes there, because that layer would hide a value written below it.
`Host::set_series_value` makes this edit, and the app uses it for the palette's series rows too, so
a row and a command never write different layers.

A line style that holds a theme token such as `{dash.series-1}` counts as solid, so the first press
gives dashed. Stepping never returns to the token; undo and the form's reset do.

**State and availability.** The host works both out from the graph when it lists commands, so a mark
follows an undo and an edit in the form. A toggle is on when the series the command would act on has
the setting on. A command is disabled when the command chart has no series of its kind, or when the
field's `when` doesn't hold, and hidden when no loaded kind has the setting. As ADR 0078 says, the
palette leaves out both.

**Hollow candles.** `chart.candles` had no single setting for this: a hollow candle was an `up_body`
of `#00000000`. It gains the bool `hollow`, off by default, which leaves the up bodies unfilled and
keeps the colour for when it is turned off. A theme whose `color.candle-up-body` is see-through
still draws hollow candles with the setting off, and so does an `up_body` the user made see-through.

The settings version stays 1, because a new field with a default needs no migration step. Opening a
workspace saved before the field adds the default to its candles, which marks the workspace as
unsaved, and the series reads a missing `hollow` as off. `chart.line` gets its command from the line
style it already has.

## Consequences

- Every bool, choice and line style of any series is a bindable command, including those of series
  plugins that know nothing of commands.
- An author who wants an action to be a command makes it a bool or a choice. An action that sets
  several settings at once has none; that would need option 1, whose section could later add to
  these commands.
- A series with many choices lists as many commands. The `>` scope shows them after the ones the
  user picks often.
- Renaming a setting changes its command's id, and the user's chord for it stops working, as when a
  plugin renames a command.
- The app must ask for the list again when it loads, reloads or unloads a series plugin.
- Implementation: #467, in `achart-desktop` and `achart-market-series`.
