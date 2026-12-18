# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

Nothing has been released yet, so this section covers everything up to the first release.

### Breaking changes

These change a public API or the plugin ABI. Only code written against `main` is affected.

- **draw, abi, desktop:** add shell swapping, the plain-window host bar, and host-reserved chords
  (#333, ADR 0056, ADR 0064). `achart_draw::input::NamedKey` gains `F1` through `F12` (encoded on
  wire tags `18` to `29` in `achart-abi`, mapped in `achart-frontend-wgpu`, `achart-desktop` and
  `web/package`), and `achart_desktop::ShellEffect` gains `ShellChanged(ShellChoice)` and
  `Reserved { window, action }`; exhaustive matches on `NamedKey` or `ShellEffect` need the new
  arms. `achart-desktop` adds `SHELL`, `SHELL_SETTING`, `shell_field`, `ShellChoice`,
  `ShellContext`, `ReservedAction`, `ReservedChords`, `default_shell_chord`, `Host::swap_shell`,
  `Host::stop_shell`, `Host::restart_shell`, `Host::reset_shell_layout`, `Host::save_shell_state`,
  `Host::installed_shells`, `Host::shell_choice`, `Host::uses_shells`, `Host::shell_states`,
  `Host::shell_state`, `Host::set_shell_states`, `Host::set_shell_state`,
  `Windows::set_reserved_chords`, `Windows::reserved_chords`, `Windows::set_shell_chord`,
  `Windows::set_primary_modifier`, `Windows::open_shells_menu`, `Windows::shells_menu_open` and
  `Windows::title_bar_shells_rect`. Swapping shells saves the running shell's state into the
  session map, stops it, and starts the chosen shell with its saved state or `None`, then sends
  Theme and Installed. A failed shell, `"None"` picked by the user, or the escape hatch
  (`Ctrl+Shift+F12` by default, the title-bar `Shells` entry, or `open_shells_menu`) shows the
  plain window with its `achart-ui` host bar on surface step 1 (tabs for charts and each panel,
  recovery actions when failed, and a `Shells` menu); apps that never enable shells keep the plain
  window without the bar. Save, settings, panic and shell escape chords are intercepted before any
  shell sees key input.

- **desktop:** `WorkspaceError` gains `Newer { version: u64 }`, returned by `Host::open_workspace`
  when `workspace.json` has a format version above `FORMAT_VERSION` (#479). Version 0, missing or
  non-integer versions, and non-JSON files stay `WorkspaceError::Read`, so apps can leave a newer
  workspace folder untouched and set a damaged file aside. Exhaustive matches on `WorkspaceError`
  need the new arm.

- **abi, sdk:** manifests may carry an optional short display name as a 6th field in
  `achart.manifest` (`[abi_version, id, version, roles, permissions, name: str]`), while unnamed
  manifests keep the 5-field encoding under ABI version 11 (#444, ADR 0012). `Manifest` gains
  `name: Option<String>` and `display_name(&self) -> &str` (falling back to `id`), `StaticManifest`
  gains `name: Option<&'static str>` and `with_name`, and `achart_abi::manifest` exports
  `MAX_NAME_LEN` (64 UTF-8 bytes) and `valid_name` (rejecting empty strings, leading or trailing
  whitespace, control characters, line or paragraph separators, bidirectional control and invisible
  format characters, and bare or whitespace-following joiners and variation selectors identically
  at compile time and decode time). `compute_plugin!`, `sink_plugin!`, `tool_plugin!`,
  `series_plugin!`, `panel_plugin!` and `shell_plugin!` accept an optional `name = "..."` clause
  after `id`. Struct literals building `Manifest` or `StaticManifest` need the new `name` field.

- **host:** `LogLine` gains `step: Option<Timestamp>`, carrying the time of the step the plugin
  wrote the line in (`Context::now`, or the time passed to `PluginCatalog::update` /
  `PluginPalette::update`), and `None` when written outside a step such as during Init,
  `OutputsFor`, or a panel, shell or tool message (#263, ADR 0034). Struct literals building
  `LogLine` need the new field.

- **ui, desktop:** add `Table` and `Menu` widgets and `Cursor::ResizeLeftRight` (#460, ADR 0063).
  `Widget` gains `Table(Table<'a, M>)` and `Menu(Menu<'a, M>)`, and `Cursor` gains
  `ResizeLeftRight`; exhaustive matches on `Widget` or `Cursor` need the new arms (updated in
  `achart-desktop` and the `form` test plugin). `Table` (`Widget::table`, `Column`, `TableRows`)
  pins a header row with sortable column headings (`semantic::Sort`, click and keyboard sorting)
  and drag-resizable column edges (`Cursor::ResizeLeftRight`), virtualizes body rows so off-screen
  rows are never laid out or drawn, and supports keyboard row selection, mouse-wheel scrolling and
  touch drag-to-scroll. `Menu` (`Widget::menu_button`, `Widget::context_menu`, `MenuTrigger`,
  `MenuItem`, `MenuAction`) opens from a button or secondary click onto the panel's popover
  surface (step 2), clamps inside the viewport, supports keyboard navigation while skipping
  disabled items and separators, emits `Role::Menu` and `Role::MenuItem` semantic nodes, and
  dismisses on Escape or outside clicks without passing events through.

- **core, workspace:** undo groups can carry a short human-readable label for undo menus and
  toasts (such as `"Undone: RSI period 34"`), kept across undo, redo, reload, repair and replay
  (#511, ADR 0045, ADR 0075). `Graph` adds `begin_group_with_label`, `undo_label` and
  `redo_label` (keeping `begin_group` unlabeled; whitespace is trimmed and blank strings become
  `None`; nested groups keep the outermost group's label). `Walked::Step` gains
  `label: Option<String>` and `Walked::label(&self) -> Option<&str>`, `HostEdit::BeginGroup`
  becomes `HostEdit::BeginGroup { label: Option<String> }`, and `SavedHistory::undo` / `redo`
  hold `Vec<SavedStep>` (`{ edits, label }`) instead of `Vec<Vec<SavedEdit>>`. `achart-workspace`
  version 7 writes optional `undo_labels` and `redo_labels` arrays when any step has a label and
  omits them otherwise.

- **core, draw, abi, sdk, series, market-series, host, palette:** colour settings now accept CSS
  `oklch(...)`, non-host-only engine colour tokens `{color.*}`, and a plugin's own tokens
  `{plugin/<plugin>/<token>}` beside `#rrggbb` and `#rrggbbaa`, and line-style settings accept
  engine dash tokens `{dash.*}` and `{plugin/<plugin>/<token>}` beside `solid`, `dashed` and
  `dotted` (#324, ADR 0061, ADR 0062). `StaticFieldKind::LineStyle` and `FieldKind::LineStyle`
  hold `&'static str` and `String` defaults instead of `LineStyle`; `StaticField::line_style_token`
  declares a token default. `achart-draw` adds `Color::parse`, `Paint::from_setting`,
  `Dash::from_setting`, `Dash::DASHED`, `Dash::DOTTED`, `DashPattern::DASHED` and
  `DashPattern::DOTTED`, and makes `ColorToken::from_name`, `DashToken::from_name`,
  `LengthToken::from_name` and `MotionToken::from_name` `const fn`. `achart-core` adds
  `SettingError::invalid`, and `achart-series` and `achart-sdk` export `paint_setting` and
  `dash_setting`. `check_plugin_settings` takes the plugin id, and `achart-abi`, `achart-host`
  and `achart-palette` add `check_static_for`, `encode_static_for`, `SettingsSchema::decode_for`,
  `SettingsSchema::check_for`, `Field::check_for`, `check_settings_for`, `check_entry_for`,
  `resolve_for`, `migrate_for`, `SettingsForm::new_for`, `SettingsForm::plugin`,
  `Resolved::plugin`, `FormTarget::plugin_id`, `parse_setting_value_for`,
  `parse_schema_inputs_for`, `parse_add_inputs_for` and `parse_setting_query_for` to validate
  `{plugin/<plugin>/<token>}` against the owning plugin while refusing unknown, wrong-kind,
  host-only (`{color.live}`, `{color.paper}`) and other plugins' tokens. All eight native series
  (`Line`, `Area`, `Baseline`, `Histogram`, `Candles`, `OhlcBars`, `Markers` and `VolumeProfile`)
  gain colour and line-style settings with token defaults matching their prior drawing.

- **abi:** `Response::Changes` gains an `update_again: bool` field, encoding as the 3-field
  `[1, outputs, rng]` when `false` and as `[1, outputs, rng, true]` when `true` so existing
  ABI version 11 plugins still decode with `update_again = false` (#459). Struct literals and
  exhaustive matches on `Response::Changes` need the new field.

- **draw and palette:** `ColorToken` gains `PaletteSurface`, `PaletteSelectedRow` and
  `PaletteText`, and `LengthToken` gains `PaletteRadius`, `PaletteWidth` and `PaletteRowHeight`,
  so exhaustive matches on either enum need new arms (#508, ADR 0075). `PaletteStyle` replaces
  `width: f32` with `width: LengthToken` and adds `selected_row`, `text`, `radius` and
  `row_height` token fields defaulting to the palette tokens.
- **core, abi, sdk:** `StaticSettingsSchema` gains `version`, `presets` and `steps` fields,
  `StaticGroup` gains `role`, and `StaticField` gains `importance`, `help`, `when`, `local`,
  `slider` and `unit`, with `const` builders for settings versions, group roles, importance, help
  text, `when` conditions, `.local()` / `.not_local()`, units, integer and `f64` slider ranges,
  built-in presets and migration steps (`StaticSlider`, `StaticValue`, `StaticWhen`,
  `StaticPreset`, `StaticStep`, `StaticRename`, `StaticTransform`, `StaticValuePair`) (#323,
  ADR 0062). `GroupRole`, `Importance`, `Slider` and `OutOfRange` moved to `achart_core::settings`
  and are re-exported from `achart_abi::settings_schema` and `achart_sdk::settings_schema`.
  `check_static` and the plugin macros check every rule of `SettingsSchema::decode` at compile
  time, `panel_plugin!` and command parameters refuse style groups at compile time, and
  `compute_plugin!`, `sink_plugin!` and `panel_plugin!` refuse a plugin asking for
  `Permission::Net` or `Permission::UserHosts` whose `str` setting leaves `.local()` or
  `.not_local()` unset. Struct literals building `StaticSettingsSchema`, `StaticGroup` or
  `StaticField` directly must switch to the constructors or set the new fields.
- **core:** `Graph::abandon_group` returns `Result<Walked, AbandonError>` instead of
  `Result<(), AbandonError>`, handing back `Walked::Nothing` when no group is open or the group
  had no edits, and `Walked::Step` with the take-back bytes of the group's app edits, latest
  first, when it took back edits (#498, ADR 0075). Callers must handle the `#[must_use]`
  `Walked` and apply its app edits after the graph's host edits are taken back.
- **host:** `PluginSeries::start` defaults to `DEFAULT_SERIES_MEMORY_BYTES` (256 MiB, via
  `Limits::for_series`) instead of taking a `Limits` argument; pass custom limits to
  `PluginSeries::start_with_limits`, which reloads keep. Resets cross in `Feed` messages of at
  most `MAX_RESET_FEED_BYTES` (1 MiB) each (a reset followed by revises of no rows at the end,
  each on a fresh tank of fuel). `PluginSeries::feed_series` takes queued changes from a `Graph`
  and calls `Graph::reset_series` on any failed Feed. `PluginSeries::reload` reloads a series up
  to `MAX_SERIES_RELOADS` (3) times per session before stopping until
  `PluginSeries::user_reload` runs. `SeriesCallError` gains `ResetTooLarge(usize)`, `ReloadLimit`
  and `NoSuchSeries(SeriesId)`, so exhaustive matches on it need new arms (#318, ADR 0065).
- **transforms:** `VolumeProfile` is a `Node` and no longer implements `Recompute`, so add it to
  a graph as it is, without `Recomputed::new` (#449).
- **ABI, host and sdk:** a command in `achart.commands` may carry a third field,
  `[aliases, keywords, flags, parameters or nil]`: up to 4 aliases and 8 keywords of 1 to 32 bytes,
  `CommandFlags` (`1` undoable, `2` plannable, `4` sensitive; `plannable` needs `undoable` and
  excludes `sensitive`, and a plugin's section may carry neither `undoable` nor `plannable`), and a
  parameters `SettingsSchema` of at most 8 input fields and 4 KiB encoded with no style groups
  (#493, ADR 0075). Two-field `[id, title]` commands still decode with default metadata. `Command`
  and `StaticCommand` gain `aliases`, `keywords`, `flags` and `parameters` fields with `new` and
  `with_*` builders, and `Command`, `Commands`, `StaticCommand`, `StaticCommands` and
  `PluginCommands` are no longer `Eq` because a parameters schema may hold `f64` fields.
  `Invocation` gains `arguments: Option<Settings>`, encoding as `[command, point]` without
  arguments and `[command, point, arguments: bin]` with them. `Bus::invoke` and `Bus::invoke_node`
  refuse arguments on commands without parameters (`InvokeError::UnexpectedArguments`) and check
  arguments against the command's parameters (`InvokeError::InvalidArguments`), so `InvokeError`
  is no longer `Copy` or `Eq` and exhaustive matches on it need new arms.

- **Crate names:** the crates are `achart-*` instead of `ace-*` (#92, ADR 0011).
- **Market crates:** `achart-indicators`, `achart-sources`, `achart-transforms` and
  `achart-trading` moved into `plugins/` under the same names. Candles, OHLC bars, markers and
  the volume profile moved from `achart-series` into the new `achart-market-series` (#181,
  ADR 0030).
- **ABI:** columns carry a validity bitmap for missing values (#145, ADR 0015) and metadata
  for display and export (#153). Schemas carry tags, and `Init` carries the plugin's order
  grant. The Update request carries the time the host asked a source to load older rows from
  (#191, ADR 0054). `ABI_VERSION` is now 10, so plugins built against an older SDK must be
  rebuilt.
- **ABI:** `ABI_VERSION` is 11, and the host refuses a plugin built for 10 when it reads the
  manifest. The `achart.settings` section has ADR 0062's layout, which the SDK writes with
  settings version 1, input groups and secondary fields, and `SettingsSchema::decode` takes
  `StyleGroups` and reads only that layout; `decode_abi_11` is gone. `StaticSettingsSchema::check`
  keeps the decoder's limits on fields, options and column types too. A group's, field's,
  option's or preset's label is 1 to `MAX_LABEL` (256) bytes, or the schema doesn't decode or
  compile, so a form that wraps labels on every frame stays quick (#305). Text without a font
  and a weight, and a stroke without a dash, no longer decode. The clip and `StrokeRects` draw
  commands are part of 11, and it reserves the manifest, message and host-call tags of the
  series, panel and shell roles (#314).
- **ABI and view:** tools take one `Frame` with series, defined in `achart-view` with
  `ChartPoint`, `XScale` and `YScale`; `achart-tools` re-exports `Frame` and `ChartPoint` and no
  longer has `YScale`. A frame's fields are `x` and `y`, and its x scale is a time scale or a
  session-time scale. On the ABI an x scale is `[0, start, end, pixels]` or
  `[1, start, end, pixels, origin, sessions]`, so tool plugins built before this change don't
  decode the frame, and a session-time scale without sessions must write origin 0 (#287,
  ADR 0065). `Frame` is `Clone` but no longer `Copy`. `SessionScale` owns its `Sessions`, has no
  lifetime and is no longer `Copy`. `Viewport::session_scale` takes `Sessions` by value and uses
  them as given, so the caller cuts them with `Sessions::between` to cover every time it will
  map, not only the visible range. `Sessions` gains an origin (`with_origin`, `origin`) and
  `between`, and `SessionError` gains `OriginAfterOpen`.
- **core and abi:** `Settings`, `Setting`, `SettingError` and the declared schema types
  (`StaticSettingsSchema`, `StaticGroup`, `StaticField`, `StaticFieldKind`, `StaticChoice`,
  `LineStyle`) live in `achart_core::settings`; `achart-abi` and the SDK re-export them where they
  were. `Settings::encode` and `Settings::decode` need the new `SettingsCodec` trait in scope,
  which `achart_abi`, `achart_sdk` and `achart_host` export. `StaticSettingsSchema`'s `check`,
  `encoded_len` and `encode` are now `achart_abi::settings_schema`'s `check_static`,
  `static_len` and `encode_static`, and `to_schema` comes from the `ToSchema` trait in
  `achart_abi::settings_schema` and `achart_sdk::settings_schema`. Code that uses only the SDK
  checks a schema with `achart_sdk::settings_schema::check_static` (#286, ADR 0073).
- **series and view:** `line`, `area`, `baseline`, `histogram`, `candles`, `ohlc_bars`,
  `markers`, `achart_series::rows::visible`, `Columns::in_view` and `achart_view::pixel_columns`
  take an `XScale` in place of a `TimeScale`, so they draw on a session-time scale too, where
  `pixel_columns` counts columns in open time (#286, #319). `SeriesError` gains `MissingInput`
  and `Setting`, so exhaustive matches on it need new arms.
- **abi:** `encode_update` takes the node's `Context` in place of its time, whether it starts
  over and its generator (#191).
- **abi, host and sdk:** `Role` has a `Series` variant, tag 3, and the host no longer refuses
  a manifest that lists it. `Request` gains `Bind`, `Feed` and `DrawSeries`, and `Response`
  gains `Bound`, `Fed` and `SeriesDrawn`, so exhaustive matches on any of the three need new
  arms. `PluginNode::new` refuses `Role::Series` (#288, ADR 0065).
- **abi, host and sdk:** `Role` has a `Panel` variant, tag 4, and the host no longer refuses
  a manifest that lists it. `HostRequest` gains `MeasureText` and `HostResponse` gains `Value`,
  so exhaustive matches on either need new arms, and `HostRequest` is no longer `Eq`, since a
  run of text has an `f32` size. `Plugin` gains `set_deadline`, which a backend without
  deadlines needn't implement (#300, ADR 0063).
- **abi and host:** `Role` has a `Shell` variant, tag 5. `ManifestError` is `#[non_exhaustive]`,
  and `UnknownRole(u64)` replaces `UnsupportedRole`: a manifest that lists a role this host has
  no number for, which a later minor version may add, says the plugin needs a newer host. A
  manifest that lists the shell role with any permission doesn't decode, and
  `read_services` refuses a shell that provides or needs a service. `HostRequest` gains
  `Shell`, the calls 17 to 32, so exhaustive matches on `Role` or `HostRequest` need new arms.
  `PluginNode::new` refuses `Role::Shell` (#306, ADR 0064).
- **core:** `Graph::add_node` takes a `NodeDescription` instead of an `Option` (#154).
  `HostEdit` has `Restart` and `Reserve` variants (#157, #196), so exhaustive matches on it
  need new arms.
- **core:** after an input's reset or revise, an append a node returns reaches its consumers
  as a revise at the end of the output. Sinks and an armed live broker no longer act on old
  rows as if they were new (#197, ADR 0037).
- **view:** scale ticks and crosshair values are formatted with a `Locale` the host passes in,
  and `TimeParts` replaces `TimeLabel` (#159, ADR 0019).
- **host:** `HostServices` takes the user's `Grants`, and a refused call returns a typed kind
  beside its message (#167, ADR 0020). `HostRequest` is no longer `Copy` (#170), and
  `NetBackend` gained methods for WebSockets and server-sent events (#173, #174).
- **host:** a broker's orders input needs the `orders` tag, a live broker's also needs
  `orders-live`, and orders reach a live broker only after the user arms it (#183, ADR 0031).
- **draw, tools:** `ColorToken` and `LengthToken` have tokens for drawings, so exhaustive
  matches on them need new arms. `Trendline` has no `stroke` field and draws with those tokens,
  and `TrendlineState` has a `color` field for a colour the user picked (#212, ADR 0038, 0039).
- **workspace:** `Workspace` has a `layout` field, a `ChartLayout`, in place of `viewport` and
  `panes`, and `ReadError` has a `Layout` variant. `workspace.json` went to format version 4,
  and files of versions 1 to 3 open as a layout of their one chart (#60, ADR 0051).
- **abi, host:** `HostRequest` has a `HandleCommands` variant, so exhaustive matches on it need
  a new arm. `Alert`'s `encode` and `decode` come from the new `TopicMessage` trait, which a
  caller has to import (#117, ADR 0052).
- **core:** `NodeFactory::build` takes the id of the node it builds, so a type that implements
  the trait needs the new parameter. Closures from a description to a node are still
  factories (#239, ADR 0055).
- **draw:** `KeyEvent` has an `unmodified` field, the key the layout gives with no modifier
  held, which keybindings match. Code that builds a `KeyEvent` has to set it (#61, ADR 0056).
- **view:** `Target` has a `Control` variant for a dialog's controls, which wins over the other
  targets, so exhaustive matches on it need a new arm (#59, ADR 0059).
- **view, workspace, desktop:** `Chart::viewport` is an `Option<Viewport>`, with `None` showing
  every row. `Workspace` has `windows` and `shells` in place of `layout`, `ReadError` has a
  `Windows` variant, and `workspace.json` is format version 5; older files open as window 0.
  The new `check_windows`, `MAX_WINDOW_KEY` and `WindowsError` hold the rules saved windows
  keep. `Host::save_workspace` takes `&[SavedWindow]` and refuses windows that break them, with
  `WorkspaceError::Windows`. `ChartView` loses `viewport` and `set_viewport` and draws the
  `Chart` it is given, so `Windows::open` shows the chart's viewport. `ChartWindow::layout` and
  `ChartWindow::focus` return an `Option`, and `WindowError` has a `Saved` variant (#243,
  ADR 0066).
- **workspace:** `SavedWindow` has `theme` and `chart_themes`, which `workspace.json` keeps as
  optional members of format version 5, so a literal of it needs them or `SavedWindow::new`.
  `WindowsError` has a `NoSuchChart` variant for a chart theme whose chart isn't in the window
  (#257, ADR 0060).
- **draw:** `Layer` has `bad_values` and `Warning` a `BadValue` variant, for a token set to text
  that isn't a value, so struct literals and exhaustive matches need updating (#257, ADR 0060).
- **abi:** `Request` has an `InitCatalog` variant, so exhaustive matches on it need a new arm
  (#273, ADR 0067).
- **draw:** a `Theme` is the engine's base, a stack of `Layer`s and a `Mode`, and its fields are
  private. `Palette` and `Overrides` are gone: `BuiltIn` names the `light`, `dark` and
  `color-blind` themes, a `Layer` holds what `Overrides` held, and `Theme::with` takes a `Layer`.
  `LengthToken::default_pixels` and `MotionToken::default_millis` are gone, as the base writes
  those values in terms of the knobs. The base's greys moved by less than 0.01 in OKLab (#255,
  ADR 0060).
- **draw:** `ThemeFile` reads and writes theme files in place of `Theme::parse` and
  `Overrides::parse`. A file without `base` builds on `default` and follows the mode the user
  picks, where it was dark. `Problem` no longer has `UnknownName`, `BaseInOverrides`,
  `UnknownPalette`, `BadColor`, `BadLength` and `BadMotion`, and has variants for the new
  syntax and for a file over 64 KiB (#255, ADR 0060).
- **desktop:** `palette` is gone. `APPEARANCE` holds the `theme`, `overlays` and `mode`
  settings, which `Appearance::from_settings` reads, and the theme is text rather than a choice.
  A saved `light`, `dark` or `color-blind` theme reads as the built-in theme in that mode, with
  the `color-blind` overlay for the last (#257, ADR 0060).
- **abi:** `SettingsSchema` has a settings version, presets and steps, `Group` a role, `Field`
  an importance, help, `when` and whether it is local, and `FieldKind::Int` and
  `FieldKind::F64` a slider and a unit, so code that builds them has to set the new fields. A
  schema read from ABI version 10's layout has them at their defaults (#294, ADR 0062).
- **core, view, workspace, desktop:** `HostEdit` and `SavedEdit` have `AddWindow`,
  `RemoveWindow`, `AddChart`, `SetChart` and `RemoveChart` variants, `LoadError` has
  `NoSuchWindow`, `ChartIdTooHigh` and `WindowIdTooHigh` variants, and `SavedGraph` has
  `windows` and `charts` fields, so exhaustive matches and struct literals need updating.
  `ChartId` moved to `achart-core`, and `achart-view` re-exports it. `Host::save_workspace`
  refuses a graph that holds charts or windows with `WorkspaceError::ChartsInGraph` until
  `workspace.json` format version 6 (#325, ADR 0062).
- **core, workspace:** `HostEdit` and `SavedEdit` have a `SetOwner` variant, `LoadError` has
  `OwnerOfNoNode` and `NoSuchOwner` variants, `SavedGraph` has an `owners` field and `Unbuilt`
  an `owner` field. `Graph::remove_chart` and `Graph::remove_window` also remove the nodes the
  chart or window owns, and `Graph::remove` of a node with an owner journals a `SetOwner` to
  none before the `Remove`, in one group. `Host::save_workspace` refuses a graph with owners
  with `WorkspaceError::ChartsInGraph` until format version 6 (#326, ADR 0062).
- **draw, frontend-canvas:** `Command` has a `Clip` variant, so exhaustive matches on it need a
  new arm, and `Canvas2d` has `save`, `restore`, `translate` and `clip` (#290).
- **core, workspace, desktop:** `HostEdit` and `SavedEdit` have `SetLayer` and `RemoveLayer`
  variants, `LoadError` has `EmptyLayerKey` and `NoSuchScope` variants, `SavedGraph` has a
  `layers` field and `Unbuilt` a `layers` field. `Graph::remove`, `remove_chart` and
  `remove_window` also remove the settings layers scoped to what they remove, in the same group.
  `WorkspaceError`'s `ChartsInGraph` is `NeedsVersion6`, and `Host::save_workspace` returns it
  for a graph with settings layers too (#296, ADR 0062).
- **draw, abi:** `Command::Text` has a `font` and a `weight`, and `Stroke` a `dash`, so code that
  builds them has to set the new fields. `Token`, `Kind`, `Resolved` and `ValueError` have
  variants for fonts, weights and dashes, and `Resolved` is no longer `Copy`. A tool plugin's
  text and strokes carry them. The host still reads text and strokes from ABI version 10
  plugins, and draws them in `font.ui` at `weight.text`, with solid lines (#266, ADR 0061).
- **core, workspace, desktop:** `Graph::undo` and `redo`, and `Host::undo` and `redo`, return
  `Result<Walked, UndoError>`. `Walked::Nothing` means there was nothing to walk, and
  `Walked::Step` holds the step's app edits for the app to apply: each one's `take_back` for an
  undo, latest first, and each one's `apply` for a redo, in the order they were made.
  `UndoError::Diverged` has the app edits walked before the edit that failed. `HostEdit` and
  `SavedEdit` have an `App` variant, and `Host::save_workspace` returns `NeedsVersion6` for a
  history with app edits (#317, ADR 0065).
- **core, view, workspace:** `SeriesId`, `PaneId` and `AxisId` moved to `achart-core`, and
  `achart-view` re-exports them. `HostEdit` and `SavedEdit` have `AddSeries`, `SetSeries`,
  `RemoveSeries` and `MoveSeries` variants, `LoadError` has `SeriesIdTooHigh`, `SeriesIdTwice` and
  `NoSuchSeriesOwner`, and `SavedGraph` has a `series` field.
  `Graph::remove_chart` and `Graph::remove_window` also remove the series the chart or window
  owns, and a chart removal takes the chart out of other series' placements, in one group.
  `Host::save_workspace` refuses a graph with series until format version 6 (#285, ADR 0065).
- **core:** `LayerScope` has a `Series` variant, so exhaustive matches on it need a new arm.
  `Graph::remove_series` removes the series' layers first, in one group with the remove (#285).
- **host:** `FormEntry` has `source`, `own`, `overridden_by` and `applies` fields and
  `SettingsForm` a `target` field, so code that builds them has to set the new fields (#295,
  ADR 0062).
- **abi:** `SettingsSchema::decode_abi_11` refuses a step with two renames from the same name
  or to the same name (#295, ADR 0062).
- **view:** `YAxis::y_span` fits the `SeriesFit` of each series on the axis, the columns and
  values its `AxisFit` declares read from its input datasets, in place of `SeriesValues`, which
  is gone (#316, ADR 0065).
- **draw:** `color.surface` is `color.surface-1`, the first of four surfaces above the
  background, and `ColorToken::Surface` is `Surface1`. Theme files still read the old name for
  two releases, with a `Warning::Renamed`, and so does a layer saved in `workspace.json`.
  `Theme::paint` and `Theme::resolve_tokens` take the step of the ladder they draw on, `Paint`
  has `Raised` and `Surface` variants, and `Reason` and `Warning` have new variants, so
  exhaustive matches on them need new arms. `ThemeFile::MAX_SKIPPED` is `MAX_NOTED`, as it caps
  `Layer::renamed` too (#266, ADR 0061).
- **draw:** `size.text-small`, `size.text` and `size.text-large` are `size.text-xs`,
  `size.text-md` and `size.text-xl`, and `LengthToken`'s `SmallTextSize`, `TextSize` and
  `LargeTextSize` are `TextXs`, `TextMd` and `TextXl`; theme files still read the old names for
  two releases. `ColorToken` and `LengthToken` have new variants, and `Warning::LowContrast` a
  `step` (#266, ADR 0061).
- **draw:** the built-in themes look different in places. The muted text and the border are
  refitted to reach 4.5 and 3 to 1 on every step of the ladder, which makes both stronger, and
  the crosshair follows the muted text. `color.line` follows `color.series-1`, so the
  `color-blind` layer draws lines blue instead of black, and that layer's down and drawing
  colours are darkened to reach 3 to 1 on every panel (#266, ADR 0061).
- **draw, market-series:** `Layer` has `trusted` and `about` fields, so code that builds one
  as a literal has to set them, and `Reason` and `Warning` have new variants. `CandleStyle`
  takes `CandleColors` for each direction and a `line_width` in place of `wick_width`. A tool
  plugin's paint that names `color.live` or `color.paper` is refused (#266, ADR 0061).
- **view:** `YAxis::y_span` and `SeriesFit::extent` take the axis's `AxisScale`, linear or log
  (#395).
- **core, workspace, desktop:** `NodeDescription` has a `settings_version` field, the settings
  version the settings were resolved for, so code that builds one has to set it; 1 suits a
  plugin without a settings schema. `Loaded::history_dropped` and the desktop's
  `Opened::history_dropped` say why the history was dropped (`HistoryDropped`) instead of
  whether. `workspace.json` version 5 reads every description at settings version 1, and
  `Host::save_workspace` returns `NeedsVersion6` for a description at another.
  `achart_host::ReloadError` is an enum, and `reload` refuses a new kind the factory builds at
  another settings version than a node's (#327, #328, ADR 0062).
- **desktop:** `DesktopError` has an `Exit` variant, so exhaustive matches on it need a new arm
  (#281).
- **draw:** `Command` has a `StrokeRects` variant, so exhaustive matches on it need a new arm.
  The candle series sends its body outlines as one `StrokeRects` for each direction in place of
  a `Polyline` for each body (#389).
- **desktop:** `DesktopError` has a `Settings` variant for a refused settings edit, so
  exhaustive matches on it need a new arm, and `Host::replace` returns a `StackError` (#297).
- **core:** `Graph::load` drops a series' placement on a chart that wasn't saved and reports it
  in the new `Loaded::unplaced`, as an `Unplaced` (#315, ADR 0065).
- **frontend-wgpu:** `RendererError` has a `DeviceLost` variant, so exhaustive matches on it
  need a new arm. `WindowRenderer::new` takes the display the windows are on first, such as
  winit's `ActiveEventLoop::owned_display_handle`, since the GPU holds it as long as it lives
  and a window held there stayed on screen after it closed (#249).
- **frontend-wgpu:** `RendererError` has a `TextureSize` variant, so exhaustive matches on it
  need a new arm (#409).
- **workspace, desktop:** `workspace.json` is format version 6. It saves the graph's windows,
  charts, owners, series and settings layers, each description's settings version, and the
  history's edits of them and app edits. The app's windows move from `windows` to `layouts`
  and lose `panels`. `SavedWindow::panels` now means the nodes the graph's owners put in the
  window: a read fills it from the owners, `Workspace::take_panels_from_owners` and
  `Host::save_workspace` set it from them, and the new `check_workspace` refuses panels that
  differ (`WindowsError::PanelsNotOwned`). Version 5 files still open, their panels turned into
  owners, and save as version 6. `fits_format` and `WorkspaceError::NeedsVersion6` are gone,
  and `Opened` has `unplaced`, the placements an open dropped. An app puts a version of its
  own in its app edits' bytes, since no format conversion can renumber ids inside them (#296,
  #315, #317, #327, ADR 0066).
- **desktop:** `Host::new` and `Host::with_runtime` take a second `FileStorage` after the
  workspace's, for the stores of the sources' catalogs, which no workspace holds (#321,
  ADR 0067).
- **core:** `HostEdit` has an `AbandonGroup` variant, so exhaustive matches on it need a new
  arm (#321).
- **host-wasmtime:** `TestHost` has a `catalog_storage` field, so a struct literal without
  `..TestHost::default()` needs it (#321).
- **chart and desktop:** `ChartView` draws the graph's series in its panes, and `Plot` is gone
  (#292, ADR 0065). `ChartView::new` takes the graph's `ChartId`, and `draw` and `draw_in` take
  `&mut self` and the host's `SeriesInstances`. `ChartError::Series` is gone: a series that
  fails is a `SeriesProblem` instead. `Windows::draw` takes `&mut self`, the graph and the
  `SeriesInstances`, and `App::draw` and `MultiWindowApp::draw` take `&mut Host`, so an app
  calls `Host::before_frame` before it draws. `DesktopError` has `NotASeries` and `Series`.
  The `testing` feature's `plot` is gone; `chart`, `line`, `rows` and `Kinds` build a chart of
  line series instead.
- **view:** `YAxis` has a `scale` field, `AxisScale::Linear` or `AxisScale::Log`, so code that
  builds one as a literal has to set it, and `YAxis::y_span` reads it instead of taking a
  scale. `LayoutError` has a `NotPositive` variant: `set_axis` and the new `set_axis_scale`
  refuse a log axis with a fixed range that isn't finite and above zero (#440).
- **indicators:** `Sma` is a `Node` and no longer implements `Recompute`, so add it to a graph
  as it is, without `Recomputed::new` (#431).
- **workspace, view, chart, desktop:** `workspace.json` is format version 7, in which a
  layout's window key is the graph's window id and its chart ids are the graph's (#357,
  ADR 0066). Files of versions 1 to 6 still open and save as version 7. Every window becomes
  the graph's, a version 5 window without panels too. A layout whose graph window has as many
  charts as it takes them in order; every other layout chart gets a new graph chart id with the
  layout chart's symbol. The graph's charts no layout shows, such as a version 6 file's own that
  didn't pair up, are reported in the new `Opened::unshown`.
  `check_workspace` and `Windows::restore` refuse a layout whose key isn't a graph window or
  whose chart isn't the graph's chart in it (`WindowsError::NoGraphWindow`,
  `WindowsError::ChartNotInWindow`).
  - `achart_view::Chart` has no `symbol`: the graph's chart keeps it. `ChartLayout::single`
    takes the chart's id, `ChartLayout::split` takes a `Beside` and the new chart's id and
    returns nothing, and `ChartLayout::set_symbol` is gone. `Beside` moved from
    `achart-desktop` to `achart-view`, and the desktop re-exports it.
  - `ChartView::new` takes no chart, and `ChartView::chart` is gone. `draw`, `draw_in`,
    `input`, `input_in` and `crosshair_time` take the chart as `(ChartId, &Chart)` or
    `(ChartId, &mut Chart)`, as `ChartLayout::charts` gives them.
  - `Windows::open` takes the host and a `NewChart` (its view, layout state, symbol and
    timeframe) and returns the key and the chart's id. `move_chart` takes the host, the chart,
    the target window and a `Beside`, and returns the window that closed; `Moved` is gone.
    `close`, `set_symbol` and `receive` take the host, `restore` takes the graph, and
    `SymbolChanged::old` is a `String`. `Windows::split` and `close_chart` are new, and so is
    `walked`. An app passes the app edits of every undo and redo through `walked` before it
    applies its own. `WindowError` has an `Edit` variant and is no longer `Copy` or `Eq`.
  - `Unplaced` has a `missing` field, `Missing::Chart` or `Missing::Pane`, and
    `Host::open_workspace` reports placements on a pane that is gone
    (`Workspace::drop_missing_panes`). `StackError` is `Clone` and `PartialEq`.
- **desktop:** panels open in windows (#304, ADR 0063). `Windows::input` takes the host in
  place of the graph and returns a `Routed`, with whether to draw again and whether a chart or
  a panel used the event, in place of a `bool`. `WindowError` has a `NoSuchPanel` variant and
  `DesktopError` a `NotAPanel` one, so exhaustive matches need new arms. `Host::load_plugin`
  loads a plugin with the panel role, and its message for a plugin without a node role names the
  panel role too. `Windows::place` and `Windows::set_focused` take the host, `set_focused`
  returns whether to draw again, and `MultiWindowApp::focused` takes the host and returns the
  same, so a window's focused panel hears when the window loses and gets the keyboard.
  `MultiWindowApp` has `text`, `cursor` and `text_area`, with defaults that do nothing.
- **desktop:** a shell arranges windows (#308, ADR 0064). `Routed` has a `paste` field and
  `DesktopError` a `NotAShell` variant, so code that builds a `Routed` or matches every error
  needs them. `Host::load_plugin` loads a plugin that is only a shell, whose nodes it refuses.
- **host:** `Meter`'s `Debug` output shows its count of updates and the panel's usage (#455).
- **abi, host, sdk:** `Chord` and `StaticChord`, the SDK's `commands::Chord`, have a `primary`
  field, so code that builds one adds `primary: false` (#474).
- **workspace, desktop:** a window's and a chart's theme layers are the graph's settings layers,
  with the plugin id `achart.theme` and the window's or the chart's scope (#458, ADR 0066), so
  setting one is an undo step, closing a window or a chart takes its layer and undoing the close
  brings it back. `SavedWindow` loses `theme` and `chart_themes`, and `WindowsError` its
  `NoSuchChart` variant. `ThemeScope` gives a layer's key and scope, `SavedTheme::layer` makes the
  layer and `SavedTheme::from_layer` reads it for a scope. `Windows::set_window_theme` and
  `set_chart_theme` take the host, and `WindowError` has an `Unwritable` variant for a theme layer
  from a newer version or one this engine can't read. `workspace.json` stays at version 7: the
  writer writes no `theme` member, and a read turns those of a version 5, 6 or 7 file into layers
  unless the graph has one under that key, and makes the saved history remove each such layer before
  its window or chart. A theme layer takes at most `MAX_THEME_LAYER_BYTES`, 64 KiB.

- **web:** `Session::new` takes the package's `SettingsSchemas` as well. `add_indicator` and
  `add_series` fill in the kind's defaults and check the settings against its schema, as the
  desktop host does a plugin's, and `add_series` refuses a series that can't read its input's
  columns instead of reporting it when drawn (#346, ADR 0068).

- **core, workspace, tools:** a drawing has a `placement`, the chart, pane and axis it is on
  (#421, ADR 0066). `Graph::add_drawing` returns a `Result` and refuses a chart the graph lacks,
  removing a chart removes its drawings in the same step, and a load drops a drawing whose chart
  or pane is gone (`Loaded::dropped_drawings`, `Workspace::drop_missing_panes` returns
  `MissingPanes`). `workspace.json` version 7 writes each drawing's `placement`, and a read puts
  the drawings of an older file on the first chart. A load cuts the history steps that don't fit
  the graph, keeping the ones before them, where it dropped the whole history, and
  `HistoryDropped::Mismatched` counts the steps cut. `Editor::handle` and `Editor::draw` take a
  `Plot`, the pane they edit, and a gesture stays on the pane it started on
  (`Editor::captured`).
- **workspace, desktop:** `Workspace::from_json` returns `Result<ReadWorkspace, ReadError>`,
  holding the `workspace` and its `warnings` (`ReadWarning`, `ViewportProblem`), and
  `ReadError::Viewport` is gone. A chart's viewport object whose range is empty or whose fields
  don't fit reads as `None` (showing every row) across every format version, and in
  `layout_from_json`, instead of failing the file. `Opened` gains `warnings` and
  `achart-desktop` re-exports `ReadWarning` and `ViewportProblem` (#369).

- **desktop:** `ThemeFiles` gains a `bundled: Option<BundledThemes>` field for an app's folder of
  bundled themes and its default theme name (#272). Code building `ThemeFiles` as a struct literal
  must set `bundled`; `ThemeFiles::beside` sets it to `None`, and `ThemeFiles::with_bundled`
  attaches one. Bundled themes stay apart from the user's `themes/` folder, take precedence over
  user files of the same name, and are trusted to set `color.live` and `color.paper` (ADR 0061).
  `ThemeFiles::list` lists themes as `ThemeList` (`ListedTheme`, `ThemeOrigin::Bundled`, `User`,
  `Plugin`, and `FolderProblem`), `ThemeFiles::default_theme`, `default_appearance`, `appearance`
  and `clear_user_changes` handle the bundled default and clearing `theme.toml` without touching
  user themes, `Appearance::reset` clears the saved appearance settings in one save, and
  `appearance_fields` builds the appearance group for a custom default theme.
- **abi:** `Request` has an `InitPalette` variant (tag 18), so exhaustive matches on it need a
  new arm (#494, ADR 0075).
- **host:** `StorageBackend` gains `clear(&mut self, plugin: &str) -> Result<(), HostError>` so
  a host can wipe a palette provider's store when its module changes and propagate any I/O
  failure (#495, ADR 0075). `MemoryStorage`, `PaletteStorage` (whose `bind_module` returns
  `Result<bool, HostError>`) and `achart-desktop`'s `FileStorage` implement it.
- **trading:** `MaCross` is a `Node` and no longer implements `Recompute`, so add it to a graph
  as it is, without `Recomputed::new` (#446).
- **trading:** `LimitDip` is a `Node` and no longer implements `Recompute`, so add it to a graph
  as it is, without `Recomputed::new` (#447).
- **trading:** `BacktestBroker` is a `Node` and no longer implements `Recompute` or `Copy`, so
  add it to a graph as it is, without `Recomputed::new` (#448).

- **ui:** `ButtonKind` gains `Destructive`, outlined in `color.down` and labelled in
  `color.down-text` rather than solid-filled; exhaustive matches on `ButtonKind` need a new
  arm (#277).

### Added

- **desktop:** `PaletteHistoryFile` persists the command palette's recent picks beside
  `preferences.toml` in `palette-history`, outside every workspace, written atomically through
  unique temporary files and renamed over the target (#505, ADR 0075). It stores up to 200 row ids
  with use counts and last-used timestamps in `achart-palette`'s `History` format, excludes query
  text, `palette.search` provider rows and sensitive commands (`record` and `record_row`), and
  supports `remove`, `remove_plugin` and `clear`. Reads and writes cap file size at 1 MiB,
  recovery keeps valid entries under a version 1 header while reporting skipped lines and overflow
  evictions in `warnings`, and saves refuse to overwrite unreadable, oversized, invalid-UTF-8,
  corrupt-header or unsupported-version files until `clear` removes them. `PALETTE_HISTORY`,
  `palette_history_field`, `PALETTE_HISTORY_SETTING` (`palette.history`) and
  `palette_history_enabled` expose the toggle for `Preferences` (`apply_settings`), and
  `PaletteHistoryFile::safe_mode` reads nothing from disk and never modifies the file.
- **desktop:** `Host::load_series_plugin` reads and keeps a series plugin's `achart.settings`
  schema, rejecting malformed schemas before compiling the module, and `Host::settings_schemas`
  lists series plugin schemas alongside node plugin schemas in byte order without duplicating
  multi-role plugins (#466, ADR 0062, ADR 0065). The settings stack (`add_resolved_series`,
  `settings_stack`, `resolve_settings`, `settings_form`, `settings_layer`, `set_settings_layer`,
  `set_layer_value`, and chart or owner edits) resolves and edits series plugins' settings across
  every scope and variant, including `{plugin/<id>/<token>}` colour and line-style defaults and
  layer values.
- **host:** `check_saved_descriptions` and `check_description` check saved node descriptions
  against what their saved settings layers resolve to under the plugins' schemas, for loaders
  that build nodes from descriptions alone without the desktop host (#328, ADR 0062).
  `check_saved_descriptions` resolves each node's ADR 0062 netstring layer stack (`defaults`,
  `workspace`, `window`, `chart`, and `node`, with `all`, `timeframe`, `symbol`, and `both`
  variants for chart-owned nodes), validates `{plugin/<kind>/<token>}` tokens against the
  node's kind, skips nodes without a schema, and returns a `DescriptionMismatch` for each node
  whose settings version or decoded settings differ (`SettingsDiff`, `FieldDiff`,
  `FieldDiffKind`), carrying any layer resolution or migration warnings (`LayerWarning`).
- **desktop, host-wasmtime:** answer the shell's host calls 17 to 32 in `achart-desktop` and mark
  hidden privileged panels (#332, ADR 0064). Starting a shell with `actions: None` wires a
  desktop `ShellActions` bridge into `Windows` so calls during an acting `Input` or `Command`
  mutate windows, panels, charts, symbols, timeframes and link groups synchronously, keeping
  committed calls if the shell traps mid-Input while refusing calls during pointer moves, wheel
  events and non-acting messages. `Windows` gains `move_panel`, `set_timeframe`, `set_link_group`,
  `shell_command`, `run_command`, `take_shell_effects` (`ShellEffect`), `hidden_privileged_panels`
  (`HiddenPanel`) and `hidden_panels_open`; `Host` gains `grants`; and `WasmtimeRuntime` derives
  `Clone`. Closing a window groups the window, its charts and its panels in one undo step;
  splitting, removing and moving charts pair ADR 0062's typed host edits with `#317`'s layout app
  edits; windows holding only panels stay open; link-group changes and divider drags (one app edit
  on release) go into the undo history; chart-plot `RunCommand` points come from the host's last
  secondary-button press; non-panel nodes, unreachable settings targets and missing windows or
  charts are refused; and hidden panels holding approved permissions show host-drawn title-bar
  marks with a clickable permissions list.
- **ui:** overflowing `List` and `Scroll` widgets scroll on touch drag once the active finger moves
  8 px past its start point, cancelling the press on any child widget underneath so releasing emits
  no message (#464). Short taps under the threshold still press and select, horizontal drags on
  text and number fields select text, nested scrollables hand off at their bounds, and scrolling
  stops where the finger lifts with no momentum.
- **core, abi, sdk, host:** a node can call `Context::update_again` during `Node::update` to
  make itself due in the next `Graph::step` without a host wake, so a node computing history in
  pieces can send a `Change::Reset` first and then `Change::Revise`s at the end across steps
  (ADR 0037) (#459). `Context::wants_update_again` exposes the flag to `achart-sdk` and plugin
  hosts, `Graph::feedback_waiting` returns `true` while either a feedback edge or an
  `update_again` node is waiting, the journal records nothing for the continuation so a replay
  that runs the node again makes the same request, and failing, removing, replacing, restarting
  or disconnecting the node clears the pending request. `achart-sdk` encodes the flag in
  `Response::Changes` and `achart-host`'s `PluginNode` forwards it into `achart-core`.

- **chart, web:** `ChartView::show_legend` and `ChartView::set_show_legend`, `Session::legend`
  and `Session::set_legend`, `Engine.setLegend`, and `ChartOptions.legend` (default `true`) let
  embedders hide each pane's top-left value legend while keeping `ChartView::readout` and
  `crosshair` events active (ADR 0068).
- **draw, ui and palette:** command palette theme tokens (#508, ADR 0075): `color.palette-surface`
  (`{color.surface-1}`), `color.palette-selected-row` (`{color.selected-row}`), `color.palette-text`
  (`{color.text}`), `radius.palette` (`{radius.large}`), `width.palette` (`560`) and
  `height.palette-row` (`2 * {size.text-md}`), with WCAG AA 4.5:1 contrast checks for
  `color.palette-text` on `color.palette-surface` and `color.palette-selected-row` at surface
  step 1. `achart-ui` adds `Roles` (`Ui::roles`, `Ui::set_roles`) so a host screen can substitute
  text, selected-row and list row-height tokens while leaving other panels unchanged.
  `achart-palette` draws its box surface, rounded corners, width, selected rows, text and row
  height from these tokens across single-group and multi-group results.
- **ui:** text and number fields keep a bounded per-field undo and redo history in `Ui`, keyed by
  the field's `Key` (up to 100 steps per field, dropping the oldest). Contiguous single-character
  typing, Backspace runs and Delete runs coalesce into one step, while cursor movement, selection
  changes, pastes, cuts and input-method commits start a new step. Control+Z / Command+Z undo and
  Control+Y / Command+Y / Control+Shift+Z / Command+Shift+Z redo, restoring text and caret (or a
  number field's draft) and keeping the shortcut even on an empty stack so it never undoes the
  graph. A field's history is dropped when it leaves the tree or when the panel replaces its text
  from outside (#463, ADR 0063).
- **palette:** the `#![no_std]` `achart-palette` crate (#499, ADR 0075), on `achart-core`,
  `achart-abi`, `achart-draw` and `achart-ui`. Covers scope prefix parsing (`>`, `@`, `+`, `#`,
  `~`, `!`), contract query parsing with an `Intents` hook for app-side natural-language parsing,
  deterministic frecency ranking with id tie-break, the 1.5 s Enter wait while catalogs load,
  grouped row building with the fixed provider/Ask/trust tail, text-routing privacy rules and Ask
  context trimming, host-side Ask plan checks and generated undo titles, pure history encoding and
  decoding, and the modal `achart-ui` Search, Form and Ask view.
- **sdk:** `compute_plugin!` accepts a `palette = make_palette` builder and checks at compile time
  that it pairs with `palette.search` or `palette.ask` in `services` (in a version the SDK speaks)
  and vice versa, routing `Request::InitPalette` through `ComputePlugin::with_palette` (#496,
  ADR 0075). `achart_sdk::palette` becomes a module re-exporting `achart_abi::palette` alongside
  `AnswerError`, `serve_search`, `serve_ask`, `respond_search`, `respond_ask`, `answer_search`,
  `answer_ask` and the native `PaletteHarness`, exercised end-to-end against `plugin_palette_in` by
  the `achart-test-plugin-palette` fixture.
- **desktop:** `Dialogs` draws app-modal message and confirm dialogs with `achart-ui` over
  `color.scrim` on `color.surface-3`, styled with theme tokens and narrower than the trust
  screens, which take priority above them. Adjacent messages batch up to `Dialogs::MAX_SHOWN`
  with OK, confirms return a `ConfirmId`, answer with `Answered` and start focus on Cancel when
  `ConfirmStyle::Destructive` so Enter alone never confirms a destructive action, and
  `App::is_open` lets a single-window `App` block closing in `close_requested` and close once
  the user confirms (#277, ADR 0059, ADR 0063).
- **desktop:** a native folder dialog for opening and saving workspaces (#478, ADR 0055).
  `Host::choose_folder` takes an optional parent `WindowKey` and a `FolderRequest` (purpose
  `FolderPurpose::Open` or `FolderPurpose::SaveInto`, title and optional starting folder),
  returns a `DialogId` or `DialogBusy` while another folder dialog is open, and shows the
  system dialog (AppKit sheet on macOS, Windows dialog, XDG desktop portal on Linux without
  GTK) without blocking the event loop. A worker thread waits for the choice, checks the folder
  against the purpose, and wakes the loop to call `App::folder_chosen` or
  `MultiWindowApp::folder_chosen` with a `FolderAnswer`. `Host::take_folder_dialog` (returning
  `FolderDialog`) and `Host::answer_folder_dialog` drive and test the flow without an event
  loop.
- **chart:** Left and Right pan a `ChartView` by a tenth of the visible range (of open time on
  a session-time scale), and `+` (or `=`) and `-` zoom around its middle, repeating while held,
  for both the desktop and web hosts (#529, ADR 0068).
- **web:** `achart-web-package`, the lite `.wasm` with the `Engine` export, and
  `scripts/build-web.sh` (#346, ADR 0068).
- **web:** `Session::paint` draws a frame on a `Canvas2d`, `Session::output_columns` names a
  node's output columns, `Session::feed_schema` tells a feed's schema, and `from_millis` is
  public. `achart-web` re-exports the engine types its calls take (#346).
- **indicators:** `Sma::SETTINGS` and `Ema::SETTINGS`, the settings the SMA and EMA plugins
  declare, and `from_settings`, which builds either from them as the plugins do (#346).
- **web:** the `achart-web` crate, with `Session`, the `achart.feed` source node, and theme
  stacks read from theme-file text (#345, ADR 0068).
- **chart:** `ChartView::point_at`, what lies under a point of the plot, for a click (#345).
- **draw:** `Layer::reduced_motion`, the layer that sets every duration to 0, which the
  desktop host's theme stack and the web host share (#345).
- **desktop:** the app's shell arranges every window (#308, ADR 0064). `Host::start_shell`
  runs one instance of a shell plugin with no grants and sends it Start and a Theme, and
  `Host::shell_installed` sends Installed, built by `Host::installed` from the loaded panel
  plugins and every command but the reserved ones, whenever it changed. `Windows::draw_window`
  asks the shell for a window's View only when something it lists or the shell's look changed,
  and draws its items in order: each drawing clipped to the content and title-bar areas, the
  chart layout or one chart alone in its area, each panel in its area, and the popover above.
  `Windows::input` walks the items from the top, gives the shell the points no item holds, sends
  a secondary-button press on a chart to the shell with the chart and keeps where it was
  (`Windows::context_press`), and sends keys and text to the shell while it is the window's
  keyboard target (`Windows::set_keyboard_target`). A press on the title-bar area where the
  shell claims no region moves the window, or maximizes it on a double-click
  (`Windows::set_title_bar`, `MultiWindowApp::take_title_bar_press`), and the paste chord in
  the shell's text field asks the app for the clipboard (`Routed::paste`, `Windows::paste`).
  A failed shell leaves each window to its `Placement`, and `Windows::follow_shell` makes every
  window forget a shell that failed or was replaced. `Host::run_command` runs a command the
  user picked or pressed, the shell's own in the shell (`Host::shell_command`) and another
  plugin's on the bus (`CommandRun`), and `Keymap::reserved` and `Keymap::is_reserved` catch a
  reserved chord before the windows see the key. `MultiWindowApp::double_click` gives the title
  bar the platform's double-click time. The demo runs a shell with `--shell`.
- **chart:** `ChartView::readout` gives the number a shell's corner readout shows: the first
  legend value of the first series, at the crosshair or the last row (#308).
- **desktop:** `layout_edit_windows` gives the windows an app edit of the `Windows` lays out,
  reading every tag the crate wrote and giving `None` for other bytes, so an app that repairs a
  workspace at load finds the saved steps to drop with `end_repair_with` without parsing the
  bytes itself (#473, ADR 0066).
- **abi, desktop:** a chord can hold the platform's primary modifier, Command on macOS and
  Control elsewhere. The `achart.commands` section writes it as `16` in a chord's modifiers,
  never with Control or Meta, which `primary_fits` checks. `chord_from_text` reads `primary` and
  `chord_text` writes it back, so `preferences.toml` binds the same keys on every platform. A
  `Keymap` resolves it with a `PrimaryModifier`, this platform's from `Keymap::new` or one
  `Keymap::with_primary` takes, when it decides which binding claims a chord and when it
  matches a key press; `Keymap::primary` gives it. Of two user overrides that stand for one
  chord, the explicit one wins and the `primary` one is shadowed. `chord_label` shows a chord by
  a `Platform`'s convention, `⇧⌘Z` on macOS and `Ctrl+Shift+Z` elsewhere, and
  `PrimaryModifier::portable` turns a recorded key press back into `primary` (#474, ADR 0056).
- **Panels in desktop windows:** a plugin with the panel role opens in a window as a node the
  window owns (#304, ADR 0063). `Windows::open_panel`, `open_panel_window` and `close_panel`
  are host edits in one undo group, so an undo puts a closed panel back in its window, and
  closing a window removes its panels in the same group. `Host::add_panel`, `panel_title`,
  `panel_failed` and `meter` are new.
- **Panel placement:** a public `Placement` of `PlacedPanel`s, which `Windows::place` sets, says
  where a window's charts and each shown panel go, for an app without a shell and for tests. A
  panel the window owns that isn't placed is hidden and keeps running (#304).
- **Panel input:** `Windows::input` gives the pointer to what a press captured it for, a panel
  or the charts, then the focused panel's popover, then the topmost panel under it, with
  `PointerAction::Left` for the panel it left. A finger stays with what it touched first. A
  press or a touch moves the window's keyboard, and a key goes to the panel with the keyboard,
  so the app runs its keymap only for a key nothing used. `Windows::text` hands it the input
  method's text, `focus_panel` moves focus, and `cursor` and `text_area` give the cursor the
  panel asked for and its caret in the window's pixels (#304).
- **Panel drawing:** `Windows::draw_panels` draws each panel's surface and list in a clip to its
  area on its step of the surfaces, the focused panel's popover on step 2 clipped to the
  window, a failed panel's notice with restart and close buttons, and an error mark on the last
  list when a View answers with an error. The host sends a Theme before the first View and when
  a length, duration, font or weight changes, and asks for a View only after a step that
  updated the node, an Input that asked for a redraw, a resize, a focus change or a Theme. The
  window keeps each resolved list until it changes (#304).
- **Panel deadline and fonts:** `Host::watch_views` stops a View's calls after 16 ms, and
  `Host::fonts_changed` moves the native measurer's generation on (#304).
- **Input method and cursor in desktop windows:** `run_windows` hands the input method's
  preedit and committed text, and the text a key types while a text field has focus, to the
  new `MultiWindowApp::text`, turns the input method on by the caret
  `MultiWindowApp::text_area` gives, and shows the cursor `MultiWindowApp::cursor` asks for,
  which an app on `Windows` takes from `Windows::text`, `text_area` and `cursor`. It calls
  `Host::watch_views` as it starts, and `Host::fonts_changed` when a window's scale factor or
  the fonts or weights of the app's theme or a window's change (#304, ADR 0063).
- **host:** a panel's Theme, View and Input messages are counted in its node's `Meter`, apart
  from its updates: `Meter::take_panel` gives a `PanelUsage` with the count, fuel, ticks and
  slowest ticks of each kind, and `Meter::updates` counts the node's updates (#455).
- **frontend-wgpu:** `TextMeasurer::next_generation` moves the measurer's
  `Measure::generation` on, after the fonts or the scale the host shapes with changed (#304).
- **Widgets:** the new `achart-ui` crate, `no_std` on `achart-draw` alone, is the widget library
  of ADR 0063. A panel builds a `Widget` tree from its state, and a `Ui` it keeps lays the tree
  out with the theme's `Lengths` and the text measurer, draws it with theme tokens, and turns
  pointer, wheel, key, touch and input-method events into the panel's messages. It has text that
  wraps, buttons, text fields with a caret, selection and composing, number fields with steps and
  limits, checkboxes and switches, segmented controls, dropdowns drawn as the popover, colour
  swatches, lists that measure only the rows they show, scroll areas, and rows, columns and
  grids. A tree borrows the panel's state, its handlers included, and a list reads its rows
  through `Rows` with keys of their own. `Ui` keeps the text it measured, so an event over an
  unchanged tree measures nothing, and forgets it when the lengths change or the measurer's new
  `Measure::generation` does, which the SDK's panel measurer moves on with each Theme message. A
  focused field keeps the keys that type from the host's keymap, `AltGr` and Option letters
  included, and every key while the input method composes. Tab and
  Shift+Tab move focus in tree order, and each widget can describe itself in an
  `achart_draw::semantic` tree under its key. The `achart-test-plugin-form` test plugin runs a
  settings form built with it on wasmtime and natively, and checks the two answer alike to the
  bit (#303).
- **workspace, core, chart:** `layout_to_json` and `layout_from_json` write and read a layout as
  `workspace.json` does, `Workspace::unshown_charts` lists the graph's charts no layout has,
  `SavedGraph::next_chart_id` gives the id a load hands the next chart, `Missing` says what an
  `Unplaced` placement lost, and `ChartView` is `Default` (#357).
- **core:** `changes_from_row` and `SentEnd` pick the changes a node sends when it recomputed
  its output from one row on, telling new rows from replaced ones by key. `Recomputed`, `Sma`,
  `Ema`, `Resample` and `Align` use it (#431).
- **view, chart, workspace:** y-axes on a log scale (#440). `YAxis::y_scale` builds an axis's
  `LinearScale` or `LogScale` from its fitted span, `PaneLayout::set_axis_scale` switches an
  axis and returns the old scale for the app's undo, and `YScale::ticks` gives either scale's
  ticks. `ChartView` fits a log axis to the values above zero, draws its series and hit-tests
  them on the log scale, and labels it 1, 2 and 5 in each decade, or powers of ten on a wide
  range. `workspace.json` saves a log axis with `"scale": "log"`; the member is optional, so
  the format stays version 6.
- **chart:** `ChartView` draws the series placed in a chart's panes, native or plugin, and
  `SeriesInstances` runs them (#292, ADR 0065). `SeriesInstances::before_frame` starts and binds
  each new series, binds again one whose settings changed, resets the inputs of a series whose
  Bind reads other ones, checks bound outputs with `Bound::check` after each Bind and each edit
  of them, feeds the series on screen, and takes and drops the changes of native series. A
  chart draws a series only when its frame, rows or settings changed, and its last list, kept
  per placement, otherwise, so a crosshair move, a `set_locale`, a `set_zone` or a theme change
  calls no series, and `hit` and `hovered` hit-test the last shapes. Each axis fits the columns
  its series declared and draws its labels, the crosshair snaps to the main input of the series
  `snap_to` picks, and each pane's legend writes the declared values in the locale.
  `set_sessions` puts the chart on a session-time scale with one origin for its life, which
  older history moves back without moving the rows there were. `drag` draws with draft settings
  until `release` makes one `set_series`. With `set_clock` each Draw is timed outside the
  journal, and `end_frame` counts frames for the budget: a series whose slowest Draw goes over
  it in 60 frames running is reported. A failed Draw is reported once until its message changes
  or a Draw works.
- **desktop:** `Host::add_native_series` and `Host::load_series_plugin` add the kinds of
  series the host runs, `Host::before_frame` gets them ready for the charts a window shows
  (`Windows::shown_charts`), `Host::draw_parts` lends the graph and the series to
  `Windows::draw`, and `Host::release_series_drag` ends a settings drag. `decode_settings`
  reads a series' settings, and `monotonic_clock` gives an app one clock for the series' budget
  and the nodes' meters. The run loop ends each frame for the budget once every window drew.
- **abi, host and sdk:** the series role (#288, ADR 0065). The ABI's Bind `[6, settings]`,
  Feed `[7, inputs]` and Draw series `[8, settings, frame]` requests are answered by Bound
  `[7, inputs, fit, include, legend]`, Fed `[8]` and Series drawn `[9, commands, shapes]`, with
  `encode_bind`, `encode_feed` and `encode_draw_series`; a Bound whose main input isn't keyed by
  time, or that names an input it doesn't read, doesn't decode. `achart_host::PluginSeries`
  runs one series plugin instance per series: each call gets the same fuel, a plugin's error or
  an answer that doesn't decode fails that call, and a trap or running out of fuel fails every
  later one. It checks
  the bound outputs' schemas after each Bind and on `check`, feeds only the key and the columns
  Bind declared, drops hit shapes past the main input's rows, and answers every host call the
  plugin makes with a refusal (`NoHostCalls`). The SDK's `series_plugin!` exports any
  `achart_series::Series` with its settings schema, and `answer_series` with `SeriesInputs`
  answers each request the way the export does, keeping a copy of each input. `Bound::check`
  and `Unfit` in `achart-series` check bound outputs for native series too, and
  `achart_host_wasmtime::testing::plugin_series` runs a series plugin in a test.
- **abi, host and sdk:** the panel role (#300,
  [ADR 0063](docs/adr/0063-panel-role-and-achart-ui.md)).
  `achart_abi::panel` holds the Theme, View and Input messages and their answers, which the
  crate docs lay out, and host call 16 measures text, answered with the new value form. In
  `achart-host`, `PluginPanel` runs them on the instance its `PluginNode` runs, shared through
  `SharedPlugin`, and `HostServices::with_measure` answers the measure call. The SDK's
  `panel_plugin!` exports a `Panel`, and `host::Measurer` measures through the host.
  `achart_host_wasmtime::testing::plugin_panel_in` runs a panel plugin in a test.
- **abi and host:** the shell role (#306, [ADR 0064](docs/adr/0064-shell-role.md)).
  `achart_abi::shell` holds the shell's Theme, Input, Start, Installed, View, Command and Save
  messages and their answers, and its calls 17 to 32, from opening a window to the install
  flow, which the crate docs lay out. In `achart-host`, `PluginShell` runs the messages with
  fresh fuel each and a deadline for Views, fails the shell as ADR 0064 says, and refuses items
  that place a chart or panel the View didn't list. `HostServices::with_shell` sends the calls
  to the app's `ShellActions`, only while the shell handles a button press or release, a key
  press, typed text or one of its commands, and answers each at once with the value form. The
  host passes on Open panel and Run command only for what the app's last Installed offered,
  caps a Set symbol at `MAX_SYMBOL_BYTES` and a Set timeframe at `MAX_TIMEFRAME_BYTES`, and
  fails a Save whose state is over `MAX_SHELL_STATE_BYTES`.
- **sdk:** `shell_plugin!` exports a `Shell`, which the SDK builds at each Start from the state
  it last saved and keeps between messages, and `host::shell::call` makes the shell's calls (#307,
  [ADR 0064](docs/adr/0064-shell-role.md)). `ShellPlugin::answer_shell` answers requests
  natively, and `answer` encoded, as the export does. The macro takes the shell's commands, and
  refuses `permissions` and `services` with a compile error. The SDK answers a Save whose state
  is over `MAX_SHELL_STATE_BYTES`, now in `achart_abi::shell`, with an error, as the host
  fails it.
  `achart_host_wasmtime::testing::plugin_shell_in` runs a shell plugin in a test, its calls
  going to the test's `ShellActions`.
  The `achart-test-plugin-shell` test plugin, a bar of tabs above each window's charts with its
  panels docked beside them, sends every message and makes 7 of the 16 calls, and answers on
  wasmtime as its native build does to the bit. Its commands and its Installed can fail it,
  so a host's tests can fail Installed, View and Save, or have a Save give too much.
- **Plugins:** `plugins/candles` and `plugins/line` build the native candles and line as
  series plugins, `chart.candles` and `chart.line`, with the same settings (#291, ADR 0065).
  `achart_host_wasmtime::testing` gains `frames`, `sessions_on` and `exact_text`, which series
  plugins' tests share.
- **series:** the `achart_series::Series` trait, with `settings`, `bind` and `draw` (ADR 0065).
  `Line`, `Area`, `Baseline` and `Histogram`, and the `Candles`, `OhlcBars`, `Markers` and
  `VolumeProfile` of `achart-market-series`, implement it, each with a settings schema. `bind`
  returns the input schemas, the axis fit and the legend's values; `draw` takes a `Frame` of
  either x scale and returns commands and hit shapes that name rows of the main input, a merged
  candle or bar its last row, and a bar that shows one row's value that row (#286). Markers
  read their events' `text` only with the new `labels` setting on, so a series binds every
  column it reads. `StaticSettingsSchema::defaults` and
  `StaticFieldKind::default_value` give a declared schema's defaults.
- **core:** typed columns and datasets (#41), built `no_std` + `alloc`.
- **core:** the dataflow graph with typed ports (#71), and the update protocol with a step
  scheduler (#72).
- **core:** a logical clock and seeded random numbers for nodes, and a journal of steps and host
  edits so a replay repeats a run (#76, #93).
- **core:** undo and redo of host edits (#154), and restarting a node with everything
  downstream (#157).
- **core:** output schemas derived from the inputs (#188).
- **core:** `Dataset::rows_before`, which drops the rows of a fetch a source has already sent,
  and `Context::with_load_older`, which hands a plugin node the host's request for older rows
  (#191, ADR 0054).
- **core:** the graph keeps windows and charts, with a chart's symbol, timeframe and window, as
  host edits the journal records and undo takes back (`Graph::add_window`, `add_chart`,
  `set_chart_symbol`, `set_chart_timeframe`, `move_chart`, and the removes). Removing a window
  removes its charts in the same group. Chart and window ids stay below `MAX_CHART_ID` and
  `MAX_WINDOW_ID`, 2^53. `achart_workspace::fits_format` says whether a graph fits the current
  `workspace.json` format (#325, ADR 0062).
- **core:** each node's owner (`Owner`): a chart, a window or none, as host edits the journal
  records and undo takes back. `Graph::add_owned` and `add_described_owned` add a node with its
  owner in one step, `set_owner` changes it, and `owner` and `owned_by` read it. Removing a
  chart or a window removes the nodes it owns in the same group (#326, ADR 0062).
- **core:** settings layers (`SettingsLayer`), each under a key the host chooses, with a scope
  (`LayerScope`: the workspace, a chart, a window or a node), a settings version and values the
  graph doesn't read, as host edits the journal records and undo takes back:
  `Graph::set_layer`, `remove_layer`, `layer`, `layers` and `layers_scoped`. Removing a chart,
  a window or a node takes the layers scoped to it in the same group, and a load refuses a
  layer whose scope wasn't saved (#296, ADR 0062).
- **core:** app edits in the undo history (`Graph::app_edit`): an `AppEdit` holds bytes the
  graph doesn't read, where `apply` makes the edit and `take_back` takes it back, such as a
  pane split. The graph records it in the open group and hands the bytes back in a `Walked`.
  The journal records app edits as marks only, and a replay applies none (#317, ADR 0065).
- **core:** series in the graph (`Series`, `Placement`): a kind, settings, bound outputs, an
  owner and placements, as host edits the journal records and undo takes back.
  `Graph::add_series`, `set_series`, `remove_series` and `move_series` change them, `series` and
  `series_in_order` read them, `take_series_changes` hands over the changes queued for each
  input, and `reset_series` makes the next take a reset (#285, ADR 0065).
- **core:** settings layers scoped to a series. `Graph::series_layer_scopes` lists the scopes a
  series resolves from: its own, then its owner's chain, then the workspace (#285, ADR 0065).
- **core:** `Graph::series_in_pane` lists the series placed in a pane with their axes, in the
  order the pane draws them, and `Graph::remove_pane` takes a pane the app removed out of every
  series' placements, in one undo step with the app's edit (#316, ADR 0065).
- **view:** `AxisFit` and `FitColumn`, the columns and values a series asks its axis to fit, and
  `SeriesFit`, which reads them from the series' inputs over the rows in view (#316, ADR 0065).
- **core:** a load drops an undo history that names another settings version than the one the
  factory builds its kind at now (`NodeFactory::settings_version`), and `Graph::check_history`
  does the same after an install or a hot reload. The desktop host's factory gives each loaded
  plugin's version and refuses a description at another (#328, ADR 0062).
- **view:** the scales moved out of the core into `achart-view` (#136, ADR 0013). Linear, log,
  time, band and session-time scales have ticks (#79, #150).
- **view:** time labels in a display time zone, with the UTC offset for clock times that occur
  twice (#141, #202).
- **view:** a viewport with pan, zoom and an auto-scaled y range (#137), and panes that share
  the x-axis with several y-axes (#158).
- **view:** a crosshair that reads every dataset under the cursor (#139, #151), and hit-testing
  of input events from the frontend (#195).
- **view:** level of detail for large datasets (#149).
- **view:** several charts in a window as a tree of resizable splits, with each chart's area,
  hit-testing of charts and dividers, and link groups whose charts follow each other's symbol
  and crosshair (#60, ADR 0051).
- **series:** draw commands, and candle, line, OHLC bar, histogram, area, baseline, marker and
  volume profile series (#83, #101, #143, #146).
- **frontend-wgpu:** draw lists rendered with wgpu (#85), and text with harfrust, skrifa and a
  glyph atlas that grows to 4096 texels (#86, #189).
- **frontend-canvas:** draw lists mapped to Canvas2D calls through a `Canvas2d` trait, with
  edges and axis-aligned lines snapped to device pixels, and a `Recorder` for tests (#343,
  ADR 0068).
- **draw, frontend-wgpu:** what panels and `achart-ui` lay out with: the `text::Measure` trait,
  which gives a run's advance, ascent, descent and caret boundaries, the theme's `Lengths`
  table, the `semantic::Node` of the screen-reader tree, and the `Font` and `Weight` a run names,
  with their tokens. `TextMeasurer` measures with the renderer's shaper (#302, ADR 0063).
- **draw, abi, frontends, chart:** a clip command that moves the commands it holds and limits
  them to a rectangle, and nests. The wgpu frontend draws it with scissor rectangles and
  Canvas2D with `save`, `clip` and `restore`; a tool plugin may send it, at most 32 deep, as
  draw-command tag 5. `ChartView` puts each line in a clip to its pane (#290, ADR 0065).
- **draw, frontend-wgpu:** the theme's font, weight and dash tokens, which theme files set as
  `font.ui = "Charter, ui"`, `weight.strong = 700` and `dash.grid = "4 3"`, with `Theme::families`,
  `Theme::weight` and `Theme::dash`. The wgpu frontend draws dashes and dots. The area series'
  default line, the chart's crosshair and trendlines name their dash tokens, and the
  `color-blind` layer dashes the fifth to eighth series lines (#266, ADR 0061).
- **draw, abi:** the ladder of surfaces, `color.background` and `color.surface-1` to
  `color.surface-4`. A theme value may read `{surface}`, the step it's drawn on, or
  `{surface+1}` to `{surface+4}` above it, and a token whose value uses them is resolved again
  on steps 1 to 3. `Paint::Raised` names a colour token raised some steps, and `Paint::Surface`
  a step of the ladder, which a tool plugin sends as `[2, name, steps]` and `[3, steps]`.
  `Theme::warnings` reports steps too close to tell apart (#266, ADR 0061).
- **draw:** the rest of the roles of ADR 0061: the chrome, scrim, faint and axis text, divider,
  focus, accent hover, hover, track, selected rows and options, list and heading rules,
  watermark, up and down text, eight series colours, volume and last-price colours, and warning,
  danger and info, with `size.text-sm`, `size.text-lg`, `radius.large` and the widths of the
  selected-row mark, the selected-option underline and the heading rule. The `color-blind` layer
  sets the eight series colours from Okabe and Ito's palette (#266, ADR 0061).
- **draw, desktop:** the host-only marks of live and paper trading, `color.live` and
  `color.paper`. Only trusted layers set them: the built-in layers, and in the desktop host the
  user's changes. No other value may refer to them. While they lie too close to each other or to
  another colour, the topmost layer that sets them loses its values for both, with
  `Warning::MarksTooClose`. The series hues 3, 5, 7 and 8 and `color.info` moved to leave room
  for the live mark's blue (#266, ADR 0061).
- **draw, market-series:** six candle tokens, `color.candle-up-body` to
  `color.candle-down-wick`. Candles draw each wick in two parts, above and below the body, and
  an outline around each body, so a see-through body draws a hollow candle (#266, ADR 0061).
- **draw:** a theme file's `about.name`, `about.author`, `about.version`, `about.description`
  and `about.license`, which `ThemeFile` writes back and `Theme::about` gives (#266, ADR 0061).
- **Plugins:** the plugin ABI in `achart-abi` (#103, ADR 0001), and plugins that run as graph
  nodes on wasmtime (#104).
- **Plugins:** `achart-sdk` for writing plugins in Rust (#106), with a test harness for a
  plugin's wasm build (#111).
- **Plugins:** MessagePack settings (#115), settings schemas the host checks and describes as
  forms (#205), and the manifest in a custom section of the module (#133, ADR 0012).
- **Plugins:** host calls as plain Rust functions (#142) for logging, storage (#168), HTTP
  (#170), WebSocket (#173), server-sent events (#174) and secrets (#175, ADR 0026).
- **Plugins:** a plugin source loads older rows when the host asks, and can keep them in its
  store so a restart reads them back instead of fetching them (#191, ADR 0054).
- **sdk:** `host::storage::RangeCache` keeps a source's cached ranges: it stores the plugin's
  bytes per range, lists a range only once they're stored, reads a span the ranges cover with no
  hole, joins overlapping ranges, and deletes rows a stop left unlisted. A range leaves the list
  when `forget` drops it, when a range that contains it joins, or when the list passes 2048
  ranges. A read of a range whose key was deleted or written over fails with
  `CacheError::Lost`. The list is format 1; a later SDK may stop reading it, and then fetches
  the ranges again (#240, ADR 0057).
- **Plugins:** each node's fuel and time metered, and plugins reloaded while running (#194).
- **Data plugins:** CSV and seeded random-walk sources (#81), and a recomputed SMA and an
  incremental EMA, also built as plugins (#82, #115).
- **Data plugins:** resampling (#94), volume profiles (#101), aligning a dataset onto another's
  times (#148) and bar replay (#178). Indicators and transforms skip missing values (#147).
- **Trading:** an MA-cross strategy and a backtest broker (#176).
- **Bus and sinks:** the bus, sink plugins and an alert sink (#182, ADR 0029).
- **Bus:** plugins offer commands, with keybindings and context-menu entries, in an
  `achart.commands` section. The app lists them with `Bus::commands` and runs one with
  `Bus::invoke` or `Bus::invoke_node`, and a plugin takes them with `host::command::handle`.
  `crosshair.1`, `symbol.1` and `selection.1` are shared topics with typed messages, the first
  two with the link group of ADR 0051. A plugin publishes them with `bus::publish_message` and
  reads them with `bus::subscribe_to`. The journal records no bus message: what a message
  changes is journaled where it enters the graph, so a replay needs no bus (#117, ADR 0052).
- **Workspaces:** `achart-workspace` saves a graph into `workspace.json`, and the graph is
  rebuilt from it (#196, ADR 0035).
- **Desktop host:** `achart-desktop` opens a window and steps a graph of wasmtime plugins from
  winit's event loop, keeps each plugin's store in a file, and has a chart the user pans, zooms
  and reads with a crosshair. `demo/` runs it with the random-walk and SMA plugins (#230,
  ADR 0053).
- **Several windows:** `run_windows` runs a `MultiWindowApp` in several windows on one host,
  all drawn with one GPU device through `Gpu` and `WindowRenderer::with_gpu`. `Windows` lays
  out each window's charts, moves a chart between windows, and keeps linked charts' crosshair
  and symbol in step across windows over `crosshair.1` and `symbol.1`. `run` and `App` work as
  before. In the demo, N opens a window and M moves a chart (#131, ADR 0058).
- **Desktop workspaces:** `Host::open_workspace` and `Host::save_workspace` open and save a
  workspace folder with its plugins' stores, and `Host::undo`, `redo`, `replace`, `restart`,
  `replay` and `with_factory` rebuild plugin nodes with their links (#56, #239, ADR 0055).
- **Windows in workspaces:** `workspace.json` saves every window with its key, its charts'
  layout and its panels. `Windows::saved` gives them for a save and `Windows::restore` opens them
  again, and the demo saves its windows on Ctrl+S and reopens them on start (#243, ADR 0066).
- **Keybindings and preferences:** the desktop host's `Keymap` says which of the app's and the
  plugins' commands a key press runs, with the user's changes on top. `Preferences` keeps the
  app's settings, the settings each plugin's new nodes start with, and the key changes in one
  TOML file the user can edit, and lists the forms for a settings screen. The theme is an app
  setting the user switches while the app runs, and T switches it in the demo (#61, ADR 0056).
- **One app setting at a time:** `Preferences::set_app_value` saves one app setting and
  `reset_app_value` takes one out, writing nothing when the file already holds what they would
  write. The rest of `[app]` stays as the user left it, unknown keys included, so a settings
  screen or an app's own state, such as the source picker's pins, doesn't write every default
  (#480).
- **Plugin installs:** `achart-desktop` installs plugins from `.wasm` files into a folder the app
  picks, keeps what the user approved for each, and asks again when an upgrade asks for more.
  `PermissionPrompt` shows what a plugin asks for and confirms live orders on a second screen,
  and `PluginManager` lists the installed plugins and removes them. `achart-demo --install`
  shows the prompt (#59, ADR 0059).
- **Source catalogs:** the `source.catalog` service contract, in `achart_abi::catalog`, lets a
  source list and search what it can load, a page at a time, with the settings that load each
  entry. A source gives `compute_plugin!` a `catalog`, which the host builds with the new
  `InitCatalog` request outside the graph (#273, ADR 0067).
- **Theme layers and knobs:** a theme token's value may refer to other tokens, to the layers
  under the one that sets it with `below`, and combine them with `mix`, `alpha` and `*`. Nine
  knobs, such as `knob.roundness` and `knob.canvas`, move the tokens the base writes in terms of
  them. `Theme::source` says which layer set a token, and `Theme::warnings` lists the values it
  dropped and the colours below WCAG AA contrast. The built-in `color-blind` layer has colours
  for both modes (#255, ADR 0060).
- **Theme files** have `[light]` and `[dark]` sections and `modes`, and skip a name they don't
  know with a warning, so a theme written for a newer app still loads (#255, ADR 0060).
- **abi:** `SettingsSchema::decode_abi_11` reads ADR 0062's layout of the settings section,
  which ABI version 11 brings (#314): migration steps, built-in presets, and what a generated
  form needs. It refuses a panel's style groups (#294).
- **desktop:** `ThemeStack` builds the theme from the user's choice: the themes the chosen one
  builds on, the theme, the overlays, the user's `theme.toml` and the workspace's. It leaves out
  a file it can't read and says why, sets every duration to 0 when the app asks for reduced
  motion, and reads no file in safe mode (#257, ADR 0060).
- **desktop:** `App::system_mode_changed` and `MultiWindowApp::system_mode_changed` tell the app
  which mode the operating system shows, when a window opens and each time it switches, so a
  theme in the `system` mode follows it (#257).
- **desktop:** a window and a chart can have their own theme layer, which `Windows` saves in
  `workspace.json` and draws with: `set_theme`, `set_window_theme`, `set_chart_theme` and
  `MultiWindowApp::window_theme` (#257, ADR 0060).
- **host:** `resolve` resolves a node's settings from its schema's defaults and ordered layers,
  with the layer that set each value and a warning for each value it skipped. `migrate` brings
  a layer written for an older settings version up to the schema's with its steps and reports
  each value it dropped, and `SettingsForm::for_layer` describes the form for one layer of the
  stack, in the primary or the full view (#295, ADR 0062).
- **desktop:** plugins' HTTP requests, WebSocket connections and server-sent event streams
  reach the network. Requests run on a pool of six worker threads with ureq, and each
  connection and event stream on a thread of its own with tungstenite or ureq, over rustls with
  ring and the system's certificate verifier. Each response and event wakes the event loop,
  which steps the graph at once. No redirects are followed, a body past 16 MiB fails, each
  plugin has at most 6 requests in flight, and closing a node or the host closes its
  connections. Plugins may no longer set `accept-encoding`, which joins `RESERVED_HEADERS`
  (#231, #232, #233, ADR 0072).
- **desktop:** the host resolves each node's and series' settings from its stack of layers.
  `Host::set_settings_layer`, `set_layer_value`, `set_chart_symbol`, `set_chart_timeframe`,
  `move_chart` and `set_owner` replace what they change in one undo step, and
  `settings_form` and `settings_layer` serve a settings screen (#297, ADR 0062).
- **core:** `Graph::description` finds a node's description, and `LayerScope::owner_chain`
  gives the scopes an owner's nodes and series resolve from (#297).
- **abi:** `settings_schema::same_setting`, the comparison a value map and a `when` use (#295).
- **draw:** `Theme::resolve_tokens` puts a theme's colours, lengths, dashes and weights in place
  of the tokens in draw commands, so a host can draw part of a window in a theme of its own. A
  font stays a token until #383 (#257, ADR 0060).
- **host, desktop:** `Bus::deliver` returns the invocations of plugins' commands that reached
  no node, as `Unreached`, and the desktop host keeps them until the app takes them with
  `Host::take_unreached`, so the app can tell the user a command did nothing. `Host::deliver`
  delivers the bus outside a step (#282).
- **desktop:** when the loop ends with windows still open, after a quit from the macOS app menu
  or a failure, `App::exiting` and `MultiWindowApp::exiting` give the app the host to save. A
  failure and a failed save come back together as `DesktopError::Exit` (#281).
- **desktop:** `App::file_drop`, and `MultiWindowApp::file_drop` with the window's key, get
  the files dragged over a window and dropped on it as a `FileDrop`, each drag's files as one
  group, so an app can highlight the window and install the plugins dropped on it (#363).
- **host, host-wasmtime:** `with_section` returns a module with its custom sections called
  `name` replaced by one with the given payload, added last, so a test can run a plugin's code
  under another manifest. The `testing` module of `achart-host-wasmtime` re-exports it (#370).
- **desktop:** `WindowIcon::with_rgba` adds another size of the window icon. On Windows the
  title bar gets the smallest size that fills its icon at the window's scale and the taskbar
  the smallest that fills the large one, so a 16-pixel drawing stays sharp. winit gives X11 one
  image for every place, which it scales, so it gets the largest (#368).
- **desktop:** `MultiWindowApp::window_failed` tells the app that a window couldn't open, or
  that its renderer failed and the loop closed it. The other windows stay open (#249).
- **host-wasmtime, desktop:** `WasmtimeRuntime::with_cache` keeps each compiled plugin module
  in a folder the app passes in, signed with a key the app keeps, so a launch after the first
  loads its plugins without compiling them: 6.8 ms instead of 404 ms for the SMA plugin. Entries
  are named by the module's SHA-256 and the engine's settings, checked with HMAC-SHA256 before
  they load, and capped at 256 MiB, least recently used first. `Host::with_runtime` runs a host
  on such a runtime, `Host::module_compiler` gives a `ModuleCompiler` that compiles an
  installed plugin into the cache on another thread, and `compile_count` counts what was
  compiled (#415, ADR 0071).
- **host, core: running source catalogs:** `Bus::providers` lists every plugin that provides a
  service with its version, and `Bus::call_catalog` sends the app's request to one plugin's
  catalog, whose answer waits in a `Reply` the app drops to stop waiting. A plugin's own
  service call never reaches a catalog (#322). `PluginCatalog` opens a catalog from services
  made with `HostServices::for_catalog`: it sends Init first and refuses a plugin whose node
  has inputs, while the services refuse every call except a log or a forget, then sends
  `InitCatalog`, and fails the requests a catalog holds when it traps, runs out of fuel or
  fails. A catalog's services refuse a publish, a subscribe, a service call and a
  handle-commands call whatever its grants. `check_entry` checks an entry's values against
  the plugin's settings schema, input fields only. `Graph::connections` and `Graph::inputs`
  list a node's wires and input schemas. `Graph::abandon_group` ends a group by taking back
  only its edits, keeping nothing to redo, and journals an `AbandonGroup` mark that a replay
  makes alike (ADR 0045). The `achart-host-wasmtime` harness opens a catalog with
  `plugin_catalog_in` (#321, ADR 0067).
- **core: repairs after a load:** edits between `Graph::begin_repair` and `Graph::end_repair`
  change the graph, its revision and the journal but leave no undo step and keep the steps to
  redo, so an app can fix what it loaded and the user's first undo takes back the latest saved
  step. `begin_repair` refuses with `RepairError::Edited` after the first edit, undo, redo,
  group or step since the load. `end_repair` drops the saved steps that no longer apply on top
  of the repair, the first that clashes and every one beyond it, and says how many in
  `Repaired`; `end_repair_with` also drops the steps the app's own state no longer fits. The
  journal records the repair's edits and the history it leaves, so a replay builds the same
  graph and history (#465, ADR 0045).
- **desktop: catalogs and opening an entry:** `Host::open_catalog` runs a catalog with the
  plugin's defaults, your defaults (`YourDefaults`, at the settings version the preferences
  file wrote them for) and the workspace's values, the plugin's grants and a store of its own.
  `Host::step_catalogs` runs those with work and closes one that fails. `Host::open_entry`
  opens an entry as one undo group: the source's own layer, or a new source in its place with
  its wires and series moved, the chart's and linked charts' symbol and timeframe, the
  replaces they cause, your defaults' copy and the app's pane edit. It refuses a plugin with
  no catalog and a source with inputs or of another chart, and abandons the group if an edit
  fails partway, or returns `EntryError::NotTakenBack` if what it made can't be taken back
  (#321, ADR 0067).
- **desktop: catalogs reach the network:** a catalog opened with `Host::open_catalog` sends
  HTTP requests and opens connections and event streams as the plugin's nodes do, under the
  plugin's id, so they share its 6 requests in flight. `Host::step_catalogs` passes the
  network's responses on before it runs the catalogs, and closing a catalog closes its
  connections. The catalog test plugin asks for `user-hosts` and fetches the URL in its `url`
  setting (#430, ADR 0067, ADR 0072).
- **frontend-wgpu:** `Tessellator` builds the triangles and vertex bytes of a draw list on the
  CPU, and `WindowRenderer` draws through one, so benchmarks can count a frame's frontend work
  under Valgrind. `TextureRenderer` draws into a texture on the GPU without a window, for
  benchmarks that time a frame up to `Queue::submit`. It refuses an empty texture or one larger
  than the GPU allows with `RendererError::TextureSize` (#409, ADR 0070).
- **json:** `achart-json` holds the engine's `no_std` JSON value tree (`Json`), RFC 8259 parser
  (`parse`, `SyntaxError`, `MAX_DEPTH`) and indented writer (`write`), moved out of
  `achart-workspace` so the developer control channel can share them without linking the
  workspace format. `achart-workspace` uses it and re-exports `SyntaxError`, with no change to
  what it reads or writes (#513, ADR 0074).
- **web:** TypeScript wrapper in `web/src/` over the lite `wasm-bindgen` engine (`createChart`,
  `Chart`, `ChartError`, feeds, indicators, series, panes, theme layers, locale and time-zone
  probing, DOM input and resize observers, and `scripts/build-web.sh` compiling it into
  `web/dist/`), with unit tests and a browser test page (#347, ADR 0068).
- **json:** `write_compact` formats a `Json` value on one line with no trailing newline, keeping
  object members in insertion order and escaping line breaks and control characters in strings and
  member names, for line-delimited messages on the developer control channel (#514, ADR 0074).
- **frontend-canvas, chart and web:** `MeasureCache` and `CachedMeasure` keep canvas text
  measurements across frames, keyed by CSS font and text, with `clear` advancing
  `Measure::generation`. `ChartView::draw_measured` and `draw_in_measured` size the y-axes, align
  value labels and centre time labels from a `Measure` and keep the measured widths for input and
  hit-testing. `Session::paint` measures labels on the canvas through a cache cleared by
  `Session::clear_measure_cache`, `Session::draw_measured` draws with a caller's `Measure`,
  `Engine.clearMeasureCache` exports it to JavaScript, and the wrapper clears the cache before
  redrawing when `document.fonts` fires `loadingdone` (#528, ADR 0068).
- **abi, host, sdk:** `achart_abi::palette` (re-exported by `achart-host` and `achart-sdk`)
  defines the `palette.search` (`0.1.0`) and `palette.ask` (`0.1.0`) contracts, palette scopes
  (`Scope`), `SearchRequest`/`SearchAnswer`/`Row`/`RowAction`,
  `AskRequest`/`ChartContext`/`ContextNode`/`TimeRange`/`AskAnswer`/`PlanStep`/`PanePlace`,
  `Declaration`/`check_declaration`, every contract limit enforced on both encode and decode,
  and `encode_init_palette` for `Request::InitPalette` (#494, ADR 0075).
- **desktop:** `TrustMark` (with `TrustMark::new`, `TrustMark::from_oklch`, `TrustMark::ink` and
  `TrustMarkError`) holds the user's symbol and opaque colour, kept on `Host` via
  `Host::set_trust_mark` and `Host::trust_mark` outside every plugin-facing API and workspace
  file. `PermissionPrompt` and `PluginManager` accept it with `with_trust_mark` and
  `set_trust_mark`, and their shared `trust` layout pins a framed badge at the start of every
  trust screen's heading with WCAG AA ink contrast in both light and dark themes (#365, ADR
  0064).
- **host, host-wasmtime:** `PluginPalette` runs a plugin providing `palette.search` or
  `palette.ask` outside the graph with `InitPalette` and no ports (#495, ADR 0075).
  `HostServices::for_palette` (and `NodeLink::is_palette`) refuses publish, subscribe, service
  calls and handle-commands, and drops `bus`, `clipboard`, `files: pick` and `read-graph` from
  the instance's grants. `Bus::call_palette` routes app requests by plugin id with a `Licence`
  that joins `NodeLink::received_licence`, keeping other plugins' service calls from reaching a
  palette instance. `PaletteStorage` with `ModuleDigest` isolates each provider's store and
  clears it when the module changes, and `achart-host-wasmtime` adds `TestPalette`,
  `TestHost::palette_storage` and `plugin_palette_in`.

### Changed

- **core, view, series, market-series, draw:** add precomputed 64-row block summaries for `f64`
  columns so drawing and fitting a million rows in view stay within ADR 0070's 8 ms frame budget
  (#293). `achart-core` adds `BLOCK_SIZE` (64), `F64Block`, `F64Blocks`, `RowExtremes` and
  `Dataset::f64_blocks`, maintaining per-column `[min, max, offsets, all_finite]` summaries across
  `Dataset::new`, `copy_rows`, `append`, `update_last` and `replace` without allocating for
  datasets under 64 rows (`Dataset`'s manual `PartialEq` drops `StructuralPartialEq`).
  `achart-view`'s `SeriesFit::extent` skips interior blocks on linear and log axes, falling back
  to row scans only for edge rows and log-axis blocks straddling zero. `achart-series` adds
  `rows::safe_y_range`, and `Line`, `Area`, `Baseline`, `Histogram`, `Candles` and `OhlcBars` skip
  interior blocks via `F64Blocks` for blocks inside the finite-pixel range, producing bit-identical
  commands and hit shapes to row-by-row scans. `achart-draw` deduplicates `contrast::luminance`
  onto `oklch::linear_from_byte` and replaces `libm::atan2` in `Oklab::to_oklch` with a half-angle
  polynomial so the lite `.wasm` stays within its 157 KB gzipped budget. Removes `missed = 293`
  from `bench/budgets.toml`, leaving no missed benchmark budgets.
- **abi, host, sdk, view, series, market-series:** speed up the series plugin draw path so the
  plugin standard chart's 100,000-row pan and zoom frames clear ADR 0070's 8 ms budget (#452).
  `achart-abi` pre-sizes `Response::SeriesDrawn` to its exact wire byte length and decodes and
  encodes points, rectangles, segments and shapes directly without `rmp` per-field dispatch;
  `achart-sdk` hands exact-capacity response buffers to the host without an extra copy;
  `achart-host` reuses `PluginSeries`'s scratch response buffer across calls; `achart-view` uses
  galloping search and 64-bit column division in `pixel_columns` and hoists column, validity and
  scale dispatch out of `SeriesFit::extent`; and `achart-series` and `achart-market-series` skip
  per-row `pixel_of` calls within a precomputed finite-pixel value range and avoid intermediate bar
  and shape reallocations. On the reference machine, `frame/plugin/pan/100000` drops to 6.2 ms,
  `frame/plugin/zoom/100000` to 5.7 ms, and `plugin_call/series_draw` to 1.0 ms (1.4× the native
  candles' 0.72 ms).
- **core and chart:** `ChartView` caches each auto-scaled y-axis's fitted data span across frames
  (reusing it in `draw`, `draw_in`, `draw_measured`, `draw_in_measured` and `point_at`) and refits
  only when the pane, axis scale, viewport range, placed bound series or input dataset versions
  change (#453). `achart-core` adds `OutputVersion` and `Graph::output_version` so caches detect dataset resets, appends, updates, revises, node restarts and graph swaps in O(1). Crosshair
  moves at 1,000,000 rows (`crosshair/1000000`) drop from 12.6 ms to 2.4 ms on the reference machine,
  clearing ADR 0070's 4 ms budget.
- **chart and desktop:** `ChartView::draw_measured` and `draw_in_measured` round measured y-axis
  gutters up to 8-pixel steps, expand at once for wider labels, and wait 30 consecutive narrower
  frames before shrinking to the widest label seen during that wait so panning doesn't jump the
  plot (#442). Gutters re-fit at once when `Measure::generation` or the theme's `size.text-xs`
  changes, stay steady when panned past the data, reset when an axis side is removed or data is
  cleared, and fall back to 56 pixels scaled with `size.text-xs` (at least 24 pixels) when no
  labels measure positively. `achart-desktop` adds `Windows::draw_measured`, and
  `Windows::draw_window` measures chart axis and legend labels with the host's measurer in each
  chart's effective theme.
- **plugins and series:** the SMA and EMA plugins mark `period` as primary with unit `"bars"`,
  the alert sink marks `webhook` as `.local()` and `text` as `.not_local()`, and the native
  series (`achart-series` and `achart-market-series`) mark their `Style` groups with
  `GroupRole::Style` (#323, ADR 0062).
- **chart:** `ChartView::draw_measured` and `draw_in_measured` measure each legend value and emit
  it as its own `Command::Text` in its declared `LegendValue::paint`, advancing across the line by
  each piece's measured advance plus the separator's width. Unmeasured draws (`draw`, `draw_in`),
  single-value legends and non-positive or non-finite measurements fall back to a single text
  command (#441).
- **transforms:** `VolumeProfile` updates incrementally: an append adds only the new bars' shares
  to their rows, and an update of the last bar restores the exact row volumes saved before that
  bar was added and adds its new shares, so a new or forming bar no longer rescans the series or
  drifts from subtraction rounding. Only the rows that changed go out downstream, and every row
  matches a full rebuild to the bit (#449).
- **desktop:** `Preferences::set_app` keeps the saved settings of fields outside the schema it's
  given, such as those of the app's other schemas or of a newer version of the app, where it
  used to drop them. It still writes every field of its schema, defaults included (#480).
- **abi:** an unknown setting reads "isn't in the schema", which fits an app's settings as well
  as a plugin's, in place of "isn't a setting the plugin takes" (#480).
- **chart:** `ChartView` fills its area with the background token before it draws, so a chart
  drawn in a theme of its own shows its background (#257, ADR 0060).
- **abi:** `MAX_HOST_CALL_BYTES` lives in `achart-abi`, so a plugin can check a page against
  it; `achart-host` still exports it (#273, ADR 0067).
- **indicators:** the SMA, native and plugin, updates incrementally: a new or forming bar
  sums one window instead of every window, so its cost no longer grows with the series. The
  averages are the same to the bit (#431).
- **core, indicators and transforms:** `Recomputed`, the SMA, the EMA, `Resample` and `Align`
  send the rows that are new as an append of their own, after an update of the last row or a
  revise of the rows before them. A finished bar and the next one in one step, or a revise in
  the middle with new rows at the end, went out as one revise, which hid the new bars from an
  alert or a live broker's order gate, since those act only on appends. A row is new if its
  key comes after the last key sent, or equals it beyond the rows already sent with that key.
  A last row whose key moved later goes out as an update of the last row (#431).
- **trading:** `MaCross` updates incrementally: each update reads the changes on both averages
  and works out orders only from the earliest slow-average row either input's changes can reach,
  keeping the crossover state before it. The orders are the same to the bit (#446).
- **trading:** `LimitDip` updates incrementally: each update reads the changes on bars and fills
  and replays only from the earliest bar either input's changes can reach, keeping the position,
  resting order and cancel state before it. The orders are the same to the bit (#447).
- **trading:** `BacktestBroker` updates incrementally: each update reads the changes on bars and
  orders and replays only from the earliest bar either input's changes can reach, keeping the
  working orders, seen names, position and cash before it. The fills and positions are the same
  to the bit (#448).

### Fixed

- **desktop:** `Preferences` no longer overwrites hand edits made to `preferences.toml` while open
  or shares one `preferences.toml.partial` file across processes. Each save checks whether the file
  changed on disk since it was last read or written, re-reads it to apply the change on top (leaving
  the file alone if it changed to damaged lines, another version or a file past `MAX_BYTES`), and
  writes through a unique `<name>.<pid>.<n>.partial` file created with `create_new` that is removed
  if the write or rename fails (#483, ADR 0056).
- **market-series:** `markers` and `Markers` measure the last bar's length and each event's
  distance past it in session time on a session-time frame, using the frame's sessions, so closed
  periods such as nights and weekends don't end the last bar early (#433).
- **host:** a panel's message that runs out of fuel counts its whole tank in the node's meter,
  rather than no fuel (#455).
- **core:** a strategy behind a source that starts over and then appends the bars it fetched no
  longer orders on them at an armed live broker. The graph treats a source's append dated at or
  before the step it started on as history (#215, ADR 0047).
- **core:** a strategy no longer orders at an armed live broker on the bars its source appends
  after reconnecting without starting over. A source declares how late its live rows can be
  with the new `Node::live_window` (default 0), and rows dated more than that before the step
  carry history, so a source whose rows are dated before its step is held back until it
  declares a window (#220, ADR 0050). Plugin sources can't declare one yet (#224).
- **core:** `Graph::connect_feedback` refuses an output not keyed by time with
  `ConnectError::NotKeyedByTime`, since nothing could date the history it sends round the loop
  (#216, ADR 0047). `ConnectError` has a new variant.
- **core:** consumers are no longer woken for changes that alter nothing.
- **core:** a string column reuses dictionary entries that no row uses. A feed with a new label
  on every tick used to fill the dictionary until edits failed (#90).
- **draw, abi, frontends, market-series:** candle outlines lie inside the body's edge, as ADR
  0061 says, instead of half outside it. `Command::StrokeRects` outlines rectangles, and each
  frontend moves the line in by half its width once it knows the width in pixels; a rectangle
  too small for its outline is filled. A tool plugin may send it as draw-command tag 6. A host
  from before this change refuses an answer that holds it, as it refuses an unknown token
  (ADR 0048), so the command ships with ABI version 11 (#314), as the clip command (tag 5)
  does. The wgpu frontend draws a solid outline as four bands, so its corners have no notch
  (#389).
- **view, tools:** a log axis fits only values above zero, so a histogram's base of 0 or a
  negative column no longer stretches it, and an axis with nothing above zero has no span, as
  an empty one has none. `LogScale::pixel_of` maps zero and below to NaN on every pixel span,
  so series skip those values, and a trendline with an end there isn't drawn (#395).
- **frontend-wgpu, desktop:** a window whose surface wgpu loses gets a new surface and draws on,
  and a lost GPU device opens a new one and makes every window's renderer again on it. A
  window that can't open, or whose renderer fails, closes alone, where it used to end every
  window of the app (#249).
- **deps:** wasmtime 51.0.1 for its security advisories, and serde 1.0.230 because 1.0.229 was
  yanked.

### Build

- The workspace, strict lints and CI. CI also checks the crates build for `wasm32`, snapshots
  each crate's public API and runs mutation tests.
- `achart-bench` holds the scenarios of ADR 0070's budgets once, timed with criterion
  (`benches/times.rs`) and counted with gungraun on Linux (`benches/counts.rs`): frames, crosshair
  moves, graph steps, dataset edits, settings resolution, workspace open and save, series, both
  frontends' work per draw command, ABI messages and plugin calls of every role that exists.
  `bench/budgets.toml` lists every time and memory budget, and `scripts/check-budgets.sh`
  compares criterion's medians with them before a release. `scripts/public-api.sh` leaves out
  crates with `publish = false` (#408, #409, #410).
- **web CI:** `scripts/build-web.sh` checks `wasm-opt` against pinned binaryen 134
  (`scripts/install-binaryen.sh`), and `scripts/check-web-size.sh` enforces ADR 0068's lite
  `.wasm` (157,000 bytes gzipped) and esbuild-bundled lite JS (12,000 bytes gzipped) budgets.
  Playwright smoke tests run across Chromium, Firefox and WebKit at 2× DPR, gated by new `web`
  and `web-windows` CI jobs in `required`, and Dependabot watches `web/` for npm updates (#348,
  ADR 0068).
- **web release:** `.github/workflows/web-release.yml` builds, checks and packs the lite web
  package on `web-v*` tags, attaching `achart-<version>.tgz` and its SHA-256 checksum to a GitHub
  release without publishing to npm, and `web/README.md` documents internal installation, `?raw`
  theme imports and `'wasm-unsafe-eval'` CSP setup for `TJKDev1/achart-site` (#349, ADR 0068).
