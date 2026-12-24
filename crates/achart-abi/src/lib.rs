//! Wire format of the AChartEngine plugin ABI (ADR 0001).
//!
//! The host and a plugin exchange MessagePack messages through plugin memory. This crate
//! encodes and decodes them, so the host (`achart-host`) and plugins agree on every byte without
//! a plugin linking the host. A compute plugin answers three [`Request`]s:
//!
//! - **Init**, with the node's [`Settings`], once after the plugin is loaded. The plugin answers
//!   with its ports, [`Response::Ports`], or [`Response::Error`].
//! - **Update**, with the step's time, whether the node starts over, the time to load older
//!   rows from if the host asked for them (ADR 0036), the node's random number generator, the
//!   changes on each input port since the last update (DESIGN §6.3) and the results of the
//!   plugin's I/O calls that finished since then. The plugin answers with its changes per
//!   output port, the generator after it drew from it and whether it asks to update again in the
//!   next step, [`Response::Changes`], or [`Response::Error`]. The host keeps the generator
//!   (DESIGN §7).
//! - **`OutputsFor`**, with the schemas feeding the node's inputs, whenever the graph derives the
//!   node's output schemas (ADR 0032). The plugin answers with its output schemas,
//!   [`Response::Outputs`]. A plugin built before this request answers [`Response::Error`],
//!   and the host keeps its declared schemas (ADR 0043).
//!
//! A tool plugin, which makes one kind of drawing, answers three other requests instead, the
//! calls of `achart_tools::Tool` (ADR 0038, ADR 0048):
//!
//! - **Create**, with the pixel the user pressed and the plot's [`Frame`](achart_tools::Frame).
//!   The plugin answers with the new drawing's state and the part the pointer drags,
//!   [`Response::Created`].
//! - **Drag**, with a drawing's state, the part grabbed, the pointer's move and the frame. The
//!   plugin answers with the new state, [`Response::Dragged`].
//! - **Draw**, with a drawing's state, the frame and whether it is selected. The plugin answers
//!   with draw commands and the shapes of the drawing's parts, [`Response::Drawn`].
//!
//! A tool answers [`Response::Error`] when it can't, such as for a state that isn't its own.
//!
//! A series plugin, which draws one kind of series such as candles, answers three more, the
//! calls of `achart_series::Series` with its inputs' rows kept in the plugin (ADR 0065):
//!
//! - **Bind**, with the series' settings. The plugin answers with what the series reads: a
//!   schema for each input, the main one first and keyed by time, the columns its axis fits and
//!   the values its legend shows, [`Response::Bound`].
//! - **Feed**, with the changes on each input since the last Feed, carrying only the key and
//!   the columns Bind declared. The plugin applies them to its copy of each input and answers
//!   [`Response::Fed`].
//! - **Draw series**, with the settings and the frame of the series' pane. The plugin answers
//!   with draw commands and the shapes a pointer may hit, each naming a row of the main input,
//!   [`Response::SeriesDrawn`].
//!
//! A panel plugin, such as a watchlist, is a graph node that speaks the compute messages and
//! also draws and takes input between steps. It answers four more requests, the [`panel`]
//! module's [`PanelRequest`](panel::PanelRequest) and [`PanelResponse`](panel::PanelResponse),
//! which are types of their own so that only a panel links their codec (ADR 0063):
//!
//! - **Theme**, with the theme's resolved lengths and durations by name. The plugin keeps them
//!   for its layout and answers Done.
//! - **View**, with the panel's size, its surface step and whether it has keyboard focus. The
//!   plugin answers with its draw list, a title, the focused text field and a popover.
//! - **Input**, with one pointer, wheel, key, touch or text event. The plugin answers whether it
//!   used it (`Handled::used`), needs a View, wants its node woken, and the cursor to show.
//! - **App data**, with bytes the app sets for the panel, such as a watchlist's rows, under a name
//!   that says what they are. The plugin keeps what it shows and answers Done (ADR 0102).
//!
//! A shell plugin arranges every window of the app (ADR 0064). It is one instance outside the
//! graph, which answers the [`shell`] module's [`ShellRequest`](shell::ShellRequest) with a
//! [`ShellResponse`](shell::ShellResponse):
//!
//! - **Theme** and **Input**, as a panel's, the Input naming its window;
//! - **Start**, with the state it saved last, and **Save**, which asks for its state;
//! - **Installed**, with the panel and tool plugins, the active tool and the commands it can
//!   offer;
//! - **View**, with one window's size, areas, charts, panels and keyboard target. The shell
//!   answers with the window's items: its own drawing, the charts and the panels, each in an
//!   area;
//! - **Command**, one of the shell's own commands.
//!
//! While it handles a button press or release, a key press, typed text or one of its commands,
//! the shell may change the app through the host calls 17 to 33, 36 and 39, [`HostRequest::Shell`].
//!
//! A source plugin with a catalog also answers **`InitCatalog`**, with the settings the
//! workspace resolves for a node with no owner (ADR 0062), by setting itself up as its
//! catalog: it answers with no ports and gets Updates as a node does, in which it serves the
//! [`catalog`] contract, the list of what the source can load (ADR 0067).
//!
//! A plugin that provides the [`palette`] contracts (`palette.search` or `palette.ask`) answers
//! **`InitPalette`** in the same way, outside the graph (ADR 0075).
//!
//! A source plugin that provides the [`quotes`] contract, `source.quotes`, answers
//! **`InitQuotes`** in the same way too. The instance gives the last price and the daily change
//! of the entries the app shows (ADR 0102).
//!
//! Only changes cross the boundary. A plugin keeps its own copy of each input by applying them,
//! the way the graph keeps its copy of each output.
//!
//! While it answers, a plugin can call the host with a [`HostRequest`], such as a log line,
//! through its `achart::host_call` import, and the host answers with a [`HostResponse`]
//! (ADR 0014).
//!
//! The [`bus`] module holds the messages of the topics the engine defines (ADR 0029,
//! ADR 0052), and the [`tags`] module the port tags the host knows (ADR 0031).
//!
//! Before any of that, the host reads the plugin's [`Manifest`] from a custom section of its
//! module (ADR 0012), which the [`manifest`] module describes. A plugin may also declare the
//! settings its node takes, in another section that the [`settings_schema`] module describes
//! (ADR 0040), so the host can check a node's settings and an app can show a form for them,
//! the services it provides to other plugins and needs from them, in a third that the
//! [`services`] module describes (ADR 0046), and the commands it offers the app, with their
//! keybindings and menu entries, in a fourth that the [`commands`] module describes
//! (ADR 0052).
//!
//! # Layout
//!
//! Every message is an array whose first element is a tag. Requests, responses, host calls
//! and the host's answers to them each number their tags separately. Lengths, counts and times
//! (nanoseconds, [`Timestamp`](achart_core::Timestamp)) are MessagePack integers.
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Manifest, in the `achart.manifest` section | `[abi_version, id: str, version: str, roles: [role, ...], permissions: [permission, ...]]` or `[abi_version, id: str, version: str, roles: [role, ...], permissions: [permission, ...], name: str]`; role `0` compute, `1` sink, `2` tool, `3` series, `4` panel, `5` shell; a shell lists no permissions |
//! | Settings schema, in the `achart.settings` section | `[version: int, groups: [group, ...], presets: [preset, ...], steps: [step, ...]]`, which [`settings_schema`] describes |
//! | Services, in the `achart.services` section | `[provides: [[name: str, version: str], ...], needs: [[name: str, range: str], ...]]`, which [`services`] describes |
//! | Commands, in the `achart.commands` section | `[commands: [[id: str, title: str] or [id: str, title: str, meta], ...], keybindings: [[chord, command: str], ...], menu: [[context, command: str], ...]]`, which [`commands`] describes |
//! | Init request | `[0, abi_version, settings: bin, orders: bool or nil]` |
//! | Granted orders, in Init | nil without the `orders` permission, `false` for paper, `true` for live, as the manifest writes them |
//! | Settings, inside Init's `bin` | `{name: value, ...}`, written with the names in byte order; a value is a bool, integer, f64 or str |
//! | Update request | `[1, now, starting_over: bool, load_older: int or nil, rng, inputs: [changes, ...], results: [result, ...]]` |
//! | `OutputsFor` request | `[2, inputs: [schema, ...]]` |
//! | Create request | `[3, at: point, frame]` |
//! | Drag request | `[4, state: bin, drag, frame]` |
//! | Draw request | `[5, state: bin, frame, look]` |
//! | Bind request | `[6, settings: bin]` |
//! | Feed request | `[7, inputs: [changes, ...]]` |
//! | Draw series request | `[8, settings: bin, frame]` |
//! | Theme request | `[9, lengths: [[name: str, pixels: f32], ...], durations: [[name: str, millis], ...], plugin lengths, plugin durations]`, the plugin's tokens by short name |
//! | View request | `[10, size: [width: f32, height: f32], step: 0 to 3, focused: bool]` |
//! | Input request | `[11, window: nil, event]` to a panel, `[11, window, event, chart or nil]` to the shell, the chart only for a secondary-button press on one |
//! | Start request | `[12, state: bin or nil]` |
//! | Installed request | `[13, panels: [[plugin: str, name: str], ...], commands: [[plugin: str or nil, id: str, title: str, chords: [chord, ...], chord labels: [str, ...], menus: [context, ...], on: bool or nil], ...], tools: [[plugin: str, name: str], ...], active tool: str or nil]`, chord and context as in the `achart.commands` section, one chord label for each chord as the host's platform writes it, `on` whether a toggle is on, nil for a command that isn't one or whose state is unknown, and the active tool one of `tools` |
//! | Shell's view request | `[14, window, size: [width: f32, height: f32], content: rect, title bar: rect or nil, charts: [[chart, symbol: str, timeframe: str, link group or nil, readout or nil, source: [name: str, connection state or nil, timeframes: [str, ...]] or nil, part: [left: f64, top: f64, right: f64, bottom: f64]], ...], panels: [[node, plugin: str, title: str], ...], active: chart or nil, keyboard target, zone: [name: str, offset: str]]`, each edge of a part 0 to 1, a readout as `[value: str, change or nil]`, a change as `[amount: str, percent: str or nil, direction: 0 up, 1 down or 2 flat, since: 0 bar, 1 session close or 2 day]`, and a connection state as in the connection state call |
//! | Command request | `[15, command: str, window]` |
//! | Save request | `[16]` |
//! | Keyboard target | `[0]` the shell, `[1, chart]` or `[2, node]` |
//! | `InitCatalog` request | `[17, abi_version, settings: bin]` |
//! | `InitPalette` request | `[18, abi_version, settings: bin]` |
//! | `InitQuotes` request | `[19, abi_version, settings: bin]` |
//! | App data request | `[20, name: str, data: bin]`, to a panel |
//! | Call result, in Update | `[id, 0, value: bin]`, or `[id, 1, kind, message: str]` if the call failed |
//! | Ports response | `[0, inputs: [schema, ...], outputs: [schema, ...]]`, or `[0, inputs: [schema, ...], outputs: [schema, ...], optional inputs: [int, ...]]` when some inputs may stay unconnected, with their port numbers in ascending order |
//! | Changes response | `[1, outputs: [changes, ...], rng]`, or `[1, outputs: [changes, ...], rng, update_again: bool]` when the node asks to update again |
//! | Error response | `[2, message: str]` |
//! | Outputs response | `[3, outputs: [schema, ...]]` |
//! | Created response | `[4, state: bin, dragging: part]` |
//! | Dragged response | `[5, state: bin]` |
//! | Drawn response | `[6, commands: [command, ...], parts: [[part, shape], ...]]` |
//! | Bound response | `[7, inputs: [schema, ...], fit: [[input, column: str], ...], include: [f64, ...], legend: [[input, column: str, label: str, paint], ...]]`; at least one input, the first keyed by time, and every `input` one of them |
//! | Fed response | `[8]` |
//! | Series drawn response | `[9, commands: [command, ...], shapes: [[row, shape], ...]]` |
//! | Done response | `[10]` |
//! | Viewed response | `[11, commands: [command, ...], title: str, text area: [field: rect, caret: rect] or nil, popover: [rect, [command, ...]] or nil]` |
//! | Handled response | `[12, used: bool, redraw: bool, wake: bool, cursor]`; cursor `0` arrow, `1` hand, `2` text, `3` resize left-right, `4` resize up-down |
//! | Shell's viewed response | `[13, items: [item, ...], text area: [field: rect, caret: rect] or nil]` |
//! | Item | `[0, step, commands: [command, ...], regions: [rect, ...]]` the shell's drawing, `[1, area: rect, chart or nil, legend: [x: f32, y: f32] or nil, header width: f32 or nil]` the whole chart layout or one chart alone, with where its legends start and the width of the header, which is what the shell draws above them (left out without one), or `[2, node, area: rect, step]` a panel |
//! | Saved response | `[14, state: bin]` |
//! | Event | `[0, action, point, modifiers]` pointer, `[1, point, delta, modifiers]` wheel, `[2, key, unmodified: key, state, modifiers]` key, `[3, phase, finger, point]` touch, `[4]` focus gained, `[5]` focus lost, `[6, text: str, cursor: [start, end] or nil]` preedit, or `[7, text: str]` commit |
//! | Pointer action | `[0]` moved, `[1, button]` pressed, `[2, button]` released, or `[3]` left; button `[0]` primary, `[1]` secondary, `[2]` middle, `[3]` back, `[4]` forward, or `[5, number]` |
//! | Wheel delta | `[0, x: f32, y: f32]` in lines, or `[1, x: f32, y: f32]` in pixels |
//! | Key | `[0, named]` with `named` 0 to 30 in the order of `NamedKey`, `[1, text: str]`, or `[2]` another key; ABI 11 hosts send Menu (30) as `[2]` to panels and shells; state `0` pressed, `1` repeated, `2` released |
//! | Modifiers | an integer of bits: `1` shift, `2` control, `4` alt, `8` meta |
//! | Touch phase | `0` started, `1` moved, `2` ended, `3` cancelled |
//! | Frame | `[x scale, y scale]` |
//! | X scale | `[0, start, end, pixels: span]` a time scale, or `[1, start, end, pixels: span, origin, sessions: [[open, close], ...]]` a session-time scale, whose origin is the session time of the first session's open, or 0 without sessions |
//! | Y scale | `[scale, domain: span, pixels: span]`; scale `0` linear, `1` log |
//! | Span | `[start: f64, end: f64]` |
//! | Drag | `[part, from: point, to: point]` |
//! | Part | `[0]` the body, or `[1, handle]` |
//! | Look | `0` plain, `1` selected |
//! | Point | `[x: f32, y: f32]`, in pixels |
//! | Rect | `[x: f32, y: f32, width: f32, height: f32]` |
//! | Paint | `[0, 0xRRGGBBAA]` a colour, `[1, name: str]` a colour token, such as `color.drawing`, `[2, name: str, steps: u8]` a colour token raised `steps` up the ladder of surfaces, or `[3, steps: u8]` the surface `steps` above the one drawn on |
//! | Length | `[0, pixels: f32]`, or `[1, name: str]` a length token, such as `width.drawing` |
//! | Font | `[1, name: str]` a font token, such as `font.ui` |
//! | Weight | `[0, weight: uint]`, or `[1, name: str]` a weight token, such as `weight.text` |
//! | Dash | `[0, lengths: [f32, ...]]`, empty for a solid line, or `[1, name: str]` a dash token, such as `dash.drawing` |
//! | Stroke | `[color: paint, width: length, dash]` |
//! | Fill rects command | `[0, color: paint, [rect, ...]]` |
//! | Fill triangles command | `[1, color: paint, [[point, point, point], ...]]` |
//! | Segments command | `[2, stroke, [[point, point], ...]]` |
//! | Polyline command | `[3, stroke, [point, ...]]` |
//! | Text command | `[4, origin: point, content: str, size: length, color: paint, font, weight]` |
//! | Clip command | `[5, offset: point, rect, [command, ...]]`, at most [`MAX_CLIP_DEPTH`] clips deep |
//! | Stroke rects command | `[6, stroke, [rect, ...]]` |
//! | Shadow command | `[7, rect, radius: length, color: paint, offset: length, blur: length]`, at most [`MAX_SHADOWS`] in a list |
//! | Disc shape | `[0, center: point, radius: f32]` |
//! | Segment shape | `[1, [point, point]]` |
//! | Rect shape | `[2, rect]` |
//! | Changes | `[change, ...]` |
//! | Reset | `[0, dataset]` |
//! | Append | `[1, dataset]` |
//! | Update last | `[2, dataset]` |
//! | Revise | `[3, start, end, dataset]` |
//! | Schema | `[columns: [[name, type], ...], key: type or nil, tags: [str, ...]]` |
//! | Dataset | `[columns: [[name, type, values, validity, meta], ...], key: name or nil]` |
//! | Type | `0` f64, `1` i64, `2` timestamp, `3` str, `4` bool |
//! | Column metadata | nil for the default, or `[precision, unit, licence]` |
//! | Precision | `[0]` auto, `[1, decimals]`, or `[2, step: f64]` |
//! | Unit | `[0]` none, `[1]` percent, or `[2, label: str]` |
//! | Licence | `[export, redistribute]`, each `0` allowed or `1` forbidden |
//! | Rng | `[s0, s1, s2, s3]`, xoshiro256\*\*'s state as integers, not all 0 |
//! | Log host call | `[0, level, message: str]`; level `0` error, `1` warn, `2` info, `3` debug, `4` trace |
//! | Storage get host call | `[1, key: str]` |
//! | Storage set host call | `[2, key: str, value: bin]` |
//! | Storage delete host call | `[3, key: str]` |
//! | Storage keys host call | `[4]` |
//! | Forget host call | `[5, id]` |
//! | HTTP host call | `[6, method, url: str, headers: [[name: str, value: str], ...], body: bin, secrets]`; method `0` GET, `1` HEAD, `2` POST, `3` PUT, `4` PATCH, `5` DELETE |
//! | Connect host call | `[7, url: str, protocols: [str, ...], secrets]` |
//! | Send host call | `[8, id, message, secrets]`; message `[0, text: str]` or `[1, bytes: bin]` |
//! | Event stream host call | `[9, url: str, headers: [[name: str, value: str], ...], secrets]` |
//! | Publish host call | `[10, topic: str, message: bin]` |
//! | Subscribe host call | `[11, topic: str]` |
//! | Service call | `[12, service: str, request: bin]` |
//! | Serve host call | `[13, service: str]` |
//! | Respond host call | `[14, request, response: bin]` |
//! | Handle commands host call | `[15]` |
//! | Measure text host call | `[16, content: str, size: f32, font, weight]` |
//! | Shell host calls | `[17]` open window, `[18, window]` close window, `[19, window, keyboard target]`, `[20, window, plugin: str]` open panel, `[21, node]` close panel, `[22, node, window]` move panel, `[23, chart, direction, place]` split chart, `[24, chart]` remove chart, `[25, chart, window]` move chart, `[26, chart, symbol: str]` of 1 to 64 bytes, `[27, chart, timeframe: str]` of 1 to 16, `[28, chart, link group or nil]`, `[29, window, [plugin: str or nil, command: str], node or nil]` run command, `[30, node, target, variant, view]` open settings, `[31]` plugin manager, `[32]` install, `[33, window, scope: uint or nil, anchor: rect or nil]` open palette; direction `0` side by side, `1` one above the other; place `0` before, `1` after; target `0` node to `5` preset, variant `0` all to `3` symbol and timeframe, view `0` primary, `1` full; scope `0` commands to `5` ask |
//! | Command state host call | `[34, command: str, on: bool]`, whether one of the plugin's toggle commands is on (ADR 0078) |
//! | Write clipboard host call | `[35, text: str]`, a panel's copy or cut (ADR 0009) |
//! | Request order host call | `[43, request, anchor: [x, y, width, height] or nil]`, with `request` as [`OrderRequest`](orders::OrderRequest) says, for a panel whose user pressed something (ADR 0105) |
//! | Can order host call | `[44]`, answered with a bool: whether a request of the panel can reach a broker (ADR 0105) |
//! | Connection state host call | `[38, state]`, how a source's connection stands: `0` connected, `1` connecting, `2` reconnecting, `3` offline or `4` error ([ADR 0064](https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0064-shell-role.md)) |
//! | Quoted entries host call | `[40]`; each result is the set of entries to quote ([ADR 0102](https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0102-quotes-from-a-source.md)) |
//! | Report quotes host call | `[41, report: bin]`, the report as the [`quotes`] module describes it |
//! | Secret uses | `[use, ...]`; use `[0, secret: str, place]` or `[1, key: str, key form, algorithm, message: [part, ...], encoding, place]` (ADR 0026) |
//! | Secret place | `[0, header: str]`, `[1, query parameter: str]` or `[2, marker: str]` |
//! | Message part | `[0, bytes: bin]` or `[1, token: str]` |
//! | Key form, algorithm, encoding | key form `0` UTF-8, `1` base64; algorithm `0` HMAC-SHA256, `1` HMAC-SHA512; encoding `0` lower-case hex, `1` upper-case hex, `2` base64 |
//! | Done answer to a host call | `[0]` |
//! | Pending answer to a host call | `[1, id]` |
//! | Error answer to a host call | `[2, kind, message: str]` |
//! | Value answer to a host call | `[3, value: bin]`, the call's value answered at once |
//! | Error kind | `0` denied, `1` unknown call, `2` too large, `3` malformed, `4` failed |
//! | Call values, in a call result's `bin` | see [`CallValue`] |
//!
//! ABI version 11 numbers the messages of the series, panel and shell roles:
//!
//! | Role | Manifest | Requests | Responses | Host calls |
//! |------|----------|----------|-----------|------------|
//! | Series ([ADR 0065](https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0065-series-plugins.md)) | `3` | Bind `6`, Feed `7`, Draw series `8` | Bound `7`, Fed `8`, Series drawn `9` | none |
//! | Panel ([ADR 0063](https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0063-panel-role-and-achart-ui.md)) | `4` | Theme `9`, View `10`, Input `11`, App data `20` | Done `10`, Viewed `11`, Handled `12` | Measure text `16`, answered with the value form `[3, value: bin]`, and write clipboard `35` during an Input |
//! | Shell ([ADR 0064](https://github.com/TJKDev1/achartengine/blob/main/docs/adr/0064-shell-role.md)) | `5` | Theme `9` and Input `11` as a panel's, Start `12`, Installed `13`, View `14`, Command `15`, Save `16` | Done `10`, Handled `12`, Viewed `13`, Saved `14` | `17` to `33` |
//!
//! A panel's Input is `[11, nil, event]` and the shell's `[11, window, event, chart or nil]`,
//! and both answer `[12, handled, redraw, wake, cursor]`, where wake is always false for a
//! shell. `InitCatalog` keeps request tag 17, `InitPalette` tag 18 and `InitQuotes` tag 19,
//! after these.
//!
//! Column values are raw little-endian arrays in a `bin`, so a column crosses as one copy:
//! 8 bytes a row for `f64`, `i64` and timestamps, and a byte of 0 or 1 a row for `bool`. A `str`
//! column is `[dictionary: [str, ...], codes: bin]`, with a little-endian `u32` code a row.
//!
//! A column's validity is nil when every row has a value. Otherwise it is a `bin` of one bit a
//! row in Arrow's layout, [`Validity`](achart_core::Validity): row `n` is bit `n % 8` of byte
//! `n / 8`, counting from the least significant bit, and a set bit means the value is there
//! (ADR 0015). It must have exactly `rows.div_ceil(8)` bytes, and the bits past the last row are
//! ignored. The values still hold a placeholder in a missing row.
//!
//! A column's metadata, [`ColumnMeta`](achart_core::ColumnMeta), says how to show its values
//! and what their licence allows (ADR 0016). It is nil when every part has its default:
//! precision auto, no unit, export and redistribution allowed. A writer may also spell the
//! default out. An unknown precision or unit tag, a licence rule other than `0` or `1`, or a
//! licence with more or fewer than two rules, is an error: a new kind of precision, unit or
//! licence rule needs a new `ABI_VERSION`.
//!
//! Decoding reads bytes the other side wrote, so it returns an error instead of panicking and
//! never reserves room for values the input claims but lacks. It also turns every NaN into the
//! same NaN, so plugins can't make runs differ through NaN bit patterns (ADR 0005). A token name
//! the build doesn't know, from a plugin built against a newer engine, doesn't decode (ADR 0048).
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

pub mod bus;
pub mod catalog;
pub mod commands;
mod const_write;
mod data;
mod host_call;
pub mod manifest;
mod message;
pub mod orders;
pub mod palette;
pub mod panel;
pub mod quotes;
mod read;
mod series;
pub mod services;
mod settings;
pub mod settings_schema;
pub mod shell;
pub mod tags;
mod tool;
mod write;

pub use commands::Commands;
pub use host_call::{
    CallResult, CallValue, ConnectionState, ErrorKind, HostError, HostRequest, HostResponse,
    HttpMethod, HttpResponse, KeyForm, LogLevel, MAX_HOST_CALL_BYTES, MacAlgorithm, MessagePart,
    SecretPlace, SecretUse, ServiceRequest, Signature, SignatureEncoding, SocketEvent,
    SocketMessage,
};
pub use manifest::{Manifest, ManifestError};
pub use message::{
    ABI_VERSION, Request, Response, encode_bind, encode_create, encode_drag, encode_draw,
    encode_draw_series, encode_feed, encode_init, encode_init_catalog, encode_init_palette,
    encode_init_quotes, encode_outputs_for, encode_update,
};
pub use services::Services;
pub use settings::{Setting, SettingError, Settings, SettingsCodec};
pub use settings_schema::{InvalidSettings, SettingsSchema};
pub use tool::{MAX_CLIP_DEPTH, MAX_SHADOWS};

use achart_core::DatasetError;
use core::fmt;

/// Why bytes couldn't be decoded as a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The value at byte `at` isn't the one the layout has there.
    Malformed {
        /// What the layout has there, as "what: shape", such as "a column name: a str".
        expected: &'static str,
        /// The offset of the value from the start of the message.
        at: usize,
    },
    /// A column's values don't make a valid dataset, such as an unsorted key.
    InvalidDataset(DatasetError),
    /// The message is complete at byte `at`, but more bytes follow.
    TrailingBytes {
        /// The offset of the first byte after the message.
        at: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { expected, at } => write!(f, "expected {expected} at byte {at}"),
            Self::InvalidDataset(error) => write!(f, "invalid dataset: {error}"),
            Self::TrailingBytes { at } => write!(
                f,
                "the message is complete at byte {at}, but more bytes follow"
            ),
        }
    }
}

impl core::error::Error for DecodeError {}

/// Why a message couldn't be encoded: a string, column or list in it is longer than `u32::MAX`,
/// which MessagePack can't express. Plugin memory is 32-bit, so it wouldn't fit in a plugin anyway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLarge;

impl fmt::Display for TooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the message has a length past u32::MAX")
    }
}

impl core::error::Error for TooLarge {}

#[cfg(test)]
mod tests;
