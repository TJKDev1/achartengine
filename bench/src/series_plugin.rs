//! The series role: Bind, Feed and Draw of the candle plugin, as ABI messages and as calls
//! through wasmtime (ADR 0065, ADR 0070).
//!
//! Each message is about the standard chart's candles at 100,000 rows in view on a plot 2,000
//! pixels wide, the size ADR 0070's Draw budget names.

use achart_abi::{Request, Response};
use achart_core::{Change, Dataset};
use achart_market_series::Candles;
use achart_series::Series;
use achart_view::Frame;

use crate::abi::REPEAT;
use crate::chart::{SeriesSettings, price_frame};
use crate::plugins::{Compiled, Plugin, SeriesPlugin};
use crate::rows::Walk;
use crate::series::{PLOT_WIDTH, PRICE_HEIGHT};
use crate::standard::{Build, StandardGraph};
use crate::{Error, HUNDRED_THOUSAND, encode};

/// A series message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesMessage {
    /// Bind: the series' settings, answered by what it reads, fits and shows.
    Bind,
    /// Feed: a new version of the last bar, answered by Fed.
    Feed,
    /// Draw: the candles on the price pane's frame, answered by their commands and hit shapes.
    Draw,
}

impl SeriesMessage {
    /// Every message.
    pub const ALL: [Self; 3] = [Self::Bind, Self::Feed, Self::Draw];

    /// The message's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bind => "bind",
            Self::Feed => "feed",
            Self::Draw => "draw",
        }
    }
}

/// The candles of the standard chart at 100,000 rows: the chart, the frame of its price pane,
/// the candles' settings, and two versions of the last bar for Feeds to send in turn.
#[derive(Debug)]
struct Setup {
    chart: StandardGraph,
    frame: Frame,
    settings: Vec<u8>,
    updates: [Dataset; 2],
}

impl Setup {
    fn new() -> Result<Self, Error> {
        let chart = StandardGraph::new(Build::Native, HUNDRED_THOUSAND)?;
        let series = SeriesSettings::new();
        let bars = chart.bars()?;
        let frame = price_frame(bars, PLOT_WIDTH, PRICE_HEIGHT)?;
        let last = bars
            .row_count()
            .checked_sub(1)
            .ok_or_else(|| Error::new("no bars"))?;
        let mut walk = Walk::new()?;
        let updates = [
            crate::data::moved_to(&walk.next_bar()?, bars, last)?,
            crate::data::moved_to(&walk.next_bar()?, bars, last)?,
        ];
        Ok(Self {
            frame,
            settings: encode(&series.candles)?,
            updates,
            chart,
        })
    }
}

/// One series message as the host encodes it and the plugin decodes it, or the native
/// candles' answer as the plugin encodes it and the host decodes it.
#[derive(Clone, Debug)]
pub struct SeriesAbi {
    request: Request,
    request_bytes: Vec<u8>,
    response: Response,
    response_bytes: Vec<u8>,
}

impl SeriesAbi {
    /// The request of `message` and the native candles' answer to it.
    ///
    /// # Errors
    ///
    /// If the chart can't be built, the candles refuse the message, or a message doesn't
    /// encode.
    pub fn new(message: SeriesMessage) -> Result<Self, Error> {
        let setup = Setup::new()?;
        let settings = SeriesSettings::new().candles;
        let refused = |error| Error::context("the candles", error);
        let (request, response) = match message {
            SeriesMessage::Bind => (
                Request::Bind {
                    settings: setup.settings.clone(),
                },
                Response::Bound(Candles.bind(&settings).map_err(refused)?),
            ),
            SeriesMessage::Feed => {
                let [update, _] = setup.updates;
                (
                    Request::Feed {
                        inputs: vec![vec![Change::UpdateLast(update)]],
                    },
                    Response::Fed,
                )
            }
            SeriesMessage::Draw => (
                Request::DrawSeries {
                    settings: setup.settings.clone(),
                    frame: setup.frame.clone(),
                },
                Response::SeriesDrawn(
                    Candles
                        .draw(&settings, &[setup.chart.bars()?], &setup.frame)
                        .map_err(refused)?,
                ),
            ),
        };
        let encoding = |error| Error::context("encoding", error);
        Ok(Self {
            request_bytes: request.encode().map_err(encoding)?,
            response_bytes: response.encode().map_err(encoding)?,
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
                return Err(Error::new("a series message didn't decode"));
            }
            decoded += 1;
        }
        Ok(decoded)
    }
}

/// One call into the candle plugin, bound and fed the standard chart's 100,000 bars during
/// setup.
#[derive(Debug)]
pub struct SeriesCall {
    message: SeriesMessage,
    setup: Setup,
    series: SeriesPlugin,
    /// Which of the setup's updates the next Feed sends.
    next: usize,
}

impl SeriesCall {
    /// The candle plugin, compiled, started, bound and fed, and called with `message` once.
    ///
    /// # Errors
    ///
    /// If the plugin can't be built or started, or a call fails.
    pub fn new(message: SeriesMessage) -> Result<Self, Error> {
        let setup = Setup::new()?;
        let compiled = Compiled::new(Plugin::Candles)?;
        let mut series = compiled.series()?;
        start(&mut series, &setup.settings, setup.chart.bars()?)?;
        let mut call = Self {
            message,
            setup,
            series,
            next: 0,
        };
        call.run()?;
        Ok(call)
    }

    /// The call. Returns the inputs Bind declared, 1 for a Feed, or the commands and shapes a
    /// Draw gave. Feeds send two versions of the last bar in turn, so the plugin's copy stays
    /// the same size.
    ///
    /// # Errors
    ///
    /// If the call fails.
    pub fn run(&mut self) -> Result<usize, Error> {
        let failed = |error| Error::context("the candle plugin", error);
        let setup = &self.setup;
        match self.message {
            SeriesMessage::Bind => {
                let outputs = [setup.chart.bars()?.schema()];
                let binding = self
                    .series
                    .bind(&setup.settings, &outputs)
                    .map_err(failed)?;
                binding
                    .outputs_fit
                    .map_err(|unfit| Error::context("the bars", unfit))?;
                Ok(self.series.bound().map_or(0, |bound| bound.inputs.len()))
            }
            SeriesMessage::Feed => {
                let update = setup.updates.get(self.next).cloned();
                self.next = 1 - self.next;
                let update = update.ok_or_else(|| Error::new("no update"))?;
                self.series
                    .feed(&[vec![Change::UpdateLast(update)]])
                    .map_err(failed)?;
                Ok(1)
            }
            SeriesMessage::Draw => {
                let drawn = self
                    .series
                    .draw(&setup.settings, &setup.frame)
                    .map_err(failed)?;
                Ok(drawn.commands.len() + drawn.shapes.len())
            }
        }
    }
}

/// Binds `series` with `settings` to `input` and feeds it all of `input`.
fn start(series: &mut SeriesPlugin, settings: &[u8], input: &Dataset) -> Result<(), Error> {
    let failed = |error| Error::context("starting a series", error);
    let binding = series.bind(settings, &[input.schema()]).map_err(failed)?;
    binding
        .outputs_fit
        .map_err(|unfit| Error::context("the series' input", unfit))?;
    series
        .feed(&[vec![Change::Reset(input.clone())]])
        .map_err(failed)
}
