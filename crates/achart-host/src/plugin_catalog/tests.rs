use achart_abi::catalog::{Entry, EntryKind, TimeUnit, Timeframe};
use achart_abi::manifest::{Manifest, Role};
use achart_abi::settings_schema::ToSchema as _;
use achart_abi::settings_schema::{Problem, StaticField, StaticGroup, StaticSettingsSchema};
use achart_abi::{
    ABI_VERSION, CallResult, ErrorKind, HostError, HostRequest, LogLevel, Request, Response,
    Settings,
};
use achart_core::{ColumnSpec, ColumnType, NodeError, Rng, Schema, Timestamp};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    InvalidEntry, InvalidValue, PluginCatalog, ValueProblem, check_entry, check_entry_for,
    check_input_values,
};
use crate::link::Caller;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Grants, HostServices, Limits, LogAuthor, LogLine, Logs, NodeLink, Plugin, Runtime};

const FUEL: u64 = 50;

type Catalog = PluginCatalog<TestPlugin<HostServices>>;

fn bars() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// What a source's Init answers: no inputs, one output.
fn source() -> Response {
    Response::Ports {
        inputs: Vec::new(),
        outputs: vec![bars()],
        optional_inputs: Vec::new(),
    }
}

fn no_ports() -> Response {
    Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    }
}

fn changes(seed: u64) -> Response {
    Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(seed),
        update_again: false,
    }
}

/// Services for the plugin `test.exchange`, a catalog's if `catalog`.
fn services(catalog: bool) -> HostServices {
    let manifest = Manifest {
        id: "test.exchange".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        ..Manifest::BLANK
    };
    let services = HostServices::new(Logs::new(), Grants::new(&manifest, &[]));
    if catalog {
        services.for_catalog()
    } else {
        services
    }
}

/// A plugin whose `call` answers with `responses`, in order, on `services`.
fn plugin(responses: &[Response], services: HostServices) -> TestPlugin<HostServices> {
    let limits = Limits {
        fuel: 100,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    plugin
}

fn open(responses: &[Response]) -> Result<Catalog, NodeError> {
    let services = services(true);
    let link = services.link();
    PluginCatalog::open(plugin(responses, services), b"settings", FUEL, 3, link)
}

fn requests(catalog: &Catalog) -> Vec<Request> {
    catalog
        .instance
        .plugin
        .requests
        .iter()
        .map(|r| Request::decode(r).unwrap())
        .collect()
}

fn error(message: &str) -> NodeError {
    NodeError {
        message: message.into(),
    }
}

#[test]
fn open_checks_the_ports_init_gives_then_builds_the_catalog() {
    let catalog = open(&[source(), no_ports()]).unwrap();
    assert_eq!(
        requests(&catalog),
        [
            Request::Init {
                abi_version: ABI_VERSION,
                settings: b"settings".to_vec(),
                orders: None,
            },
            Request::InitCatalog {
                abi_version: ABI_VERSION,
                settings: b"settings".to_vec(),
            },
        ],
        "Init with no orders grant, then InitCatalog with the same settings"
    );
    assert!(!catalog.link().probing(), "the services take calls again");
    assert!(!catalog.has_work(), "nothing waits for a new catalog");
}

#[test]
fn open_refuses_a_plugin_whose_node_has_inputs() {
    let filter = Response::Ports {
        inputs: vec![bars(), bars()],
        outputs: vec![bars()],
        optional_inputs: Vec::new(),
    };
    let refused = open(&[filter, no_ports()]).unwrap_err();
    assert_eq!(
        refused,
        error("only a source has a catalog, and the plugin's node has inputs")
    );
}

#[test]
fn open_refuses_services_that_arent_a_catalogs() {
    let services = services(false);
    let link = services.link();
    let refused = PluginCatalog::open(
        plugin(&[source(), no_ports()], services),
        b"settings",
        FUEL,
        3,
        link,
    )
    .unwrap_err();
    assert_eq!(
        refused,
        error("a catalog's services come from HostServices::for_catalog")
    );
}

#[test]
fn a_catalogs_services_cant_run_a_node() {
    let services = services(true);
    let link = services.link();
    let refused = crate::PluginNode::new(
        plugin(&[source()], services),
        Role::Compute,
        b"settings",
        FUEL,
        link,
    )
    .unwrap_err();
    assert_eq!(
        refused,
        error("a catalog's services can't run a node; run it as a catalog")
    );
}

#[test]
fn open_fails_unless_both_answers_fit() {
    let cases = [
        (
            "Init refused",
            vec![Response::Error("no such market".into())],
            "no such market",
        ),
        (
            "Init answered with changes",
            vec![changes(0)],
            "the plugin answered Init with something other than its ports",
        ),
        (
            "no catalog",
            vec![
                source(),
                Response::Error("the plugin has no catalog".into()),
            ],
            "the plugin has no catalog",
        ),
        (
            "a catalog with ports",
            vec![source(), source()],
            "a catalog has no ports, but the plugin declared some",
        ),
        (
            "InitCatalog answered with outputs",
            vec![source(), Response::Outputs(Vec::new())],
            "the plugin answered InitCatalog with something other than no ports",
        ),
        (
            "a trap in Init",
            Vec::new(),
            "plugin trapped: no response left",
        ),
    ];
    for (case, responses, message) in cases {
        assert_eq!(open(&responses).unwrap_err(), error(message), "{case}");
    }
}

#[test]
fn updates_carry_the_time_and_the_generator_and_start_over_once() {
    let mut catalog = open(&[source(), no_ports(), changes(8), changes(9)]).unwrap();
    catalog.update(Timestamp(40)).unwrap();
    catalog.update(Timestamp(41)).unwrap();
    let updates: Vec<(Timestamp, bool, Rng)> = requests(&catalog)
        .into_iter()
        .filter_map(|request| {
            let Request::Update {
                now,
                starting_over,
                rng,
                inputs,
                ..
            } = request
            else {
                return None;
            };
            assert_eq!(inputs, Vec::<Vec<_>>::new(), "a catalog has no inputs");
            Some((now, starting_over, rng))
        })
        .collect();
    assert_eq!(
        updates,
        [
            (Timestamp(40), true, Rng::new(3)),
            (Timestamp(41), false, Rng::new(8)),
        ],
        "the host's seed first, then the generator the plugin sent back"
    );
}

#[test]
fn a_failed_update_fails_the_pending_requests_and_every_later_update() {
    let mut catalog = open(&[source(), no_ports()]).unwrap();
    let app = NodeLink::default();
    let inbox = catalog.link().inbox();
    inbox.open_stream(0);
    app.inbox().expect(5);
    let caller = Caller::Node {
        inbox: app.inbox().downgrade(),
        id: 5,
    };
    inbox
        .push_request(0, b"page", achart_core::Licence::default(), caller)
        .unwrap();
    assert!(catalog.has_work(), "a request waits");
    let trapped = error("plugin trapped: no response left");
    assert_eq!(catalog.update(Timestamp(1)), Err(trapped.clone()));
    assert_eq!(
        app.take_results(),
        [CallResult {
            id: 5,
            outcome: Err(HostError {
                kind: ErrorKind::Failed,
                message: "the catalog failed: plugin trapped: no response left".into(),
            }),
        }],
        "the request fails with why"
    );
    assert!(!catalog.has_work(), "a failed catalog waits for nothing");
    assert_eq!(
        catalog.update(Timestamp(2)),
        Err(trapped),
        "a later update fails the same way, without running the plugin"
    );
    assert_eq!(requests(&catalog).len(), 3, "Init, InitCatalog, one Update");
}

#[test]
fn an_update_must_answer_with_changes_for_no_outputs() {
    let with_outputs = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(0),
        update_again: false,
    };
    let cases = [
        (
            with_outputs,
            "a catalog has no outputs, but the plugin answered with changes",
        ),
        (Response::Error("bad cursor".into()), "bad cursor"),
        (
            no_ports(),
            "the plugin answered Update with something other than changes",
        ),
    ];
    for (response, message) in cases {
        let mut catalog = open(&[source(), no_ports(), response]).unwrap();
        assert_eq!(catalog.update(Timestamp(1)), Err(error(message)));
        let stopped = catalog.link().stop_record().stopped();
        assert_eq!(stopped, None, "the call ran to its end, as for a node");
    }
}

#[test]
fn updates_run_on_the_catalogs_fuel() {
    let mut catalog = open(&[source(), no_ports(), changes(1)]).unwrap();
    catalog.update(Timestamp(1)).unwrap();
    // `alloc`, `call` and `free` cost one fuel each on the test plugin.
    assert_eq!(catalog.instance.plugin.fuel(), Ok(FUEL - 3));
}

const MARKET: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Market",
        &[
            StaticField::text("symbol", "Symbol", "BTCUSDT"),
            StaticField::int("minutes", "Minutes", 1, 1..=1440, 1),
        ],
    ),
    StaticGroup::style(
        "Style",
        &[StaticField::colour("colour", "Colour", "#3366ff")],
    ),
]);

/// The market schema, with its second group only about looks.
fn market() -> achart_abi::SettingsSchema {
    MARKET.to_schema()
}

fn entry(settings: Settings, timeframes: Vec<Timeframe>) -> Entry {
    Entry {
        id: "ETHUSDT".into(),
        title: "ETH/USDT".into(),
        detail: String::new(),
        kind: EntryKind::Symbol("ETHUSDT".into()),
        settings,
        timeframes,
    }
}

fn minutes(count: u32) -> Timeframe {
    Timeframe {
        count,
        unit: TimeUnit::Minutes,
        settings: Settings::new().with("minutes", i64::from(count)),
    }
}

#[test]
fn an_entry_of_input_values_that_fit_checks() {
    let settings = Settings::new().with("symbol", "ETHUSDT");
    assert_eq!(
        check_entry(&market(), &entry(settings, vec![minutes(1), minutes(5)])),
        Ok(()),
        "an entry need not set every field"
    );
}

#[test]
fn check_entry_lists_every_value_that_doesnt_fit() {
    let settings = Settings::new()
        .with("symbol", 7_i64)
        .with("colour", "#000000")
        .with("region", "eu");
    let invalid =
        check_entry(&market(), &entry(settings, vec![minutes(5), minutes(2000)])).unwrap_err();
    let value = |name: &str, problem| InvalidValue {
        name: name.into(),
        problem,
    };
    assert_eq!(
        invalid,
        InvalidEntry {
            invalid: vec![
                value("colour", ValueProblem::NotAnInput),
                value("region", ValueProblem::Invalid(Problem::Unknown)),
                value(
                    "symbol",
                    ValueProblem::Invalid(Problem::WrongType { expected: "a str" })
                ),
                value(
                    "minutes",
                    ValueProblem::Invalid(Problem::IntOutOfRange { min: 1, max: 1440 })
                ),
            ],
        },
        "the entry's values by name, then each timeframe's"
    );
    assert_eq!(
        invalid.to_string(),
        "the setting `colour` sets how the node looks, which a catalog may not; the setting \
         `region` isn't in the schema; the setting `symbol` must be a str; the \
         setting `minutes` must be from 1 to 1440"
    );
}

const STYLED_INPUTS: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Market",
        &[
            StaticField::text("symbol", "Symbol", "BTCUSDT"),
            StaticField::colour("tint", "Tint", "{plugin/acme.exchange/tint}"),
            StaticField::line_style_token("dash", "Dash", "{plugin/acme.exchange/dash}"),
        ],
    ),
    StaticGroup::style(
        "Style",
        &[StaticField::colour(
            "style_tint",
            "Style tint",
            "{plugin/acme.exchange/style_tint}",
        )],
    ),
]);

#[test]
fn check_entry_for_accepts_own_plugin_tokens() {
    let schema = STYLED_INPUTS.to_schema();
    let own_entry = entry(
        Settings::new()
            .with("symbol", "ETHUSDT")
            .with("tint", "{plugin/acme.exchange/alt}"),
        vec![Timeframe {
            count: 5,
            unit: TimeUnit::Minutes,
            settings: Settings::new().with("dash", "{plugin/acme.exchange/dash2}"),
        }],
    );
    assert_eq!(
        check_entry_for(&schema, &own_entry, Some("acme.exchange")),
        Ok(()),
        "entry and timeframe own-plugin tokens pass"
    );
    assert_eq!(
        check_entry(&schema, &own_entry),
        Err(InvalidEntry {
            invalid: vec![
                InvalidValue {
                    name: "tint".into(),
                    problem: ValueProblem::Invalid(Problem::NotAColour),
                },
                InvalidValue {
                    name: "dash".into(),
                    problem: ValueProblem::Invalid(Problem::NotALineStyle),
                },
            ],
        }),
        "check_entry without plugin id refuses plugin tokens"
    );
}

#[test]
fn check_entry_for_refuses_foreign_plugin_tokens_and_style_fields() {
    let schema = STYLED_INPUTS.to_schema();
    let foreign_entry = entry(
        Settings::new()
            .with("tint", "{plugin/other.plug/alt}")
            .with("style_tint", "{plugin/acme.exchange/style_tint}"),
        vec![Timeframe {
            count: 1,
            unit: TimeUnit::Minutes,
            settings: Settings::new().with("dash", "{plugin/other.plug/dash}"),
        }],
    );
    assert_eq!(
        check_entry_for(&schema, &foreign_entry, Some("acme.exchange")),
        Err(InvalidEntry {
            invalid: vec![
                InvalidValue {
                    name: "style_tint".into(),
                    problem: ValueProblem::NotAnInput,
                },
                InvalidValue {
                    name: "tint".into(),
                    problem: ValueProblem::Invalid(Problem::NotAColour),
                },
                InvalidValue {
                    name: "dash".into(),
                    problem: ValueProblem::Invalid(Problem::NotALineStyle),
                },
            ],
        }),
        "foreign plugin tokens fail validation and style fields are still NotAnInput"
    );
}

#[test]
fn catalog_logs_carry_the_step_time_during_update_and_none_during_open() {
    let manifest = Manifest {
        id: "test.exchange".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        ..Manifest::BLANK
    };
    let logs = Logs::new();
    let services = HostServices::new(logs.clone(), Grants::new(&manifest, &[])).for_catalog();
    let link = services.link();
    let mut test_plugin = plugin(&[source(), no_ports(), changes(1)], services);
    let log = |message| {
        HostRequest::Log {
            level: LogLevel::Info,
            message,
        }
        .encode()
        .unwrap()
    };
    test_plugin.host_calls = [
        vec![log("probe-init")],
        vec![log("init-catalog")],
        vec![log("update-40")],
        vec![log("before-trap")],
    ]
    .into();
    let mut catalog = PluginCatalog::open(test_plugin, b"", FUEL, 3, link.clone()).unwrap();
    assert_eq!(link.step_time(), None, "open leaves no step time");
    catalog.update(Timestamp(40)).unwrap();
    assert_eq!(link.step_time(), None, "update clears its step time");
    assert!(
        catalog.update(Timestamp(41)).is_err(),
        "no response left traps"
    );
    assert_eq!(link.step_time(), None, "trapping update clears step time");

    let entry = |message: &str, step| LogLine {
        level: LogLevel::Info,
        message: message.into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    };
    assert_eq!(
        logs.take(),
        [
            entry("probe-init", None),
            entry("init-catalog", None),
            entry("update-40", Some(Timestamp(40))),
            entry("before-trap", Some(Timestamp(41))),
            LogLine {
                level: LogLevel::Error,
                author: LogAuthor::Host,
                ..entry("Stopped: crashed", None)
            },
        ]
    );
}

#[test]
fn check_input_values_lists_each_value_that_doesnt_fit_an_input() {
    let schema = STYLED_INPUTS.to_schema();
    let fits = Settings::new().with("tint", "{plugin/acme.exchange/alt}");
    assert_eq!(
        check_input_values(&schema, &fits, Some("acme.exchange")),
        Vec::new(),
        "an input with the plugin's own token fits"
    );
    let unfit = Settings::new()
        .with("style_tint", "{plugin/acme.exchange/style_tint}")
        .with("nothing", 1_i64);
    assert_eq!(
        check_input_values(&schema, &unfit, Some("acme.exchange")),
        vec![
            InvalidValue {
                name: "nothing".into(),
                problem: ValueProblem::Invalid(Problem::Unknown),
            },
            InvalidValue {
                name: "style_tint".into(),
                problem: ValueProblem::NotAnInput,
            },
        ],
        "a style field and a field the schema lacks don't fit"
    );
}
