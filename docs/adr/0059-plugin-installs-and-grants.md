# 0059: Installing plugins and keeping the user's grants

- Status: accepted, amended by [ADR 0063](0063-panel-role-and-achart-ui.md) (the screens measure their text with `achart-ui`), [ADR 0071](0071-compiled-module-cache.md) (an install compiles the plugin ahead of the next launch), [ADR 0074](0074-developer-control-channel.md) (a developer tool's install opens a labelled prompt that ignores early clicks and never offers live orders), [ADR 0079](0079-changing-a-loaded-plugins-grants.md) (a review applies to the loaded plugin at once) and [ADR 0104](0104-where-a-plugins-keys-go.md) (a plugin also asks for more when it adds a server to a key or changes the key's kind), and by its own [amendment](#amendment-removing-a-bundled-plugin-keeps-the-users-work-693) (removing a bundled plugin keeps the user's work) and [the one after it](#amendment-a-page-for-each-plugin-921) (a page for each plugin)
- Date: 2026-12-10
- Issue: #59

## Context

[ADR 0023](0023-open-app-and-desktop-host.md) puts plugin installs and the trust screens, the
permission prompt and the plugin manager, in `achart-desktop`. `achart-host` already enforces
what a plugin may do with `Grants`, built from the manifest and what the user approved
([ADR 0020](0020-grants-and-typed-refusals.md)), and left keeping the approvals to the app.
DESIGN §8 says the user approves a plugin's permissions when they install it and may approve
only some, and that `orders: live` asks for an extra confirmation.

Four things weren't settled: where an installed plugin lives, how its approval is kept, what
happens when a new version asks for more, and how a click on a trust screen finds its button.

## Options

Where installed plugins live:

1. **A folder per plugin**, `<folder>/<plugin id>/`, holding the module and the approval, under
   a folder the app passes in. Removing a plugin removes one folder, and a file only ever holds
   one plugin's data.
2. **One folder of modules and one file of every approval.** One write changes every plugin's
   approval, so a damaged file loses them all.

How the approval is kept:

1. **A line-based text file**, one permission a line, written whole to a file beside it and
   renamed over it, as `FileStorage` writes a store. A user or a support person can read it.
2. **MessagePack**, as the manifest is. The ABI's encoder for permissions runs only in `const`,
   so the desktop would need a second encoder or a new dependency.

When an upgrade asks for more:

1. **Keep the old approval and ask again**: the plugin runs with what the user approved before,
   which `Grants::new` bounds by the new manifest, until the user answers.
2. **Grant nothing until the user answers.** Safe, but an upgrade that adds one host would stop
   a plugin that worked.
3. **Grant the new manifest's permissions.** An upgrade could then widen what the user approved.

How a trust screen hit-tests its buttons:

1. **A `Control` target in `achart-view`'s `hit_test`**, beside series rows, drawings and
   handles, so a dialog over a chart hit-tests the way the chart does.
2. **Each screen tests its own rectangles.** No change to the view crate, but a second hit-test
   for the same pixels.

## Decision

Option 1 for each.

**The folder.** `PluginFolder` installs into a folder the app passes in, such as `plugins` in
its data folder; the desktop reads no environment variable or platform folder. Each plugin has
`<folder>/<plugin id>/plugin.wasm` and `<folder>/<plugin id>/grants`. The id must name a folder
on every platform, the rule `FileStorage` applies to stores. A module copied into another id's
folder is refused when it's read, so it can't run under that plugin's grants. An install writes
the module, then the grants, each through a file that is flushed and renamed; a write that fails
removes its partial file. The grants name the module they were written for, by its length and
64-bit FNV-1a hash, and grants that name another module grant nothing. So a crash or a failed
write between the two files can't leave the new module with the old grants, or the old module
with the new ones: the plugin gets nothing until the user decides again. The hash only tells
two installs apart. It isn't a defence against tampering, since whoever can write the module
can write the grants too.

**Reading a plugin.** `PluginFile` reads a module of at most 64 MiB and its manifest, settings
schema, services and commands without running it, and refuses a module that `achart-host`
refuses. It also refuses a `net` host that isn't 1 to 259 bytes of lower-case ASCII letters,
digits, `-`, `.`, `:`, `[` and `]`, or that names a port no URL names it with: 0, one past
65535, one with a leading zero, or 443 on a host other than this computer, since a URL on
HTTPS's default port names no port. No request can reach such a host, since `achart-host`
compares hosts in lower case and without the scheme's default port (ADR 0022), and a host
holding a line break could show the user one server while naming another. For the same
reason it refuses a version that isn't 1 to 64 bytes of ASCII letters, digits, `.`, `-` and
`+`, since the prompt's heading shows it. Wasmtime compiles the module only when the app loads
it, or, since [ADR 0071](0071-compiled-module-cache.md), when the app compiles it into the
module cache after the install.

**The grants file** is UTF-8 text, at most 1 MiB:

```
achart-grants 1
module 48213 5f0c2e7a91d4b8c3
asked net api.example.com stream.example.com:8443
asked orders live
approved net api.example.com
approved orders paper
```

The `module` line names the module the grants were written for. `asked` lines are what the
manifest asked for when the user decided, and `approved` lines are what they allowed, in the
form `Grants::new` takes. Each line is a permission's name from DESIGN §8 and its list; `bus`
puts `|` between the topics it publishes and those it subscribes to. A file that breaks the
format is damaged, and its plugin doesn't load until the user installs it again or removes it.

**Upgrades.** A plugin asks for more when its manifest has a permission, host, secret or topic
that the `asked` lines don't, or live orders where they had paper. The plugin then keeps the
grants of its old approval, and the plugin manager lists what is new until the user reviews it.
A list that asks for nothing is never new. A new version with the same or fewer permissions
installs without asking. The prompt says whether an install replaces the same version, another
one, or one that no longer loads, and warns when both versions are semver and the new one is
older; versions that aren't semver aren't compared. A review saves with
`PluginFolder::set_approval`, which takes the `PluginFile` the user reviewed, so if another
install replaced the module since, the saved approval names the old module and grants nothing.

**Removing.** `PluginFolder::remove` refuses while a loaded plugin needs a service only this one
provides (`Bus::dependents`), and returns the plugins that turn to another provider. The plugin
manager then asks the user, and `remove_anyway` removes it. The plugin's store stays.

**Bundled plugins.** An app lists the plugins it bundles with `PluginManager::with_bundled`. The
manager draws them under "Built in", above the installed ones, with the grants the app gives
them and whether the app needs them. They have no review button, because the app decides their
grants (#596).

**The screens.** `PermissionPrompt` and `PluginManager` are plain state with a `draw` that
returns draw commands and the controls' hit shapes, laid out in a panel with fixed rules and
coloured only with theme tokens. An app can draw the models with its own widgets, and restyle
the built-in drawing with its theme, but the engine decides what they list. The prompt starts
each permission allowed, except live orders, which start as paper only. Approving with live
orders allowed opens a second screen that says they spend real money, where the user confirms
them, allows paper orders only, or goes back. Paper orders only sits where the approve button
was, and is wider, so a double-click can't allow live orders. Enter never approves, and a click
must land inside a control. The screens were first laid out by an estimate of 0.6 font sizes a
character; since #305 they are drawn with `achart-ui` and measure their text with the
frontend's shaper, so text wraps where it runs out of room and a button is as wide as its label
([ADR 0063](0063-panel-role-and-achart-ui.md)). A column that doesn't fit scrolls with the wheel
and says so. A window too small to show each row and button whole at some scroll, or a
confirmation whose text doesn't fit, shows only a note asking for a larger window, with nothing
to click, so the user can't approve what they haven't seen.

**Hit-testing.** `achart_view::Target` gains `Control(ControlId)`, which wins over handles,
drawings and series rows because a control is drawn over the chart.

## Consequences

- An app keeps its installed plugins in a folder it chooses and loads each with
  `Host::load_plugin`, passing `file.wasm()` and the `approved` list of its `approval`, or an
  empty list when `approval` is `None`. `Host::unload_plugin` unloads a removed plugin from a
  running `Host` (#518), and after a review the app passes the saved approval to
  `Host::set_approval`, which restarts the plugin's nodes and open catalog with the new grants
  ([ADR 0079](0079-changing-a-loaded-plugins-grants.md)).
- A plugin that asks for `user-hosts` needs the app to ask for the hosts with a text field and
  pass them to `PermissionPrompt::set_user_hosts`.
- `achart-host`'s grants and the order gate are unchanged: the desktop stores, shows and edits
  approvals, and the host enforces them.
- A new permission kind needs a word in the grants file, words for the prompt in `describe`,
  and an upgrade rule in `Approval::newly_asked`. Each is an exhaustive match, so the compiler
  points at all three.
- The grants file has a format version, so a later format can read this one.

## Amendment: removing a bundled plugin keeps the user's work (#693)

achart-app #73 lets the user remove any bundled plugin, even one the app marks required, and
restore it later. Removing an installed plugin with `Host::unload_plugin` takes its nodes and
series out of the graph in one undo step, so a save drops them. For a bundled plugin that loses
the user's charts: removing Candles would leave every chart without its series, and Restore
couldn't bring them back. So the host gets a second way to unload, which keeps the work.

`Host::unload_plugin_keeping` unloads the plugin as `unload_plugin` does: its catalog and palette
instance close, its services and commands leave the bus (its catalog leaves search with them),
its module goes, and it refuses in the same cases, a running shell included. The app stops the
shell with `Host::stop_shell` first. Its nodes leave the graph into `Host::unbuilt_nodes` with
their owners, settings layers and wires, through `Graph::unbuild`, as an open keeps the nodes of
a missing plugin ([ADR 0074](0074-developer-control-channel.md)). Its series stay in the graph
with their kind and settings, undrawn with `Problem::UnknownKind`
([ADR 0065](0065-series-plugins.md)). No undo step is pushed; the history's steps that touch
those nodes apply to the unbuilt entries, as they do after such an open. A save keeps both, so a
workspace saved while the plugin is removed opens with it later.

Loading a plugin, by `load_plugin`, `begin_load` or `load_series_plugin`, now builds its unbuilt
nodes back into the graph with `Graph::rebuild_unbuilt`, whichever way they became unbuilt, and
its series draw again on the next frame, without a reopen or a restart. The journal records each
node taken out and put back, so a replay matches.

A chart none of whose series can draw, because a series kind isn't loaded or a node upstream of
what they read is unbuilt, still draws its grid and axes. The window draws over it "Nothing to
draw", the missing plugin's name with "removed" if the user removed it and "missing" otherwise,
and a Restore button
(`Host::missing_plugin`). Restore reports `ShellEffect::RestorePlugin` for the app to load the
plugin again.

With the shell removed, the plain window's host bar is the only chrome left, so it always has a
Plugins button beside Shells, which reports `ShellEffect::PluginManager`. The bar has no
shortcuts of its own, so the app's plugins chord (⇧⌘X) still reaches the app's keymap with the
shell stopped. Swapping the shell back in with `Host::swap_shell` starts it with its saved
state.

The plugin manager's "Built in" rows carry what the app knows about each plugin, including how
to confirm its removal (`ConfirmLevel`), which the app picks from its own setting and from
whether it marks the plugin required. `None` removes at once and shows "Removed X" with Undo,
`Ask` turns the row into a confirmation on a highlighted band, which Enter or Remove confirms,
and `TypeName` opens a warning with the effects as a list and takes Remove, filled in
`color.danger`, only once the user typed the plugin's name exactly, in an `achart-ui` text field
that keeps its own state between draws. Enter confirms there without focus starting on Cancel, as
a confirm dialog's does, because the user has already chosen this one plugin's Remove, and for a
required plugin typed its name, which is the confirmation, as typing a repository's name is
before deleting it; Restore and Undo take it back. The manager asks with
`ManagerRequest::RemoveBundled`, `RestoreBundled` (Restore and Undo), `RestoreDefaults` and
`Install`, and the app hands it the new rows with `PluginManager::set_bundled` once it acted.

A bundled row tags a plugin that may reach the network "Network", and a click on its name opens
its page, which lists every grant in words (see the amendment for #921). The heading
carries Install… and Close, drawn as ×, and the footer the count of bundled plugins and a Restore
defaults link; the toast sits above the footer, so it stays in view however far the list
scrolls. Escape on the list closes it as Close does. The manager uses `achart-ui`'s `decorations` feature for the tags,
bold text, list dots, Restore defaults link and filled Remove button (#724).

## Amendment: a page for each plugin (#921)

A row has room for a name, a few tags and Remove. The rest had grown under the rows, and there was
no place for a plugin's log or for who made it.

**The page takes the list's place** in the card. A click on a plugin's name or on the arrow at the
row's end opens it, and the arrow at the start of the header goes back to the list, which is where
it was. Escape and the left arrow key go back too. The page shows the plugin's name, where it comes
from and its version, why the host stopped it, what it may do and what else it asks for, and its
log. Remove, Restore and Review are on it, and the question about removing a bundled plugin opens
there. For an installed plugin that others need, the app asks with `confirm_removal`, as from the
list. An installed row in the list is now one line, with its tags: "Stopped", "Asks for more", "Not
reviewed", "Paper only", "Network" or "Doesn't load". The row of a stopped one says why before its
id. The id stays, or a plugin that calls itself "Candles" could stop on purpose to hide
it. Rows are as tall as those of the bundled plugins, so the areas of two rows never overlap and
the marked row is the one a click acts on.

**The page explains no permission.** It names what the plugin may do and the servers, keys and
topics that covers, with "(this computer)" beside a local server. The permission prompt keeps its
explanations, since the user decides there.

**A name breaks so that no line reads as another.** Broken anywhere, `shop.example.com` could leave
`example.com` on a line of its own, and a plugin picks the names it asks for. A server's name or an
id breaks before a dot, and its next line starts further in. A part between two dots that is wider
than a line breaks after a hyphen, or anywhere. A line that a name goes on after ends with "…",
since `api.kraken.com` could otherwise stand alone above the rest of a longer name, and a line that
starts inside a part starts with "…" too. The prompt does the same.

**An installed plugin can have a bundled one's id.** Its page is its own, and Remove there removes
the installed one. It has no Review, since the plugin that runs under that id is the bundled one.
Logs and stops go by id, so the manager shows neither for the installed one.

**What the plugin says about itself is marked as its own.** The author and the summary come from the
manifest ([ADR 0012](0012-plugin-manifest.md)), and nobody has checked them. They stand behind a bar
under the label "Plugin says", and the bar has a least width, since a theme can give its selected
rows no mark. The label and the words are one row of the panel, which draws a row
whole or not at all, so no scroll position shows the words without the label. Their characters
follow the rule for a display name, so a claim has no line break in it. Marks can still stack on a
letter past its line, so each text that a plugin wrote draws nothing outside its own place and
covers none of the app's words. A bundled plugin has no
such block, since the app vouches for it: its page says "Built in".

**The log** is a box that scrolls on its own and starts at the newest line. The host's lines are
bold on a fill with "App" in place of a level. A plugin can write the words "Stopped: ran too long",
but its line shows its level and has no fill. Copy, or the platform's copy chord, asks the app to
put the log on the clipboard with `ManagerRequest::Copy`, and the button says "Copied" once the app
confirms with `PluginManager::log_copied` (#1111). The box lays out only the lines in view
and shows the first 400 bytes of a line, so a plugin that logs a lot can't make its own Remove slow
to reach; Copy has all of it. A box scrolled up keeps its lines in place while the plugin logs more,
and one at the newest line follows. The app gives the page the log and the
reason of a stop with `PluginManager::read_log`.

**A long name can't break the list.** A plugin's name can be 64 bytes, wider than the card. The list
cuts it with "…" where it doesn't fit, and the id under it too. The page shows both whole.

**Every button can be reached from the keyboard.** In the list, Up and Down go from plugin to plugin
and mark the row, whose Remove then has its outline as under the pointer. On a page they scroll. Tab
goes through every button, and scrolls to those out of view. Enter or Space opens the marked plugin's
page or presses the button, and going back marks that plugin again. Nothing is marked until a key is
used, and a click takes the mark away. The bar of a marked row has a least width in every theme,
since the fill alone looks like the pointer's row. The ring around a button has one too, except in
the question that asks for the plugin's name: `achart-ui` draws that one, and it is missing in a
theme with `width.focus` at 0. A log box doesn't scroll from the keyboard; Copy has all of it.

**Enter and Space do only what the screen shows they will.** If the button is scrolled out of view,
they scroll to it and do nothing else. A question in a row or on a page that a key opens scrolls into
view, from its top if it is taller than the window. Its Remove has the keyboard, with a ring, and Tab
goes between Cancel and Remove. If a click opened it, nothing has a ring until Tab is used, and Enter
presses Remove, which is filled. A question that asks for the plugin's name starts in its field, and
Tab scrolls it into view. In the question about the plugins that need this one, nothing has the
keyboard until Tab is used, and Enter does nothing.

A second Enter within the time of a double click, or a held one, does nothing. Nor does one that soon
after a click that opened a question. So Enter can't answer a question the user hasn't read, or undo
a removal.

When the list changes, the keyboard stays with its plugin, or goes to the name of the one that takes
its place, so a second Enter never removes another plugin.
