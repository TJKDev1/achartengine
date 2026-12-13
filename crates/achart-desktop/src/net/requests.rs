//! Each plugin's share of the request pool, so one plugin's requests can't keep another's
//! waiting (ADR 0072).

use std::collections::{BTreeMap, VecDeque};

use achart_abi::{ErrorKind, HostError, HttpResponse};

use super::http::{HttpJob, HttpPool};
use super::{CallSink, Tuning};

/// The requests that wait or are in flight, by plugin. A plugin has at most
/// [`Tuning::plugin_in_flight`] requests in the pool's queue or on its workers, and up to
/// [`Tuning::plugin_queued`] more wait here for one of those to finish. The pool takes requests
/// in order, so another plugin's request waits behind at most that many of each plugin's.
pub(super) struct Requests<C> {
    in_flight: usize,
    queued: usize,
    /// Each request not finished yet, with the plugin that sent it.
    calls: BTreeMap<u64, Call<C>>,
    plugins: BTreeMap<String, PluginQueue>,
}

struct Call<C> {
    plugin: String,
    done: C,
}

#[derive(Default)]
struct PluginQueue {
    /// Its requests the pool holds.
    in_flight: usize,
    /// Its requests waiting for one of those to finish, oldest first.
    waiting: VecDeque<(u64, HttpJob)>,
}

impl<C: CallSink> Requests<C> {
    pub(super) fn new(tuning: Tuning) -> Self {
        Self {
            in_flight: tuning.plugin_in_flight,
            queued: tuning.plugin_queued,
            calls: BTreeMap::new(),
            plugins: BTreeMap::new(),
        }
    }

    /// Hands `request`, a call's id and job, from `plugin` to `pool`, or keeps it until the
    /// plugin's earlier requests make room. Past the plugin's queue it fails `done` with Too
    /// large.
    pub(super) fn start(
        &mut self,
        pool: &HttpPool,
        plugin: &str,
        request: (u64, HttpJob),
        done: C,
    ) {
        let (call, job) = request;
        let queue = self.plugins.entry(plugin.to_owned()).or_default();
        if queue.in_flight < self.in_flight {
            if let Err(error) = pool.submit(call, job) {
                done.deliver(Err(error));
                return;
            }
            queue.in_flight += 1;
        } else if queue.waiting.len() < self.queued {
            queue.waiting.push_back((call, job));
        } else {
            let waiting = queue.waiting.len();
            done.deliver(Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!("the plugin has {waiting} requests waiting to be sent already"),
            }));
            return;
        }
        let plugin = plugin.to_owned();
        self.calls.insert(call, Call { plugin, done });
    }

    /// Finishes call `call` with `outcome`, and hands its plugin's next waiting request to
    /// `pool`.
    pub(super) fn finish(
        &mut self,
        pool: &HttpPool,
        call: u64,
        outcome: Result<HttpResponse, HostError>,
    ) {
        let Some(Call { plugin, done }) = self.calls.remove(&call) else {
            return;
        };
        done.deliver(outcome);
        let Some(queue) = self.plugins.get_mut(&plugin) else {
            return;
        };
        queue.in_flight = queue.in_flight.saturating_sub(1);
        while queue.in_flight < self.in_flight
            && let Some((next, job)) = queue.waiting.pop_front()
        {
            match pool.submit(next, job) {
                Ok(()) => queue.in_flight += 1,
                Err(error) => {
                    if let Some(call) = self.calls.remove(&next) {
                        call.done.deliver(Err(error));
                    }
                }
            }
        }
        if queue.in_flight == 0 && queue.waiting.is_empty() {
            self.plugins.remove(&plugin);
        }
    }
}
