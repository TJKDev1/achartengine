//! HTTP requests on a pool of worker threads, and the client that event streams use.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use achart_abi::{ErrorKind, HostError, HttpMethod, HttpResponse};
use achart_host::{EVENT_STREAM_TYPE, HttpRequest, MAX_HTTP_RESPONSE_BYTES};
use ureq::Proxy;
use ureq::http::{self, Method};

use super::event_stream;
use super::tls::Tls;
use super::{Outbox, Report, Tuning, failed};

/// How many bytes a read of a body asks for at once: 16 KiB.
pub(super) const READ_CHUNK: usize = 16_384;

/// A request as the network sends it: the host's checked request, with the URL as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HttpJob {
    pub(crate) method: HttpMethod,
    /// The URL the host rebuilt from the parts it checked.
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    /// Whether it goes over TLS. One that doesn't reaches only localhost, and never goes
    /// through a proxy.
    pub(crate) secure: bool,
}

impl From<HttpRequest> for HttpJob {
    fn from(request: HttpRequest) -> Self {
        Self {
            secure: request.url.scheme().is_secure(),
            method: request.method,
            url: request.url.to_string(),
            headers: request.headers,
            body: request.body,
        }
    }
}

/// Worker threads that send requests one at a time each, taking them from one queue in order.
#[derive(Debug)]
pub(super) struct HttpPool {
    /// Dropping it ends each worker once the queue is empty.
    jobs: Sender<(u64, HttpJob)>,
    /// Shutting them down breaks off the requests in flight.
    agents: Agents,
}

/// The agents the workers share, one for each kind of URL.
#[derive(Clone, Debug)]
struct Agents {
    /// For `https`, through the proxy if there is one.
    secure: ureq::Agent,
    /// For plain `http`, which only reaches localhost, and never through a proxy: a proxy on
    /// another machine would send the request, secrets and all, to its own localhost.
    plain: ureq::Agent,
}

impl HttpPool {
    /// Starts [`Tuning::http_workers`] workers, which send `https` requests through `proxy`
    /// and report each response to `outbox`.
    pub(super) fn new(tls: &Tls, tuning: Tuning, proxy: Option<&Proxy>, outbox: &Outbox) -> Self {
        let agents = Agents {
            secure: request_agent(tls, tuning, proxy.cloned()),
            plain: request_agent(tls, tuning, None),
        };
        let (jobs, queue) = mpsc::channel();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..tuning.http_workers {
            let worker = Worker {
                agents: agents.clone(),
                queue: Arc::clone(&queue),
                outbox: outbox.clone(),
            };
            // A worker that doesn't start leaves the others; with none, requests wait in the
            // queue until the network is dropped, and each one's completion then fails it.
            let _not_started = thread::Builder::new()
                .name("achart-http".into())
                .spawn(move || worker.run());
        }
        Self { jobs, agents }
    }

    /// Queues `job` as call `call`.
    pub(super) fn submit(&self, call: u64, job: HttpJob) -> Result<(), HostError> {
        self.jobs
            .send((call, job))
            .map_err(|_shut_down| failed("the network has shut down".into()))
    }

    /// Breaks off the requests in flight and ends the workers.
    pub(super) fn shut_down(self) {
        self.agents.secure.shutdown();
        self.agents.plain.shutdown();
    }
}

struct Worker {
    agents: Agents,
    queue: Arc<Mutex<Receiver<(u64, HttpJob)>>>,
    outbox: Outbox,
}

impl Worker {
    fn run(self) {
        loop {
            // The lock is held only while waiting, so one worker waits and the rest wait for
            // the lock.
            let next = self
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv();
            let Ok((call, job)) = next else {
                return;
            };
            let agent = if job.secure {
                &self.agents.secure
            } else {
                &self.agents.plain
            };
            let outcome = fetch(agent, &job);
            self.outbox.send(Report::Response { call, outcome });
        }
    }
}

/// An agent for requests, through `proxy` if there is one. Connections to a server are kept
/// for the next request to it, which no plugin can tell from a new one: the agent keeps no
/// cookies or credentials.
fn request_agent(tls: &Tls, tuning: Tuning, proxy: Option<Proxy>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(tls.for_ureq())
        .proxy(proxy)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_resolve(Some(tuning.connect))
        .timeout_connect(Some(tuning.connect))
        .timeout_per_read(Some(tuning.idle))
        .timeout_per_write(Some(tuning.idle))
        .timeout_global(Some(tuning.request))
        .build()
        .new_agent()
}

/// An agent for one event stream, through `proxy` if there is one. Shutting it down closes the
/// stream. Reads may wait [`Tuning::event_stream_idle`] and the stream may last forever. A
/// plain stream to localhost must get no proxy, as [`Agents::plain`] says.
pub(super) fn event_stream_agent(tls: &Tls, tuning: Tuning, proxy: Option<Proxy>) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .tls_config(tls.for_ureq())
        .proxy(proxy)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_resolve(Some(tuning.connect))
        .timeout_connect(Some(tuning.connect))
        .timeout_recv_response(Some(tuning.idle))
        .timeout_per_read(Some(tuning.event_stream_idle))
        .timeout_per_write(Some(tuning.idle))
        .build();
    event_stream::interruptible_agent(&config)
}

/// Sends `job` and reads the whole response.
fn fetch(agent: &ureq::Agent, job: &HttpJob) -> Result<HttpResponse, HostError> {
    let mut response = start_response(agent, job, &[])?;
    let status = status_of(&response)?;
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let body = if job.method == HttpMethod::Head {
        Vec::new()
    } else {
        read_capped(response.body_mut().as_reader())?
    };
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

/// Sends `job` with `extra` headers after its own, and returns the response with its body
/// still to read.
pub(super) fn start_response(
    agent: &ureq::Agent,
    job: &HttpJob,
    extra: &[(&str, &str)],
) -> Result<http::Response<ureq::Body>, HostError> {
    let mut builder = http::Request::builder()
        .method(method(job.method))
        .uri(&job.url);
    for (name, value) in &job.headers {
        builder = builder.header(name, value);
    }
    for &(name, value) in extra {
        builder = builder.header(name, value);
    }
    // A request with no body sends none, rather than an empty one with `content-length: 0`.
    let sent = if job.body.is_empty() {
        builder.body(()).map(|request| agent.run(request))
    } else {
        builder
            .body(job.body.clone())
            .map(|request| agent.run(request))
    };
    sent.map_err(|error| failed(format!("the request couldn't be built: {error}")))?
        .map_err(|error| ureq_failure(&job.url, &error))
}

/// The `accept` header an event stream sends.
pub(super) const ACCEPT_EVENT_STREAM: (&str, &str) = ("accept", EVENT_STREAM_TYPE);

/// The response's status, which must be 100 to 599, since a plugin can't decode another.
pub(super) fn status_of<B>(response: &http::Response<B>) -> Result<u16, HostError> {
    let status = response.status().as_u16();
    if (100..=599).contains(&status) {
        Ok(status)
    } else {
        Err(failed(format!("the server sent status {status}")))
    }
}

/// Reads `body` to its end, failing with Too large past [`MAX_HTTP_RESPONSE_BYTES`] without
/// holding more than that and one chunk.
fn read_capped(mut body: impl std::io::Read) -> Result<Vec<u8>, HostError> {
    let mut bytes = Vec::new();
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let read = body
            .read(&mut chunk)
            .map_err(|error| failed(format!("the response broke off: {error}")))?;
        let Some(read) = chunk.get(..read) else {
            return Err(failed("the body's reader overran its buffer".into()));
        };
        if read.is_empty() {
            return Ok(bytes);
        }
        if bytes.len() + read.len() > MAX_HTTP_RESPONSE_BYTES {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "the response body is past the limit of {MAX_HTTP_RESPONSE_BYTES} bytes"
                ),
            });
        }
        bytes.extend_from_slice(read);
    }
}

fn method(method: HttpMethod) -> Method {
    match method {
        HttpMethod::Get => Method::GET,
        HttpMethod::Head => Method::HEAD,
        HttpMethod::Post => Method::POST,
        HttpMethod::Put => Method::PUT,
        HttpMethod::Patch => Method::PATCH,
        HttpMethod::Delete => Method::DELETE,
    }
}

/// Why no response came from `url`.
pub(super) fn ureq_failure(url: &str, error: &ureq::Error) -> HostError {
    let reason = if let ureq::Error::Timeout(_) = error {
        "it timed out".to_owned()
    } else {
        error.to_string()
    };
    failed(format!("no response came from {url}: {reason}"))
}
