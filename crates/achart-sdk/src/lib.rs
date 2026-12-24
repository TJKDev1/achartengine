//! Rust SDK for AChartEngine plugins.
//!
//! A plugin is a WASM module that speaks the plugin ABI (ADR 0001). With this crate, a compute
//! plugin is an ordinary [`Node`](achart_core::Node) and a function that builds it from the
//! node's settings. [`compute_plugin!`] exports that function to the host, with the plugin's id
//! and the permissions it asks for:
//!
//! ```
//! use achart_sdk::Settings;
//! use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
//!
//! /// A node with no ports, to keep the example short.
//! #[derive(Debug)]
//! struct Nothing;
//!
//! impl Recompute for Nothing {
//!     fn inputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn outputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn recompute(
//!         &mut self,
//!         _context: &mut Context<'_>,
//!         _inputs: &[&Dataset],
//!     ) -> Result<Vec<Dataset>, NodeError> {
//!         Ok(Vec::new())
//!     }
//! }
//!
//! /// Builds the node from its settings, which this plugin has none of.
//! fn nothing(_settings: &Settings) -> Result<Recomputed<Nothing>, String> {
//!     Ok(Recomputed::new(Nothing))
//! }
//!
//! achart_sdk::compute_plugin!(nothing, id = "example.nothing");
//! ```
//!
//! A sink, whose node has inputs and no outputs, is exported the same way with [`sink_plugin!`]
//! (ADR 0029).
//!
//! A tool plugin makes one kind of drawing, such as a trendline. It is a
//! [`Tool`](achart_tools::Tool), which [`tool_plugin!`] exports, and the host's editor calls it
//! as it calls a native tool (ADR 0038, ADR 0048).
//!
//! A series plugin draws one kind of series, such as candles. It is a
//! [`Series`](achart_series::Series), which [`series_plugin!`] exports: the SDK keeps a copy of
//! each input the series binds, fed by the changes the host sends, and calls the series' `bind`
//! and `draw` as the host calls a native series (ADR 0065).
//!
//! A panel plugin, such as a watchlist, is a node that also draws in its area of a window and
//! takes input there between steps. It is a [`Panel`], which [`panel_plugin!`] exports: the
//! SDK keeps the theme's lengths from the host's Theme message and measures text through the
//! host with [`host::Measurer`] (ADR 0063).
//!
//! A shell plugin arranges every window of the app: where the charts and panels go, and the
//! toolbars, tabs and menus around them. It is a [`Shell`], which [`shell_plugin!`] exports: the
//! SDK builds it each time the host starts it, from the state it last saved, and keeps it
//! between messages. Its calls in [`host::shell`] change the windows, panels and charts for the
//! user (ADR 0064).
//!
//! Build the plugin as a `cdylib` for `wasm32-unknown-unknown`. The exports exist only there,
//! so the plugin's own tests run natively and can drive it through [`ComputePlugin`],
//! [`palette::PaletteHarness`], [`answer_tool`], [`answer_series`], [`PanelPlugin`] and
//! [`ShellPlugin`], which answer requests the way the exports do.
//!
//! The SDK keeps a copy of each input by applying the changes the host sends, so the node gets
//! the whole dataset with each update, as it would in a graph. [`Recomputed`] turns a function
//! from whole inputs to whole outputs into a node, for a plugin that doesn't want to handle
//! changes (DESIGN §6.3).
//!
//! A node whose output columns depend on its inputs', such as a transform that passes extra
//! columns through, overrides [`outputs_for`](achart_core::Node::outputs_for). The SDK calls it
//! when the graph derives the node's output schemas, and the host keeps the declared outputs'
//! tags (ADR 0043).
//!
//! The [`host`] module calls the host as ordinary functions, such as [`host::log`], which adds
//! a line to the node's log, and [`host::storage`], the plugin's private key-value store.
//!
//! [`Recomputed`]: achart_core::Recomputed

#![cfg_attr(
    target_arch = "wasm32",
    expect(
        unsafe_code,
        reason = "the exports read and write the buffers the host hands over by pointer"
    )
)]

mod compute;
#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod export;
pub mod host;
pub mod palette;
mod panel_role;
pub mod quotes;
mod series_role;
mod shell_role;
mod tool;

pub use achart_abi::manifest::Orders;
/// A permission a plugin asks for in [`compute_plugin!`]. The host reads it back as
/// `achart_host::manifest::Permission`, which owns its strings.
pub use achart_abi::manifest::StaticPermission as Permission;
/// The values of the panel messages: what a panel's [`Panel::view`] and [`Panel::input`] take
/// and return (ADR 0063).
pub use achart_abi::panel;
/// The values of the shell messages and calls: what a shell's [`Shell`] methods take and
/// return, and the [`ShellCall`](shell::ShellCall)s of [`host::shell`] (ADR 0064).
pub use achart_abi::shell;
pub use achart_abi::{Setting, SettingError, Settings, SettingsCodec};
pub use achart_series::{dash_setting, paint_setting};
pub use compute::ComputePlugin;
pub use panel_role::{Panel, PanelPlugin};
pub use series_role::{SeriesInputs, answer_series};
pub use shell_role::{Shell, ShellPlugin};
pub use tool::answer_tool;

/// The settings schema a plugin declares in [`compute_plugin!`], [`sink_plugin!`],
/// [`series_plugin!`] or [`panel_plugin!`], so the host can check a node's settings before Init,
/// migrate older layers and show a form for them (ADR 0040, ADR 0062). A field's
/// `with_aliases` and `with_keywords` let search find it by other words, such as `lookback`
/// for "Period", within a command's caps (ADR 0077).
///
/// ```
/// use achart_sdk::core::ColumnType;
/// use achart_sdk::settings_schema::{
///     Choice, Field, Group, LineStyle, OutOfRange, Preset, Rename, SettingsSchema, Step, ToSchema,
///     Transform, Value, ValuePair, check_static,
/// };
///
/// const METHODS: &[Choice] = &[
///     Choice { value: "sma", label: "Simple" },
///     Choice { value: "ema", label: "Exponential" },
/// ];
///
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[
///     Group::inputs(
///         "Inputs",
///         &[
///             Field::column("column", "Source", "close", &[ColumnType::F64]),
///             Field::int("period", "Period", 20, 1..=500, 1)
///                 .primary()
///                 .with_help("Bars in the average")
///                 .with_int_slider(5..=200)
///                 .with_unit("bars")
///                 .with_keywords(&["length", "lookback"]),
///             Field::choice("method", "Method", "sma", METHODS),
///             Field::f64("smoothing", "Smoothing", 2.0, 0.5..=10.0, 0.1)
///                 .advanced()
///                 .with_when("method", &[Value::Str("ema")])
///                 .with_f64_slider(1.0..=5.0)
///                 .with_unit("x"),
///         ],
///     ),
///     Group::style(
///         "Style",
///         &[Field::line_style("line", "Line", LineStyle::Solid)],
///     ),
/// ])
/// .with_version(2)
/// .with_presets(&[Preset::new("fast", "Fast", &[("period", Value::Int(9))])])
/// .with_steps(&[Step::to(2)
///     .with_renames(&[Rename::new("length", "period")])
///     .with_transforms(&[
///         Transform::value_map(
///             "method",
///             &[ValuePair::new(Value::Str("simple"), Value::Str("sma"))],
///         ),
///         Transform::linear_map("smoothing", 1.0, 0.0, OutOfRange::Clamp),
///         Transform::copy("slow", "period"),
///     ])
///     .with_resets(&["line"])]);
///
/// assert_eq!(check_static(&SETTINGS), Ok(()));
/// let defaults = SETTINGS.to_schema().defaults();
/// assert_eq!(defaults.int("period"), Ok(20));
/// ```
pub mod settings_schema {
    pub use achart_abi::settings_schema::GroupRole;
    pub use achart_abi::settings_schema::Importance;
    pub use achart_abi::settings_schema::LineStyle;
    pub use achart_abi::settings_schema::OutOfRange;
    pub use achart_abi::settings_schema::Slider;
    /// An option of a choice field.
    pub use achart_abi::settings_schema::StaticChoice as Choice;
    /// One setting: its name, its label and what it holds. Its functions, such as
    /// [`Field::int`], build each kind, and its modifiers attach importance, help, `when`,
    /// `local`, slider ranges and units.
    pub use achart_abi::settings_schema::StaticField as Field;
    /// What a setting holds, with its default and limits.
    pub use achart_abi::settings_schema::StaticFieldKind as FieldKind;
    /// Settings that a form shows together, such as the inputs or the style.
    pub use achart_abi::settings_schema::StaticGroup as Group;
    /// A built-in preset: a named set of values for input fields.
    pub use achart_abi::settings_schema::StaticPreset as Preset;
    /// A setting that changed name in a migration [`Step`].
    pub use achart_abi::settings_schema::StaticRename as Rename;
    /// The settings a plugin's node takes, with their version, groups, presets and migration
    /// steps. The SDK writes it into the module at compile time, where the host reads it as
    /// `achart_host::settings_schema::SettingsSchema`.
    pub use achart_abi::settings_schema::StaticSettingsSchema as SettingsSchema;
    pub use achart_abi::settings_schema::StaticSlider;
    /// A migration step leading to a settings version.
    pub use achart_abi::settings_schema::StaticStep as Step;
    /// A value transform in a migration [`Step`].
    pub use achart_abi::settings_schema::StaticTransform as Transform;
    /// One setting's value in `const`, for a [`When`], [`Preset`] or [`ValuePair`].
    pub use achart_abi::settings_schema::StaticValue as Value;
    /// One replacement pair of a [`Transform::ValueMap`].
    pub use achart_abi::settings_schema::StaticValuePair as ValuePair;
    /// When a field applies: while an earlier bool or choice field holds one of `values`.
    pub use achart_abi::settings_schema::StaticWhen as When;
    /// Turns a declared schema into the schema as the host reads it, with `to_schema`.
    pub use achart_abi::settings_schema::ToSchema;
    /// Checks a declared schema against the rules the host applies, as the SDK's macros do at
    /// compile time.
    pub use achart_abi::settings_schema::check_static;
    /// As [`check_static`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}`.
    pub use achart_abi::settings_schema::check_static_for;
}

/// The services a plugin provides to other plugins and needs from them, which it declares in
/// [`compute_plugin!`] so the host can match them before it runs anything (ADR 0046). Its
/// [`host::service`] calls send the requests and answer them.
///
/// ```
/// use achart_sdk::services::{Needed, Provided, Services};
///
/// const SERVICES: Services = Services {
///     provides: &[Provided { name: "symbols.search", version: "1.2.0" }],
///     needs: &[Needed { name: "calendar", range: "^0.3" }],
/// };
/// assert_eq!(SERVICES.check(), Ok(()));
/// ```
pub mod services {
    /// A service the plugin needs, by name, and the versions of its contract it can talk to,
    /// as a range with Cargo's rules, such as `"^1.2"`.
    pub use achart_abi::services::StaticNeeded as Needed;
    /// A service the plugin provides, by name, and the version of its contract it implements,
    /// such as `"1.2.0"`.
    pub use achart_abi::services::StaticProvided as Provided;
    /// The services a plugin provides and needs. The SDK writes them into the module at
    /// compile time, where the host reads them as `achart_host::Services`.
    pub use achart_abi::services::StaticServices as Services;
}

/// What a source can load, which its catalog lists and searches for the app (ADR 0067).
///
/// A source with a catalog provides [`catalog::SERVICE`] at [`catalog::VERSION`], gives
/// [`compute_plugin!`] a `catalog` that builds a node with no ports, and in that node's updates
/// answers each request to the service with a [`catalog::CatalogAnswer`]. The host refuses an
/// answer as too large while the bus is full, so the catalog keeps it and sends it again in its
/// next update:
///
/// ```
/// use achart_sdk::Settings;
/// use achart_sdk::catalog::{self, CatalogAnswer, CatalogRequest, Entry, EntryKind, Page};
/// use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
/// use achart_sdk::host::ErrorKind;
/// use achart_sdk::host::service::{self, Serving};
/// use achart_sdk::services::{Provided, Services};
/// use achart_sdk::settings_schema::{Choice, Field, Group, SettingsSchema};
///
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Market",
///     &[Field::choice(
///         "symbol",
///         "Symbol",
///         "BTCUSDT",
///         &[Choice { value: "BTCUSDT", label: "BTC/USDT" }],
///     )],
/// )]);
///
/// const SERVICES: Services = Services {
///     provides: &[Provided { name: catalog::SERVICE, version: catalog::VERSION }],
///     needs: &[],
/// };
///
/// /// Lists one symbol, whatever the query.
/// #[derive(Debug)]
/// struct Symbols {
///     serving: Option<Serving>,
///     /// Answers the host refused, by request id, to send again.
///     refused: Vec<(u64, Vec<u8>)>,
/// }
///
/// impl Symbols {
///     fn answer(request: &[u8]) -> CatalogAnswer {
///         match CatalogRequest::decode(request) {
///             Ok(_query) => CatalogAnswer::Page(Page {
///                 entries: vec![Entry {
///                     id: "BTCUSDT".into(),
///                     title: "BTC/USDT".into(),
///                     detail: String::new(),
///                     kind: EntryKind::Symbol("BTCUSDT".into()),
///                     settings: Settings::new().with("symbol", "BTCUSDT"),
///                     timeframes: Vec::new(),
///                 }],
///                 next: None,
///             }),
///             Err(error) => CatalogAnswer::Problem {
///                 problem: catalog::Problem::Failed,
///                 message: error.to_string(),
///             },
///         }
///     }
/// }
///
/// impl Node for Symbols {
///     fn inputs(&self) -> Vec<Schema> {
///         Vec::new()
///     }
///
///     fn outputs(&self) -> Vec<Schema> {
///         Vec::new()
///     }
///
///     fn update(
///         &mut self,
///         _context: &mut Context<'_>,
///         _inputs: &[Input<'_>],
///     ) -> Result<Vec<Vec<Change>>, NodeError> {
///         let mut answers = std::mem::take(&mut self.refused);
///         if let Some(serving) = &mut self.serving {
///             while let Some(Ok(request)) = serving.next_request() {
///                 let answer = Self::answer(&request.request).encode();
///                 let bytes = answer.map_err(|error| NodeError { message: error.to_string() })?;
///                 answers.push((request.id, bytes));
///             }
///         }
///         for (id, bytes) in answers {
///             // Too large means the bus is full until its next delivery. Any other refusal,
///             // such as for a request the host already failed, would fail again.
///             if let Err(error) = service::respond(id, &bytes)
///                 && error.kind == ErrorKind::TooLarge
///             {
///                 self.refused.push((id, bytes));
///             }
///         }
///         Ok(Vec::new())
///     }
/// }
///
/// fn symbols(_settings: &Settings) -> Result<Symbols, String> {
///     // Natively there's no host, so the catalog runs without serving.
///     let serving = service::serve(catalog::SERVICE).ok();
///     Ok(Symbols { serving, refused: Vec::new() })
/// }
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Node for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn update(&mut self, _: &mut Context<'_>, _: &[Input<'_>]) -> Result<Vec<Vec<Change>>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Bars, String> { Ok(Bars) }
///
/// achart_sdk::compute_plugin!(
///     bars,
///     id = "example.exchange",
///     settings = SETTINGS,
///     services = SERVICES,
///     catalog = symbols,
/// );
/// ```
pub use achart_abi::catalog;

/// The commands a plugin offers the app, with the keybindings it suggests for them and the
/// context menus they go in, which it declares in [`compute_plugin!`] so the app can list them
/// before it runs anything (ADR 0052). Its [`host::command`] calls take the commands the app
/// runs.
///
/// A chord with `primary` holds the platform's primary modifier: Command on macOS and Control
/// elsewhere, so the chord below is Command+M on a Mac and Control+M on a PC (ADR 0056). Such a
/// chord holds neither Control nor Meta besides.
///
/// ```
/// use achart_sdk::commands::{
///     Chord, Command, CommandFlags, Commands, Key, Keybinding, MenuContext, MenuEntry, Modifiers,
/// };
/// use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
///
/// const MARK_PARAMS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Mark",
///     &[Field::text("label", "Label", "")],
/// )]);
///
/// const COMMANDS: Commands = Commands {
///     commands: &[Command::new("mark", "Mark the crosshair")
///         .with_aliases(&["m"])
///         .with_keywords(&["crosshair", "pin"])
///         .with_flags(CommandFlags::NONE)
///         .with_parameters(MARK_PARAMS)],
///     keybindings: &[Keybinding {
///         chord: Chord { modifiers: Modifiers::NONE, primary: true, key: Key::Character("m") },
///         command: "mark",
///     }],
///     menu: &[MenuEntry { context: MenuContext::Chart, command: "mark" }],
/// };
/// assert_eq!(COMMANDS.check(), Ok(()));
/// ```
pub mod commands {
    /// Flags on a [`Command`], such as whether it is sensitive (ADR 0075).
    pub use achart_abi::commands::CommandFlags;
    /// Which context menu an entry goes in.
    pub use achart_abi::commands::MenuContext;
    /// The keys of a keybinding: a key, with the modifiers held.
    pub use achart_abi::commands::StaticChord as Chord;
    /// A command: an id, a title, and optional aliases, keywords, flags and parameters.
    pub use achart_abi::commands::StaticCommand as Command;
    /// The commands a plugin offers, with their keybindings and menu entries. The SDK writes
    /// them into the module at compile time, where the host reads them as
    /// `achart_host::Commands`.
    pub use achart_abi::commands::StaticCommands as Commands;
    /// The key of a [`Chord`]: a named key, or the character a key types without Shift.
    pub use achart_abi::commands::StaticKey as Key;
    /// The chord a plugin suggests for one of its commands.
    pub use achart_abi::commands::StaticKeybinding as Keybinding;
    /// A command in a context menu.
    pub use achart_abi::commands::StaticMenuEntry as MenuEntry;
    /// The modifier keys of a [`Chord`], and the named keys of a [`Key`].
    pub use achart_draw::input::{Modifiers, NamedKey};
}

/// The engine's core, which a plugin builds its nodes from.
pub use achart_core as core;
/// Draw commands and theme tokens, which tool and series plugins draw with.
pub use achart_draw as draw;
/// Series: the [`Series`](achart_series::Series) trait a series plugin implements, what it binds
/// and what it draws, and the native series a plugin can build on.
pub use achart_series as series;
/// Drawing tools: the [`Tool`](achart_tools::Tool) trait a tool plugin implements, and the
/// frame, parts and shapes its calls take and return.
pub use achart_tools as tools;
/// Scales and hit shapes, which the frames, parts and shapes of tool and series plugins are
/// made of.
pub use achart_view as view;

/// Items that [`compute_plugin!`]'s expansion uses. They aren't part of the SDK's API: a
/// plugin declares its manifest through the macro, not with these types.
#[doc(hidden)]
pub mod __private {
    pub use achart_abi::catalog::{
        Declaration as CatalogDeclaration, check_declaration as check_catalog,
    };
    pub use achart_abi::manifest::{Role, StaticManifest};
    pub use achart_abi::palette::{
        Declaration as PaletteDeclaration, check_declaration as check_palette,
    };
    pub use achart_abi::quotes::{
        Declaration as QuotesDeclaration, check_declaration as check_quotes,
    };
    pub use achart_abi::settings_schema::{
        StyleGroups, check_plugin_settings, encode_static, encode_static_for, static_len,
    };
}

/// The version of `name` that the services list as provided, or `None` with no services.
#[doc(hidden)]
#[macro_export]
macro_rules! __service_version {
    ($name:expr) => {
        None
    };
    ($name:expr, $services:expr) => {
        $services.provided_version($name)
    };
}

/// `true` if it is given anything, `false` if nothing: whether an optional argument of
/// [`compute_plugin!`] was given.
#[doc(hidden)]
#[macro_export]
macro_rules! __given {
    () => {
        false
    };
    ($($given:tt)+) => {
        true
    };
}

/// Exports a compute plugin and writes its manifest. `make` builds the plugin's node from its
/// settings.
///
/// `make` is a function `fn(&Settings) -> Result<N, String>`, where `N` is a
/// [`Node`](achart_core::Node). The plugin calls it when the host sets it up, with the
/// [`Settings`] from Init (ADR 0008). An error refuses the settings, and so do settings that
/// don't decode.
///
/// `id` is the plugin's id, 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`, such as
/// `"achart.sma"`. `name = "..."`, which may be left out and goes right after `id`, is the short
/// display name an app shows for the plugin, 1 to 64 UTF-8 bytes with no leading or trailing
/// whitespace, control or invisible characters, or bare joiners or variation selectors
/// ([`achart_abi::manifest::valid_name`]); without it the host falls back to `id`.
///
/// `author = "..."` and `summary = "..."` may follow the name, in this order. They say who made
/// the plugin, in up to 64 bytes, and what it does in one line of up to 120, and take the same
/// characters as `name`. An app that shows them says they are the plugin's own claims.
///
/// `permissions`, which may be left out, lists the [`Permission`]s the plugin asks for, each kind
/// once:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(
///     quotes,
///     id = "example.quotes",
///     name = "Example Quotes",
///     author = "Example Labs",
///     summary = "Quotes of the example exchange",
///     permissions = [
///         achart_sdk::Permission::Net(&["api.example.com"]),
///         achart_sdk::Permission::Storage,
///     ],
/// );
/// ```
///
/// The macro writes the manifest, with the version from the crate's `Cargo.toml`, into the
/// module's `achart.manifest` section, where the host reads it before running the plugin
/// (ADR 0012). An id outside that format, a `name`, `author` or `summary` that breaks the rules
/// above, or a kind of permission listed twice, doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "Example Quotes");
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "example.quotes", name = "");
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(
///     quotes,
///     id = "example.quotes",
///     name = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
/// );
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "example.quotes", name = "Quotes\nPro");
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "example.quotes", name = " Quotes");
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "example.quotes", summary = "Two\nlines");
/// ```
///
/// `settings = SETTINGS` is optional and goes after `id` (and `name`, `author` and `summary`, if
/// given) and before `permissions`. `SETTINGS` is the plugin's
/// [`settings_schema::SettingsSchema`]: the settings `make` reads, with their limits, defaults and
/// labels. The macro writes it into the module's
/// `achart.settings` section, where the host reads it to check a node's settings before Init and
/// an app reads it to show a form (ADR 0040). A schema that breaks the rules there, such as a
/// default outside its range, doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Inputs",
///     &[Field::int("period", "Period", 0, 1..=500, 1)],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// Colour and line-style defaults may name non-host-only engine tokens, OKLCH colours, or the
/// plugin's own `{plugin/<id>/<token>}`, while unknown, wrong-kind, host-only, and other plugins'
/// tokens fail to compile:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
///     "Style",
///     &[
///         Field::colour("color", "Colour", "{color.series-2}"),
///         Field::colour("own", "Own", "{plugin/example.average/accent}"),
///         Field::colour("oklch", "OKLCH", "oklch(0.62 0.15 160)"),
///         Field::line_style_token("line", "Line", "{dash.series-2}"),
///     ],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
///     "Style",
///     &[Field::colour("color", "Colour", "{color.live}")],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
///     "Style",
///     &[Field::colour("color", "Colour", "{plugin/other.plugin/accent}")],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
///     "Style",
///     &[Field::line_style_token("line", "Line", "{color.series-2}")],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// Every other rule of `SettingsSchema::decode` is checked at compile time too: a version of 0,
/// migration steps that skip a version or don't end at the schema's version, a `when` that names
/// a later field, a slider outside its field's limits, a unit on a non-number, or a preset that
/// sets a style field all fail to compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::SettingsSchema;
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::EMPTY.with_version(0);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{SettingsSchema, Step};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::EMPTY
///     .with_version(3)
///     .with_steps(&[Step::to(2)]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema, Value};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Inputs",
///     &[
///         Field::int("width", "Width", 2, 1..=10, 1).with_when("bands", &[Value::Bool(true)]),
///         Field::bool("bands", "Bands", false),
///     ],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Inputs",
///     &[Field::int("period", "Period", 20, 1..=500, 1).with_int_slider(0..=200)],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Inputs",
///     &[Field::bool("bands", "Bands", false).with_unit("bars")],
/// )]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, Preset, SettingsSchema, Value};
/// # #[derive(Debug)]
/// # struct Average;
/// # impl Recompute for Average {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn average(_: &Settings) -> Result<Recomputed<Average>, String> {
/// #     Ok(Recomputed::new(Average))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
///     "Style",
///     &[Field::colour("colour", "Colour", "#ff8800")],
/// )])
/// .with_presets(&[Preset::new("red", "Red", &[("colour", Value::Str("#ff0000"))])]);
/// achart_sdk::compute_plugin!(average, id = "example.average", settings = SETTINGS);
/// ```
///
/// For a plugin that asks for `net` or `user-hosts`, every `str` field (`text`, `choice`,
/// `colour`, `line_style` or `column`) must say whether it is `.local()` or `.not_local()`, so
/// a webhook URL or endpoint isn't shared by mistake (ADR 0062). Leaving it unset doesn't
/// compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Connection",
///     &[Field::text("endpoint", "Endpoint", "https://api.example.com")],
/// )]);
/// achart_sdk::compute_plugin!(
///     quotes,
///     id = "example.quotes",
///     settings = SETTINGS,
///     permissions = [achart_sdk::Permission::Net(&["api.example.com"])],
/// );
/// ```
///
/// Marking each `str` field `.local()` or `.not_local()` (while leaving numeric or bool fields
/// unmarked) compiles:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Connection",
///     &[
///         Field::text("symbol", "Symbol", "BTCUSD").not_local(),
///         Field::text("endpoint", "Endpoint", "").local(),
///         Field::int("limit", "Limit", 100, 1..=1000, 1),
///     ],
/// )]);
/// achart_sdk::compute_plugin!(
///     quotes,
///     id = "example.quotes",
///     settings = SETTINGS,
///     permissions = [achart_sdk::Permission::Net(&["api.example.com"])],
/// );
/// ```
///
/// `services = SERVICES` is optional too, and goes after `settings` and before `permissions`.
/// `SERVICES` is the plugin's [`services::Services`]: those it provides to other plugins and
/// those it needs from them, with versions. The macro writes them into the module's
/// `achart.services` section, where the host reads them to match each need with a provider
/// (ADR 0046). A plugin without it provides and needs nothing. A version that doesn't parse
/// doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Needed, Services};
/// # #[derive(Debug)]
/// # struct Caller;
/// # impl Recompute for Caller {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn caller(_: &Settings) -> Result<Recomputed<Caller>, String> {
/// #     Ok(Recomputed::new(Caller))
/// # }
/// const SERVICES: Services = Services {
///     provides: &[],
///     needs: &[Needed { name: "greeting", range: "^1.x" }],
/// };
/// achart_sdk::compute_plugin!(caller, id = "example.caller", services = SERVICES);
/// ```
///
/// `commands = COMMANDS` is optional too, and goes after `services` and before `permissions`.
/// `COMMANDS` is the plugin's [`commands::Commands`]: the commands it offers the app, with the
/// keybindings it suggests and the context menus they go in. The macro writes them into the
/// module's `achart.commands` section, where the app reads them to list them (ADR 0052). A
/// keybinding that names a command the plugin doesn't declare doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::commands::{Chord, Command, Commands, Key, Keybinding, Modifiers};
/// # #[derive(Debug)]
/// # struct Marker;
/// # impl Recompute for Marker {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn marker(_: &Settings) -> Result<Recomputed<Marker>, String> {
/// #     Ok(Recomputed::new(Marker))
/// # }
/// const COMMANDS: Commands = Commands {
///     commands: &[Command::new("mark", "Mark")],
///     keybindings: &[Keybinding {
///         chord: Chord { modifiers: Modifiers::CONTROL, primary: false, key: Key::Character("m") },
///         command: "clear",
///     }],
///     menu: &[],
/// };
/// achart_sdk::compute_plugin!(marker, id = "example.marker", commands = COMMANDS);
/// ```
///
/// Nor does a chord with `primary` and Control or Meta, one of which `primary` stands for:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::commands::{Chord, Command, Commands, Key, Keybinding, Modifiers};
/// # #[derive(Debug)]
/// # struct Marker;
/// # impl Recompute for Marker {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn marker(_: &Settings) -> Result<Recomputed<Marker>, String> {
/// #     Ok(Recomputed::new(Marker))
/// # }
/// const COMMANDS: Commands = Commands {
///     commands: &[Command::new("mark", "Mark")],
///     keybindings: &[Keybinding {
///         chord: Chord { modifiers: Modifiers::CONTROL, primary: true, key: Key::Character("m") },
///         command: "mark",
///     }],
///     menu: &[],
/// };
/// achart_sdk::compute_plugin!(marker, id = "example.marker", commands = COMMANDS);
/// ```
///
/// Nor does a plugin command marked undoable or plannable, unless it is a toggle marked both
/// (ADR 0075, #512):
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::commands::{Command, CommandFlags, Commands};
/// # #[derive(Debug)]
/// # struct Marker;
/// # impl Recompute for Marker {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn marker(_: &Settings) -> Result<Recomputed<Marker>, String> {
/// #     Ok(Recomputed::new(Marker))
/// # }
/// const COMMANDS: Commands = Commands {
///     commands: &[Command::new("mark", "Mark").with_flags(CommandFlags::UNDOABLE)],
///     keybindings: &[],
///     menu: &[],
/// };
/// achart_sdk::compute_plugin!(marker, id = "example.marker", commands = COMMANDS);
/// ```
///
/// Nor does a command with more than 4 aliases or more than 8 parameter fields:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::commands::{Command, Commands};
/// # #[derive(Debug)]
/// # struct Marker;
/// # impl Recompute for Marker {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn marker(_: &Settings) -> Result<Recomputed<Marker>, String> {
/// #     Ok(Recomputed::new(Marker))
/// # }
/// const COMMANDS: Commands = Commands {
///     commands: &[Command::new("mark", "Mark").with_aliases(&["a", "b", "c", "d", "e"])],
///     keybindings: &[],
///     menu: &[],
/// };
/// achart_sdk::compute_plugin!(marker, id = "example.marker", commands = COMMANDS);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::commands::{Command, Commands};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Marker;
/// # impl Recompute for Marker {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn marker(_: &Settings) -> Result<Recomputed<Marker>, String> {
/// #     Ok(Recomputed::new(Marker))
/// # }
/// const PARAMS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Too many",
///     &[
///         Field::bool("f1", "F1", false),
///         Field::bool("f2", "F2", false),
///         Field::bool("f3", "F3", false),
///         Field::bool("f4", "F4", false),
///         Field::bool("f5", "F5", false),
///         Field::bool("f6", "F6", false),
///         Field::bool("f7", "F7", false),
///         Field::bool("f8", "F8", false),
///         Field::bool("f9", "F9", false),
///     ],
/// )]);
/// const COMMANDS: Commands = Commands {
///     commands: &[Command::new("mark", "Mark").with_parameters(PARAMS)],
///     keybindings: &[],
///     menu: &[],
/// };
/// achart_sdk::compute_plugin!(marker, id = "example.marker", commands = COMMANDS);
/// ```
///
/// `catalog = make_catalog` is optional too, and goes after `commands` and before
/// `permissions`. A source that lists what it can load gives a function
/// `fn(&Settings) -> Result<C, String>` that builds its catalog, a [`Node`](achart_core::Node)
/// with no ports that serves the [`catalog`] contract. The host builds the catalog outside the
/// graph when the app's picker opens on the source (ADR 0067). A plugin with a catalog lists
/// [`catalog::SERVICE`] as provided in `services`, in a version [`catalog::VERSION`] can talk
/// to, and has `settings`:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::catalog::{SERVICE, VERSION};
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// # const CATALOG: Services = Services {
/// #     provides: &[Provided { name: SERVICE, version: VERSION }],
/// #     needs: &[],
/// # };
/// // A catalog, its service and a settings schema.
/// achart_sdk::compute_plugin!(
///     bars,
///     id = "example.bars",
///     settings = SETTINGS,
///     services = CATALOG,
///     catalog = bars,
/// );
/// ```
///
/// The same without the schema doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::catalog::{SERVICE, VERSION};
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// # const CATALOG: Services = Services {
/// #     provides: &[Provided { name: SERVICE, version: VERSION }],
/// #     needs: &[],
/// # };
/// // A catalog and its service, without a settings schema.
/// achart_sdk::compute_plugin!(bars, id = "example.bars", services = CATALOG, catalog = bars);
/// ```
///
/// Nor does the service without a catalog:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::catalog::{SERVICE, VERSION};
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// # const CATALOG: Services = Services {
/// #     provides: &[Provided { name: SERVICE, version: VERSION }],
/// #     needs: &[],
/// # };
/// // The service without a catalog.
/// achart_sdk::compute_plugin!(bars, id = "example.bars", settings = SETTINGS, services = CATALOG);
/// ```
///
/// Nor the service in a version the SDK's catalog module doesn't speak:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::catalog::{SERVICE, VERSION};
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// # const CATALOG: Services = Services {
/// #     provides: &[Provided { name: SERVICE, version: VERSION }],
/// #     needs: &[],
/// # };
/// // Version 0.2 of the contract, which a 0.1 decoder can't read.
/// const LATER: Services = Services {
///     provides: &[Provided { name: SERVICE, version: "0.2.0" }],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(
///     bars,
///     id = "example.bars",
///     settings = SETTINGS,
///     services = LATER,
///     catalog = bars,
/// );
/// ```
///
/// `quotes = make_quotes` is optional too, and goes after `catalog` and before `palette`. A
/// source that can give the last price of many symbols at once gives a function
/// `fn(&Settings) -> Result<Q, String>` that builds a [`Node`](achart_core::Node) with no ports,
/// which the host runs outside the graph while the app shows entries of the source (ADR 0102).
/// The [`quotes`] module says what the node does. The plugin lists [`quotes::SERVICE`] as
/// provided in `services`, and has a catalog, whose ids name the entries:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # use achart_sdk::{catalog, quotes};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// const SERVICES: Services = Services {
///     provides: &[
///         Provided { name: catalog::SERVICE, version: catalog::VERSION },
///         Provided { name: quotes::SERVICE, version: quotes::VERSION },
///     ],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(
///     bars,
///     id = "example.bars",
///     settings = SETTINGS,
///     services = SERVICES,
///     catalog = bars,
///     quotes = bars,
/// );
/// ```
///
/// The service without quotes doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # use achart_sdk::{catalog, quotes};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// const SERVICES: Services = Services {
///     provides: &[
///         Provided { name: catalog::SERVICE, version: catalog::VERSION },
///         Provided { name: quotes::SERVICE, version: quotes::VERSION },
///     ],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(
///     bars,
///     id = "example.bars",
///     settings = SETTINGS,
///     services = SERVICES,
///     catalog = bars,
/// );
/// ```
///
/// `palette = make_palette` is optional too, and goes after `quotes` and before `permissions`.
/// A plugin that adds rows to the command palette or answers questions gives a function
/// `fn(&Settings) -> Result<P, String>` that builds its palette provider, a
/// [`Node`](achart_core::Node) with no ports that serves [`palette::SEARCH_SERVICE`],
/// [`palette::ASK_SERVICE`], or both. The host builds it outside the graph with `InitPalette`
/// when the palette opens (ADR 0075). A plugin with a palette provider must list at least one of
/// those contracts in `services`, in a version [`palette`] speaks:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::palette::{ASK_SERVICE, ASK_VERSION, SEARCH_SERVICE, SEARCH_VERSION};
/// # use achart_sdk::services::{Provided, Services};
/// # #[derive(Debug)]
/// # struct Helper;
/// # impl Recompute for Helper {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn helper(_: &Settings) -> Result<Recomputed<Helper>, String> {
/// #     Ok(Recomputed::new(Helper))
/// # }
/// const PALETTE_SERVICES: Services = Services {
///     provides: &[
///         Provided { name: SEARCH_SERVICE, version: SEARCH_VERSION },
///         Provided { name: ASK_SERVICE, version: ASK_VERSION },
///     ],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(
///     helper,
///     id = "example.helper",
///     services = PALETTE_SERVICES,
///     palette = helper,
/// );
/// ```
///
/// A palette builder without `palette.search` or `palette.ask` in `services` doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Helper;
/// # impl Recompute for Helper {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn helper(_: &Settings) -> Result<Recomputed<Helper>, String> {
/// #     Ok(Recomputed::new(Helper))
/// # }
/// achart_sdk::compute_plugin!(helper, id = "example.helper", palette = helper);
/// ```
///
/// Nor does declaring `palette.search` or `palette.ask` without a palette builder:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::palette::{SEARCH_SERVICE, SEARCH_VERSION};
/// # use achart_sdk::services::{Provided, Services};
/// # #[derive(Debug)]
/// # struct Helper;
/// # impl Recompute for Helper {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn helper(_: &Settings) -> Result<Recomputed<Helper>, String> {
/// #     Ok(Recomputed::new(Helper))
/// # }
/// const SEARCH_ONLY: Services = Services {
///     provides: &[Provided { name: SEARCH_SERVICE, version: SEARCH_VERSION }],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(helper, id = "example.helper", services = SEARCH_ONLY);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::palette::{ASK_SERVICE, ASK_VERSION};
/// # use achart_sdk::services::{Provided, Services};
/// # #[derive(Debug)]
/// # struct Helper;
/// # impl Recompute for Helper {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn helper(_: &Settings) -> Result<Recomputed<Helper>, String> {
/// #     Ok(Recomputed::new(Helper))
/// # }
/// const ASK_ONLY: Services = Services {
///     provides: &[Provided { name: ASK_SERVICE, version: ASK_VERSION }],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(helper, id = "example.helper", services = ASK_ONLY);
/// ```
///
/// Nor does a palette contract in a version the SDK's palette module doesn't speak:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::palette::SEARCH_SERVICE;
/// # use achart_sdk::services::{Provided, Services};
/// # #[derive(Debug)]
/// # struct Helper;
/// # impl Recompute for Helper {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn helper(_: &Settings) -> Result<Recomputed<Helper>, String> {
/// #     Ok(Recomputed::new(Helper))
/// # }
/// const LATER: Services = Services {
///     provides: &[Provided { name: SEARCH_SERVICE, version: "0.2.0" }],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(helper, id = "example.helper", services = LATER, palette = helper);
/// ```
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::palette::ASK_SERVICE;
/// # use achart_sdk::services::{Provided, Services};
/// # #[derive(Debug)]
/// # struct Helper;
/// # impl Recompute for Helper {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn helper(_: &Settings) -> Result<Recomputed<Helper>, String> {
/// #     Ok(Recomputed::new(Helper))
/// # }
/// const LATER: Services = Services {
///     provides: &[Provided { name: ASK_SERVICE, version: "0.3.0" }],
///     needs: &[],
/// };
/// achart_sdk::compute_plugin!(helper, id = "example.helper", services = LATER, palette = helper);
/// ```
///
/// The macro defines the sections and the ABI's `alloc`, `free` and `call` exports when the
/// target is wasm32, and checks the manifest, the schema, the services and the commands on
/// every target. Use it once per plugin.
#[macro_export]
macro_rules! compute_plugin {
    (
        $make:path,
        id = $id:literal
        $(, name = $name:literal)?
        $(, author = $author:literal)?
        $(, summary = $summary:literal)?
        $(, settings = $settings:expr)?
        $(, services = $services:expr)?
        $(, commands = $commands:expr)?
        $(, catalog = $catalog:path)?
        $(, quotes = $quotes:path)?
        $(, palette = $palette:path)?
        $(, permissions = [$($permission:expr),* $(,)?])?
        $(,)?
    ) => {
        $crate::__export_plugin!(
            Compute,
            $make,
            $id,
            [
                $(with_name($name))?
                $(with_author($author))?
                $(with_summary($summary))?
            ],
            [$($settings)?],
            [$($services)?],
            [$($commands)?],
            [$($catalog)?],
            [$($quotes)?],
            [$($palette)?],
            [$($($permission),*)?]
        );
    };
}

/// Exports a sink plugin and writes its manifest, as [`compute_plugin!`] does for a compute
/// plugin. A sink sends things out of the app, such as an alert, and its node has inputs and
/// no outputs: the host refuses one that declares outputs (ADR 0029).
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Notify;
/// # impl Recompute for Notify {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn notify(_: &Settings) -> Result<Recomputed<Notify>, String> {
/// #     Ok(Recomputed::new(Notify))
/// # }
/// achart_sdk::sink_plugin!(
///     notify,
///     id = "example.notify",
///     name = "Notify",
///     author = "Example Labs",
///     summary = "Sends alerts to a webhook",
///     permissions = [
///         achart_sdk::Permission::UserHosts,
///         achart_sdk::Permission::Bus { publish: &["alert"], subscribe: &[] },
///     ],
/// );
/// ```
///
/// As with [`compute_plugin!`], a sink that asks for `net` or `user-hosts` must mark every `str`
/// field `.local()` or `.not_local()`:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Notify;
/// # impl Recompute for Notify {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn notify(_: &Settings) -> Result<Recomputed<Notify>, String> {
/// #     Ok(Recomputed::new(Notify))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Alert",
///     &[Field::text("webhook", "Webhook URL", "")],
/// )]);
/// achart_sdk::sink_plugin!(
///     notify,
///     id = "example.notify",
///     settings = SETTINGS,
///     permissions = [achart_sdk::Permission::UserHosts],
/// );
/// ```
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Notify;
/// # impl Recompute for Notify {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn notify(_: &Settings) -> Result<Recomputed<Notify>, String> {
/// #     Ok(Recomputed::new(Notify))
/// # }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Alert",
///     &[
///         Field::text("text", "Message", "triggered").not_local(),
///         Field::text("webhook", "Webhook URL", "").local(),
///     ],
/// )]);
/// achart_sdk::sink_plugin!(
///     notify,
///     id = "example.notify",
///     settings = SETTINGS,
///     permissions = [achart_sdk::Permission::UserHosts],
/// );
/// ```
///
/// A sink isn't a source, so one that provides `source.catalog` doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::catalog::{SERVICE, VERSION};
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::services::{Provided, Services};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # #[derive(Debug)]
/// # struct Bars;
/// # impl Recompute for Bars {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn bars(_: &Settings) -> Result<Recomputed<Bars>, String> {
/// #     Ok(Recomputed::new(Bars))
/// # }
/// # const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
/// #     "Bars",
/// #     &[Field::bool("live", "Live", true)],
/// # )]);
/// # const CATALOG: Services = Services {
/// #     provides: &[Provided { name: SERVICE, version: VERSION }],
/// #     needs: &[],
/// # };
/// // A sink can't have a catalog.
/// achart_sdk::sink_plugin!(bars, id = "example.sink", settings = SETTINGS, services = CATALOG);
/// ```
///
/// Nor does a sink that declares `palette.search` or `palette.ask` (it takes no palette builder):
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # use achart_sdk::palette::{SEARCH_SERVICE, SEARCH_VERSION};
/// # use achart_sdk::services::{Provided, Services};
/// # #[derive(Debug)]
/// # struct Notify;
/// # impl Recompute for Notify {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn notify(_: &Settings) -> Result<Recomputed<Notify>, String> {
/// #     Ok(Recomputed::new(Notify))
/// # }
/// const SEARCH: Services = Services {
///     provides: &[Provided { name: SEARCH_SERVICE, version: SEARCH_VERSION }],
///     needs: &[],
/// };
/// achart_sdk::sink_plugin!(notify, id = "example.sink", services = SEARCH);
/// ```
#[macro_export]
macro_rules! sink_plugin {
    (
        $make:path,
        id = $id:literal
        $(, name = $name:literal)?
        $(, author = $author:literal)?
        $(, summary = $summary:literal)?
        $(, settings = $settings:expr)?
        $(, services = $services:expr)?
        $(, commands = $commands:expr)?
        $(, permissions = [$($permission:expr),* $(,)?])?
        $(,)?
    ) => {
        $crate::__export_plugin!(
            Sink,
            $make,
            $id,
            [
                $(with_name($name))?
                $(with_author($author))?
                $(with_summary($summary))?
            ],
            [$($settings)?],
            [$($services)?],
            [$($commands)?],
            [],
            [],
            [],
            [$($($permission),*)?]
        );
    };
}

/// Exports a tool plugin and writes its manifest. `tool` is an expression whose value is an
/// [`achart_tools::Tool`]. It is evaluated for every call, so make it a unit struct or a
/// constant, which cost nothing to build.
///
/// ```
/// use achart_sdk::draw::Point;
/// use achart_sdk::tools::{Created, Drag, Drawn, Frame, Look, Part, Tool, ToolError};
///
/// /// A drawing with nothing to draw, to keep the example short.
/// struct Nothing;
///
/// impl Tool for Nothing {
///     fn kind(&self) -> &str {
///         "nothing"
///     }
///
///     fn create(&self, _at: Point, _frame: &Frame) -> Result<Created, ToolError> {
///         Ok(Created { state: Vec::new(), dragging: Part::Body })
///     }
///
///     fn drag(&self, state: &[u8], _drag: Drag, _frame: &Frame) -> Result<Vec<u8>, ToolError> {
///         Ok(state.to_vec())
///     }
///
///     fn draw(&self, _state: &[u8], _frame: &Frame, _look: Look) -> Result<Drawn, ToolError> {
///         Ok(Drawn::default())
///     }
/// }
///
/// achart_sdk::tool_plugin!(Nothing, id = "example.nothing");
/// ```
///
/// `id` and the optional `name`, `author` and `summary` follow the rules of [`compute_plugin!`]. A
/// tool takes no settings, services or permissions: each call is a function of the drawing's
/// state and the frame, and the host keeps the state (ADR 0048). The host gives the tool's
/// drawings the plugin's id as their kind, so [`Tool::kind`](achart_tools::Tool::kind) stays on
/// the native side.
///
/// ```
/// # use achart_sdk::draw::Point;
/// # use achart_sdk::tools::{Created, Drag, Drawn, Frame, Look, Part, Tool, ToolError};
/// # struct Nothing;
/// # impl Tool for Nothing {
/// #     fn kind(&self) -> &str { "nothing" }
/// #     fn create(&self, _: Point, _: &Frame) -> Result<Created, ToolError> {
/// #         Ok(Created { state: Vec::new(), dragging: Part::Body })
/// #     }
/// #     fn drag(&self, state: &[u8], _: Drag, _: &Frame) -> Result<Vec<u8>, ToolError> {
/// #         Ok(state.to_vec())
/// #     }
/// #     fn draw(&self, _: &[u8], _: &Frame, _: Look) -> Result<Drawn, ToolError> {
/// #         Ok(Drawn::default())
/// #     }
/// # }
/// achart_sdk::tool_plugin!(
///     Nothing,
///     id = "example.nothing",
///     name = "Nothing",
///     author = "Example Labs",
///     summary = "Draws nothing",
///     icon = "horizontal-line",
/// );
/// ```
///
/// The optional `icon` is the name of the `achart-ui` icon a toolbar shows for the tool, as
/// `Icon::name` gives it. It is a name of 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`, so a
/// path doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::draw::Point;
/// # use achart_sdk::tools::{Created, Drag, Drawn, Frame, Look, Part, Tool, ToolError};
/// # struct Nothing;
/// # impl Tool for Nothing {
/// #     fn kind(&self) -> &str { "nothing" }
/// #     fn create(&self, _: Point, _: &Frame) -> Result<Created, ToolError> {
/// #         Ok(Created { state: Vec::new(), dragging: Part::Body })
/// #     }
/// #     fn drag(&self, state: &[u8], _: Drag, _: &Frame) -> Result<Vec<u8>, ToolError> {
/// #         Ok(state.to_vec())
/// #     }
/// #     fn draw(&self, _: &[u8], _: &Frame, _: Look) -> Result<Drawn, ToolError> {
/// #         Ok(Drawn::default())
/// #     }
/// # }
/// achart_sdk::tool_plugin!(Nothing, id = "example.nothing", icon = "icons/nothing.svg");
/// ```
///
/// The macro can't check that the set has the icon. A host whose set lacks it still loads the
/// plugin and shows its name instead.
///
/// The macro writes the manifest with the `tool` role into the module's `achart.manifest`
/// section, and defines the ABI's `alloc`, `free` and `call` exports when the target is
/// wasm32. `call` answers each request with [`answer_tool`]. Use it once per plugin.
#[macro_export]
macro_rules! tool_plugin {
    (
        $tool:expr,
        id = $id:literal
        $(, name = $name:literal)?
        $(, author = $author:literal)?
        $(, summary = $summary:literal)?
        $(, icon = $icon:literal)?
        $(,)?
    ) => {
        $crate::__export_manifest!(
            Tool,
            $id,
            [
                $(with_name($name))?
                $(with_author($author))?
                $(with_summary($summary))?
                $(with_icon($icon))?
            ],
            []
        );

        // Elsewhere only the plugin's tests would use the tool, so this keeps it from looking
        // unused. The closure never runs.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            let _tool = $tool;
        };

        #[cfg(target_arch = "wasm32")]
        const _: () = {
            $crate::__export_buffers!();

            #[unsafe(no_mangle)]
            unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
                // SAFETY: the host hands over a request it wrote into a buffer from `alloc`.
                unsafe { $crate::export::call_tool(ptr, len, &$tool) }
            }
        };
    };
}

/// Exports a series plugin and writes its manifest and settings schema. `series` is an
/// expression whose value is an [`achart_series::Series`]. It is evaluated for every call, so
/// make it a unit struct or a constant, which cost nothing to build.
///
/// ```
/// use achart_sdk::core::Dataset;
/// use achart_sdk::core::settings::Settings;
/// use achart_sdk::series::{Bound, Drawn, Series, SeriesError};
/// use achart_sdk::settings_schema::SettingsSchema;
/// use achart_sdk::view::Frame;
///
/// /// A series that reads nothing and draws nothing, to keep the example short.
/// struct Nothing;
///
/// impl Nothing {
///     const SETTINGS: SettingsSchema = SettingsSchema::EMPTY;
/// }
///
/// impl Series for Nothing {
///     fn settings(&self) -> SettingsSchema {
///         Self::SETTINGS
///     }
///
///     fn bind(&self, _settings: &Settings) -> Result<Bound, SeriesError> {
///         Ok(Bound::default())
///     }
///
///     fn draw(
///         &self,
///         _settings: &Settings,
///         _inputs: &[&Dataset],
///         _frame: &Frame,
///     ) -> Result<Drawn, SeriesError> {
///         Ok(Drawn::default())
///     }
/// }
///
/// achart_sdk::series_plugin!(Nothing, id = "example.nothing", settings = Nothing::SETTINGS);
/// ```
///
/// `id` and the optional `name`, `author` and `summary` follow the rules of [`compute_plugin!`],
/// and `settings` is the schema [`Series::settings`](achart_series::Series::settings) returns,
/// which the macro writes into the module's `achart.settings` section as [`compute_plugin!`]
/// does. A series takes no services or permissions, and the host refuses every host call it
/// makes, so the rows it reads stay in the app (ADR 0065).
///
/// ```
/// # use achart_sdk::core::Dataset;
/// # use achart_sdk::core::settings::Settings;
/// # use achart_sdk::series::{Bound, Drawn, Series, SeriesError};
/// # use achart_sdk::settings_schema::SettingsSchema;
/// # use achart_sdk::view::Frame;
/// # struct Nothing;
/// # impl Nothing { const SETTINGS: SettingsSchema = SettingsSchema::EMPTY; }
/// # impl Series for Nothing {
/// #     fn settings(&self) -> SettingsSchema { Self::SETTINGS }
/// #     fn bind(&self, _: &Settings) -> Result<Bound, SeriesError> { Ok(Bound::default()) }
/// #     fn draw(&self, _: &Settings, _: &[&Dataset], _: &Frame) -> Result<Drawn, SeriesError> {
/// #         Ok(Drawn::default())
/// #     }
/// # }
/// achart_sdk::series_plugin!(
///     Nothing,
///     id = "example.nothing",
///     name = "Nothing",
///     author = "Example Labs",
///     summary = "Draws nothing",
///     settings = Nothing::SETTINGS,
/// );
/// ```
///
/// A schema that breaks the decoder's rules doesn't compile:
///
/// ```compile_fail
/// # use achart_sdk::core::Dataset;
/// # use achart_sdk::core::settings::Settings;
/// # use achart_sdk::series::{Bound, Drawn, Series, SeriesError};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # use achart_sdk::view::Frame;
/// # struct Bad;
/// # impl Bad {
/// #     const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
/// #         "Style",
/// #         &[Field::f64("width", "Width", 1.5, 0.5..=8.0, 0.5).with_f64_slider(0.0..=8.0)],
/// #     )]);
/// # }
/// # impl Series for Bad {
/// #     fn settings(&self) -> SettingsSchema { Self::SETTINGS }
/// #     fn bind(&self, _: &Settings) -> Result<Bound, SeriesError> { Ok(Bound::default()) }
/// #     fn draw(&self, _: &Settings, _: &[&Dataset], _: &Frame) -> Result<Drawn, SeriesError> {
/// #         Ok(Drawn::default())
/// #     }
/// # }
/// achart_sdk::series_plugin!(Bad, id = "example.bad", settings = Bad::SETTINGS);
/// ```
///
/// The SDK keeps a copy of each input the last Bind declared and applies each Feed's changes to
/// it, so the series' `draw` gets whole datasets, as a native series does. The macro writes the
/// manifest with the `series` role, and defines the ABI's `alloc`, `free` and `call` exports
/// when the target is wasm32. `call` answers each request with [`answer_series`]. Use it once
/// per plugin.
#[macro_export]
macro_rules! series_plugin {
    (
        $series:expr,
        id = $id:literal,
        $(name = $name:literal,)?
        $(author = $author:literal,)?
        $(summary = $summary:literal,)?
        settings = $settings:expr $(,)?
    ) => {
        $crate::__export_manifest!(
            Series,
            $id,
            [
                $(with_name($name))?
                $(with_author($author))?
                $(with_summary($summary))?
            ],
            []
        );
        $crate::__export_settings!([$settings], $id, Allowed, []);

        // Elsewhere only the plugin's tests would use the series, so this keeps it from looking
        // unused, and checks its type. The closure never runs.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            let _series: &dyn $crate::series::Series = &$series;
        };

        #[cfg(target_arch = "wasm32")]
        const _: () = {
            $crate::__export_buffers!();

            #[unsafe(no_mangle)]
            unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
                // SAFETY: the host hands over a request it wrote into a buffer from `alloc`.
                unsafe { $crate::export::call_series(ptr, len, &$series) }
            }
        };
    };
}

/// Exports a panel plugin and writes its manifest and settings schema. `make` builds the
/// plugin's [`Panel`] from its settings, as [`compute_plugin!`]'s `make` builds a node.
///
/// ```
/// use achart_sdk::Settings;
/// use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
/// use achart_sdk::draw::text::Measure;
/// use achart_sdk::draw::theme::Lengths;
/// use achart_sdk::panel::{Event, Handled, View, Viewed};
/// use achart_sdk::Panel;
///
/// /// A panel with no ports that draws nothing, to keep the example short.
/// #[derive(Debug)]
/// struct Empty;
///
/// impl Node for Empty {
///     fn inputs(&self) -> Vec<Schema> {
///         Vec::new()
///     }
///
///     fn outputs(&self) -> Vec<Schema> {
///         Vec::new()
///     }
///
///     fn update(
///         &mut self,
///         _context: &mut Context<'_>,
///         _inputs: &[Input<'_>],
///     ) -> Result<Vec<Vec<Change>>, NodeError> {
///         Ok(Vec::new())
///     }
/// }
///
/// impl Panel for Empty {
///     fn view(&mut self, _: &View, _: &Lengths, _: &dyn Measure) -> Result<Viewed, String> {
///         Ok(Viewed::default())
///     }
///
///     fn input(&mut self, _: &Event, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> {
///         Ok(Handled::default())
///     }
/// }
///
/// fn empty(_settings: &Settings) -> Result<Empty, String> {
///     Ok(Empty)
/// }
///
/// achart_sdk::panel_plugin!(empty, id = "example.empty");
/// ```
///
/// `id`, `name`, `author`, `summary`, `settings` and `permissions` follow the rules of
/// [`compute_plugin!`], and all but `id` may be left out. A panel's looks come from theme
/// tokens, never from its settings, so a panel's schema with a style group doesn't compile
/// (ADR 0062):
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
/// # use achart_sdk::draw::text::Measure;
/// # use achart_sdk::draw::theme::Lengths;
/// # use achart_sdk::panel::{Event, Handled, View, Viewed};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # use achart_sdk::Panel;
/// # #[derive(Debug)]
/// # struct Empty;
/// # impl Node for Empty {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn update(&mut self, _: &mut Context<'_>, _: &[Input<'_>]) -> Result<Vec<Vec<Change>>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # impl Panel for Empty {
/// #     fn view(&mut self, _: &View, _: &Lengths, _: &dyn Measure) -> Result<Viewed, String> { Ok(Viewed::default()) }
/// #     fn input(&mut self, _: &Event, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> { Ok(Handled::default()) }
/// # }
/// # fn empty(_: &Settings) -> Result<Empty, String> { Ok(Empty) }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::style(
///     "Style",
///     &[Field::colour("accent", "Accent", "#ff8800")],
/// )]);
/// achart_sdk::panel_plugin!(empty, id = "example.empty", settings = SETTINGS);
/// ```
///
/// A panel that asks for `net` or `user-hosts` must also mark every `str` field `.local()` or
/// `.not_local()`:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
/// # use achart_sdk::draw::text::Measure;
/// # use achart_sdk::draw::theme::Lengths;
/// # use achart_sdk::panel::{Event, Handled, View, Viewed};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # use achart_sdk::Panel;
/// # #[derive(Debug)]
/// # struct Empty;
/// # impl Node for Empty {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn update(&mut self, _: &mut Context<'_>, _: &[Input<'_>]) -> Result<Vec<Vec<Change>>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # impl Panel for Empty {
/// #     fn view(&mut self, _: &View, _: &Lengths, _: &dyn Measure) -> Result<Viewed, String> { Ok(Viewed::default()) }
/// #     fn input(&mut self, _: &Event, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> { Ok(Handled::default()) }
/// # }
/// # fn empty(_: &Settings) -> Result<Empty, String> { Ok(Empty) }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Feed",
///     &[Field::text("url", "URL", "")],
/// )]);
/// achart_sdk::panel_plugin!(
///     empty,
///     id = "example.empty",
///     settings = SETTINGS,
///     permissions = [achart_sdk::Permission::Net(&["api.example.com"])],
/// );
/// ```
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
/// # use achart_sdk::draw::text::Measure;
/// # use achart_sdk::draw::theme::Lengths;
/// # use achart_sdk::panel::{Event, Handled, View, Viewed};
/// # use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
/// # use achart_sdk::Panel;
/// # #[derive(Debug)]
/// # struct Empty;
/// # impl Node for Empty {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn update(&mut self, _: &mut Context<'_>, _: &[Input<'_>]) -> Result<Vec<Vec<Change>>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # impl Panel for Empty {
/// #     fn view(&mut self, _: &View, _: &Lengths, _: &dyn Measure) -> Result<Viewed, String> { Ok(Viewed::default()) }
/// #     fn input(&mut self, _: &Event, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> { Ok(Handled::default()) }
/// # }
/// # fn empty(_: &Settings) -> Result<Empty, String> { Ok(Empty) }
/// const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
///     "Feed",
///     &[
///         Field::text("symbol", "Symbol", "BTCUSD").not_local(),
///         Field::text("url", "URL", "").local(),
///     ],
/// )]);
/// achart_sdk::panel_plugin!(
///     empty,
///     id = "example.empty",
///     name = "Empty Panel",
///     author = "Example Labs",
///     summary = "A panel with nothing in it",
///     settings = SETTINGS,
///     permissions = [achart_sdk::Permission::Net(&["api.example.com"])],
/// );
/// ```
///
/// The macro writes the manifest with the `panel` role, and defines the ABI's `alloc`, `free`
/// and `call` exports when the target is wasm32. `call` answers each request with a
/// [`PanelPlugin`], which measures text through the host. Use it once per plugin.
#[macro_export]
macro_rules! panel_plugin {
    (
        $make:path,
        id = $id:literal
        $(, name = $name:literal)?
        $(, author = $author:literal)?
        $(, summary = $summary:literal)?
        $(, settings = $settings:expr)?
        $(, permissions = [$($permission:expr),* $(,)?])?
        $(,)?
    ) => {
        $crate::__export_manifest!(
            Panel,
            $id,
            [
                $(with_name($name))?
                $(with_author($author))?
                $(with_summary($summary))?
            ],
            [$($($permission),*)?]
        );
        $crate::__export_settings!([$($settings)?], $id, Refused, [$($($permission),*)?]);

        // Elsewhere only the plugin's tests would use `make`, so this keeps it from looking
        // unused, and checks its type as the wasm32 build does. The closure never runs.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            let _plugin = $crate::PanelPlugin::new($make);
        };

        #[cfg(target_arch = "wasm32")]
        const _: () = {
            fn make_plugin() -> $crate::PanelPlugin {
                $crate::PanelPlugin::new($make)
            }

            $crate::__export_buffers!();

            #[unsafe(no_mangle)]
            unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
                // SAFETY: the host hands over a request it wrote into a buffer from `alloc`.
                unsafe { $crate::export::call_panel(ptr, len, make_plugin) }
            }
        };
    };
}

/// Exports a shell plugin and writes its manifest. `make` builds the plugin's [`Shell`] from
/// the state it saved last in the workspace, or `None` when it has saved none, each time the
/// host starts it.
///
/// ```
/// use achart_sdk::draw::text::Measure;
/// use achart_sdk::draw::theme::Lengths;
/// use achart_sdk::panel::Handled;
/// use achart_sdk::shell::{
///     Installed, Item, ShellCommand, ShellInput, ShellViewed, WindowView,
/// };
/// use achart_sdk::Shell;
///
/// /// A shell that fills each window's content area with its charts, to keep the example short.
/// struct Fill;
///
/// impl Shell for Fill {
///     fn installed(&mut self, _: Installed) -> Result<(), String> {
///         Ok(())
///     }
///
///     fn view(
///         &mut self,
///         view: &WindowView,
///         _: &Lengths,
///         _: &dyn Measure,
///     ) -> Result<ShellViewed, String> {
///         Ok(ShellViewed {
///             items: vec![Item::Charts {
///                 area: view.content,
///                 chart: None,
///                 legend: None,
///                 header_width: None,
///                 by_chart: Vec::new(),
///             }],
///             text_area: None,
///         })
///     }
///
///     fn input(
///         &mut self,
///         _: &ShellInput,
///         _: &Lengths,
///         _: &dyn Measure,
///     ) -> Result<Handled, String> {
///         Ok(Handled::default())
///     }
///
///     fn command(&mut self, command: &ShellCommand) -> Result<(), String> {
///         Err(format!("no command {}", command.command))
///     }
///
///     fn save(&self) -> Result<Vec<u8>, String> {
///         Ok(Vec::new())
///     }
/// }
///
/// fn fill(_state: Option<&[u8]>) -> Result<Fill, String> {
///     Ok(Fill)
/// }
///
/// achart_sdk::shell_plugin!(fill, id = "example.fill");
/// ```
///
/// `id` and the optional `name`, `author` and `summary` follow the rules of [`compute_plugin!`].
/// `commands = COMMANDS`, which may be left out, declares the shell's own commands as
/// [`compute_plugin!`]'s does; the host sends the shell a Command when the user runs one.
///
/// ```
/// # use achart_sdk::draw::text::Measure;
/// # use achart_sdk::draw::theme::Lengths;
/// # use achart_sdk::panel::Handled;
/// # use achart_sdk::shell::{Installed, ShellCommand, ShellInput, ShellViewed, WindowView};
/// # struct Fill;
/// # impl achart_sdk::Shell for Fill {
/// #     fn installed(&mut self, _: Installed) -> Result<(), String> { Ok(()) }
/// #     fn view(&mut self, _: &WindowView, _: &Lengths, _: &dyn Measure) -> Result<ShellViewed, String> { Ok(ShellViewed::default()) }
/// #     fn input(&mut self, _: &ShellInput, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> { Ok(Handled::default()) }
/// #     fn command(&mut self, _: &ShellCommand) -> Result<(), String> { Ok(()) }
/// #     fn save(&self) -> Result<Vec<u8>, String> { Ok(Vec::new()) }
/// # }
/// # fn fill(_: Option<&[u8]>) -> Result<Fill, String> { Ok(Fill) }
/// achart_sdk::shell_plugin!(fill, id = "example.fill", name = "Fill Shell");
/// ```
///
/// A shell takes no settings, and asks for no permissions and
/// no services, so what it sees of the user's work it can't send anywhere: the host refuses a
/// shell that does, and the macro doesn't compile with either:
///
/// ```compile_fail
/// # use achart_sdk::draw::text::Measure;
/// # use achart_sdk::draw::theme::Lengths;
/// # use achart_sdk::panel::Handled;
/// # use achart_sdk::shell::{Installed, ShellCommand, ShellInput, ShellViewed, WindowView};
/// # struct Fill;
/// # impl achart_sdk::Shell for Fill {
/// #     fn installed(&mut self, _: Installed) -> Result<(), String> { Ok(()) }
/// #     fn view(&mut self, _: &WindowView, _: &Lengths, _: &dyn Measure) -> Result<ShellViewed, String> { Ok(ShellViewed::default()) }
/// #     fn input(&mut self, _: &ShellInput, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> { Ok(Handled::default()) }
/// #     fn command(&mut self, _: &ShellCommand) -> Result<(), String> { Ok(()) }
/// #     fn save(&self) -> Result<Vec<u8>, String> { Ok(Vec::new()) }
/// # }
/// # fn fill(_: Option<&[u8]>) -> Result<Fill, String> { Ok(Fill) }
/// achart_sdk::shell_plugin!(
///     fill,
///     id = "example.fill",
///     name = "Fill Shell",
///     author = "Example Labs",
///     summary = "One chart that fills the window",
///     permissions = [achart_sdk::Permission::Storage],
/// );
/// ```
///
/// ```compile_fail
/// # use achart_sdk::draw::text::Measure;
/// # use achart_sdk::draw::theme::Lengths;
/// # use achart_sdk::panel::Handled;
/// # use achart_sdk::services::{Needed, Services};
/// # use achart_sdk::shell::{Installed, ShellCommand, ShellInput, ShellViewed, WindowView};
/// # struct Fill;
/// # impl achart_sdk::Shell for Fill {
/// #     fn installed(&mut self, _: Installed) -> Result<(), String> { Ok(()) }
/// #     fn view(&mut self, _: &WindowView, _: &Lengths, _: &dyn Measure) -> Result<ShellViewed, String> { Ok(ShellViewed::default()) }
/// #     fn input(&mut self, _: &ShellInput, _: &Lengths, _: &dyn Measure) -> Result<Handled, String> { Ok(Handled::default()) }
/// #     fn command(&mut self, _: &ShellCommand) -> Result<(), String> { Ok(()) }
/// #     fn save(&self) -> Result<Vec<u8>, String> { Ok(Vec::new()) }
/// # }
/// # fn fill(_: Option<&[u8]>) -> Result<Fill, String> { Ok(Fill) }
/// const SERVICES: Services = Services {
///     provides: &[],
///     needs: &[Needed { name: "greeting", range: "^1" }],
/// };
/// achart_sdk::shell_plugin!(fill, id = "example.fill", services = SERVICES);
/// ```
///
/// The macro writes the manifest with the `shell` role, and defines the ABI's `alloc`, `free`
/// and `call` exports when the target is wasm32. `call` answers each request with a
/// [`ShellPlugin`], which measures text through the host. Use it once per plugin.
#[macro_export]
macro_rules! shell_plugin {
    (
        $make:path,
        id = $id:literal,
        $(name = $name:literal,)?
        $(author = $author:literal,)?
        $(summary = $summary:literal,)?
        $(commands = $commands:expr,)?
        permissions = $($rest:tt)*
    ) => {
        ::core::compile_error!(
            "a shell may ask for no permissions, so the host refuses one that does (ADR 0064)"
        );
    };
    (
        $make:path,
        id = $id:literal,
        $(name = $name:literal,)?
        $(author = $author:literal,)?
        $(summary = $summary:literal,)?
        $(commands = $commands:expr,)?
        services = $($rest:tt)*
    ) => {
        ::core::compile_error!(
            "a shell may provide and need no services, so the host refuses one that does \
             (ADR 0064)"
        );
    };
    (
        $make:path,
        id = $id:literal
        $(, name = $name:literal)?
        $(, author = $author:literal)?
        $(, summary = $summary:literal)?
        $(, commands = $commands:expr)?
        $(,)?
    ) => {
        $crate::__export_manifest!(
            Shell,
            $id,
            [
                $(with_name($name))?
                $(with_author($author))?
                $(with_summary($summary))?
            ],
            []
        );
        $($crate::__export_commands!($commands);)?

        // Elsewhere only the plugin's tests would use `make`, so this keeps it from looking
        // unused, and checks its type as the wasm32 build does. The closure never runs.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            let _plugin = $crate::ShellPlugin::new($make);
        };

        #[cfg(target_arch = "wasm32")]
        const _: () = {
            fn make_plugin() -> $crate::ShellPlugin {
                $crate::ShellPlugin::new($make)
            }

            $crate::__export_buffers!();

            #[unsafe(no_mangle)]
            unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
                // SAFETY: the host hands over a request it wrote into a buffer from `alloc`.
                unsafe { $crate::export::call_shell(ptr, len, make_plugin) }
            }
        };
    };
}

/// The manifest section of a plugin of `role`, checked on every target. The first list holds the
/// `StaticManifest` methods that set its optional fields.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_manifest {
    (
        $role:ident,
        $id:literal,
        [$($set:ident($value:literal))*],
        [$($permission:expr),*]
    ) => {
        const _: () = {
            const MANIFEST: $crate::__private::StaticManifest = $crate::__private::StaticManifest {
                id: $id,
                version: env!("CARGO_PKG_VERSION"),
                roles: &[$crate::__private::Role::$role],
                permissions: &[$($permission),*],
                ..$crate::__private::StaticManifest::BLANK
            }
            $(.$set($value))*;

            // Checked on every target, so a plugin's native build refuses a bad manifest too.
            const _: () = if let Err(message) = MANIFEST.check() {
                panic!("{}", message)
            };

            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "achart.manifest")]
            #[used]
            static SECTION: [u8; MANIFEST.encoded_len()] = match MANIFEST.encode() {
                Ok(bytes) => bytes,
                Err(message) => panic!("{}", message),
            };
        };
    };
}

/// The settings section of a plugin, checked on every target.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_settings {
    ([], $id:literal, $style_groups:ident, [$($permission:expr),*]) => {};
    ([$settings:expr], $id:literal, $style_groups:ident, [$($permission:expr),*]) => {
        const _: () = {
            // A plugin usually names its own schema `SETTINGS`, and a `const SETTINGS =
            // SETTINGS` here would refer to itself, so this one has another name.
            const __ACHART_SETTINGS: $crate::settings_schema::SettingsSchema = $settings;
            const __ACHART_PERMISSIONS: &[$crate::Permission] = &[$($permission),*];

            // Checked on every target, as the manifest is.
            const _: () = if let Err(message) = $crate::__private::check_plugin_settings(
                &__ACHART_SETTINGS,
                $id,
                $crate::__private::StyleGroups::$style_groups,
                __ACHART_PERMISSIONS,
            ) {
                panic!("{}", message)
            };

            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "achart.settings")]
            #[used]
            static SECTION: [u8; $crate::__private::static_len(&__ACHART_SETTINGS)] =
                match $crate::__private::encode_static_for(&__ACHART_SETTINGS, Some($id)) {
                    Ok(bytes) => bytes,
                    Err(message) => panic!("{}", message),
                };
        };
    };
}

/// The commands section of a plugin, checked on every target.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_commands {
    ($commands:expr) => {
        const _: () = {
            // Another name than the plugin's own, as for the settings schema.
            const __ACHART_COMMANDS: $crate::commands::Commands = $commands;

            // Checked on every target, as the manifest is.
            const _: () = if let Err(message) = __ACHART_COMMANDS.check() {
                panic!("{}", message)
            };

            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "achart.commands")]
            #[used]
            static SECTION: [u8; __ACHART_COMMANDS.encoded_len()] = match __ACHART_COMMANDS.encode()
            {
                Ok(bytes) => bytes,
                Err(message) => panic!("{}", message),
            };
        };
    };
}

/// The `alloc` and `free` exports every plugin has.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_buffers {
    () => {
        #[unsafe(no_mangle)]
        extern "C" fn alloc(len: u32) -> u32 {
            $crate::export::alloc(len)
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn free(ptr: u32, len: u32) {
            // SAFETY: the host frees only buffers that `alloc` gave it, once.
            unsafe { $crate::export::free(ptr, len) }
        }
    };
}

/// What [`compute_plugin!`] and [`sink_plugin!`] expand to, with the plugin's role.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_plugin {
    (
        $role:ident,
        $make:path,
        $id:literal,
        [$($set:ident($value:literal))*],
        [$($settings:expr)?],
        [$($services:expr)?],
        [$($commands:expr)?],
        [$($catalog:path)?],
        [$($quotes:path)?],
        [$($palette:path)?],
        [$($permission:expr),*]
    ) => {
        $crate::__export_manifest!($role, $id, [$($set($value))*], [$($permission),*]);

        $crate::__export_settings!([$($settings)?], $id, Allowed, [$($permission),*]);

        $(
            const _: () = {
                // Another name than the plugin's own, as for the settings schema.
                const __ACHART_SERVICES: $crate::services::Services = $services;

                // Checked on every target, as the manifest is.
                const _: () = if let Err(message) = __ACHART_SERVICES.check() {
                    panic!("{}", message)
                };

                #[cfg(target_arch = "wasm32")]
                #[unsafe(link_section = "achart.services")]
                #[used]
                static SECTION: [u8; __ACHART_SERVICES.encoded_len()] = match __ACHART_SERVICES.encode() {
                    Ok(bytes) => bytes,
                    Err(message) => panic!("{}", message),
                };
            };
        )?

        $($crate::__export_commands!($commands);)?

        // Checked on every target, as the manifest is.
        const _: () = if let Err(message) =
            $crate::__private::check_catalog($crate::__private::CatalogDeclaration {
                provided: $crate::__service_version!($crate::catalog::SERVICE $(, $services)?),
                catalog: $crate::__given!($($catalog)?),
                settings: $crate::__given!($($settings)?),
                sink: matches!($crate::__private::Role::$role, $crate::__private::Role::Sink),
            })
        {
            panic!("{}", message)
        };

        // Checked on every target, as the catalog declaration is.
        const _: () = if let Err(message) =
            $crate::__private::check_quotes($crate::__private::QuotesDeclaration {
                provided: $crate::__service_version!($crate::quotes::SERVICE $(, $services)?),
                quotes: $crate::__given!($($quotes)?),
                catalog: $crate::__given!($($catalog)?),
            })
        {
            panic!("{}", message)
        };

        // Checked on every target, as the catalog declaration is.
        const _: () = if let Err(message) =
            $crate::__private::check_palette($crate::__private::PaletteDeclaration {
                search: $crate::__service_version!($crate::palette::SEARCH_SERVICE $(, $services)?),
                ask: $crate::__service_version!($crate::palette::ASK_SERVICE $(, $services)?),
                palette: $crate::__given!($($palette)?),
            })
        {
            panic!("{}", message)
        };

        // Elsewhere only the plugin's tests would use `make`, the catalog, the quotes and the
        // palette provider, so this keeps them from looking unused, and checks their types as
        // the wasm32 build does. The closure never runs.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            let _plugin = $crate::ComputePlugin::new($make)
                $(.with_catalog($catalog))?
                $(.with_quotes($quotes))?
                $(.with_palette($palette))?;
        };

        #[cfg(target_arch = "wasm32")]
        const _: () = {
            fn make_plugin() -> $crate::ComputePlugin {
                $crate::ComputePlugin::new($make)
                    $(.with_catalog($catalog))?
                    $(.with_quotes($quotes))?
                    $(.with_palette($palette))?
            }

            $crate::__export_buffers!();

            #[unsafe(no_mangle)]
            unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
                // SAFETY: the host hands over a request it wrote into a buffer from `alloc`.
                unsafe { $crate::export::call(ptr, len, make_plugin) }
            }
        };
    };
}
