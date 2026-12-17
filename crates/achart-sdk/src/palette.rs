//! The `palette.search` and `palette.ask` contracts for command palette providers, with answer
//! helpers and a native test harness (ADR 0075).
//!
//! A plugin that adds rows or answers questions in the command palette declares
//! [`SEARCH_SERVICE`] at [`SEARCH_VERSION`], [`ASK_SERVICE`] at [`ASK_VERSION`], or both in its
//! `services` section, and passes a `palette = make_palette` builder to [`crate::compute_plugin!`].
//! The builder returns a [`Node`](achart_core::Node) with no ports that calls [`serve_search`] or
//! [`serve_ask`] on init and answers incoming requests with [`answer_search`], [`answer_ask`],
//! [`respond_search`] or [`respond_ask`] in its updates.
//!
//! [`PaletteHarness`] runs that builder natively without compiling WASM:
//!
//! ```
//! use achart_sdk::Settings;
//! use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
//! use achart_sdk::host::service::Serving;
//! use achart_sdk::palette::{
//!     self, ASK_SERVICE, ASK_VERSION, AskAnswer, AskRequest, PaletteHarness, Row, RowAction,
//!     SEARCH_SERVICE, SEARCH_VERSION, SearchAnswer, SearchRequest,
//! };
//! use achart_sdk::services::{Provided, Services};
//!
//! const SERVICES: Services = Services {
//!     provides: &[
//!         Provided { name: SEARCH_SERVICE, version: SEARCH_VERSION },
//!         Provided { name: ASK_SERVICE, version: ASK_VERSION },
//!     ],
//!     needs: &[],
//! };
//!
//! #[derive(Debug)]
//! struct Helper {
//!     search: Serving,
//!     ask: Serving,
//! }
//!
//! impl Node for Helper {
//!     fn inputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn outputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn update(
//!         &mut self,
//!         _context: &mut Context<'_>,
//!         _inputs: &[Input<'_>],
//!     ) -> Result<Vec<Vec<Change>>, NodeError> {
//!         while let Some(request) = self.search.next_request() {
//!             let request = request.map_err(|error| NodeError { message: error.message })?;
//!             palette::answer_search(&request, |query| {
//!                 SearchAnswer::Rows(vec![Row {
//!                     id: "btc".into(),
//!                     title: format!("Open {}", query.query),
//!                     hint: String::new(),
//!                     action: RowAction::Symbol("BTCUSD".into()),
//!                 }])
//!             })
//!             .map_err(|error| NodeError { message: error.to_string() })?;
//!         }
//!         while let Some(request) = self.ask.next_request() {
//!             let request = request.map_err(|error| NodeError { message: error.message })?;
//!             palette::answer_ask(&request, |ask| AskAnswer::Answer {
//!                 text: format!("Heard: {}", ask.question),
//!                 plan: None,
//!             })
//!             .map_err(|error| NodeError { message: error.to_string() })?;
//!         }
//!         Ok(Vec::new())
//!     }
//! }
//!
//! fn make_palette(_settings: &Settings) -> Result<Helper, String> {
//!     Ok(Helper {
//!         search: palette::serve_search().map_err(|error| error.message)?,
//!         ask: palette::serve_ask().map_err(|error| error.message)?,
//!     })
//! }
//!
//! # #[derive(Debug)]
//! # struct Idle;
//! # impl Node for Idle {
//! #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
//! #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
//! #     fn update(&mut self, _: &mut Context<'_>, _: &[Input<'_>]) -> Result<Vec<Vec<Change>>, NodeError> {
//! #         Ok(Vec::new())
//! #     }
//! # }
//! # fn make_node(_: &Settings) -> Result<Idle, String> { Ok(Idle) }
//! achart_sdk::compute_plugin!(
//!     make_node,
//!     id = "example.helper",
//!     services = SERVICES,
//!     palette = make_palette,
//! );
//!
//! let mut harness = PaletteHarness::open(make_palette, &Settings::new()).unwrap();
//! let search = harness
//!     .search(&SearchRequest { query: "btc".into(), scope: None, limit: 5 })
//!     .unwrap();
//! assert!(matches!(search, SearchAnswer::Rows(rows) if rows.len() == 1));
//! let ask = harness
//!     .ask(&AskRequest { question: "hello".into(), context: None, thread: 1 })
//!     .unwrap();
//! assert_eq!(ask, AskAnswer::Answer { text: "Heard: hello".into(), plan: None });
//! ```

#[cfg(not(target_arch = "wasm32"))]
mod harness;
#[cfg(not(target_arch = "wasm32"))]
#[cfg(test)]
mod tests;

use core::fmt;

use achart_abi::DecodeError;
pub use achart_abi::palette::{
    ASK_SERVICE, ASK_VERSION, AskAnswer, AskRequest, ChartContext, ContextNode, Declaration,
    MAX_ANSWER_BYTES, MAX_ARGUMENT_STR_BYTES, MAX_ARGUMENTS_BYTES, MAX_ASK_REQUEST_BYTES,
    MAX_CONTEXT_ROWS, MAX_HINT_BYTES, MAX_MESSAGE_BYTES, MAX_PLAN_STEPS, MAX_QUERY_BYTES,
    MAX_QUESTION_BYTES, MAX_ROW_ID_BYTES, MAX_SEARCH_ROWS, MAX_SET_VALUE_BYTES, MAX_SYMBOL_BYTES,
    MAX_TIMEFRAME_BYTES, MAX_TITLE_BYTES, PaletteError, PanePlace, PlanStep, Problem, Row,
    RowAction, SEARCH_SERVICE, SEARCH_VERSION, Scope, SearchAnswer, SearchRequest, TimeRange,
    check_declaration,
};
#[cfg(not(target_arch = "wasm32"))]
pub use harness::PaletteHarness;

use crate::host::HostError;
use crate::host::service::{self, ServiceRequest, Serving};

/// Why answering a `palette.search` or `palette.ask` request failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerError {
    /// The answer broke a rule of the palette contract and wasn't sent.
    Invalid(PaletteError),
    /// The host refused the response, such as [`ErrorKind::TooLarge`](crate::host::ErrorKind::TooLarge)
    /// when the bus is full.
    Host(HostError),
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => fmt::Display::fmt(error, f),
            Self::Host(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl core::error::Error for AnswerError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Invalid(error) => Some(error),
            Self::Host(error) => Some(error),
        }
    }
}

impl From<PaletteError> for AnswerError {
    fn from(error: PaletteError) -> Self {
        Self::Invalid(error)
    }
}

impl From<HostError> for AnswerError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

/// Starts serving [`SEARCH_SERVICE`]. Keep the [`Serving`] in the palette provider and answer its
/// requests with [`answer_search`] or [`respond_search`].
///
/// # Errors
///
/// Why the host refused the call, such as [`ErrorKind::Denied`](crate::host::ErrorKind::Denied) if
/// the plugin doesn't declare [`SEARCH_SERVICE`] in `services`.
pub fn serve_search() -> Result<Serving, HostError> {
    service::serve(SEARCH_SERVICE)
}

/// Starts serving [`ASK_SERVICE`]. Keep the [`Serving`] in the palette provider and answer its
/// requests with [`answer_ask`] or [`respond_ask`].
///
/// # Errors
///
/// Why the host refused the call, such as [`ErrorKind::Denied`](crate::host::ErrorKind::Denied) if
/// the plugin doesn't declare [`ASK_SERVICE`] in `services`.
pub fn serve_ask() -> Result<Serving, HostError> {
    service::serve(ASK_SERVICE)
}

/// Encodes `answer` and sends it as the reply to `palette.search` request `request`.
///
/// # Errors
///
/// [`AnswerError::Invalid`] if `answer` breaks a rule of the contract, or [`AnswerError::Host`] if
/// the host refused the response.
pub fn respond_search(request: u64, answer: &SearchAnswer) -> Result<(), AnswerError> {
    let bytes = answer.encode()?;
    service::respond(request, &bytes)?;
    Ok(())
}

/// Encodes `answer` and sends it as the reply to `palette.ask` request `request`.
///
/// # Errors
///
/// [`AnswerError::Invalid`] if `answer` breaks a rule of the contract, or [`AnswerError::Host`] if
/// the host refused the response.
pub fn respond_ask(request: u64, answer: &AskAnswer) -> Result<(), AnswerError> {
    let bytes = answer.encode()?;
    service::respond(request, &bytes)?;
    Ok(())
}

/// Decodes `request` as a [`SearchRequest`], builds the [`SearchAnswer`] with `answer`, checks
/// that it stays within the request's row limit, and sends it.
///
/// A request that doesn't decode is answered with [`Problem::Failed`] and the decode error's
/// message, without calling `answer`.
///
/// # Errors
///
/// [`AnswerError::Invalid`] if the answer breaks a rule of the contract (including
/// [`PaletteError::PastTheLimit`]), or [`AnswerError::Host`] if the host refused the response.
pub fn answer_search(
    request: &ServiceRequest,
    answer: impl FnOnce(&SearchRequest) -> SearchAnswer,
) -> Result<(), AnswerError> {
    let reply = match SearchRequest::decode(&request.request) {
        Ok(decoded) => {
            let reply = answer(&decoded);
            reply.check_limit(&decoded)?;
            reply
        }
        Err(error) => SearchAnswer::Problem {
            problem: Problem::Failed,
            message: decode_problem_message(&error),
        },
    };
    respond_search(request.id, &reply)
}

/// Decodes `request` as an [`AskRequest`], builds the [`AskAnswer`] with `answer`, and sends it.
///
/// A request that doesn't decode is answered with [`Problem::Failed`] and the decode error's
/// message, without calling `answer`.
///
/// # Errors
///
/// [`AnswerError::Invalid`] if the answer breaks a rule of the contract, or [`AnswerError::Host`]
/// if the host refused the response.
pub fn answer_ask(
    request: &ServiceRequest,
    answer: impl FnOnce(&AskRequest) -> AskAnswer,
) -> Result<(), AnswerError> {
    let reply = match AskRequest::decode(&request.request) {
        Ok(decoded) => answer(&decoded),
        Err(error) => AskAnswer::Problem {
            problem: Problem::Failed,
            message: decode_problem_message(&error),
        },
    };
    respond_ask(request.id, &reply)
}

fn decode_problem_message(error: &DecodeError) -> String {
    let mut message = format!("couldn't decode the request: {error}");
    message.truncate(message.floor_char_boundary(MAX_MESSAGE_BYTES));
    message
}
