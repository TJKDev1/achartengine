//! The network behind `HostServices`, as a plugin's node reaches it: the calls a stand-in plugin
//! makes go through the host's checks to the network, and the results come back through
//! `achart-host`'s `Completion`, `SocketEvents` and `ServerEvents` to the node's next update.

use achart_abi::SettingsCodec as _;
use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{
    CallResult, CallValue, ErrorKind, HostRequest, HttpMethod, HttpResponse, Request, Response,
    Settings, SocketEvent,
};
use achart_core::{Graph, NodeDescription, NodeId, Timestamp};
use achart_host::{
    Grants, HostCall as _, HostServices, Logs, NetBackend, NodeLink, Plugin, PluginError,
    PluginNode, Region, copy_in, copy_out,
};
use tungstenite::Message;
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;

use super::{
    EVENT_STREAM_HEAD, TUNING, closed_port, event_server, http_server, read_close_code, reply,
    ws_server,
};
use crate::net::{Network, Wake};

/// The plugin's id.
const PLUGIN: &str = "test.through-host";

/// A stand-in for a plugin: memory, a bump allocator, and an export that makes `calls` while
/// it's built and keeps the results each update brings.
struct StandIn {
    memory: Vec<u8>,
    services: Option<HostServices>,
    /// The host calls to make during Init, each encoded.
    calls: Vec<Vec<u8>>,
    results: Rc<RefCell<Vec<CallResult>>>,
}

impl std::fmt::Debug for StandIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StandIn")
    }
}

impl Plugin for StandIn {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        match name {
            "alloc" => {
                let ptr = self.memory.len().max(8);
                self.memory
                    .resize(ptr + usize::try_from(args[0]).unwrap(), 0);
                Ok(vec![u64::try_from(ptr).unwrap()])
            }
            "free" => Ok(Vec::new()),
            "call" => {
                let region = Region {
                    ptr: u32::try_from(args[0]).unwrap(),
                    len: u32::try_from(args[1]).unwrap(),
                };
                let request = copy_out(self, region)?;
                let response = self.answer(&Request::decode(&request).unwrap())?;
                Ok(vec![copy_in(self, &response.encode().unwrap())?.pack()])
            }
            other => panic!("no export {other}"),
        }
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        let start = ptr as usize;
        let bytes =
            self.memory
                .get(start..start + buffer.len())
                .ok_or(PluginError::OutOfBounds {
                    ptr,
                    len: buffer.len(),
                })?;
        buffer.copy_from_slice(bytes);
        Ok(())
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        let start = ptr as usize;
        let len = bytes.len();
        self.memory
            .get_mut(start..start + len)
            .ok_or(PluginError::OutOfBounds { ptr, len })?
            .copy_from_slice(bytes);
        Ok(())
    }

    fn set_fuel(&mut self, _fuel: u64) -> Result<(), PluginError> {
        Ok(())
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        Ok(0)
    }
}

impl StandIn {
    fn answer(&mut self, request: &Request) -> Result<Response, PluginError> {
        match request {
            Request::Init { .. } => {
                for call in std::mem::take(&mut self.calls) {
                    let region = copy_in(self, &call)?;
                    let mut services = self.services.take().unwrap();
                    services.host_call(self, region.ptr, region.len)?;
                    self.services = Some(services);
                }
                Ok(Response::Ports {
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    optional_inputs: Vec::new(),
                })
            }
            Request::Update { results, rng, .. } => {
                self.results.borrow_mut().extend(results.iter().cloned());
                Ok(Response::Changes {
                    outputs: Vec::new(),
                    rng: rng.clone(),
                    update_again: false,
                })
            }
            Request::OutputsFor { .. } => Ok(Response::Outputs(Vec::new())),
            other @ (Request::Create { .. }
            | Request::Drag { .. }
            | Request::Draw { .. }
            | Request::InitCatalog { .. }
            | Request::InitPalette { .. }
            | Request::InitQuotes { .. }
            | Request::Bind { .. }
            | Request::Feed { .. }
            | Request::DrawSeries { .. }) => panic!("the node sent {other:?}"),
        }
    }
}

/// A graph with one node of a stand-in plugin granted `127.0.0.1:port`, which made `calls`
/// while it was built, and the network behind it.
struct Harness {
    graph: Graph,
    node: NodeId,
    link: NodeLink,
    network: Rc<RefCell<Network>>,
    rings: std::sync::mpsc::Receiver<()>,
    results: Rc<RefCell<Vec<CallResult>>>,
    now: i64,
}

impl Harness {
    fn new(port: u16, calls: &[HostRequest<'_>]) -> Self {
        let (rang, rings) = std::sync::mpsc::channel();
        let wake = Wake::default();
        wake.set(move || {
            let _gone = rang.send(());
        });
        let network = Rc::new(RefCell::new(Network::new(TUNING, None, wake)));
        let net = vec![format!("127.0.0.1:{port}")];
        let manifest = Manifest {
            id: PLUGIN.into(),
            version: "1.0.0".into(),
            roles: vec![Role::Sink],
            permissions: vec![Permission::Net(net.clone())],
            ..Manifest::BLANK
        };
        let backend: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<Network>>::clone(&network);
        let services =
            HostServices::new(Logs::new(), Grants::new(&manifest, &[Permission::Net(net)]))
                .with_net(PLUGIN, backend);
        let link = services.link();
        let results = Rc::new(RefCell::new(Vec::new()));
        let stand_in = StandIn {
            memory: Vec::new(),
            services: Some(services),
            calls: calls.iter().map(|call| call.encode().unwrap()).collect(),
            results: Rc::clone(&results),
        };
        let settings = Settings::new().encode().unwrap();
        let node = PluginNode::new(stand_in, Role::Sink, &settings, 1_000, link.clone()).unwrap();
        let mut graph = Graph::with_seed(1);
        let node = graph.add_node(
            Box::new(node),
            NodeDescription {
                kind: PLUGIN.into(),
                settings,
                settings_version: 1,
            },
        );
        Self {
            graph,
            node,
            link,
            network,
            rings,
            results,
            now: 0,
        }
    }

    /// Steps the graph as the network's reports arrive, until `done` holds for the results.
    fn step_until(&mut self, done: impl Fn(&[CallResult]) -> bool) -> Vec<CallResult> {
        // 100 waits of at most 50 ms: PATIENCE.
        for _ in 0..100 {
            self.network.borrow_mut().deliver();
            if self.link.has_results() {
                self.now += 1;
                assert!(self.graph.wake(self.node), "the node is there");
                self.graph.step(Timestamp(self.now)).unwrap();
            }
            if done(&self.results.borrow()) {
                return self.results.borrow().clone();
            }
            let _quiet = self
                .rings
                .recv_timeout(std::time::Duration::from_millis(50));
        }
        panic!(
            "the node didn't get there in time: {:?}",
            self.results.borrow()
        );
    }
}

/// The events in `results`, each decoded, or the kind of its failure.
fn events(results: &[CallResult]) -> Vec<Result<SocketEvent, ErrorKind>> {
    results
        .iter()
        .map(|result| match &result.outcome {
            Ok(bytes) => Ok(SocketEvent::decode(bytes).unwrap()),
            Err(error) => Err(error.kind),
        })
        .collect()
}

/// Whether the last of `results` ends a stream.
fn ended(results: &[CallResult]) -> bool {
    events(results)
        .last()
        .is_some_and(|event| matches!(event, Err(_) | Ok(SocketEvent::Closed { .. })))
}

#[test]
fn a_response_reaches_the_node() {
    let (port, _requests) = http_server(vec![reply("201 Created", &["x-id: 7"], b"made")]);
    let url = format!("http://127.0.0.1:{port}/orders");
    let mut harness = Harness::new(
        port,
        &[HostRequest::Http {
            method: HttpMethod::Post,
            url: &url,
            headers: Vec::new(),
            body: b"buy",
            secrets: Vec::new(),
        }],
    );
    let results = harness.step_until(|results| !results.is_empty());
    let response = HttpResponse::decode(results[0].outcome.as_ref().unwrap()).unwrap();
    assert_eq!(response.status, 201, "the status");
    assert_eq!(response.body, b"made", "the body");
}

#[test]
fn a_websockets_messages_and_close_reach_the_node() {
    let (port, _offered) = ws_server(None, |socket| {
        socket.send(Message::text("hi")).unwrap();
        socket
            .close(Some(CloseFrame {
                code: CloseCode::from(4000),
                reason: "bye".into(),
            }))
            .unwrap();
        let _closed = read_close_code(socket);
    });
    let url = format!("ws://127.0.0.1:{port}/feed");
    let mut harness = Harness::new(
        port,
        &[HostRequest::Connect {
            url: &url,
            protocols: Vec::new(),
            secrets: Vec::new(),
        }],
    );
    let results = harness.step_until(ended);
    assert_eq!(
        events(&results),
        [
            Ok(SocketEvent::Opened {
                protocol: String::new()
            }),
            Ok(SocketEvent::Text("hi".into())),
            Ok(SocketEvent::Closed {
                code: 4000,
                reason: "bye".into()
            }),
        ],
        "the events"
    );
}

#[test]
fn a_websocket_that_cant_connect_fails_at_the_node() {
    let port = closed_port();
    let url = format!("ws://127.0.0.1:{port}/feed");
    let mut harness = Harness::new(
        port,
        &[HostRequest::Connect {
            url: &url,
            protocols: Vec::new(),
            secrets: Vec::new(),
        }],
    );
    let results = harness.step_until(ended);
    let error = results[0].outcome.as_ref().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "{error}");
    assert!(
        error.message.contains("couldn't connect"),
        "the network's own message, not a dropped stream's: {error}"
    );
}

#[test]
fn an_event_streams_events_reach_the_node() {
    let (port, pieces, _requests) = event_server(EVENT_STREAM_HEAD);
    pieces.send(b"data: a\n\n".to_vec()).unwrap();
    drop(pieces);
    let url = format!("http://127.0.0.1:{port}/events");
    let mut harness = Harness::new(
        port,
        &[HostRequest::EventStream {
            url: &url,
            headers: Vec::new(),
            secrets: Vec::new(),
        }],
    );
    let results = harness.step_until(ended);
    assert_eq!(
        events(&results),
        [
            Ok(SocketEvent::Opened {
                protocol: String::new()
            }),
            Ok(SocketEvent::ServerEvent {
                event: "message".into(),
                data: "a".into(),
                id: String::new()
            }),
            Ok(SocketEvent::Closed {
                code: 1000,
                reason: String::new()
            }),
        ],
        "the response opened the stream, and its event and end followed"
    );
}

#[test]
fn an_event_stream_that_cant_connect_fails_at_the_node() {
    let port = closed_port();
    let url = format!("http://127.0.0.1:{port}/events");
    let mut harness = Harness::new(
        port,
        &[HostRequest::EventStream {
            url: &url,
            headers: Vec::new(),
            secrets: Vec::new(),
        }],
    );
    let results = harness.step_until(ended);
    let error = results[0].outcome.as_ref().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "{error}");
    assert!(
        error.message.contains("no response came"),
        "the network's own message, not a dropped stream's: {error}"
    );
}
