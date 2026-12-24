use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::panel::{
    AppData, Cursor, Event, Handled, PanelRequest, PanelResponse, ThemeValues, View, Viewed,
};
use achart_abi::{CallValue, ErrorKind, HostError, HostRequest, HostResponse, LogLevel, Response};
use achart_core::{Context, Licence, LicenceRule, Node, Rng, Timestamp};
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent};
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Font, Weight};
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{PanelCallError, PluginPanel, SharedPlugin};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Grants, HostServices, Limits, LogAuthor, LogLine, Logs, Plugin as _, PluginError, PluginNode,
    Runtime, StopReason, copy_in,
};

/// Fuel for each message: `alloc`, `call` and `free` cost one each, and each host call two more
/// (`free` for the call, `alloc` for the answer).
const FUEL: u64 = 3;

type Shared = SharedPlugin<TestPlugin<HostServices>>;

/// Measures every character as half the size wide, as a fixed-width font would.
struct HalfEm;

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let width = run.size / 2.0;
        let mut boundaries = Vec::new();
        let mut x = 0.0;
        for (offset, _) in run.content.char_indices() {
            boundaries.push(Boundary { offset, x });
            x += width;
        }
        boundaries.push(Boundary {
            offset: run.content.len(),
            x,
        });
        Metrics {
            advance: x,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries,
        }
    }
}

fn run() -> Run<'static> {
    Run {
        content: "ab",
        size: 10.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

fn measure_call() -> Vec<u8> {
    HostRequest::MeasureText(run()).encode().unwrap()
}

fn measured() -> Vec<u8> {
    HostResponse::Value(HalfEm.measure(&run()).encode().unwrap())
        .encode()
        .unwrap()
}

pub(super) fn refusal(kind: ErrorKind, message: &str) -> Vec<u8> {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
    .encode()
    .unwrap()
}

pub(super) fn panel_refusal() -> Vec<u8> {
    refusal(
        ErrorKind::Denied,
        "a panel makes only log, measure and `can_order` calls while it lays out, draws or takes app data",
    )
}

fn outside_refusal() -> Vec<u8> {
    refusal(
        ErrorKind::Denied,
        "the host measures text only for a panel's Theme, View, Input and App data",
    )
}

/// A panel with no ports, its node and the instance they share, whose plugin answers with
/// `responses` after Init, each message on `fuel`, and whose services measure with [`HalfEm`]
/// and allow `grants`.
pub(super) struct Fixture {
    shared: Shared,
    pub(super) node: PluginNode<Shared>,
    pub(super) panel: PluginPanel<TestPlugin<HostServices>>,
}

impl Fixture {
    fn new(responses: &[Vec<u8>], fuel: u64) -> Self {
        let services =
            HostServices::new(Logs::new(), Grants::default()).with_measure(Rc::new(HalfEm));
        Self::with_services(services, responses, fuel)
    }

    pub(super) fn with_services(services: HostServices, responses: &[Vec<u8>], fuel: u64) -> Self {
        let link = services.link();
        let limits = Limits {
            fuel,
            memory_bytes: 1 << 17,
            deadline_ticks: None,
        };
        let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
        let ports = Response::Ports {
            inputs: Vec::new(),
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        };
        plugin.responses = core::iter::once(ports.encode().unwrap())
            .chain(responses.iter().cloned())
            .collect();
        let shared = SharedPlugin::new(plugin);
        let node = PluginNode::new(shared.clone(), Role::Panel, &[], fuel, link.clone()).unwrap();
        let panel = PluginPanel::new(shared.clone(), link, fuel);
        Self {
            shared,
            node,
            panel,
        }
    }

    /// Runs `inspect` on the plugin.
    fn plugin<T>(&self, inspect: impl FnOnce(&mut TestPlugin<HostServices>) -> T) -> T {
        inspect(&mut self.shared.0.plugin.borrow_mut())
    }

    /// Queues the host calls the plugin makes in its next answers, one list for each.
    pub(super) fn calls(&self, calls: Vec<Vec<Vec<u8>>>) {
        self.plugin(|plugin| plugin.host_calls = calls.into());
    }

    pub(super) fn host_answers(&self) -> Vec<Vec<u8>> {
        self.plugin(|plugin| core::mem::take(&mut plugin.host_answers))
    }

    fn last_request(&self) -> Vec<u8> {
        self.plugin(|plugin| plugin.requests.last().cloned().unwrap())
    }

    pub(super) fn update(
        &mut self,
    ) -> Result<Vec<Vec<achart_core::Change>>, achart_core::NodeError> {
        let mut rng = Rng::new(1);
        let mut context = Context::new(Timestamp(7), &mut rng, false);
        self.node.update(&mut context, &[])
    }
}

/// A panel's answer, as the plugin writes it.
pub(super) fn p(response: &PanelResponse) -> Vec<u8> {
    response.encode().unwrap()
}

/// A node's answer, as the plugin writes it.
pub(super) fn n(response: &Response) -> Vec<u8> {
    response.encode().unwrap()
}

pub(super) fn view() -> View {
    View {
        width: 300.0,
        height: 120.0,
        step: 1,
        focused: true,
    }
}

pub(super) fn viewed() -> Viewed {
    Viewed {
        title: "Watchlist".into(),
        ..Viewed::default()
    }
}

pub(super) fn handled() -> Handled {
    Handled {
        used: true,
        redraw: true,
        wake: false,
        cursor: Cursor::Hand,
    }
}

pub(super) fn click() -> Event {
    Event::Text(TextEvent::Commit("x".into()))
}

#[test]
fn a_panel_is_a_node_that_is_always_journaled() {
    let fixture = Fixture::new(&[], FUEL);
    assert!(
        fixture.node.journaled(),
        "a panel without permissions is still journaled"
    );
    assert!(fixture.node.inputs().is_empty() && fixture.node.outputs().is_empty());
}

#[test]
fn each_message_crosses_as_its_request_and_returns_its_answer() {
    let mut fixture = Fixture::new(
        &[
            p(&PanelResponse::Done),
            p(&PanelResponse::Viewed(viewed())),
            p(&PanelResponse::Handled(handled())),
        ],
        FUEL,
    );
    let theme = ThemeValues {
        lengths: vec![("space.medium".into(), 9.0)],
        ..ThemeValues::default()
    };
    assert_eq!(fixture.panel.theme(theme.clone()), Ok(()));
    assert_eq!(
        fixture.last_request(),
        PanelRequest::Theme(theme).encode().unwrap()
    );
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(
        fixture.last_request(),
        PanelRequest::View(view()).encode().unwrap()
    );
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(
        fixture.last_request(),
        PanelRequest::Input(click()).encode().unwrap()
    );
}

#[test]
fn app_data_crosses_with_the_licence_the_panel_then_holds() {
    let keep = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let data = AppData {
        name: "test.rows.1".into(),
        data: b"rows".to_vec(),
    };
    let answers = [p(&PanelResponse::Done), p(&PanelResponse::Viewed(viewed()))];
    let mut fixture = Fixture::new(&answers, 100);
    let storage = HostRequest::StorageKeys.encode().unwrap();
    fixture.calls(vec![vec![storage, measure_call()]]);
    let free = fixture.panel.link.received_licence();
    assert_eq!(free, Licence::default());
    assert_eq!(fixture.panel.app_data(data.clone(), keep), Ok(()));
    assert_eq!(
        fixture.last_request(),
        PanelRequest::AppData(data.clone()).encode().unwrap()
    );
    assert_eq!(fixture.host_answers(), [panel_refusal(), measured()]);
    assert_eq!(fixture.panel.link.received_licence(), keep);
    let usage = fixture.panel.link.meter().take_panel().unwrap();
    assert_eq!((usage.app_data.count, usage.themes.count), (1, 0));
    assert_eq!(
        fixture.panel.app_data(data, Licence::default()),
        Err(PanelCallError::Answer(
            "the plugin answered App data with a view".into()
        ))
    );
    assert_eq!(
        fixture.panel.link.received_licence(),
        keep,
        "a licence never relaxes"
    );
}

#[test]
fn menu_reaches_an_abi_11_panel_as_another_key() {
    let mut fixture = Fixture::new(&[p(&PanelResponse::Handled(handled()))], FUEL);
    let event = |key: Key| {
        Event::Input(Input::Key(KeyEvent {
            key: key.clone(),
            unmodified: key,
            modifiers: Modifiers::ALT,
            state: KeyState::Pressed,
        }))
    };
    assert_eq!(
        fixture
            .panel
            .input(event(Key::Named(NamedKey::ContextMenu))),
        Ok(handled())
    );
    assert_eq!(
        fixture.last_request(),
        PanelRequest::Input(event(Key::Other)).encode().unwrap()
    );
}

#[test]
fn each_message_gets_a_fresh_tank_of_the_nodes_fuel() {
    let mut fixture = Fixture::new(
        &[
            p(&PanelResponse::Viewed(viewed())),
            p(&PanelResponse::Viewed(viewed())),
        ],
        FUEL,
    );
    for message in 0..2 {
        assert_eq!(fixture.panel.view(view()), Ok(viewed()), "view {message}");
        assert_eq!(
            fixture.plugin(|plugin| crate::Plugin::fuel(plugin)),
            Ok(0),
            "view {message} spent the whole tank"
        );
    }
}

#[test]
fn the_plugins_own_errors_fail_only_their_message() {
    let mut fixture = Fixture::new(
        &[
            p(&PanelResponse::Error("no rows yet".into())),
            p(&PanelResponse::Done),
            p(&PanelResponse::Handled(handled())),
            p(&PanelResponse::Viewed(viewed())),
        ],
        FUEL,
    );
    assert_eq!(
        fixture.panel.view(view()),
        Err(PanelCallError::Plugin("no rows yet".into()))
    );
    assert_eq!(
        fixture.panel.view(view()),
        Err(PanelCallError::Answer(
            "the plugin answered View with done".into()
        ))
    );
    assert_eq!(
        fixture.panel.theme(ThemeValues::default()),
        Err(PanelCallError::Answer(
            "the plugin answered Theme with a handled input".into()
        ))
    );
    assert_eq!(
        fixture.panel.input(click()),
        Err(PanelCallError::Answer(
            "the plugin answered Input with a view".into()
        ))
    );
    assert_eq!(fixture.panel.failed(), None, "nothing failed in the plugin");
}

#[test]
fn an_answer_that_doesnt_decode_fails_only_its_message() {
    let mut fixture = Fixture::new(&[p(&PanelResponse::Viewed(viewed()))], FUEL);
    fixture.plugin(|plugin| plugin.responses.push_front(vec![0x91, 99]));
    let Err(PanelCallError::Answer(message)) = fixture.panel.view(view()) else {
        panic!("an answer that doesn't decode");
    };
    assert!(
        message.starts_with("couldn't decode the plugin's answer"),
        "{message}"
    );
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(fixture.panel.link.stop_record().stopped(), None);
}

#[test]
fn a_trap_fails_the_panel_and_its_node() {
    let mut fixture = Fixture::new(&[], FUEL);
    let trap = PluginError::Trap("no response left".into());
    assert_eq!(
        fixture.panel.view(view()),
        Err(PanelCallError::Failed(trap.clone()))
    );
    assert_eq!(fixture.panel.failed(), Some(trap.clone()));
    let stopped = fixture.panel.link.stop_record().stopped();
    assert_eq!(stopped.unwrap().reason, StopReason::Crashed);
    fixture.plugin(|plugin| {
        plugin
            .responses
            .push_back(PanelResponse::Done.encode().unwrap());
    });
    assert_eq!(
        fixture.panel.theme(ThemeValues::default()),
        Err(PanelCallError::Failed(trap.clone())),
        "every later message fails, though the plugin has an answer"
    );
    let error = fixture.update().unwrap_err();
    assert_eq!(error.message, trap.to_string(), "the node fails too");
}

#[test]
fn a_failed_update_fails_the_panel() {
    let mut fixture = Fixture::new(&[], FUEL);
    assert!(fixture.update().is_err(), "no response left");
    assert_eq!(
        fixture.panel.input(click()),
        Err(PanelCallError::Failed(PluginError::Trap(
            "no response left".into()
        )))
    );
}

#[test]
fn running_out_of_fuel_fails_the_panel() {
    let mut fixture = Fixture::new(&[p(&PanelResponse::Viewed(viewed()))], FUEL);
    // A log during the View costs two more fuel than the message has.
    fixture.calls(vec![vec![
        HostRequest::Log {
            level: LogLevel::Info,
            message: "drawing",
        }
        .encode()
        .unwrap(),
    ]]);
    let Err(PanelCallError::Failed(error)) = fixture.panel.view(view()) else {
        panic!("the View ran out of fuel");
    };
    assert_eq!(error, PluginError::OutOfFuel);
    let usage = fixture.panel.link.meter().take_panel().unwrap();
    assert_eq!(usage.views.fuel, Some(FUEL), "it spent the whole tank");
    assert!(fixture.update().is_err(), "the node failed with it");
}

#[test]
fn a_view_past_its_deadline_fails_the_panel() {
    let fixture = Fixture::new(&[p(&PanelResponse::Viewed(viewed()))], FUEL);
    let mut panel = fixture.panel;
    assert_eq!(panel.set_view_deadline(0), Ok(()));
    assert_eq!(
        panel.view(view()),
        Err(PanelCallError::Failed(PluginError::DeadlineExceeded))
    );
    assert_eq!(panel.failed(), Some(PluginError::DeadlineExceeded));
}

#[test]
fn only_a_view_gets_the_view_deadline_and_the_old_one_comes_back() {
    let fixture = Fixture::new(
        &[
            p(&PanelResponse::Done),
            p(&PanelResponse::Viewed(viewed())),
            p(&PanelResponse::Handled(handled())),
        ],
        FUEL,
    );
    fixture.plugin(|plugin| plugin.deadline = Some(9));
    let shared = fixture.shared.clone();
    // A deadline of 0 would stop the Theme and the Input, as it stops a View.
    let mut panel = fixture.panel;
    assert_eq!(panel.set_view_deadline(5), Ok(()));
    assert_eq!(panel.theme(ThemeValues::default()), Ok(()));
    assert_eq!(panel.view(view()), Ok(viewed()));
    assert_eq!(
        shared.0.plugin.borrow().deadline,
        Some(9),
        "the plugin's own deadline is back after the View"
    );
    assert_eq!(panel.input(click()), Ok(handled()));
}

#[test]
fn a_backend_without_deadlines_refuses_a_view_deadline_and_keeps_the_panel() {
    #[derive(Debug)]
    struct NoDeadlines(TestPlugin<HostServices>);

    impl crate::Plugin for NoDeadlines {
        fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
            self.0.call(name, args)
        }

        fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
            self.0.read(ptr, buffer)
        }

        fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
            self.0.write(ptr, bytes)
        }

        fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
            self.0.set_fuel(fuel)
        }

        fn fuel(&self) -> Result<u64, PluginError> {
            self.0.fuel()
        }
    }

    let services = HostServices::new(Logs::new(), Grants::default());
    let link = services.link();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 1 << 17,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.responses = [PanelResponse::Viewed(viewed()).encode().unwrap()].into();
    let shared = SharedPlugin::new(NoDeadlines(plugin));
    let mut panel = PluginPanel::new(shared, link, FUEL);
    assert_eq!(
        panel.set_view_deadline(5),
        Err(PluginError::Trap("the backend has no deadlines".into())),
        "the app learns it when it builds the panel"
    );
    assert_eq!(panel.failed(), None, "the refusal fails nothing");
    assert_eq!(
        panel.view(view()),
        Ok(viewed()),
        "the panel draws without a deadline"
    );
}

#[test]
fn a_theme_or_a_view_may_only_log_and_measure() {
    let forget = HostRequest::Forget { id: 3 }.encode().unwrap();
    let log = HostRequest::Log {
        level: LogLevel::Debug,
        message: "laying out",
    }
    .encode()
    .unwrap();
    let mut fixture = Fixture::new(
        &[p(&PanelResponse::Done), p(&PanelResponse::Viewed(viewed()))],
        20,
    );
    let calls = vec![log.clone(), measure_call(), forget.clone()];
    fixture.calls(vec![calls.clone(), calls]);
    let done = HostResponse::Done.encode().unwrap();
    let expected = [done, measured(), panel_refusal()];
    assert_eq!(fixture.panel.theme(ThemeValues::default()), Ok(()));
    assert_eq!(fixture.host_answers(), expected, "during a Theme");
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(fixture.host_answers(), expected, "during a View");
}

#[test]
fn an_input_may_make_any_call() {
    let forget = HostRequest::Forget { id: 3 }.encode().unwrap();
    let mut fixture = Fixture::new(&[p(&PanelResponse::Handled(handled()))], 20);
    fixture.calls(vec![vec![measure_call(), forget]]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    let not_waiting = fixture.host_answers().pop().unwrap();
    assert_eq!(
        HostResponse::decode(&not_waiting).map(|answer| match answer {
            HostResponse::Error(error) => error.kind,
            other
            @ (HostResponse::Done | HostResponse::Pending { .. } | HostResponse::Value(_)) =>
                panic!("{other:?}"),
        }),
        Ok(ErrorKind::Malformed),
        "the forget reaches the services, which know no call 3"
    );
}

#[test]
fn an_input_measures_text() {
    let mut fixture = Fixture::new(&[p(&PanelResponse::Handled(handled()))], 20);
    fixture.calls(vec![vec![measure_call()]]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(fixture.host_answers(), [measured()]);
}

#[test]
fn text_isnt_measured_outside_a_panel_message() {
    let changes = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let mut fixture = Fixture::new(&[n(&changes), p(&PanelResponse::Viewed(viewed()))], 20);
    fixture.calls(vec![vec![measure_call()]]);
    assert!(fixture.update().is_ok());
    assert_eq!(
        fixture.host_answers(),
        [outside_refusal()],
        "during an Update"
    );
    // After a View, no panel message runs any more.
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    let answer = fixture.plugin(|plugin| {
        let region = copy_in(plugin, &measure_call()).unwrap();
        let results =
            crate::Plugin::call(plugin, "ask_host", &[region.ptr.into(), region.len.into()])
                .unwrap();
        crate::copy_out(plugin, crate::Region::unpack(results[0])).unwrap()
    });
    assert_eq!(answer, outside_refusal(), "between messages");
}

#[test]
fn without_a_measurer_a_measure_fails() {
    let services = HostServices::new(Logs::new(), Grants::default());
    let mut fixture = Fixture::with_services(services, &[p(&PanelResponse::Viewed(viewed()))], 20);
    fixture.calls(vec![vec![measure_call()]]);
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Failed,
            "the app gives plugins no text measurer"
        )]
    );
}

/// A panel granted the network for `api.example.com`, with no network to send on.
fn networked(responses: &[Vec<u8>]) -> Fixture {
    let net = Permission::Net(vec!["api.example.com".into()]);
    let manifest = Manifest {
        id: "test.watchlist".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Panel],
        permissions: vec![net.clone()],
        ..Manifest::BLANK
    };
    let services = HostServices::new(Logs::new(), Grants::new(&manifest, &[net]));
    Fixture::with_services(services, responses, 20)
}

fn http_call() -> Vec<u8> {
    HostRequest::Http {
        method: achart_abi::HttpMethod::Get,
        url: "https://api.example.com/quotes",
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    }
    .encode()
    .unwrap()
}

#[test]
fn an_input_lends_the_licence_of_what_the_node_read() {
    let changes = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let mut fixture = networked(&[
        p(&PanelResponse::Handled(handled())),
        n(&changes),
        p(&PanelResponse::Handled(handled())),
    ]);
    fixture.calls(vec![vec![http_call()]]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Failed,
            "the app gives plugins no network"
        )],
        "after Init, which read nothing, the request passes the licence check"
    );

    let mut rng = Rng::new(1);
    let forbidden = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    let mut context = Context::new(Timestamp(7), &mut rng, false).with_read_licence(forbidden);
    assert!(fixture.node.update(&mut context, &[]).is_ok());
    fixture.calls(vec![vec![http_call()]]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Denied,
            "the node has read rows whose licence forbids sending them outside the app"
        )],
        "after an Update that read rows that may not leave the app"
    );
}

#[test]
fn the_licence_is_lent_only_during_the_input() {
    let mut fixture = networked(&[p(&PanelResponse::Handled(handled()))]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    let answer = fixture.plugin(|plugin| {
        let region = copy_in(plugin, &http_call()).unwrap();
        let results =
            crate::Plugin::call(plugin, "ask_host", &[region.ptr.into(), region.len.into()])
                .unwrap();
        crate::copy_out(plugin, crate::Region::unpack(results[0])).unwrap()
    });
    assert_eq!(
        answer,
        refusal(
            ErrorKind::Denied,
            "the host can't tell what the node has read outside Init and Update"
        )
    );
}

#[test]
fn the_shared_plugin_reads_the_instances_fuel_until_a_call_fails() {
    let mut fixture = Fixture::new(&[], FUEL);
    assert_eq!(
        crate::Plugin::fuel(&fixture.shared),
        Ok(0),
        "Init spent it all"
    );
    fixture.plugin(|plugin| crate::Plugin::set_fuel(plugin, 7).unwrap());
    assert_eq!(crate::Plugin::fuel(&fixture.shared), Ok(7));
    assert!(fixture.panel.view(view()).is_err(), "no response left");
    let trap = PluginError::Trap("no response left".into());
    assert_eq!(crate::Plugin::fuel(&fixture.shared), Err(trap.clone()));
    assert_eq!(
        alloc::format!("{:?}", fixture.shared),
        alloc::format!("SharedPlugin {{ failed: Some({trap:?}), .. }}")
    );
}

#[test]
fn a_call_error_says_what_went_wrong() {
    let cases = [
        (PanelCallError::Plugin("no rows".into()), "no rows"),
        (
            PanelCallError::Answer("answered View with done".into()),
            "answered View with done",
        ),
        (
            PanelCallError::Failed(PluginError::OutOfFuel),
            "plugin ran out of fuel",
        ),
        (
            PanelCallError::TooLarge,
            "the request is too large for the ABI",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn a_measure_with_a_bad_size_or_too_much_text_is_refused() {
    let measure = |content: &'static str, size: f32| {
        HostRequest::MeasureText(Run {
            content,
            size,
            ..run()
        })
        .encode()
        .unwrap()
    };
    let long = "x".repeat(crate::MAX_MEASURED_BYTES + 1).leak();
    let longest = "x".repeat(crate::MAX_MEASURED_BYTES).leak();
    let mut fixture = Fixture::new(&[p(&PanelResponse::Viewed(viewed()))], 40);
    fixture.calls(vec![vec![
        measure("a", 0.0),
        measure("a", -1.0),
        measure("a", f32::NAN),
        measure("a", f32::INFINITY),
        measure(long, 10.0),
        measure(longest, 10.0),
    ]]);
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    let kinds: Vec<Option<ErrorKind>> = fixture
        .host_answers()
        .iter()
        .map(|answer| match HostResponse::decode(answer).unwrap() {
            HostResponse::Error(error) => Some(error.kind),
            HostResponse::Done | HostResponse::Pending { .. } | HostResponse::Value(_) => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            Some(ErrorKind::Malformed),
            Some(ErrorKind::Malformed),
            Some(ErrorKind::Malformed),
            Some(ErrorKind::Malformed),
            Some(ErrorKind::TooLarge),
            None,
        ]
    );
}

/// A clock that moves on by `step` ticks each time it's read, starting at 100.
fn ticking(step: u64) -> crate::Clock {
    let time = core::cell::Cell::new(100);
    Rc::new(move || {
        let now = time.get();
        time.set(now + step);
        now
    })
}

#[test]
fn each_message_goes_into_the_nodes_meter_apart_from_its_updates() {
    let mut fixture = Fixture::new(
        &[
            p(&PanelResponse::Done),
            p(&PanelResponse::Viewed(viewed())),
            p(&PanelResponse::Viewed(viewed())),
            p(&PanelResponse::Handled(handled())),
        ],
        // A host call costs two more than a plain message's three.
        FUEL + 2,
    );
    let meter = fixture.panel.link.meter();
    meter.set_clock(ticking(4));
    assert_eq!(meter.take_panel(), None, "nothing before a message");
    fixture.calls(vec![Vec::new(), Vec::new(), vec![measure_call()]]);
    fixture.panel.theme(ThemeValues::default()).unwrap();
    fixture.panel.view(view()).unwrap();
    fixture.panel.view(view()).unwrap();
    fixture.panel.input(click()).unwrap();
    let usage = meter.take_panel().unwrap();
    let one = |fuel| crate::MessageUsage {
        count: 1,
        fuel: Some(fuel),
        ticks: Some(4),
        slowest: Some(4),
    };
    assert_eq!(usage.themes, one(3), "a Theme");
    assert_eq!(
        usage.views,
        crate::MessageUsage {
            count: 2,
            fuel: Some(8),
            ticks: Some(8),
            slowest: Some(4),
        },
        "two Views, the second with a measure call"
    );
    assert_eq!(usage.inputs, one(3), "an Input");
    assert_eq!(meter.take_panel(), None, "taking empties it");
    assert_eq!(meter.take(), None, "no update was recorded");
    assert_eq!(meter.updates(), 0);
}

#[test]
fn a_failed_message_is_metered_without_its_fuel() {
    let mut fixture = Fixture::new(&[], FUEL);
    let meter = fixture.panel.link.meter();
    assert!(fixture.panel.view(view()).is_err(), "no response left");
    let usage = meter.take_panel().unwrap();
    assert_eq!(
        usage.views,
        crate::MessageUsage {
            count: 1,
            fuel: None,
            ticks: None,
            slowest: None,
        },
        "the trapped plugin's gauge can't be read, and the meter has no clock"
    );
}

fn info_log(message: &str) -> Vec<u8> {
    HostRequest::Log {
        level: LogLevel::Info,
        message,
    }
    .encode()
    .unwrap()
}

fn info_line(message: &str, step: Option<Timestamp>) -> LogLine {
    LogLine {
        level: LogLevel::Info,
        message: message.into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    }
}

fn logging_panel(responses: &[Vec<u8>], messages: &[&str]) -> (Fixture, Logs) {
    let logs = Logs::new();
    let services = HostServices::new(logs.clone(), Grants::default()).with_measure(Rc::new(HalfEm));
    let fixture = Fixture::with_services(services, responses, FUEL + 2);
    fixture.calls(messages.iter().map(|m| vec![info_log(m)]).collect());
    (fixture, logs)
}

#[test]
fn panel_messages_log_without_a_step_while_updates_carry_the_step_time() {
    let changes = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let (mut fixture, logs) = logging_panel(
        &[
            p(&PanelResponse::Done),
            p(&PanelResponse::Viewed(viewed())),
            p(&PanelResponse::Handled(handled())),
            changes.encode().unwrap(),
            p(&PanelResponse::Viewed(viewed())),
            Response::Error("update failed".into()).encode().unwrap(),
            p(&PanelResponse::Handled(handled())),
        ],
        &[
            "theme",
            "view-before",
            "input-before",
            "update-ok",
            "view-after",
            "update-err",
            "input-after-err",
        ],
    );
    fixture.panel.theme(ThemeValues::default()).unwrap();
    fixture.panel.view(view()).unwrap();
    fixture.panel.input(click()).unwrap();
    let mut rng = Rng::new(1);
    fixture
        .node
        .update(&mut Context::new(Timestamp(12), &mut rng, true), &[])
        .unwrap();
    fixture.panel.view(view()).unwrap();
    assert!(
        fixture
            .node
            .update(&mut Context::new(Timestamp(34), &mut rng, false), &[])
            .is_err()
    );
    fixture.panel.input(click()).unwrap();
    assert_eq!(
        logs.take(),
        [
            info_line("theme", None),
            info_line("view-before", None),
            info_line("input-before", None),
            info_line("update-ok", Some(Timestamp(12))),
            info_line("view-after", None),
            info_line("update-err", Some(Timestamp(34))),
            info_line("input-after-err", None),
        ]
    );
}

#[test]
fn a_shared_plugin_says_it_was_refused_memory() {
    let mut plugin = TestPlugin::new();
    plugin.memory_full = true;
    let mut shared = SharedPlugin::new(plugin);
    assert!(!shared.memory_refused(), "it asked for none yet");
    assert_eq!(copy_in(&mut shared, b"x"), Err(PluginError::OutOfMemory));
}
