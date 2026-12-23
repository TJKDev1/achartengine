//! An event stream's thread: it sends the `GET` and passes the body's bytes on as they come.
//! `achart-host` parses them into events (ADR 0025).

use std::io::Read as _;
use std::sync::Arc;
use std::thread;

use achart_abi::HostError;
use ureq::http::header::CONTENT_TYPE;

use super::flow::Flow;
use super::http::{ACCEPT_EVENT_STREAM, HttpJob, READ_CHUNK, start_response, status_of};
use super::{EventReport, LiveStream, Outbox, Report, failed};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::interruptible_agent;

/// What an event stream's thread needs.
pub(super) struct Thread {
    pub(super) id: u64,
    pub(super) job: HttpJob,
    pub(super) agent: ureq::Agent,
    pub(super) outbox: Outbox,
    pub(super) flow: Arc<Flow>,
}

impl Thread {
    /// Starts the thread, which holds `live` until it ends.
    pub(super) fn spawn(self, live: LiveStream) -> Result<(), HostError> {
        thread::Builder::new()
            .name("achart-event-stream".into())
            .spawn(move || {
                let _live = live;
                self.run();
            })
            .map(drop)
            .map_err(|error| failed(format!("the stream's thread didn't start: {error}")))
    }

    fn run(self) {
        let end = match self.follow() {
            Ok(Some(end)) => end,
            Ok(None) => return,
            Err(error) => EventReport::Failed(error),
        };
        if !self.flow.is_closing() {
            self.report(end);
        }
    }

    /// Sends the request and passes on the response, and returns the report that ends the
    /// stream, or `None` once the host closed it.
    fn follow(&self) -> Result<Option<EventReport>, HostError> {
        let mut response = start_response(&self.agent, &self.job, &[ACCEPT_EVENT_STREAM])?;
        let status = status_of(&response)?;
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .unwrap_or_default();
        self.report(EventReport::Response {
            status,
            content_type,
        });
        let mut body = response.body_mut().as_reader();
        let mut chunk = vec![0; READ_CHUNK];
        loop {
            let read = body
                .read(&mut chunk)
                .map_err(|error| failed(format!("the event stream broke off: {error}")))?;
            let Some(bytes) = chunk.get(..read) else {
                return Err(failed("the body's reader overran its buffer".into()));
            };
            if bytes.is_empty() {
                return Ok(Some(EventReport::Ended));
            }
            if !self.flow.reserve(bytes.len()) {
                return Ok(None);
            }
            self.report(EventReport::Body(bytes.to_vec()));
        }
    }

    fn report(&self, event: EventReport) {
        self.outbox.send(Report::Events {
            stream: self.id,
            event,
        });
    }
}

/// An agent with `config` whose shutdown ends a read that already waits. Outside Windows ureq's
/// own agent does that.
#[cfg(not(windows))]
pub(super) fn interruptible_agent(config: &ureq::config::Config) -> ureq::Agent {
    config.new_agent()
}
