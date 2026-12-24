//! A panel plugin: a node behind the compute messages that also answers Theme, View, Input and
//! App data between steps (ADR 0063, ADR 0102).

use core::fmt;

use achart_abi::panel::{AppData, Event, Handled, PanelRequest, PanelResponse, View, Viewed};
use achart_abi::{Request, Response, Settings};
use achart_core::Node;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::Lengths;

use crate::compute::{NodeState, encode_response};
use crate::host::Measurer;

/// A panel, such as a watchlist: a graph node that also draws in its area of a window and takes
/// input there (ADR 0063).
///
/// As a node it reads its inputs and writes its outputs in its updates, as any node does. Between
/// steps the host asks it what to draw and passes it the user's input. Both get the theme's
/// lengths and durations, as the last Theme message gave them, and a measurer for text, which
/// in a plugin asks the host.
pub trait Panel: Node {
    /// What to draw for `view`: the draw list in the panel's own pixels, with (0, 0) at its top
    /// left, a title, the focused text field and a popover.
    ///
    /// # Errors
    ///
    /// Why the panel can't draw now. The host draws its last list with an error mark.
    fn view(
        &mut self,
        view: &View,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Viewed, String>;

    /// Handles one input event, in the panel's pixels, and says what it did: whether the panel
    /// used it, needs a View, wants its node woken, and the cursor to show.
    ///
    /// # Errors
    ///
    /// Why the panel can't take the event. The host treats it as not used.
    fn input(
        &mut self,
        event: &Event,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Handled, String>;

    /// Takes data the app sets for the panel, such as a watchlist's rows, which comes from no
    /// node of the graph (ADR 0102). It comes whole each time it changes, before the View or
    /// Input after the change, and again after the panel is built anew. A panel that doesn't
    /// override this ignores it.
    ///
    /// Only log, measure and can order calls work here. The data's licence counts as something the
    /// panel has read, so it may stop later network calls and copies.
    ///
    /// ```
    /// use achart_sdk::panel::AppData;
    ///
    /// struct List {
    ///     rows: Vec<String>,
    /// }
    ///
    /// impl List {
    ///     /// The body of a panel's `app_data`, whose app sends one row a line.
    ///     fn app_data(&mut self, data: &AppData) -> Result<(), String> {
    ///         if data.name != "example.rows.1" {
    ///             return Ok(()); // Not for this panel, so it keeps the rows it has.
    ///         }
    ///         let text = std::str::from_utf8(&data.data).map_err(|error| error.to_string())?;
    ///         self.rows = text.lines().map(str::to_owned).collect();
    ///         Ok(())
    ///     }
    /// }
    /// # let mut list = List { rows: Vec::new() };
    /// # let mut data = AppData { name: "example.rows.1".into(), data: b"BTC 64000.5".to_vec() };
    /// # list.app_data(&data).unwrap();
    /// # data.name = "example.other.1".into();
    /// # list.app_data(&data).unwrap();
    /// # assert_eq!(list.rows, ["BTC 64000.5"]);
    /// ```
    ///
    /// # Errors
    ///
    /// Why the panel can't read it. The host drops the error and doesn't send this data to the
    /// instance again, so log it if someone should see it. The panel keeps running.
    fn app_data(&mut self, _data: &AppData) -> Result<(), String> {
        Ok(())
    }
}

/// A panel plugin's state between requests: its node, its copy of each input, and the theme's
/// lengths from the last Theme message.
///
/// [`panel_plugin!`](crate::panel_plugin) keeps one for the exports. A plugin's tests can make
/// their own, with a measurer of their own, and send it requests encoded with `achart-abi`.
pub struct PanelPlugin {
    state: NodeState<dyn Panel>,
    lengths: Lengths,
    measure: Themed,
}

/// A panel's or a shell's measurer, whose [`Measure::generation`] moves on with each Theme
/// message: the host sends one when the theme's fonts or weights change as well as its lengths,
/// so a panel or shell that keeps measured text, as `achart-ui` does, measures again.
pub(crate) struct Themed {
    pub(crate) measure: Box<dyn Measure>,
    /// How many Theme messages came.
    pub(crate) themes: u64,
}

impl Measure for Themed {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        self.measure.measure(run)
    }

    fn generation(&self) -> u64 {
        self.themes.wrapping_add(self.measure.generation())
    }
}

impl PanelPlugin {
    /// A plugin whose panel `make` builds from the settings in Init, which measures text
    /// through the host.
    #[must_use]
    pub fn new<P: Panel + 'static>(make: fn(&Settings) -> Result<P, String>) -> Self {
        Self {
            state: NodeState::new(Box::new(move |settings| {
                let panel: Box<dyn Panel> = Box::new(make(settings)?);
                Ok(panel)
            })),
            lengths: Lengths::base(),
            measure: Themed {
                measure: Box::new(Measurer),
                themes: 0,
            },
        }
    }

    /// The same plugin, measuring text with `measure`, as a test does natively, where there's
    /// no host to ask.
    #[must_use]
    pub fn with_measure(self, measure: impl Measure + 'static) -> Self {
        Self {
            measure: Themed {
                measure: Box::new(measure),
                themes: self.measure.themes,
            },
            ..self
        }
    }

    /// The theme's lengths and durations, as the last Theme message gave them: the base values
    /// before one, and the base value of each token the host didn't send.
    #[must_use]
    pub fn lengths(&self) -> &Lengths {
        &self.lengths
    }

    /// Answers an encoded request with an encoded response, as the `call` export does.
    ///
    /// Theme keeps the lengths, moves the measurer's generation on, and answers Done; a name
    /// the SDK doesn't know is skipped. View, Input and App data call the panel's
    /// [`Panel::view`], [`Panel::input`] and [`Panel::app_data`]. The compute messages are
    /// answered as a [`ComputePlugin`](crate::ComputePlugin) answers them, with no catalog,
    /// and the tool and series messages with an error.
    #[must_use]
    pub fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        if PanelRequest::is_panel_request(request) {
            let response = match PanelRequest::decode(request) {
                Ok(request) => self
                    .answer_panel(request)
                    .unwrap_or_else(PanelResponse::Error),
                Err(error) => PanelResponse::Error(format!("couldn't decode the request: {error}")),
            };
            // Encoding fails only for a list over 4 GiB, which wasm32 memory can't hold, so
            // the empty fallback never runs.
            return response
                .encode()
                .or_else(|too_large| PanelResponse::Error(too_large.to_string()).encode())
                .unwrap_or_default();
        }
        let response = match Request::decode(request) {
            Ok(request) => self.answer_node(request).unwrap_or_else(Response::Error),
            Err(error) => Response::Error(format!("couldn't decode the request: {error}")),
        };
        encode_response(&response)
    }

    fn answer_panel(&mut self, request: PanelRequest) -> Result<PanelResponse, String> {
        match request {
            PanelRequest::Theme(values) => {
                self.lengths = values.lengths();
                self.measure.themes = self.measure.themes.wrapping_add(1);
                Ok(PanelResponse::Done)
            }
            PanelRequest::View(view) => {
                let panel = self.state.node_mut().ok_or("View came before Init")?;
                panel
                    .view(&view, &self.lengths, &self.measure)
                    .map(PanelResponse::Viewed)
            }
            PanelRequest::Input(event) => {
                let panel = self.state.node_mut().ok_or("Input came before Init")?;
                panel
                    .input(&event, &self.lengths, &self.measure)
                    .map(PanelResponse::Handled)
            }
            PanelRequest::AppData(data) => {
                let panel = self.state.node_mut().ok_or("App data came before Init")?;
                panel.app_data(&data).map(|()| PanelResponse::Done)
            }
        }
    }

    fn answer_node(&mut self, request: Request) -> Result<Response, String> {
        match request {
            Request::Create { .. } | Request::Drag { .. } | Request::Draw { .. } => {
                Err("a panel plugin doesn't answer the tool messages".into())
            }
            Request::Bind { .. } | Request::Feed { .. } | Request::DrawSeries { .. } => {
                Err("a panel plugin doesn't answer the series messages".into())
            }
            compute @ (Request::Init { .. }
            | Request::Update { .. }
            | Request::OutputsFor { .. }
            | Request::InitCatalog { .. }
            | Request::InitPalette { .. }
            | Request::InitQuotes { .. }) => self.state.answer_request(compute),
        }
    }
}

impl fmt::Debug for PanelPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PanelPlugin")
            .field("state", &self.state)
            .field("lengths", &self.lengths)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
