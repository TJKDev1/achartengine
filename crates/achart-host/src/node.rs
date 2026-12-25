//! Runs a compute, sink or panel plugin as a node of the graph.

use achart_abi::manifest::{Orders, Role};
use achart_abi::tags::{LIVE_ORDERS, LIVE_ORDERS_BY_HAND, ORDERS, ORDERS_BY_HAND};
use achart_abi::{Response, encode_init, encode_outputs_for, encode_update};
use achart_core::{Change, ColumnType, Context, Dataset, Input, Licence, Node, NodeError, Schema};
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::link::InstanceKind;
use crate::memory::copy_out_into;
use crate::order_gate::OrderGate;
use crate::recording::{
    InitSnapshot, PendingStep, RawStepOutcome, RecordedCallResult, check_pre_update_licence,
    redact_call_result,
};
use crate::unanswered::AnswerPorts;
use crate::{NodeLink, Plugin, PluginError, Region, StopReason, StopRecord, copy_in};

/// A graph node that a WASM plugin computes, using the compute messages from `achart-abi`.
///
/// Each request goes to the plugin's `call(ptr, len) -> u64` export. The host places the
/// request with the plugin's `alloc`, and `call` returns its response as a packed
/// [`Region`]. Whoever receives a buffer frees it: the plugin frees the request, and the host
/// frees the response.
///
/// Only changes cross the boundary. The plugin keeps its own copy of each input by applying
/// them, so an update with one new bar sends one row.
///
/// Every request starts with the same `fuel`, so a plugin stops at the same point on every run
/// (DESIGN §7). Each Update carries the node's random number generator, and the plugin sends it
/// back after drawing from it. A failed update leaves the generator as it was.
///
/// The node shares a [`NodeLink`] with the plugin's [`HostServices`](crate::HostServices).
/// While the plugin handles an Update, the node lends
/// the services the update's [`Context::read_licence`] and [`Context::now`] through it, so the
/// host calls the plugin makes then can check the licence (ADR 0016) and tag log lines with the
/// step's time (#263). Each Update carries the results of the plugin's pending
/// host calls that arrived through it since the last one (ADR 0021), and the node is journaled
/// if the link says so.
///
/// While the plugin handles Init, the node lends a licence that allows everything, since the
/// plugin hasn't read any rows yet, so a source can send a request when it's built (ADR 0022).
///
/// Init tells the plugin the orders it was granted, and the node keeps only the port tags its
/// grants allow (ADR 0031). An input that needs [`LIVE_ORDERS`] passes through a gate, which drops
/// orders until the app arms the node through its link, and makes the node journaled. An input for
/// orders placed by hand has a gate too, which needs no arming. One for a strategy's orders on
/// paper has a gate that the app can switch off through the link, which makes the node journaled
/// too (ADR 0105).
///
/// The node derives its output schemas by asking the plugin (ADR 0043). If the plugin fails
/// that request, the node fails its next update with why.
///
/// Each update that reaches the plugin records the fuel it spent and the time it took in the
/// link's [`Meter`](crate::Meter), whether it succeeds or not (ADR 0034).
///
/// A failed request can leave the plugin's state, and buffers in its memory, behind, and the
/// results a failed Update carried are gone. An error from the node means the plugin can't be
/// trusted, so drop it rather than update it again.
#[derive(Debug)]
pub struct PluginNode<P> {
    /// In a cell, because [`Node::outputs_for`] asks the plugin through `&self`.
    plugin: RefCell<P>,
    /// Fuel for each request.
    fuel: u64,
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    /// The inputs that may stay unconnected, by port number.
    optional_inputs: Vec<usize>,
    /// A gate for each input that takes orders the host may hold back.
    gates: Vec<Option<OrderGate>>,
    /// Where it answers a strategy's orders, if it is a broker that does.
    answers: Option<AnswerPorts>,
    /// Why an `OutputsFor` request failed, if one did. The plugin may be left half changed, so
    /// the node stops asking it for schemas and fails each update with this.
    broken: RefCell<Option<NodeError>>,
    link: NodeLink,
    /// Whether the node is a panel's, which is always journaled (ADR 0063).
    panel: bool,
}

impl<P: Plugin> PluginNode<P> {
    /// Starts `plugin` as a node of `role` with `settings`, encoded however the plugin chose
    /// (ADR 0008), and asks it for its ports. Every request, this one included, gets `fuel`.
    /// The node shares `link` with the plugin's [`HostServices`](crate::HostServices), from
    /// [`HostServices::link`](crate::HostServices::link).
    ///
    /// The three roles speak the compute messages. A [`Role::Sink`] has no outputs (ADR 0029). A
    /// [`Role::Panel`]'s node is always journaled, since the user reaches it between steps, and
    /// its plugin answers the panel messages through a [`PluginPanel`](crate::PluginPanel)
    /// that shares the instance (ADR 0063). A [`Role::Tool`] isn't a node: run it as a
    /// [`PluginTool`](crate::PluginTool) instead, a [`Role::Series`] as a
    /// [`PluginSeries`](crate::PluginSeries), and a [`Role::Shell`] as a
    /// [`PluginShell`](crate::PluginShell).
    ///
    /// The node drops an output tag the plugin's grants don't allow, so a strategy without the
    /// `orders` grant runs but can't feed a broker. Its link starts disarmed (ADR 0031).
    ///
    /// # Errors
    ///
    /// That `role` is [`Role::Tool`], [`Role::Series`] or [`Role::Shell`], that `link` is a
    /// catalog's or a palette instance's, the plugin's own error if it refuses the settings, why
    /// the request failed (a trap, a limit, or a response that breaks the ABI), that a sink
    /// declared outputs, that a port has a tag the host doesn't know, that an optional input's
    /// schema doesn't list its key column, or what is wrong with an input that takes orders. Each
    /// of those needs a time key. No input takes both a strategy's orders and those placed by hand,
    /// only one takes orders by hand, and no node takes one strategy's orders on paper and
    /// another's live.
    pub fn new(
        mut plugin: P,
        role: Role,
        settings: &[u8],
        fuel: u64,
        link: NodeLink,
    ) -> Result<Self, NodeError> {
        check_node_role(role)?;
        check_node_link(link.kind())?;
        let request =
            encode_init(settings, link.granted_orders()).map_err(|error| node_error(&error))?;
        let read_licence = link.read_licence();
        // The default licence allows everything, and the plugin has read nothing yet.
        read_licence.set(Some(Licence::default()));
        let init_guard = link.recorder().enter_init();
        let (response, _spent) = exchange(&mut plugin, link.stop_record(), fuel, &request);
        let (init_host_calls, init_overflowed) = init_guard.finish();
        read_licence.set(None);
        let DeclaredPorts {
            mut inputs,
            outputs,
            optional_inputs,
        } = decode_init_ports(response?, role)?;
        check_optional_inputs(&inputs, &optional_inputs)?;
        let gates = gates_for(&mut inputs, link.networked())?;
        let outputs = granted_outputs(outputs, link.granted_orders())?;
        // Only once the ports are valid, so a failed node leaves the link as it was.
        // A new node starts disarmed, and has read nothing. Its strategy is off or on again if the
        // user switched that of the node this one takes over from. Every gate that gives the user
        // a say gives the same one.
        let left = link.strategy_switch();
        link.set_strategy_control(gates.iter().flatten().find_map(|gate| gate.control(left)));
        link.set_last_read(Some(Licence::default()));
        link.recorder().finish_init(InitSnapshot {
            role,
            settings: settings.to_vec(),
            orders: link.granted_orders(),
            fuel,
            inputs: inputs.clone(),
            outputs: outputs.clone(),
            host_calls: init_host_calls,
            overflowed: init_overflowed,
        });
        let answers = AnswerPorts::of(&outputs);
        Ok(Self {
            plugin: RefCell::new(plugin),
            fuel,
            inputs,
            outputs,
            optional_inputs,
            gates,
            answers,
            link,
            broken: RefCell::new(None),
            panel: role == Role::Panel,
        })
    }

    /// The [`NodeLink`] shared with this node's [`HostServices`](crate::HostServices).
    #[must_use]
    pub fn link(&self) -> &NodeLink {
        &self.link
    }

    /// The plugin's output schemas for `inputs`, or `None` when the plugin can't answer: it
    /// refuses the request, as a plugin built before `OutputsFor` does, answers with the wrong
    /// number of schemas, or the call fails. The node then keeps its declared schemas. A failed
    /// call, such as a trap or running out of fuel, also marks the node broken.
    ///
    /// Each schema gets its port's declared tags, which [`PluginNode::new`] limited to the
    /// plugin's grants, so a plugin that passes its input through can't pick up a tag such as
    /// [`ORDERS`] from it (ADR 0031).
    ///
    /// The request runs on the node's fuel and lends the plugin no licence, as nothing has
    /// been read for it. Its fuel isn't metered, since the meter records updates (ADR 0034).
    fn derived_outputs(&self, inputs: &[Schema]) -> Option<Vec<Schema>> {
        if self.broken.try_borrow().ok()?.is_some() {
            return None;
        }
        let request = encode_outputs_for(inputs).ok()?;
        // The graph never asks while the plugin runs, so the cell is never borrowed here.
        let mut plugin = self.plugin.try_borrow_mut().ok()?;
        let recording = self.link.recorder().is_active();
        let (response, host_calls) = if recording {
            let guard = self.link.recorder().enter_recorded_call();
            let (response, _spent) =
                exchange(&mut *plugin, self.link.stop_record(), self.fuel, &request);
            let (calls, _overflowed) = guard.finish();
            (response, calls)
        } else {
            let (response, _spent) =
                exchange(&mut *plugin, self.link.stop_record(), self.fuel, &request);
            (response, Vec::new())
        };
        let derived = self.interpret_outputs_for(response);
        if recording {
            self.link
                .recorder()
                .record_outputs_for(inputs, host_calls, derived.clone());
        }
        derived
    }

    fn interpret_outputs_for(&self, response: Result<Response, NodeError>) -> Option<Vec<Schema>> {
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                // A broken node fails each update from now on, and its toggles' states no
                // longer hold (ADR 0078).
                self.link.inbox().mark_failed();
                *self.broken.try_borrow_mut().ok()? = Some(NodeError {
                    message: format!(
                        "the plugin failed while deriving its output schemas: {}",
                        error.message
                    ),
                });
                return None;
            }
        };
        // A wrong answer counts as a refusal, which leaves the plugin as it was.
        let derived = match response {
            Response::Outputs(derived) => derived,
            Response::Ports { .. }
            | Response::Changes { .. }
            | Response::Error(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_) => {
                return None;
            }
        };
        if derived.len() != self.outputs.len() {
            return None;
        }
        // The graph gives a derived schema its declared tags too. This keeps them for a caller
        // that asks the node directly.
        Some(
            derived
                .into_iter()
                .zip(&self.outputs)
                .map(|(schema, declared)| Schema {
                    tags: declared.tags.clone(),
                    ..schema
                })
                .collect(),
        )
    }
}

impl<P: Plugin + fmt::Debug> Node for PluginNode<P> {
    fn inputs(&self) -> Vec<Schema> {
        self.inputs.clone()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.outputs.clone()
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.optional_inputs.contains(&port)
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        self.derived_outputs(inputs)
            .unwrap_or_else(|| self.outputs.clone())
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            let gates = self.gates.iter().flatten();
            let inputs = gates.filter(|gate| gate.is_for_paper()).count();
            self.link.unanswered_orders().note_start(inputs);
        }
        let updated = self.run_update(context, inputs);
        if let (Some(ports), Ok(outputs)) = (self.answers, &updated) {
            self.link.unanswered_orders().note_answers(ports, outputs);
        }
        if updated.is_ok() {
            self.link.mark_updated_well();
        } else {
            // The plugin can't be trusted after a failed update, so the states it reported of
            // its toggles no longer hold (ADR 0078).
            self.link.inbox().mark_failed();
        }
        updated
    }

    fn journaled(&self) -> bool {
        // What a broker does that trades for real depends on the exchange and on when the user
        // armed it, what a broker with a switch does on when the user switched its strategy, and
        // what a panel returns on what the user did in it. A replay can know none of that. The gate
        // for orders by hand passes the same rows each time, so it needs no journal.
        let trades_for_real =
            |input| has_tag(input, LIVE_ORDERS) || has_tag(input, LIVE_ORDERS_BY_HAND);
        self.panel
            || self.link.journaled()
            || self.link.strategy_switch().is_some()
            || self.inputs.iter().any(trades_for_real)
    }
}

impl<P: Plugin> PluginNode<P> {
    /// Runs an update, recorded if a recording is active.
    fn run_update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if self.link.recorder().is_active() {
            return self.update_recorded(context, inputs);
        }
        if let Some(error) = self.broken.get_mut() {
            return Err(error.clone());
        }
        let meter = self.link.meter();
        let started_at_tick = meter.read_clock();
        let passed = self.pass_orders(inputs)?;
        let changes: Vec<&[Change]> = inputs
            .iter()
            .zip(&passed)
            .map(|(input, passed)| passed.as_deref().unwrap_or(input.changes))
            .collect();
        let results = self.link.take_results();
        let request =
            encode_update(context, &changes, &results).map_err(|error| node_error(&error))?;
        let read_licence = self.link.read_licence();
        read_licence.set(context.read_licence());
        let (response, spent) = {
            let _step = self.link.enter_step(context.now());
            exchange(
                self.plugin.get_mut(),
                self.link.stop_record(),
                self.fuel,
                &request,
            )
        };
        read_licence.set(None);
        self.link.tighten_last_read(context.read_licence());
        self.link.mark_updated();
        // Before `response?`, so a failed update is recorded too.
        meter.record(context.now(), started_at_tick, spent);
        decode_update_response(context, response)
    }
}

impl<P: Plugin> PluginNode<P> {
    /// Runs an update while recording is active, checking export licences and redacting
    /// `storage.get` results before committing the step.
    fn update_recorded(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if let Some(error) = self.broken.get_mut().clone() {
            let raw_changes: Vec<&[Change]> = inputs.iter().map(|input| input.changes).collect();
            self.record_broken_step(context, inputs, &raw_changes, &error);
            return Err(error);
        }
        let meter = self.link.meter();
        let started_at_tick = meter.read_clock();
        let passed = self.pass_orders(inputs)?;
        let changes: Vec<&[Change]> = inputs
            .iter()
            .zip(&passed)
            .map(|(input, passed)| passed.as_deref().unwrap_or(input.changes))
            .collect();
        let allowed = match check_pre_update_licence(
            context.read_licence(),
            self.link.received_licence(),
            inputs,
            &changes,
        ) {
            Ok(()) => true,
            Err(error) => {
                self.link.recorder().fail(error);
                false
            }
        };
        let rng_before = context.rng().clone();
        let (results, recorded_results) = if allowed {
            take_and_redact_results(&self.link)
        } else {
            (self.link.take_results(), Vec::new())
        };
        let request =
            encode_update(context, &changes, &results).map_err(|error| node_error(&error))?;
        let (response, spent, host_calls) = self.exchange_update(context, &request, allowed);
        meter.record(context.now(), started_at_tick, spent);
        let result = decode_update_response(context, response);
        if allowed {
            let outcome = match &result {
                Ok(outputs) => RawStepOutcome::Changes {
                    outputs: outputs.clone(),
                    update_again: context.wants_update_again(),
                },
                Err(error) => RawStepOutcome::Error(error.message.clone()),
            };
            self.link.recorder().record_step(PendingStep {
                now: context.now(),
                starting_over: context.starting_over(),
                load_older: context.load_older(),
                rng_before,
                inputs,
                changes: &changes,
                gated: &self.gated(),
                results: recorded_results,
                host_calls,
                received_licence: self.link.received_licence(),
                outcome,
            });
        }
        result
    }

    fn exchange_update(
        &mut self,
        context: &Context<'_>,
        request: &[u8],
        capture_calls: bool,
    ) -> (
        Result<Response, NodeError>,
        Option<u64>,
        Vec<crate::RecordedHostCall>,
    ) {
        let read_licence = self.link.read_licence();
        read_licence.set(context.read_licence());
        let (response, spent, host_calls) = {
            let _step = self.link.enter_step(context.now());
            if capture_calls {
                let guard = self.link.recorder().enter_recorded_call();
                let (response, spent) = exchange(
                    self.plugin.get_mut(),
                    self.link.stop_record(),
                    self.fuel,
                    request,
                );
                let (calls, _overflowed) = guard.finish();
                (response, spent, calls)
            } else {
                let (response, spent) = exchange(
                    self.plugin.get_mut(),
                    self.link.stop_record(),
                    self.fuel,
                    request,
                );
                (response, spent, Vec::new())
            }
        };
        read_licence.set(None);
        self.link.tighten_last_read(context.read_licence());
        self.link.mark_updated();
        (response, spent, host_calls)
    }

    fn record_broken_step(
        &self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
        changes: &[&[Change]],
        error: &NodeError,
    ) {
        if let Err(record_err) = check_pre_update_licence(
            context.read_licence(),
            self.link.received_licence(),
            inputs,
            changes,
        ) {
            self.link.recorder().fail(record_err);
            return;
        }
        self.link.recorder().record_step(PendingStep {
            now: context.now(),
            starting_over: context.starting_over(),
            load_older: context.load_older(),
            rng_before: context.rng().clone(),
            inputs,
            changes,
            gated: &self.gated(),
            results: Vec::new(),
            host_calls: Vec::new(),
            received_licence: self.link.received_licence(),
            outcome: RawStepOutcome::Error(error.message.clone()),
        });
    }
}

fn take_and_redact_results(
    link: &NodeLink,
) -> (Vec<achart_abi::CallResult>, Vec<RecordedCallResult>) {
    let pairs = link.take_results_with_storage_keys();
    let mut raw = Vec::with_capacity(pairs.len());
    let mut recorded = Vec::with_capacity(pairs.len());
    for (result, storage_key) in pairs {
        raw.push(result.clone());
        recorded.push(redact_call_result(result, storage_key));
    }
    (raw, recorded)
}

/// Checks that each optional input can read as an empty dataset while it is unconnected.
fn check_optional_inputs(inputs: &[Schema], optional: &[usize]) -> Result<(), NodeError> {
    for &port in optional {
        if inputs.get(port).and_then(Dataset::empty).is_none() {
            return Err(NodeError {
                message: format!(
                    "input {port} is optional, so its schema has to list its key column and give \
                     each column its own name"
                ),
            });
        }
    }
    Ok(())
}

/// The ports a plugin declares in its answer to Init.
struct DeclaredPorts {
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    /// The inputs that may stay unconnected, by port number.
    optional_inputs: Vec<usize>,
}

fn decode_init_ports(response: Response, role: Role) -> Result<DeclaredPorts, NodeError> {
    match response {
        Response::Ports { outputs, .. } if role == Role::Sink && !outputs.is_empty() => {
            Err(NodeError {
                message: format!(
                    "a sink has no outputs, but the plugin declared {}",
                    outputs.len()
                ),
            })
        }
        Response::Ports {
            inputs,
            outputs,
            optional_inputs,
        } => Ok(DeclaredPorts {
            inputs,
            outputs,
            optional_inputs,
        }),
        Response::Error(message) => Err(NodeError { message }),
        Response::Changes { .. } => Err(NodeError {
            message: "the plugin answered Init with changes instead of its ports".into(),
        }),
        Response::Outputs(_) => Err(NodeError {
            message: "the plugin answered Init with output schemas instead of its ports".into(),
        }),
        Response::Created(_) | Response::Dragged(_) | Response::Drawn(_) => Err(NodeError {
            message: "the plugin answered Init with a tool's answer instead of its ports".into(),
        }),
        Response::Bound(_) | Response::Fed | Response::SeriesDrawn(_) => Err(NodeError {
            message: "the plugin answered Init with a series' answer instead of its ports".into(),
        }),
    }
}

fn decode_update_response(
    context: &mut Context<'_>,
    response: Result<Response, NodeError>,
) -> Result<Vec<Vec<Change>>, NodeError> {
    match response? {
        Response::Changes {
            outputs,
            rng,
            update_again,
        } => {
            *context.rng() = rng;
            if update_again {
                context.update_again();
            }
            Ok(outputs)
        }
        Response::Error(message) => Err(NodeError { message }),
        Response::Ports { .. } => Err(NodeError {
            message: "the plugin answered Update with its ports instead of changes".into(),
        }),
        Response::Outputs(_) => Err(NodeError {
            message: "the plugin answered Update with output schemas instead of changes".into(),
        }),
        Response::Created(_) | Response::Dragged(_) | Response::Drawn(_) => Err(NodeError {
            message: "the plugin answered Update with a tool's answer instead of changes".into(),
        }),
        Response::Bound(_) | Response::Fed | Response::SeriesDrawn(_) => Err(NodeError {
            message: "the plugin answered Update with a series' answer instead of changes".into(),
        }),
    }
}

impl<P> PluginNode<P> {
    /// The changes each gate lets through, or `None` for an input that gets all of its own.
    fn pass_orders(&mut self, inputs: &[Input<'_>]) -> Result<Vec<Option<Vec<Change>>>, NodeError> {
        let (link, has_answers) = (&self.link, self.answers.is_some());
        self.gates
            .iter_mut()
            .zip(inputs)
            .map(|(gate, input)| {
                let Some(gate) = gate else {
                    return Ok(None);
                };
                let passed = gate.pass(input.changes, link)?;
                if has_answers && gate.is_for_paper() {
                    let sent = passed.as_deref().unwrap_or(input.changes);
                    link.unanswered_orders().note_sent(sent);
                }
                Ok(passed)
            })
            .collect()
    }

    /// For each input, whether the plugin's copy of it may differ from the input's dataset.
    fn gated(&self) -> Vec<bool> {
        let holds_back = |gate: &OrderGate| gate.holds_back(&self.link);
        self.gates
            .iter()
            .map(|gate| gate.as_ref().is_some_and(holds_back))
            .collect()
    }
}

/// Checks the tags of `inputs`, and returns a gate for each that takes orders. It depends on
/// nothing that changes while the graph is open, so that a node built again has the same signature.
///
/// On a `networked` plugin, an input that needs [`ORDERS`] needs [`LIVE_ORDERS`] too, whatever it
/// declares: a broker that can reach the network may trade for real, so it takes only live orders
/// and passes them only while armed (ADR 0031). For the same reason its input for orders placed by
/// hand needs [`LIVE_ORDERS_BY_HAND`]. An input has only one of the two tags for orders by hand, so
/// the host's node for a paper broker never fits a live one, nor the other way round.
///
/// # Errors
///
/// If an input has a tag the host doesn't know, or takes orders through a gate without a time key,
/// which the gate needs to tell new orders from those it has seen. If an input takes a strategy's
/// orders and those placed by hand, which the gate couldn't tell apart, or two inputs take orders
/// placed by hand. If one input takes a strategy's orders on paper and another a strategy's live
/// orders, since the user switches the one and arms the other.
fn gates_for(inputs: &mut [Schema], networked: bool) -> Result<Vec<Option<OrderGate>>, NodeError> {
    let taken = inputs
        .iter()
        .enumerate()
        .map(|(port, input)| taken_orders(input, port, networked))
        .collect::<Result<Vec<_>, _>>()?;
    let mut by_hand = (taken.iter().enumerate())
        .filter(|(_, taken)| matches!(taken, TakenOrders::ByHand { .. }))
        .map(|(port, _)| port);
    if let (Some(first), Some(second)) = (by_hand.next(), by_hand.next()) {
        return Err(NodeError {
            message: format!("inputs {first} and {second} both take orders placed by hand"),
        });
    }
    let port_of = |wanted: TakenOrders| taken.iter().position(|&taken| taken == wanted);
    if let (Some(paper), Some(live)) = (port_of(TakenOrders::Paper), port_of(TakenOrders::Live)) {
        return Err(NodeError {
            message: format!(
                "input {paper} takes a strategy's orders on paper and input {live} live ones, and a \
                 broker trades either on paper or for real"
            ),
        });
    }
    inputs
        .iter_mut()
        .zip(taken)
        .enumerate()
        .map(|(port, (input, taken))| {
            let gate = gate_for(input, taken);
            match &gate {
                Some(gate) if input.key != Some(ColumnType::Timestamp) => Err(NodeError {
                    message: format!(
                        "input {port} takes {}, so it needs a time key, but it doesn't",
                        gate.takes()
                    ),
                }),
                Some(_) | None => Ok(gate),
            }
        })
        .collect()
}

/// The gate of `input`, which takes `taken`. Gives the input the tags that such an input needs.
fn gate_for(input: &mut Schema, taken: TakenOrders) -> Option<OrderGate> {
    match taken {
        TakenOrders::None => None,
        TakenOrders::Paper => Some(OrderGate::paper()),
        TakenOrders::Live => {
            if !has_tag(input, LIVE_ORDERS) {
                input.tags.push(LIVE_ORDERS.into());
            }
            Some(OrderGate::live())
        }
        TakenOrders::ByHand { live } => {
            let tag = if live {
                LIVE_ORDERS_BY_HAND
            } else {
                ORDERS_BY_HAND
            };
            input.tags = vec![tag.into()];
            Some(OrderGate::by_hand())
        }
    }
}

/// The orders an input takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TakenOrders {
    None,
    /// A strategy's, on paper.
    Paper,
    /// A strategy's, which may trade for real.
    Live,
    /// Those the user places by hand.
    ByHand {
        live: bool,
    },
}

/// The orders that `input`, at `port`, takes by its tags on a plugin that is `networked` or not.
fn taken_orders(input: &Schema, port: usize, networked: bool) -> Result<TakenOrders, NodeError> {
    let known = [ORDERS, LIVE_ORDERS, ORDERS_BY_HAND, LIVE_ORDERS_BY_HAND];
    if let Some(unknown) = input.tags.iter().find(|tag| !known.contains(&tag.as_str())) {
        return Err(unknown_tag("input", port, unknown));
    }
    let live_strategy = has_tag(input, LIVE_ORDERS);
    let from_strategy = has_tag(input, ORDERS) || live_strategy;
    let live_hand = has_tag(input, LIVE_ORDERS_BY_HAND);
    if !has_tag(input, ORDERS_BY_HAND) && !live_hand {
        return Ok(match (from_strategy, live_strategy || networked) {
            (false, _) => TakenOrders::None,
            (true, false) => TakenOrders::Paper,
            (true, true) => TakenOrders::Live,
        });
    }
    if from_strategy {
        return Err(NodeError {
            message: format!(
                "input {port} takes a strategy's orders and those placed by hand, which need an \
                 input each"
            ),
        });
    }
    Ok(TakenOrders::ByHand {
        live: live_hand || networked,
    })
}

fn has_tag(schema: &Schema, tag: &str) -> bool {
    schema.tags.iter().any(|own| own == tag)
}

/// `outputs` with only the tags that `orders`, the plugin's grant, allows. No grant allows the tags
/// of orders placed by hand, which only the host's own node writes (ADR 0105).
///
/// # Errors
///
/// If an output has a tag the host doesn't know.
fn granted_outputs(
    mut outputs: Vec<Schema>,
    orders: Option<Orders>,
) -> Result<Vec<Schema>, NodeError> {
    for (port, output) in outputs.iter_mut().enumerate() {
        let mut kept = Vec::new();
        for tag in output.tags.drain(..) {
            let granted = match tag.as_str() {
                ORDERS => orders.is_some(),
                LIVE_ORDERS => orders == Some(Orders::Live),
                ORDERS_BY_HAND | LIVE_ORDERS_BY_HAND => false,
                unknown => return Err(unknown_tag("output", port, unknown)),
            };
            if granted {
                kept.push(tag);
            }
        }
        output.tags = kept;
    }
    Ok(outputs)
}

fn unknown_tag(side: &str, port: usize, tag: &str) -> NodeError {
    NodeError {
        message: format!("{side} {port} has the tag `{tag}`, which the host doesn't know"),
    }
}

/// The fuel `plugin` spent since it was given `fuel`, or `None` if its backend can't say.
fn spent_fuel(plugin: &dyn Plugin, fuel: u64) -> Option<u64> {
    let left = plugin.fuel().ok()?;
    Some(fuel.saturating_sub(left))
}

/// Sets the fuel, runs `request` through the plugin's `call` export, and decodes the response.
///
/// Also returns the fuel the request spent. That is `None` if the fuel couldn't be set, since
/// the plugin's gauge then still shows what the previous request left. Notes in `stop_record` a
/// call that failed or an answer that doesn't decode, and clears it after any other answer.
pub(crate) fn exchange(
    plugin: &mut dyn Plugin,
    stop_record: &StopRecord,
    fuel: u64,
    request: &[u8],
) -> (Result<Response, NodeError>, Option<u64>) {
    if let Err(error) = plugin.set_fuel(fuel) {
        stop_record.note_error(&error);
        return (Err(node_error(&error)), None);
    }
    let answer = call_export(plugin, request);
    let spent = spent_fuel(plugin, fuel);
    let response = match answer {
        Ok(response) => response,
        Err(error) => {
            stop_record.note_error(&error);
            return (Err(node_error(&error)), spent);
        }
    };
    let response = match Response::decode(&response) {
        Ok(response) => response,
        Err(error) => {
            stop_record.note(StopReason::Crashed);
            let error = node_error(&format!("couldn't decode the plugin's response: {error}"));
            return (Err(error), spent);
        }
    };
    stop_record.clear();
    (Ok(response), spent)
}

/// Copies `request` into the plugin, calls `call` with it, and copies the response out.
pub(crate) fn call_export(plugin: &mut dyn Plugin, request: &[u8]) -> Result<Vec<u8>, PluginError> {
    let mut response = Vec::new();
    call_export_into(plugin, request, &mut response)?;
    Ok(response)
}

/// As [`call_export`], writing the response bytes into `response` so callers can reuse its buffer.
pub(crate) fn call_export_into(
    plugin: &mut dyn Plugin,
    request: &[u8],
    response: &mut Vec<u8>,
) -> Result<(), PluginError> {
    let request = copy_in(plugin, request)?;
    let results = plugin.call("call", &[request.ptr.into(), request.len.into()])?;
    let [packed] = results[..] else {
        return Err(PluginError::Abi(format!(
            "`call` returned {} values instead of one",
            results.len()
        )));
    };
    copy_out_into(plugin, Region::unpack(packed), response)
}

/// Refuses a role that isn't a node's. A match, so a new role must be placed on one side or the
/// other.
fn check_node_role(role: Role) -> Result<(), NodeError> {
    match role {
        Role::Compute | Role::Sink | Role::Panel => Ok(()),
        Role::Tool => Err(not_a_node("tool")),
        Role::Series => Err(not_a_node("series")),
        Role::Shell => Err(not_a_node("shell")),
    }
}

/// Refuses a link whose services aren't for a node, but for an instance outside the graph.
fn check_node_link(kind: InstanceKind) -> Result<(), NodeError> {
    if kind == InstanceKind::Node {
        return Ok(());
    }
    let kind = kind.name();
    Err(NodeError {
        message: format!("a {kind}'s services can't run a node; run it as a {kind}"),
    })
}

/// The error for a plugin of a role that isn't a node, such as `tool`.
fn not_a_node(role: &str) -> NodeError {
    NodeError {
        message: format!("a {role} plugin isn't a node; run it as a {role}"),
    }
}

pub(crate) fn node_error(error: &impl ToString) -> NodeError {
    NodeError {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod feedback_tests;
