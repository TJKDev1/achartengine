//! The messages between the host and a plugin, of every role.

use achart_core::{Change, Context, Rng, Schema, Timestamp};
use achart_draw::Point;
use achart_series::Bound;
use achart_tools::{Created, Drag, Drawn, Look};
use achart_view::Frame;
use alloc::string::String;
use alloc::vec::Vec;

use crate::data::{read_port_changes, read_schema, write_port_changes, write_schema};
use crate::host_call::{CallResult, read_results, write_results};
use crate::manifest::Orders;
use crate::read::Reader;
use crate::series::{
    read_bound, read_series_drawn, series_drawn_bytes, write_bound, write_series_drawn,
};
use crate::tool::{
    read_created, read_drag, read_drawn, read_frame, read_look, read_point, write_bin,
    write_created, write_drag, write_drawn, write_frame, write_look, write_point,
};
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The version of the messages, which Init carries so a plugin can refuse a host it wasn't
/// built for. It changes whenever the layout does, until the ABI is published (DESIGN §6.5).
///
/// Adding a request doesn't raise it when an older plugin's error in reply is harmless, as
/// for [`Request::OutputsFor`] (ADR 0043), or when only a plugin of a new role gets it, as for
/// the tool role's (ADR 0048) and the series role's (ADR 0065). Neither does a last element that
/// an older plugin leaves out of its response, as the optional inputs of [`Response::Ports`].
/// Changing a message a plugin already answers in any other way does.
pub const ABI_VERSION: u32 = 11;

/// The tags of [`Request`]'s variants.
const INIT: u64 = 0;
const UPDATE: u64 = 1;
const OUTPUTS_FOR: u64 = 2;
const CREATE: u64 = 3;
const DRAG: u64 = 4;
const DRAW: u64 = 5;
const BIND: u64 = 6;
const FEED: u64 = 7;
const DRAW_SERIES: u64 = 8;
/// After the series, panel and shell roles' tags (ADR 0067).
const INIT_CATALOG: u64 = 17;
/// A palette provider instance, outside the graph (ADR 0075).
const INIT_PALETTE: u64 = 18;
/// A source's quotes instance, outside the graph (ADR 0102).
const INIT_QUOTES: u64 = 19;

// The panel role's requests and responses, 9 to 11 and 10 to 12, are the `panel` module's
// `PanelRequest` and `PanelResponse`, so a plugin of another role doesn't link their codec
// (ADR 0063). The shell role's, 12 to 16 and 13 to 14, are the `shell` module's `ShellRequest`
// and `ShellResponse` (ADR 0064).

/// The tags of [`Response`]'s variants.
const PORTS: u64 = 0;
const CHANGES: u64 = 1;
/// An error, which answers a panel message too.
pub(crate) const ERROR: u64 = 2;
const OUTPUTS: u64 = 3;
const CREATED: u64 = 4;
const DRAGGED: u64 = 5;
const DRAWN: u64 = 6;
const BOUND: u64 = 7;
const FED: u64 = 8;
const SERIES_DRAWN: u64 = 9;

/// A message from the host to a plugin.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Sets the plugin up as a node with these settings. The first message a plugin gets.
    Init {
        /// The [`ABI_VERSION`] of the host.
        abi_version: u32,
        /// The node's settings, in the encoding the plugin chose (ADR 0008).
        settings: Vec<u8>,
        /// The orders the plugin was granted, or `None` without the `orders` permission, so a
        /// plugin built only for live trading can refuse paper (ADR 0031).
        orders: Option<Orders>,
    },
    /// Asks the node to update, as [`Node::update`](achart_core::Node::update) does.
    Update {
        /// The step's time.
        now: Timestamp,
        /// Whether the node starts over, as [`Context::starting_over`](achart_core::Context)
        /// says.
        starting_over: bool,
        /// The time the host asked the node to load older rows from, as
        /// [`Context::load_older`](achart_core::Context::load_older) says (ADR 0036, ADR 0054).
        load_older: Option<Timestamp>,
        /// The node's random number generator. The plugin draws from it and sends it back in
        /// [`Response::Changes`].
        rng: Rng,
        /// The changes on each input port since the last update.
        inputs: Vec<Vec<Change>>,
        /// The results of the plugin's I/O calls that finished since the last update, in the
        /// order the host received them (ADR 0014).
        results: Vec<CallResult>,
    },
    /// Asks for the node's output schemas given the schemas feeding its inputs, as
    /// [`Node::outputs_for`](achart_core::Node::outputs_for) does (ADR 0032).
    OutputsFor {
        /// The schema of the output feeding each input port, in port order.
        inputs: Vec<Schema>,
    },
    /// Asks a tool for a new drawing where the user pressed, as
    /// [`Tool::create`](achart_tools::Tool::create) does (ADR 0048).
    Create {
        /// Where the user pressed, in pixels.
        at: Point,
        /// The scales of the plot.
        frame: Frame,
    },
    /// Asks a tool for a drawing's state with a part moved, as
    /// [`Tool::drag`](achart_tools::Tool::drag) does.
    Drag {
        /// The drawing's state.
        state: Vec<u8>,
        /// The part and the pointer's move.
        drag: Drag,
        /// The scales of the plot.
        frame: Frame,
    },
    /// Asks a tool for the commands and shapes of a drawing, as
    /// [`Tool::draw`](achart_tools::Tool::draw) does.
    Draw {
        /// The drawing's state.
        state: Vec<u8>,
        /// The scales of the plot.
        frame: Frame,
        /// Whether the drawing is selected.
        look: Look,
    },
    /// Asks a series what it reads with these settings, as
    /// [`Series::bind`](achart_series::Series::bind) does (ADR 0065).
    Bind {
        /// The series' settings, in the encoding of Init's.
        settings: Vec<u8>,
    },
    /// The changes on each of a series' inputs since the last Feed, which the plugin applies to
    /// its copies of them. Each change carries only the key and the columns Bind declared.
    Feed {
        /// The changes on each input, in the order Bind gave the inputs.
        inputs: Vec<Vec<Change>>,
    },
    /// Asks a series for the commands and shapes of its rows on a frame, as
    /// [`Series::draw`](achart_series::Series::draw) does with the plugin's copies.
    DrawSeries {
        /// The series' settings, in the encoding of Init's. Every Draw carries them, so a
        /// settings drag draws with the draft.
        settings: Vec<u8>,
        /// The scales of the series' pane and axis.
        frame: Frame,
    },
    /// Sets the plugin up as a source's catalog, outside the graph, which lists and searches
    /// what the source can load (ADR 0067). The plugin answers with
    /// [`Response::Ports`] and no ports, then gets Updates as a node does, in which it serves
    /// the [`catalog`](crate::catalog) contract. A plugin without a catalog, such as one built
    /// before this request, answers [`Response::Error`], which does no harm (ADR 0043), so the
    /// request leaves [`ABI_VERSION`] as it is.
    InitCatalog {
        /// The [`ABI_VERSION`] of the host.
        abi_version: u32,
        /// The plugin's settings as the workspace resolves them for a node with no owner
        /// (ADR 0062), in the encoding of Init.
        settings: Vec<u8>,
    },
    /// Sets the plugin up as a command palette provider, outside the graph, serving
    /// `palette.search` or `palette.ask` (ADR 0075). The plugin answers with [`Response::Ports`]
    /// and no ports, then gets Updates as a node does. Only a plugin that lists either contract
    /// gets it, so [`ABI_VERSION`] stays as it is.
    InitPalette {
        /// The [`ABI_VERSION`] of the host.
        abi_version: u32,
        /// The plugin's settings from the layers a catalog reads (ADR 0062), in the encoding of
        /// Init.
        settings: Vec<u8>,
    },
    /// Sets the plugin up as a source's quotes, outside the graph, which gives the prices of a
    /// set of entries by the [`quotes`](crate::quotes) contract (ADR 0102). The plugin answers
    /// with [`Response::Ports`] and no ports, then gets Updates as a node does. Only a plugin
    /// that lists the contract gets it, so [`ABI_VERSION`] stays as it is.
    InitQuotes {
        /// The [`ABI_VERSION`] of the host.
        abi_version: u32,
        /// The settings a catalog of the plugin gets, in the encoding of Init.
        settings: Vec<u8>,
    },
}

impl Request {
    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        match self {
            Self::Init {
                abi_version,
                settings,
                orders,
            } => encode_init_with(*abi_version, settings, *orders),
            Self::Update {
                now,
                starting_over,
                load_older,
                rng,
                inputs,
                results,
            } => {
                let head = UpdateHead {
                    now: *now,
                    starting_over: *starting_over,
                    load_older: *load_older,
                    rng,
                };
                encode_update_of(&head, inputs, results)
            }
            Self::OutputsFor { inputs } => encode_outputs_for(inputs),
            Self::Create { at, frame } => encode_create(*at, frame),
            Self::Drag { state, drag, frame } => encode_drag(state, drag, frame),
            Self::Draw { state, frame, look } => encode_draw(state, frame, *look),
            Self::Bind { settings } => encode_bind(settings),
            Self::Feed { inputs } => encode_feed(inputs),
            Self::DrawSeries { settings, frame } => encode_draw_series(settings, frame),
            Self::InitCatalog {
                abi_version,
                settings,
            } => encode_init_service(INIT_CATALOG, *abi_version, settings),
            Self::InitPalette {
                abi_version,
                settings,
            } => encode_init_service(INIT_PALETTE, *abi_version, settings),
            Self::InitQuotes {
                abi_version,
                settings,
            } => encode_init_service(INIT_QUOTES, *abi_version, settings),
        }
    }

    /// Decodes a request.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one request.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a request: an array")?;
        let tag = reader.uint("a request's tag: 0 to 8 or 17 to 19")?;
        let request = match (tag, fields) {
            (INIT, 4) => read_init(&mut reader)?,
            (UPDATE, 7) => read_update(&mut reader)?,
            (OUTPUTS_FOR, 2) => Self::OutputsFor {
                inputs: read_schemas(&mut reader)?,
            },
            (CREATE, 3) => Self::Create {
                at: read_point(&mut reader)?,
                frame: read_frame(&mut reader)?,
            },
            (DRAG, 4) => Self::Drag {
                state: reader.bin("a drawing's state: a bin")?.to_vec(),
                drag: read_drag(&mut reader)?,
                frame: read_frame(&mut reader)?,
            },
            (DRAW, 4) => Self::Draw {
                state: reader.bin("a drawing's state: a bin")?.to_vec(),
                frame: read_frame(&mut reader)?,
                look: read_look(&mut reader)?,
            },
            (BIND, 2) => Self::Bind {
                settings: reader.bin("settings: a bin")?.to_vec(),
            },
            (FEED, 2) => Self::Feed {
                inputs: read_port_changes(&mut reader)?,
            },
            (DRAW_SERIES, 3) => Self::DrawSeries {
                settings: reader.bin("settings: a bin")?.to_vec(),
                frame: read_frame(&mut reader)?,
            },
            (INIT_CATALOG, 3) => {
                read_init_service(&mut reader, |abi_version, settings| Self::InitCatalog {
                    abi_version,
                    settings,
                })?
            }
            (INIT_PALETTE, 3) => {
                read_init_service(&mut reader, |abi_version, settings| Self::InitPalette {
                    abi_version,
                    settings,
                })?
            }
            (INIT_QUOTES, 3) => {
                read_init_service(&mut reader, |abi_version, settings| Self::InitQuotes {
                    abi_version,
                    settings,
                })?
            }
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a request: tag 0 to 8 or 17 to 19, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(request)
    }
}

/// Encodes an Init request with the current [`ABI_VERSION`], without copying the settings into a
/// [`Request`] first. `orders` is what the plugin was granted, if anything.
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_init(settings: &[u8], orders: Option<Orders>) -> Result<Vec<u8>, TooLarge> {
    encode_init_with(ABI_VERSION, settings, orders)
}

fn encode_init_with(
    abi_version: u32,
    settings: &[u8],
    orders: Option<Orders>,
) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(4);
    writer.uint(INIT);
    writer.uint(abi_version.into());
    writer.bin_len(settings.len());
    writer.raw(settings);
    match orders {
        Some(orders) => writer.bool(matches!(orders, Orders::Live)),
        None => writer.nil(),
    }
    writer.finish()
}

/// Encodes an `InitCatalog` request with the current [`ABI_VERSION`], without copying the
/// settings into a [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_init_catalog(settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    encode_init_service(INIT_CATALOG, ABI_VERSION, settings)
}

/// Encodes an `InitPalette` request with the current [`ABI_VERSION`], without copying the
/// settings into a [`Request`] first (ADR 0075).
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_init_palette(settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    encode_init_service(INIT_PALETTE, ABI_VERSION, settings)
}

/// Encodes an `InitQuotes` request with the current [`ABI_VERSION`], without copying the
/// settings into a [`Request`] first (ADR 0102).
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_init_quotes(settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    encode_init_service(INIT_QUOTES, ABI_VERSION, settings)
}

fn encode_init_service(tag: u64, abi_version: u32, settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(tag);
    writer.uint(abi_version.into());
    write_bin(&mut writer, settings);
    writer.finish()
}

fn read_init(reader: &mut Reader<'_>) -> Result<Request, DecodeError> {
    Ok(Request::Init {
        abi_version: read_abi_version(reader)?,
        settings: reader.bin("settings: a bin")?.to_vec(),
        orders: read_granted_orders(reader)?,
    })
}

fn read_update(reader: &mut Reader<'_>) -> Result<Request, DecodeError> {
    Ok(Request::Update {
        now: Timestamp(reader.int("a time: an integer")?),
        starting_over: reader.bool("whether the node starts over: a bool")?,
        load_older: read_load_older(reader)?,
        rng: read_rng(reader)?,
        inputs: read_port_changes(reader)?,
        results: read_results(reader)?,
    })
}

/// Reads the fields of a request that sets up an instance outside the graph, which `request`
/// makes from the ABI version and the settings.
fn read_init_service(
    reader: &mut Reader<'_>,
    request: impl FnOnce(u32, Vec<u8>) -> Request,
) -> Result<Request, DecodeError> {
    let abi_version = read_abi_version(reader)?;
    let settings = reader.bin("settings: a bin")?.to_vec();
    Ok(request(abi_version, settings))
}

/// Init's granted orders: nil without the permission, or whether they're live, the bool the
/// manifest writes for `orders` too.
fn read_granted_orders(reader: &mut Reader<'_>) -> Result<Option<Orders>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let live = reader.bool("the granted orders: nil or a bool")?;
    Ok(Some(if live { Orders::Live } else { Orders::Paper }))
}

/// Encodes an Update request from the context the graph updates a node with and the changes it
/// holds, without copying them into a [`Request`] first. The context is borrowed mutably only
/// because its generator is.
///
/// # Errors
///
/// [`TooLarge`] if a length doesn't fit in a `u32`.
pub fn encode_update(
    context: &mut Context<'_>,
    inputs: &[&[Change]],
    results: &[CallResult],
) -> Result<Vec<u8>, TooLarge> {
    let now = context.now();
    let starting_over = context.starting_over();
    let load_older = context.load_older();
    let head = UpdateHead {
        now,
        starting_over,
        load_older,
        rng: context.rng(),
    };
    encode_update_of(&head, inputs, results)
}

/// The fields of an Update request before its inputs.
struct UpdateHead<'a> {
    now: Timestamp,
    starting_over: bool,
    load_older: Option<Timestamp>,
    rng: &'a Rng,
}

/// [`encode_update`] for changes held either way, borrowed or in a [`Request`].
fn encode_update_of<C: AsRef<[Change]>>(
    head: &UpdateHead<'_>,
    inputs: &[C],
    results: &[CallResult],
) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(7);
    writer.uint(UPDATE);
    writer.int(head.now.0);
    writer.bool(head.starting_over);
    match head.load_older {
        Some(from) => writer.int(from.0),
        None => writer.nil(),
    }
    write_rng(&mut writer, head.rng);
    write_port_changes(&mut writer, inputs);
    write_results(&mut writer, results);
    writer.finish()
}

/// Update's request for older rows: nil, or the time to load back to.
fn read_load_older(reader: &mut Reader<'_>) -> Result<Option<Timestamp>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    Ok(Some(Timestamp(reader.int(
        "the time to load older rows from: nil or an integer",
    )?)))
}

/// Encodes an `OutputsFor` request for the schemas feeding a node's inputs, without copying them
/// into a [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if a length doesn't fit in a `u32`.
pub fn encode_outputs_for(inputs: &[Schema]) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(2);
    writer.uint(OUTPUTS_FOR);
    write_schemas(&mut writer, inputs);
    writer.finish()
}

/// Encodes a Create request.
///
/// # Errors
///
/// Never in practice: a Create holds no list or string. [`TooLarge`] keeps it in line with
/// the other encoders.
pub fn encode_create(at: Point, frame: &Frame) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(CREATE);
    write_point(&mut writer, at);
    write_frame(&mut writer, frame);
    writer.finish()
}

/// Encodes a Drag request for a drawing's state, without copying it into a [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if the state is longer than `u32::MAX` bytes.
pub fn encode_drag(state: &[u8], drag: &Drag, frame: &Frame) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(4);
    writer.uint(DRAG);
    write_bin(&mut writer, state);
    write_drag(&mut writer, drag);
    write_frame(&mut writer, frame);
    writer.finish()
}

/// Encodes a Draw request for a drawing's state, without copying it into a [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if the state is longer than `u32::MAX` bytes.
pub fn encode_draw(state: &[u8], frame: &Frame, look: Look) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(4);
    writer.uint(DRAW);
    write_bin(&mut writer, state);
    write_frame(&mut writer, frame);
    write_look(&mut writer, look);
    writer.finish()
}

/// Encodes a Bind request for a series' settings, without copying them into a [`Request`]
/// first.
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes.
pub fn encode_bind(settings: &[u8]) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(2);
    writer.uint(BIND);
    write_bin(&mut writer, settings);
    writer.finish()
}

/// Encodes a Feed request from the changes on each of a series' inputs, held either way,
/// without copying them into a [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if a length doesn't fit in a `u32`.
pub fn encode_feed<C: AsRef<[Change]>>(inputs: &[C]) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(2);
    writer.uint(FEED);
    write_port_changes(&mut writer, inputs);
    writer.finish()
}

/// Encodes a Draw series request for a series' settings, without copying them into a
/// [`Request`] first.
///
/// # Errors
///
/// [`TooLarge`] if the settings are longer than `u32::MAX` bytes, or the frame holds more
/// sessions than that.
pub fn encode_draw_series(settings: &[u8], frame: &Frame) -> Result<Vec<u8>, TooLarge> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(DRAW_SERIES);
    write_bin(&mut writer, settings);
    write_frame(&mut writer, frame);
    writer.finish()
}

/// Writes a generator's state as an array of its four words.
fn write_rng(writer: &mut Writer, rng: &Rng) {
    let state = rng.state();
    writer.array(state.len());
    for word in state {
        writer.uint(word);
    }
}

/// Reads a generator's state, which can't be all zeros.
fn read_rng(reader: &mut Reader<'_>) -> Result<Rng, DecodeError> {
    let at = reader.at();
    reader.fields(4, "a generator's state: an array of 4 integers")?;
    let mut state = [0; 4];
    for word in &mut state {
        *word = reader.uint("a word of a generator's state: an integer")?;
    }
    Rng::from_state(state).ok_or(DecodeError::Malformed {
        expected: "a generator's state: not all zeros",
        at,
    })
}

/// Reads an Init's version, which must fit in a `u32`.
pub(crate) fn read_abi_version(reader: &mut Reader<'_>) -> Result<u32, DecodeError> {
    let at = reader.at();
    let version = reader.uint("an ABI version")?;
    u32::try_from(version).map_err(|_overflow| DecodeError::Malformed {
        expected: "an ABI version that fits in u32",
        at,
    })
}

/// A plugin's answer to a [`Request`].
#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    /// The node's ports, in answer to Init, as [`Node::inputs`](achart_core::Node::inputs) and
    /// [`Node::outputs`](achart_core::Node::outputs) give them.
    Ports {
        /// What each input port needs.
        inputs: Vec<Schema>,
        /// What each output port gives.
        outputs: Vec<Schema>,
        /// The numbers of the input ports that may stay unconnected, in ascending order
        /// ([`Node::input_is_optional`](achart_core::Node::input_is_optional)). A plugin built
        /// before optional inputs leaves them out, so all of its inputs are required.
        optional_inputs: Vec<usize>,
    },
    /// The node's changes, in answer to Update.
    Changes {
        /// The changes on each output port.
        outputs: Vec<Vec<Change>>,
        /// The generator from the request, after the plugin drew from it.
        rng: Rng,
        /// Whether the node asks to update again in the next step
        /// ([`Context::update_again`](achart_core::Context::update_again)).
        update_again: bool,
    },
    /// Why the plugin couldn't do what the request asked.
    Error(String),
    /// The answer to [`Request::OutputsFor`]: one schema per output port.
    Outputs(Vec<Schema>),
    /// The answer to [`Request::Create`]: the new drawing and the part the pointer drags.
    Created(Created),
    /// The answer to [`Request::Drag`]: the drawing's new state.
    Dragged(Vec<u8>),
    /// The answer to [`Request::Draw`]: the drawing's commands and the shapes of its parts.
    Drawn(Drawn),
    /// The answer to [`Request::Bind`]: what the series reads.
    Bound(Bound),
    /// The answer to [`Request::Feed`]: the plugin applied the changes to its copies.
    Fed,
    /// The answer to [`Request::DrawSeries`]: the series' commands, and the shapes a pointer
    /// may hit, each naming a row of the main input.
    SeriesDrawn(achart_series::Drawn),
}

impl Response {
    /// Encodes the response.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let capacity = if let Self::SeriesDrawn(drawn) = self {
            series_drawn_bytes(drawn)
        } else {
            0
        };
        let mut writer = Writer::with_capacity(capacity);
        match self {
            Self::Ports {
                inputs,
                outputs,
                optional_inputs,
            } => write_ports(&mut writer, inputs, outputs, optional_inputs),
            Self::Changes {
                outputs,
                rng,
                update_again,
            } => write_changes(&mut writer, outputs, rng, *update_again),
            Self::Error(message) => {
                writer.array(2);
                writer.uint(ERROR);
                writer.str(message);
            }
            Self::Outputs(outputs) => {
                writer.array(2);
                writer.uint(OUTPUTS);
                write_schemas(&mut writer, outputs);
            }
            Self::Created(created) => {
                writer.array(3);
                writer.uint(CREATED);
                write_created(&mut writer, created);
            }
            Self::Dragged(state) => {
                writer.array(2);
                writer.uint(DRAGGED);
                write_bin(&mut writer, state);
            }
            Self::Drawn(drawn) => {
                writer.array(3);
                writer.uint(DRAWN);
                write_drawn(&mut writer, drawn);
            }
            Self::Bound(bound) => {
                writer.array(5);
                writer.uint(BOUND);
                write_bound(&mut writer, bound);
            }
            Self::Fed => {
                writer.array(1);
                writer.uint(FED);
            }
            Self::SeriesDrawn(drawn) => {
                writer.array(3);
                writer.uint(SERIES_DRAWN);
                write_series_drawn(&mut writer, drawn);
            }
        }
        writer.finish()
    }

    /// Decodes a response.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one response.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a response: an array")?;
        let tag = reader.uint("a response's tag: 0 to 9")?;
        let response = match (tag, fields) {
            (PORTS, 3 | 4) => read_ports(&mut reader, fields == 4)?,
            (CHANGES, 3) => Self::Changes {
                outputs: read_port_changes(&mut reader)?,
                rng: read_rng(&mut reader)?,
                update_again: false,
            },
            (CHANGES, 4) => Self::Changes {
                outputs: read_port_changes(&mut reader)?,
                rng: read_rng(&mut reader)?,
                update_again: reader.bool("whether the node updates again: a bool")?,
            },
            (ERROR, 2) => Self::Error(reader.str("an error message: a str")?.into()),
            (OUTPUTS, 2) => Self::Outputs(read_schemas(&mut reader)?),
            (CREATED, 3) => Self::Created(read_created(&mut reader)?),
            (DRAGGED, 2) => Self::Dragged(reader.bin("a drawing's state: a bin")?.to_vec()),
            (DRAWN, 3) => Self::Drawn(read_drawn(&mut reader)?),
            (BOUND, 5) => Self::Bound(read_bound(&mut reader)?),
            (FED, 1) => Self::Fed,
            (SERIES_DRAWN, 3) => Self::SeriesDrawn(read_series_drawn(&mut reader)?),
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a response: tag 0 to 9, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(response)
    }
}

/// Writes a Ports response. Without optional inputs it is the message of a plugin built before
/// them, so an older host reads it too.
fn write_ports(writer: &mut Writer, inputs: &[Schema], outputs: &[Schema], optional: &[usize]) {
    writer.array(if optional.is_empty() { 3 } else { 4 });
    writer.uint(PORTS);
    write_schemas(writer, inputs);
    write_schemas(writer, outputs);
    if !optional.is_empty() {
        writer.array(optional.len());
        for &port in optional {
            writer.uint(u64::try_from(port).unwrap_or(u64::MAX));
        }
    }
}

/// Reads a Ports response after its tag. `lists_optional` says whether the optional inputs
/// follow the schemas.
fn read_ports(reader: &mut Reader<'_>, lists_optional: bool) -> Result<Response, DecodeError> {
    let inputs = read_schemas(reader)?;
    let outputs = read_schemas(reader)?;
    let optional_inputs = if lists_optional {
        read_optional_inputs(reader, inputs.len())?
    } else {
        Vec::new()
    };
    Ok(Response::Ports {
        inputs,
        outputs,
        optional_inputs,
    })
}

/// Reads the numbers of the optional inputs of a node with `inputs` inputs. Each must be one of
/// them, and above the one before it.
fn read_optional_inputs(reader: &mut Reader<'_>, inputs: usize) -> Result<Vec<usize>, DecodeError> {
    let len = reader.array("the optional inputs: an array")?;
    let mut optional = reader.vec_for(len);
    // The lowest number the next one may have.
    let mut lowest = 0_usize;
    for _ in 0..len {
        let at = reader.at();
        let port = usize::try_from(reader.uint("an optional input's number: an integer")?)
            .ok()
            .filter(|&port| port >= lowest && port < inputs)
            .ok_or(DecodeError::Malformed {
                expected: "the numbers of inputs the node has, in ascending order",
                at,
            })?;
        lowest = port.saturating_add(1);
        optional.push(port);
    }
    Ok(optional)
}

fn write_changes(writer: &mut Writer, outputs: &[Vec<Change>], rng: &Rng, update_again: bool) {
    writer.array(if update_again { 4 } else { 3 });
    writer.uint(CHANGES);
    write_port_changes(writer, outputs);
    write_rng(writer, rng);
    if update_again {
        writer.bool(true);
    }
}

fn write_schemas(writer: &mut Writer, schemas: &[Schema]) {
    writer.array(schemas.len());
    for schema in schemas {
        write_schema(writer, schema);
    }
}

fn read_schemas(reader: &mut Reader<'_>) -> Result<Vec<Schema>, DecodeError> {
    let len = reader.array("a list of schemas: an array")?;
    let mut schemas = reader.vec_for(len);
    for _ in 0..len {
        schemas.push(read_schema(reader)?);
    }
    Ok(schemas)
}

#[cfg(test)]
mod tests;
