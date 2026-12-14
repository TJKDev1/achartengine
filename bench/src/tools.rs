//! The tool role: a trendline's Create, Drag and Draw, as ABI messages and as calls into the
//! trendline plugin through wasmtime (ADR 0048, ADR 0070).
//!
//! Every message is about one trendline on the standard chart's plot, 2,000 by 1,000 pixels over
//! 1,000 bars.

use achart_abi::{Request, Response};
use achart_draw::Point;
use achart_host::PluginTool;
use achart_tools::{Drag, Frame, Look, Part, Tool, Trendline};
use achart_view::{LinearScale, Span, TimeScale, XScale, YScale};

use crate::Error;
use crate::abi::REPEAT;
use crate::plugins::{Compiled, Plugin, Shared};
use crate::rows::bar_time;

/// A tool message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolMessage {
    /// Create: the user presses on the plot to start a trendline.
    Create,
    /// Drag: the user drags the trendline's second handle.
    Drag,
    /// Draw: the trendline drawn selected, with its handles.
    Draw,
}

impl ToolMessage {
    /// Every message.
    pub const ALL: [Self; 3] = [Self::Create, Self::Drag, Self::Draw];

    /// The message's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Drag => "drag",
            Self::Draw => "draw",
        }
    }
}

/// A trendline on the standard chart's plot: the frame its messages carry, its state, and the
/// drag that moves its second handle.
#[derive(Clone, Debug)]
struct Line {
    frame: Frame,
    state: Vec<u8>,
    drag: Drag,
}

impl Line {
    fn new() -> Result<Self, Error> {
        let time = TimeScale::new(bar_time(0), bar_time(999), Span::new(0.0, 2_000.0))
            .map_err(|error| Error::context("time scale", error))?;
        let value = LinearScale::new(Span::new(95.0, 105.0), Span::new(1_000.0, 0.0))
            .map_err(|error| Error::context("value scale", error))?;
        let frame = Frame {
            x: XScale::Time(time),
            y: YScale::Linear(value),
        };
        let created = Trendline
            .create(START, &frame)
            .map_err(|error| Error::context("creating a trendline", error))?;
        let drag = Drag {
            part: created.dragging,
            from: START,
            to: END,
        };
        let state = Trendline
            .drag(&created.state, drag, &frame)
            .map_err(|error| Error::context("dragging a trendline", error))?;
        let drag = Drag {
            part: Part::Handle(1),
            from: END,
            to: Point::new(END.x + 10.0, END.y - 10.0),
        };
        Ok(Self { frame, state, drag })
    }
}

/// Where the trendline starts and where its second handle first lands.
const START: Point = Point::new(400.0, 600.0);
const END: Point = Point::new(1_400.0, 300.0);

/// One tool message as the host encodes it and the plugin decodes it, or the plugin's answer as
/// the plugin encodes it and the host decodes it.
#[derive(Clone, Debug)]
pub struct ToolAbi {
    request: Request,
    request_bytes: Vec<u8>,
    response: Response,
    response_bytes: Vec<u8>,
}

impl ToolAbi {
    /// The request of `message` and the native trendline's answer to it.
    ///
    /// # Errors
    ///
    /// If the trendline refuses the message or a message doesn't encode.
    pub fn new(message: ToolMessage) -> Result<Self, Error> {
        let line = Line::new()?;
        let refused = |error| Error::context("the trendline", error);
        let (request, response) = match message {
            ToolMessage::Create => (
                Request::Create {
                    at: START,
                    frame: line.frame.clone(),
                },
                Response::Created(Trendline.create(START, &line.frame).map_err(refused)?),
            ),
            ToolMessage::Drag => (
                Request::Drag {
                    state: line.state.clone(),
                    drag: line.drag,
                    frame: line.frame.clone(),
                },
                Response::Dragged(
                    Trendline
                        .drag(&line.state, line.drag, &line.frame)
                        .map_err(refused)?,
                ),
            ),
            ToolMessage::Draw => (
                Request::Draw {
                    state: line.state.clone(),
                    frame: line.frame.clone(),
                    look: Look::Selected,
                },
                Response::Drawn(
                    Trendline
                        .draw(&line.state, &line.frame, Look::Selected)
                        .map_err(refused)?,
                ),
            ),
        };
        let encoded =
            |bytes: Result<Vec<u8>, _>| bytes.map_err(|error| Error::context("encoding", error));
        Ok(Self {
            request_bytes: encoded(request.encode())?,
            response_bytes: encoded(response.encode())?,
            request,
            response,
        })
    }

    /// Encodes the request and the answer [`REPEAT`] times each. Returns the bytes of the last
    /// pair.
    ///
    /// # Errors
    ///
    /// If a message doesn't encode.
    pub fn encode(&self) -> Result<usize, Error> {
        let encoding = |error| Error::context("encoding", error);
        let mut bytes = 0;
        for _ in 0..REPEAT {
            let request = self.request.encode().map_err(encoding)?;
            let response = self.response.encode().map_err(encoding)?;
            bytes = request.len() + response.len();
        }
        Ok(bytes)
    }

    /// Decodes the request and the answer [`REPEAT`] times each. Returns how many decoded.
    ///
    /// # Errors
    ///
    /// If a message doesn't decode.
    pub fn decode(&self) -> Result<usize, Error> {
        let mut decoded = 0;
        for _ in 0..REPEAT {
            let fine = Request::decode(&self.request_bytes).is_ok()
                && Response::decode(&self.response_bytes).is_ok();
            if !fine {
                return Err(Error::new("a tool message didn't decode"));
            }
            decoded += 1;
        }
        Ok(decoded)
    }
}

/// One call into the trendline plugin, compiled and started during setup.
#[derive(Debug)]
pub struct ToolCall {
    message: ToolMessage,
    tool: PluginTool<Shared>,
    line: Line,
}

impl ToolCall {
    /// The trendline plugin, compiled and started, and called with `message` once.
    ///
    /// # Errors
    ///
    /// If the plugin can't be built or started.
    pub fn new(message: ToolMessage) -> Result<Self, Error> {
        let compiled = Compiled::new(Plugin::Trendline)?;
        let tool = compiled.tool()?;
        let call = Self {
            message,
            tool,
            line: Line::new()?,
        };
        // The first call sets up the plugin's allocator, which later calls reuse.
        call.run()?;
        Ok(call)
    }

    /// The call. Returns the bytes of state or the commands the plugin answered with.
    ///
    /// # Errors
    ///
    /// If the call fails.
    pub fn run(&self) -> Result<usize, Error> {
        let line = &self.line;
        let failed = |error| Error::context("the trendline plugin", error);
        Ok(match self.message {
            ToolMessage::Create => self
                .tool
                .create(START, &line.frame)
                .map_err(failed)?
                .state
                .len(),
            ToolMessage::Drag => self
                .tool
                .drag(&line.state, line.drag, &line.frame)
                .map_err(failed)?
                .len(),
            ToolMessage::Draw => self
                .tool
                .draw(&line.state, &line.frame, Look::Selected)
                .map_err(failed)?
                .commands
                .len(),
        })
    }
}
