//! Native test harness for palette providers (ADR 0075).

use core::cell::{Cell, RefCell};
use core::fmt;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use achart_abi::{
    CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse, HttpResponse, LogLevel,
    Response, ServiceRequest, Settings, SettingsCodec as _, encode_init_palette, encode_update,
};
use achart_core::{Context, Node, Rng, Timestamp};

use super::{ASK_SERVICE, AskAnswer, AskRequest, SEARCH_SERVICE, SearchAnswer, SearchRequest};
use crate::ComputePlugin;
use crate::host::with_native_host;

/// The most consecutive updates one request may take while waiting on storage or HTTP results.
const MAX_UPDATE_ROUNDS: usize = 16;

/// Drives a plugin's palette provider natively, without compiling WASM (ADR 0075).
///
/// [`open`](Self::open) sends `InitPalette` with `settings`, checks that the provider declares no
/// ports, and records the `palette.search` and `palette.ask` services it registers with
/// [`serve_search`](super::serve_search) or [`serve_ask`](super::serve_ask).
/// [`search`](Self::search) and [`ask`](Self::ask) deliver encoded requests through `Update` and
/// decode the replies the same way the host does.
///
/// Host calls forbidden on a palette instance (`bus`, `service::call`, `command::handle`,
/// `measure_text`, `shell`) are refused with [`ErrorKind::Denied`]. Storage calls run against an
/// in-memory store local to the harness, HTTP calls return responses registered with
/// [`respond_http`](Self::respond_http) or [`ErrorKind::Denied`] otherwise, and sockets and event
/// streams aren't simulated by `PaletteHarness` and are refused with [`ErrorKind::Denied`].
pub struct PaletteHarness {
    plugin: Option<ComputePlugin>,
    host: Rc<RefCell<NativeHost>>,
    rng: Rng,
    now: Timestamp,
    updated: bool,
}

impl PaletteHarness {
    /// Builds the palette provider `make` with `settings` via `InitPalette`.
    ///
    /// # Errors
    ///
    /// If `settings` fail to encode, `make` returns an error, or the provider declares ports.
    pub fn open<P: Node + 'static>(
        make: fn(&Settings) -> Result<P, String>,
        settings: &Settings,
    ) -> Result<Self, String> {
        let encoded_settings = settings.encode().map_err(|error| error.to_string())?;
        let request = encode_init_palette(&encoded_settings).map_err(|error| error.to_string())?;
        let mut plugin = ComputePlugin::new(make).with_palette(make);
        let host = Rc::new(RefCell::new(NativeHost::default()));
        let raw = run_in(&host, || plugin.answer(&request));
        match decode_init_response(&raw) {
            Ok(()) => Ok(Self {
                plugin: Some(plugin),
                host,
                rng: Rng::new(0),
                now: Timestamp(1),
                updated: false,
            }),
            Err(error) => {
                // Drop inside the native host so any Serving registered before failure forgets
                // cleanly without leaving stale entries in the SDK's pending-call table.
                run_in(&host, || drop(plugin));
                Err(error)
            }
        }
    }

    /// Sets the RNG seed passed into the provider's updates, matching `PluginPalette::open`.
    #[must_use]
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.rng = Rng::new(seed);
        self
    }

    /// Sets the logical timestamp for the next update; each update ticks it forward by 1.
    pub fn set_now(&mut self, now: Timestamp) {
        self.now = now;
    }

    /// Registers the outcome for HTTP calls to `url`. An `Err` with [`ErrorKind::Denied`] is
    /// returned at once as a host refusal; any other outcome arrives on the next update.
    pub fn respond_http(
        &mut self,
        url: impl Into<String>,
        response: Result<HttpResponse, HostError>,
    ) {
        self.host.borrow_mut().http.insert(url.into(), response);
    }

    /// Writes `value` under `key` in the harness's private palette store.
    pub fn set_storage(&mut self, key: impl Into<String>, value: Vec<u8>) {
        self.host.borrow_mut().storage.insert(key.into(), value);
    }

    /// Reads `key` from the harness's private palette store.
    #[must_use]
    pub fn storage(&self, key: &str) -> Option<Vec<u8>> {
        self.host.borrow().storage.get(key).cloned()
    }

    /// The log lines the provider wrote so far, oldest first.
    #[must_use]
    pub fn logs(&self) -> Vec<(LogLevel, String)> {
        self.host.borrow().logs.clone()
    }

    /// Sends `request` to the provider's `palette.search` service, steps it until it replies, and
    /// decodes and limit-checks the [`SearchAnswer`].
    ///
    /// # Errors
    ///
    /// If `request` breaks the contract, the provider isn't serving `palette.search`, an update
    /// fails, the provider doesn't reply, or the reply breaks the contract or exceeds
    /// `request.limit`.
    pub fn search(&mut self, request: &SearchRequest) -> Result<SearchAnswer, String> {
        let encoded = request.encode().map_err(|error| error.to_string())?;
        let bytes = self.send_raw(SEARCH_SERVICE, encoded)?;
        let answer = SearchAnswer::decode(&bytes).map_err(|error| error.to_string())?;
        answer
            .check_limit(request)
            .map_err(|error| error.to_string())?;
        Ok(answer)
    }

    /// Sends `request` to the provider's `palette.ask` service, steps it until it replies, and
    /// decodes the [`AskAnswer`].
    ///
    /// # Errors
    ///
    /// If `request` breaks the contract, the provider isn't serving `palette.ask`, an update
    /// fails, the provider doesn't reply, or the reply breaks the contract.
    pub fn ask(&mut self, request: &AskRequest) -> Result<AskAnswer, String> {
        let encoded = request.encode().map_err(|error| error.to_string())?;
        let bytes = self.send_raw(ASK_SERVICE, encoded)?;
        AskAnswer::decode(&bytes).map_err(|error| error.to_string())
    }

    /// Sends raw `request` bytes to `service` (`palette.search` or `palette.ask`) and returns the
    /// raw reply bytes. Useful for testing malformed inputs or comparing wire bytes against WASM.
    ///
    /// # Errors
    ///
    /// If `service` isn't a palette contract, the provider isn't serving it, an update fails, or
    /// no reply arrives.
    pub fn send_raw(&mut self, service: &str, request: Vec<u8>) -> Result<Vec<u8>, String> {
        let request_id = self.queue_service_request(service, request)?;
        let outcome = self.drive_until_reply(request_id);
        self.host.borrow_mut().waiting_requests.remove(&request_id);
        outcome
    }

    fn queue_service_request(&self, service: &str, request: Vec<u8>) -> Result<u64, String> {
        let mut host = self.host.borrow_mut();
        let serve_id = match service {
            SEARCH_SERVICE => host.search_call,
            ASK_SERVICE => host.ask_call,
            other => return Err(format!("unsupported palette service `{other}`")),
        }
        .ok_or_else(|| format!("the palette provider isn't serving {service}"))?;
        let request_id = host.next_request;
        host.next_request += 1;
        let payload = ServiceRequest {
            id: request_id,
            request,
        }
        .encode()
        .map_err(|error| error.to_string())?;
        host.waiting_requests.insert(request_id);
        host.pending_results.push(CallResult {
            id: serve_id,
            outcome: Ok(payload),
        });
        Ok(request_id)
    }

    fn drive_until_reply(&mut self, request_id: u64) -> Result<Vec<u8>, String> {
        for _ in 0..MAX_UPDATE_ROUNDS {
            self.step_update()?;
            let mut host = self.host.borrow_mut();
            if let Some(reply) = host.responses.remove(&request_id) {
                return Ok(reply);
            }
            if host.pending_results.is_empty() {
                return Err("the palette provider didn't answer the request".into());
            }
        }
        Err(format!(
            "the palette provider didn't answer within {MAX_UPDATE_ROUNDS} updates"
        ))
    }

    fn step_update(&mut self) -> Result<(), String> {
        let results = core::mem::take(&mut self.host.borrow_mut().pending_results);
        let step_now = self.now;
        self.now = Timestamp(self.now.0.saturating_add(1));
        let mut rng = self.rng.clone();
        let mut context = Context::new(step_now, &mut rng, !self.updated);
        let request =
            encode_update(&mut context, &[], &results).map_err(|error| error.to_string())?;
        let Some(plugin) = self.plugin.as_mut() else {
            return Err("the palette harness has been dropped".into());
        };
        let raw = run_in(&self.host, || plugin.answer(&request));
        let (outputs, next_rng) = decode_update_response(&raw)?;
        if !outputs.is_empty() {
            return Err(
                "a palette provider has no outputs, but its update returned changes".into(),
            );
        }
        self.rng = next_rng;
        self.updated = true;
        Ok(())
    }
}

impl Drop for PaletteHarness {
    fn drop(&mut self) {
        let plugin = self.plugin.take();
        run_in(&self.host, || drop(plugin));
    }
}

impl fmt::Debug for PaletteHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = self.host.borrow();
        f.debug_struct("PaletteHarness")
            .field("serving_search", &host.search_call.is_some())
            .field("serving_ask", &host.ask_call.is_some())
            .field("now", &self.now)
            .field("updated", &self.updated)
            .finish_non_exhaustive()
    }
}

/// Runs `run` with `host` answering all SDK host calls on this thread.
fn run_in<R>(host: &Rc<RefCell<NativeHost>>, run: impl FnOnce() -> R) -> R {
    let shared = Rc::clone(host);
    with_native_host(move |request| shared.borrow_mut().answer(request), run)
}

pub(super) fn decode_init_response(raw: &[u8]) -> Result<(), String> {
    match Response::decode(raw).map_err(|error| error.to_string())? {
        Response::Ports { .. } => Ok(()),
        Response::Error(message) => Err(message),
        Response::Changes { .. }
        | Response::Outputs(_)
        | Response::Created(_)
        | Response::Dragged(_)
        | Response::Drawn(_)
        | Response::Bound(_)
        | Response::Fed
        | Response::SeriesDrawn(_) => Err("unexpected InitPalette response".into()),
    }
}

pub(super) fn decode_update_response(
    raw: &[u8],
) -> Result<(Vec<Vec<achart_core::Change>>, Rng), String> {
    match Response::decode(raw).map_err(|error| error.to_string())? {
        Response::Changes { outputs, rng, .. } => Ok((outputs, rng)),
        Response::Error(message) => Err(message),
        Response::Ports { .. }
        | Response::Outputs(_)
        | Response::Created(_)
        | Response::Dragged(_)
        | Response::Drawn(_)
        | Response::Bound(_)
        | Response::Fed
        | Response::SeriesDrawn(_) => Err("unexpected Update response".into()),
    }
}

/// In-memory host backend behind [`PaletteHarness`].
#[derive(Default)]
struct NativeHost {
    search_call: Option<u64>,
    ask_call: Option<u64>,
    next_request: u64,
    waiting_requests: BTreeSet<u64>,
    responses: BTreeMap<u64, Vec<u8>>,
    pending_results: Vec<CallResult>,
    storage: BTreeMap<String, Vec<u8>>,
    http: BTreeMap<String, Result<HttpResponse, HostError>>,
    logs: Vec<(LogLevel, String)>,
}

impl NativeHost {
    fn answer(&mut self, raw: &[u8]) -> Result<Vec<u8>, HostError> {
        let request = HostRequest::decode(raw)?;
        let response = self.dispatch(&request);
        response.encode().map_err(|_too_large| HostError {
            kind: ErrorKind::TooLarge,
            message: "the host response is longer than 4 GiB".into(),
        })
    }

    fn dispatch(&mut self, request: &HostRequest<'_>) -> HostResponse {
        match request {
            HostRequest::Log { level, message } => {
                self.logs.push((*level, (*message).into()));
                HostResponse::Done
            }
            HostRequest::StorageGet { key } => {
                let value = self.storage.get(*key).cloned();
                self.finish_value(&value)
            }
            HostRequest::StorageSet { key, value } => {
                self.storage.insert((*key).into(), value.to_vec());
                self.finish_value(&())
            }
            HostRequest::StorageDelete { key } => {
                self.storage.remove(*key);
                self.finish_value(&())
            }
            HostRequest::StorageKeys => {
                let keys: Vec<String> = self.storage.keys().cloned().collect();
                self.finish_value(&keys)
            }
            HostRequest::Forget { id } => {
                self.forget(*id);
                HostResponse::Done
            }
            HostRequest::Http { url, .. } => self.answer_http(url),
            HostRequest::Serve { service } => self.answer_serve(service),
            HostRequest::Respond { request, response } => self.answer_respond(*request, response),
            HostRequest::Publish { .. }
            | HostRequest::Subscribe { .. }
            | HostRequest::CallService { .. }
            | HostRequest::HandleCommands
            | HostRequest::MeasureText(_)
            | HostRequest::Shell(_)
            | HostRequest::CommandState { .. }
            | HostRequest::CommandAvailability { .. }
            | HostRequest::ConnectionState(_)
            | HostRequest::QuotedEntries
            | HostRequest::StorageClaim { .. }
            | HostRequest::ReportQuotes { .. }
            | HostRequest::RequestOrder(_)
            | HostRequest::CanOrder
            | HostRequest::WriteClipboard { .. } => HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                message: "this host call isn't allowed in a palette provider".into(),
            }),
            HostRequest::Connect { .. }
            | HostRequest::Send { .. }
            | HostRequest::EventStream { .. } => HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                message: "PaletteHarness doesn't simulate sockets or event streams".into(),
            }),
        }
    }

    fn finish_value<T: CallValue>(&mut self, value: &T) -> HostResponse {
        let id = next_call_id();
        let outcome = value.encode().map_err(|_too_large| HostError {
            kind: ErrorKind::TooLarge,
            message: "the host call's value is longer than 4 GiB".into(),
        });
        self.pending_results.push(CallResult { id, outcome });
        HostResponse::Pending { id }
    }

    fn forget(&mut self, id: u64) {
        if self.search_call == Some(id) {
            self.search_call = None;
        }
        if self.ask_call == Some(id) {
            self.ask_call = None;
        }
        self.pending_results.retain(|result| result.id != id);
    }

    fn answer_http(&mut self, url: &str) -> HostResponse {
        match self.http.get(url).cloned() {
            Some(Ok(response)) => self.finish_value(&response),
            Some(Err(error)) if error.kind == ErrorKind::Denied => HostResponse::Error(error),
            Some(Err(error)) => {
                let id = next_call_id();
                self.pending_results.push(CallResult {
                    id,
                    outcome: Err(error),
                });
                HostResponse::Pending { id }
            }
            None => HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                message: format!("no response is set for {url}"),
            }),
        }
    }

    fn answer_serve(&mut self, service: &str) -> HostResponse {
        let slot = match service {
            SEARCH_SERVICE => &mut self.search_call,
            ASK_SERVICE => &mut self.ask_call,
            other => {
                return HostResponse::Error(HostError {
                    kind: ErrorKind::Denied,
                    message: format!("a palette provider can't serve `{other}`"),
                });
            }
        };
        if slot.is_some() {
            return HostResponse::Error(HostError {
                kind: ErrorKind::Malformed,
                message: format!("already serving `{service}`"),
            });
        }
        let id = next_call_id();
        *slot = Some(id);
        HostResponse::Pending { id }
    }

    fn answer_respond(&mut self, request: u64, response: &[u8]) -> HostResponse {
        if !self.waiting_requests.remove(&request) {
            return HostResponse::Error(HostError {
                kind: ErrorKind::Malformed,
                message: format!("no request {request} is waiting for an answer"),
            });
        }
        self.responses.insert(request, response.to_vec());
        HostResponse::Done
    }
}

thread_local! {
    /// Shared call-id counter so multiple harnesses alive on one thread never collide in the
    /// SDK's thread-local pending-call table.
    static NEXT_CALL_ID: Cell<u64> = const { Cell::new(0) };
}

fn next_call_id() -> u64 {
    NEXT_CALL_ID.with(|next| {
        let id = next.get();
        next.set(id + 1);
        id
    })
}
