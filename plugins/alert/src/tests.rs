//! T9, the alert test of DESIGN §10: MA-cross orders fire the alert plugin on wasmtime, which
//! logs each one, publishes it on the bus and posts it to a webhook on a host the user named
//! (ADR 0029).

use achart_sdk::SettingsCodec;
use std::cell::RefCell;
use std::rc::Rc;

use achart_host_wasmtime::testing::{
    CannedNet, Delivered, HttpResponse, LogLine, NodeLink, Permission, TestHost, plugin_node_in,
    read_settings_schema,
};
use achart_indicators::Sma;
use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnMeta, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Licence,
    LicenceRule, Node, NodeDescription, NodeError, NodeId, Recompute, Recomputed, Schema,
    Timestamp,
};
use achart_sdk::host::bus::{ALERT, Alert, TopicMessage};
use achart_sdk::host::{HttpMethod, LogLevel};
use achart_sources::RandomWalk;
use achart_trading::MaCross;

const FUEL: u64 = 10_000_000;

const STEPS: i64 = 300;

/// A minute, in nanoseconds.
const MINUTE: i64 = 60_000_000_000;

/// The webhook the alerts go to.
const WEBHOOK: &str = "https://hooks.example.com/alert";

/// What the user approves: the webhook's host, which the plugin asks the user to name, and
/// publishing alerts.
fn approved_with_host() -> Vec<Permission> {
    vec![
        Permission::Net(vec!["hooks.example.com".into()]),
        bus_approval(),
    ]
}

fn bus_approval() -> Permission {
    Permission::Bus {
        publish: vec![ALERT.into()],
        subscribe: Vec::new(),
    }
}

/// A host whose user approved `approved`, and whose webhook answers 204.
fn host(approved: Vec<Permission>) -> TestHost {
    let mut net = CannedNet::new();
    net.respond(WEBHOOK, Ok(response(204)));
    TestHost {
        net: Rc::new(RefCell::new(net)),
        approved: Some(approved),
        ..TestHost::default()
    }
}

fn response(status: u16) -> HttpResponse {
    HttpResponse {
        status,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// The alert plugin as a node in `host`, with `settings`.
fn alert_node(host: &TestHost, settings: &Settings) -> (Box<dyn Node>, NodeLink) {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let (node, link) = plugin_node_in(host, &wasm, &settings.encode().unwrap(), FUEL).unwrap();
    assert!(node.journaled(), "a plugin with permissions is journaled");
    assert!(node.outputs().is_empty(), "a sink has no outputs");
    assert_eq!(
        node.inputs(),
        [Schema {
            columns: Vec::new(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }],
        "any dataset keyed by time"
    );
    (node, link)
}

/// Settings that say each order's quantity and post it to `webhook`.
fn settings(webhook: &str) -> Settings {
    Settings::new()
        .with("text", "order {quantity}")
        .with("webhook", webhook)
}

/// A random walk, two SMAs and the MA-cross strategy, whose orders feed the alert plugin.
struct Run {
    graph: Graph,
    walk: NodeId,
    strategy: NodeId,
    alert: NodeId,
    link: NodeLink,
}

impl Run {
    fn new(host: &TestHost) -> Self {
        let mut graph = Graph::with_seed(9);
        let walk = graph.add_node(
            Box::new(RandomWalk::new(100.0, 0.02).unwrap()),
            describe("random_walk"),
        );
        let fast = graph.add_node(Box::new(Sma::new("close", 5).unwrap()), describe("fast"));
        let slow = graph.add_node(Box::new(Sma::new("close", 20).unwrap()), describe("slow"));
        let strategy = graph.add_node(
            Box::new(MaCross::new("sma", "sma", 1.0).unwrap()),
            describe("ma_cross"),
        );
        let (node, link) = alert_node(host, &settings(WEBHOOK));
        let alert = graph.add_node(node, describe("achart.alert"));
        for (from, to) in [
            (walk.output(0), fast.input(0)),
            (walk.output(0), slow.input(0)),
            (fast.output(0), strategy.input(0)),
            (slow.output(0), strategy.input(1)),
            (strategy.output(0), alert.input(0)),
        ] {
            graph.connect(from, to).unwrap();
        }
        Self {
            graph,
            walk,
            strategy,
            alert,
            link,
        }
    }

    /// Runs every step, delivering the bus and waking the alert node for its results after
    /// each, as an app does.
    fn run(&mut self, host: &TestHost) {
        for step in 0..STEPS {
            self.graph.wake(self.walk);
            if self.link.has_results() {
                self.graph.wake(self.alert);
            }
            self.graph.step(Timestamp(step * MINUTE)).unwrap();
            let _unreached = host.bus.deliver();
        }
    }

    /// The strategy's orders, as the alerts they should fire.
    fn expected_alerts(&self) -> Vec<Alert> {
        let orders = self.graph.output(self.strategy.output(0)).unwrap();
        let (Some(ColumnValues::Timestamp(times)), Some(ColumnValues::F64(quantities))) = (
            orders.column("time").map(|column| &column.values),
            orders.column("quantity").map(|column| &column.values),
        ) else {
            panic!("orders have a time and a quantity");
        };
        times
            .iter()
            .zip(quantities)
            .map(|(&time, quantity)| Alert {
                time,
                text: format!("order {quantity}"),
            })
            .collect()
    }
}

/// The alerts the bus delivered, each of which carries the licence of the orders' rows: they
/// allow everything.
fn decode_all(delivered: &[Delivered]) -> Vec<Alert> {
    delivered
        .iter()
        .map(|delivered| {
            assert_eq!(delivered.licence, Licence::default());
            Alert::decode(&delivered.message).unwrap()
        })
        .collect()
}

fn lines_at(lines: &[LogLine], level: LogLevel) -> Vec<String> {
    lines
        .iter()
        .filter(|line| line.level == level)
        .map(|line| line.message.clone())
        .collect()
}

#[test]
fn each_order_fires_an_alert_on_the_log_the_bus_and_the_webhook() {
    let host = host(approved_with_host());
    let alerts = host.bus.listen(ALERT);
    let mut run = Run::new(&host);
    run.run(&host);

    let expected = run.expected_alerts();
    assert!(
        expected.len() >= 2,
        "the walk crosses at least twice: {expected:?}"
    );
    assert_eq!(decode_all(&alerts.take()), expected, "the bus");

    let lines = host.logs.take();
    let texts: Vec<String> = expected.iter().map(|alert| alert.text.clone()).collect();
    assert_eq!(lines_at(&lines, LogLevel::Info), texts, "the log");
    assert_eq!(lines_at(&lines, LogLevel::Warn), Vec::<String>::new());

    let net = host.net.borrow();
    let sent = net.sent();
    assert_eq!(sent.len(), expected.len(), "one post per alert");
    for ((plugin, request), alert) in sent.iter().zip(&expected) {
        assert_eq!(plugin, "achart.alert");
        assert_eq!(request.method, HttpMethod::Post);
        assert_eq!(request.url.to_string(), WEBHOOK);
        assert_eq!(
            request.headers,
            [("content-type".to_owned(), "application/json".to_owned())]
        );
        let body = format!(r#"{{"time":{},"text":"{}"}}"#, alert.time.0, alert.text);
        assert_eq!(String::from_utf8_lossy(&request.body), body);
    }
}

#[test]
fn without_a_named_host_the_webhook_is_refused_and_the_rest_goes_on() {
    let host = host(vec![bus_approval()]);
    let alerts = host.bus.listen(ALERT);
    let mut run = Run::new(&host);
    run.run(&host);

    let expected = run.expected_alerts();
    assert!(!expected.is_empty());
    assert_eq!(decode_all(&alerts.take()), expected, "the bus");
    assert!(host.net.borrow().sent().is_empty(), "no request left");
    let warnings = lines_at(&host.logs.take(), LogLevel::Warn);
    assert_eq!(warnings.len(), expected.len(), "a warning per alert");
    assert!(
        warnings
            .iter()
            .all(|warning| warning.starts_with("couldn't post the alert: ")
                && warning.contains("hooks.example.com")),
        "{warnings:?}"
    );
}

#[test]
fn without_the_bus_the_alert_is_logged_and_posted() {
    let host = host(vec![Permission::Net(vec!["hooks.example.com".into()])]);
    let alerts = host.bus.listen(ALERT);
    let mut run = Run::new(&host);
    run.run(&host);

    let expected = run.expected_alerts();
    assert!(alerts.take().is_empty(), "nothing on the bus");
    assert_eq!(host.net.borrow().sent().len(), expected.len());
    let warnings = lines_at(&host.logs.take(), LogLevel::Warn);
    let refused = "couldn't publish the alert: the plugin wasn't granted the bus permission to \
                   publish on `alert`";
    assert_eq!(warnings.len(), expected.len(), "{warnings:?}");
    assert!(
        warnings.iter().all(|warning| warning == refused),
        "{warnings:?}"
    );
}

/// A source that sends the next batch of changes each time it updates.
#[derive(Debug)]
struct Script {
    batches: Vec<Vec<Change>>,
}

impl Node for Script {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![rows(&[], &[]).schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let batch = if self.batches.is_empty() {
            Vec::new()
        } else {
            self.batches.remove(0)
        };
        Ok(vec![batch])
    }
}

fn rows(times: &[i64], quantities: &[f64]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("quantity", ColumnValues::F64(quantities.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

/// The script feeding the alert plugin with `settings` in `host`, run one step per batch.
/// Returns the step errors.
fn run_script(host: &TestHost, settings: &Settings, batches: Vec<Vec<Change>>) -> Vec<String> {
    run_script_through(host, settings, batches, None)
}

/// [`run_script`], with an optional `middle` node between the script and the alert plugin.
fn run_script_through(
    host: &TestHost,
    settings: &Settings,
    batches: Vec<Vec<Change>>,
    middle: Option<Box<dyn Node>>,
) -> Vec<String> {
    let steps = batches.len() + 1;
    let mut graph = Graph::with_seed(1);
    let source = graph.add_node(Box::new(Script { batches }), describe("script"));
    let feed = match middle {
        Some(node) => {
            let middle_id = graph.add_node(node, describe("middle"));
            graph.connect(source.output(0), middle_id.input(0)).unwrap();
            middle_id
        }
        None => source,
    };
    let (node, link) = alert_node(host, settings);
    let alert = graph.add_node(node, describe("achart.alert"));
    graph.connect(feed.output(0), alert.input(0)).unwrap();
    let mut errors = Vec::new();
    for step in (0..).take(steps) {
        graph.wake(source);
        if link.has_results() {
            graph.wake(alert);
        }
        if let Err(failed) = graph.step(Timestamp(step)) {
            errors.extend(failed.iter().map(ToString::to_string));
        }
        let _unreached = host.bus.deliver();
    }
    errors
}

#[test]
fn only_appended_rows_fire_and_a_failed_post_is_logged() {
    let host = host(approved_with_host());
    host.net.borrow_mut().respond(WEBHOOK, Ok(response(500)));
    let alerts = host.bus.listen(ALERT);
    let batches = vec![
        vec![Change::Reset(rows(&[1, 2], &[1.0, -1.0]))],
        vec![Change::Append(rows(&[3], &[2.0]))],
        vec![Change::UpdateLast(rows(&[3], &[3.0]))],
        vec![Change::Revise {
            rows: 0..3,
            with: rows(&[1], &[4.0]),
        }],
        // Older rows loaded for the chart.
        vec![Change::Revise {
            rows: 0..0,
            with: rows(&[0], &[5.0]),
        }],
    ];
    let errors = run_script(&host, &settings(WEBHOOK), batches);
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(
        decode_all(&alerts.take()),
        [Alert {
            time: Timestamp(3),
            text: "order 2".into()
        }],
        "only the appended row, not the reset, the update, the revision or the older row"
    );
    let warnings = lines_at(&host.logs.take(), LogLevel::Warn);
    assert_eq!(warnings, ["the webhook answered the alert with 500"]);
}

/// Passes its input on whole, as a [`Recomputed`] node does with any computation.
#[derive(Debug)]
struct Whole;

impl Recompute for Whole {
    fn inputs(&self) -> Vec<Schema> {
        vec![rows(&[], &[]).schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![rows(&[], &[]).schema()]
    }

    fn recompute(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        Ok(inputs.iter().map(|&input| input.clone()).collect())
    }
}

#[test]
fn older_rows_reaching_an_empty_input_fire_nothing() {
    let host = host(approved_with_host());
    let alerts = host.bus.listen(ALERT);
    let batches = vec![
        vec![Change::Reset(rows(&[], &[]))],
        // Older rows, which a source sends as a revise at row 0. `Recomputed` sends them on as
        // an append, since what it had sent is empty, and the graph makes that a revise.
        vec![Change::Revise {
            rows: 0..0,
            with: rows(&[1, 2], &[1.0, 2.0]),
        }],
        vec![Change::Append(rows(&[5], &[3.0]))],
    ];
    let errors = run_script_through(
        &host,
        &settings(""),
        batches,
        Some(Box::new(Recomputed::new(Whole))),
    );
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(
        decode_all(&alerts.take()),
        [Alert {
            time: Timestamp(5),
            text: "order 3".into()
        }],
        "only the live row after the history fires"
    );
}

#[test]
fn a_bar_that_starts_as_the_last_one_ends_fires_after_an_sma() {
    let host = host(approved_with_host());
    let alerts = host.bus.listen(ALERT);
    let batches = vec![
        vec![Change::Reset(rows(&[1, 2, 3], &[2.0, 4.0, 8.0]))],
        // The forming bar ends unchanged and the next one starts, in one step. The SMA resends
        // its last average and appends the new one, which must still fire.
        vec![
            Change::UpdateLast(rows(&[3], &[8.0])),
            Change::Append(rows(&[4], &[2.0])),
        ],
        // The same with a last bar that changed.
        vec![
            Change::UpdateLast(rows(&[4], &[4.0])),
            Change::Append(rows(&[5], &[6.0])),
        ],
    ];
    let settings = Settings::new()
        .with("text", "average {sma}")
        .with("webhook", "");
    let sma = Sma::new("quantity", 2).unwrap();
    let errors = run_script_through(&host, &settings, batches, Some(Box::new(sma)));
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(
        decode_all(&alerts.take()),
        [
            Alert {
                time: Timestamp(4),
                text: "average 5".into()
            },
            Alert {
                time: Timestamp(5),
                text: "average 5".into()
            },
        ],
        "each new bar's average, and not the updated ones"
    );
}

#[test]
fn an_empty_webhook_posts_nothing() {
    let host = host(approved_with_host());
    let batches = vec![
        vec![Change::Reset(rows(&[], &[]))],
        vec![Change::Append(rows(&[1], &[1.0]))],
    ];
    let errors = run_script(&host, &settings(""), batches);
    assert_eq!(errors, Vec::<String>::new());
    assert!(host.net.borrow().sent().is_empty());
    let lines = host.logs.take();
    assert_eq!(lines_at(&lines, LogLevel::Info), ["order 1"]);
    assert_eq!(
        lines_at(&lines, LogLevel::Warn),
        Vec::<String>::new(),
        "no request was tried"
    );
}

#[test]
fn a_text_naming_a_missing_column_fails_the_update() {
    let host = host(approved_with_host());
    let batches = vec![
        vec![Change::Reset(rows(&[], &[]))],
        vec![Change::Append(rows(&[1], &[1.0]))],
    ];
    let settings = Settings::new().with("text", "{price}").with("webhook", "");
    let errors = run_script(&host, &settings, batches);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("the input has no column `price`"),
        "{errors:?}"
    );
}

#[test]
fn bad_settings_are_refused() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    for (settings, error) in [
        (Settings::new(), "the setting `text` is missing"),
        (settings("").with("text", "{a"), "without a `}`"),
        (
            Settings::new().with("text", "hi").with("webhook", 1_i64),
            "`webhook` must be a str",
        ),
    ] {
        let Err(refusal) = plugin_node_in(
            &TestHost::default(),
            &wasm,
            &settings.encode().unwrap(),
            FUEL,
        ) else {
            panic!("{settings:?} was accepted");
        };
        assert!(refusal.message.contains(error), "{refusal:?}");
    }
}

/// `rows` whose quantities have `licence`.
fn licensed_rows(times: &[i64], quantities: &[f64], licence: Licence) -> Dataset {
    let meta = ColumnMeta {
        licence,
        ..ColumnMeta::default()
    };
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("quantity", ColumnValues::F64(quantities.to_vec())).with_meta(meta),
        ],
        Some("time"),
    )
    .unwrap()
}

const NO_REDISTRIBUTION: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

/// The warning the plugin logs when the host refuses its post for the licence.
const LICENCE_REFUSAL: &str = "couldn't post the alert: the node has read rows whose licence \
    forbids sending them outside the app";

#[test]
fn alerts_from_licensed_rows_stay_in_the_app() {
    let host = host(approved_with_host());
    let alerts = host.bus.listen(ALERT);
    let batches = vec![
        vec![Change::Reset(licensed_rows(&[], &[], NO_REDISTRIBUTION))],
        vec![Change::Append(licensed_rows(
            &[1],
            &[1.0],
            NO_REDISTRIBUTION,
        ))],
    ];
    let errors = run_script(&host, &settings(WEBHOOK), batches);
    assert_eq!(errors, Vec::<String>::new());
    let delivered = alerts.take();
    assert_eq!(
        delivered
            .iter()
            .map(|delivered| delivered.licence)
            .collect::<Vec<_>>(),
        [NO_REDISTRIBUTION],
        "the alert reaches the app, carrying the rows' licence"
    );
    assert!(host.net.borrow().sent().is_empty(), "nothing left the app");
    let warnings = lines_at(&host.logs.take(), LogLevel::Warn);
    assert_eq!(warnings, [LICENCE_REFUSAL]);
}

/// Copies its input with the metadata dropped, as a node that computes new columns from
/// licensed ones does. Its ports take and give the schema of [`rows`].
#[derive(Debug)]
struct Strip;

impl Recompute for Strip {
    fn inputs(&self) -> Vec<Schema> {
        vec![rows(&[], &[]).schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![rows(&[], &[]).schema()]
    }

    fn recompute(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        Ok(inputs
            .iter()
            .map(|&input| {
                let columns = input
                    .columns()
                    .iter()
                    .map(|column| Column::new(column.name.clone(), column.values.clone()))
                    .collect();
                Dataset::new(columns, Some("time")).unwrap()
            })
            .collect())
    }
}

/// Runs the script through [`Strip`] into the alert plugin, with rows that have `licence`.
/// The alert plugin's input carries no licence because Strip dropped it, so only the graph's
/// record of what Strip read tells the host. Returns the step errors.
fn run_licensed_through_strip(host: &TestHost, licence: Licence) -> Vec<String> {
    let batches = vec![
        vec![Change::Reset(licensed_rows(&[], &[], licence))],
        vec![Change::Append(licensed_rows(&[1], &[1.0], licence))],
    ];
    run_script_through(
        host,
        &settings(WEBHOOK),
        batches,
        Some(Box::new(Recomputed::new(Strip))),
    )
}

#[test]
fn a_redistribute_ban_read_upstream_blocks_the_post() {
    let host = host(approved_with_host());
    let errors = run_licensed_through_strip(&host, NO_REDISTRIBUTION);
    assert_eq!(errors, Vec::<String>::new());
    assert!(host.net.borrow().sent().is_empty(), "nothing left the app");
    let warnings = lines_at(&host.logs.take(), LogLevel::Warn);
    assert_eq!(warnings, [LICENCE_REFUSAL]);
}

#[test]
fn an_export_ban_read_upstream_lets_the_post_through() {
    let host = host(approved_with_host());
    let alerts = host.bus.listen(ALERT);
    let errors = run_licensed_through_strip(&host, NO_EXPORT);
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(
        host.net.borrow().sent().len(),
        1,
        "the webhook got the alert"
    );
    let delivered = alerts.take();
    assert_eq!(
        delivered
            .iter()
            .map(|delivered| (
                Alert::decode(&delivered.message).unwrap(),
                delivered.licence
            ))
            .collect::<Vec<_>>(),
        [(
            Alert {
                time: Timestamp(1),
                text: "order 1".into()
            },
            NO_EXPORT
        )],
        "the bus got the alert, carrying the licence read upstream"
    );
    let lines = host.logs.take();
    assert_eq!(lines_at(&lines, LogLevel::Info), ["order 1"]);
    assert_eq!(lines_at(&lines, LogLevel::Warn), Vec::<String>::new());
}

#[test]
fn the_schema_marks_webhook_local_and_text_not_local() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let schema = read_settings_schema(&wasm)
        .expect("alert schema decodes")
        .expect("alert declares a settings schema");
    let text = schema.field("text").expect("text field");
    let webhook = schema.field("webhook").expect("webhook field");
    assert!(!text.local, "alert text is shared");
    assert!(webhook.local, "alert webhook stays local");
}
