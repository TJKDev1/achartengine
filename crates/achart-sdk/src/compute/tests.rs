use achart_abi::manifest::Orders;
use achart_abi::{
    ABI_VERSION, CallResult, Request, Response, Settings, SettingsCodec, encode_init,
    encode_init_catalog, encode_init_palette, encode_init_quotes, encode_outputs_for,
    encode_update,
};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Rng, Schema, Timestamp, Validity,
};

use super::ComputePlugin;

/// A node with two inputs that reports what it was given: the row count of each input, the
/// time, whether it starts over, and one number drawn from its generator. Its output schemas,
/// given its inputs', are those inputs' in reverse order, which only `outputs_for` can say.
#[derive(Debug)]
struct Probe;

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema("x"), schema("y")]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![report(&[]).schema()]
    }

    fn input_is_optional(&self, port: usize) -> bool {
        port == 1
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.iter().rev().cloned().collect()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut values: Vec<i64> = inputs
            .iter()
            .map(|input| i64::try_from(input.dataset.row_count()).unwrap())
            .collect();
        values.push(context.now().0);
        values.push(context.starting_over().into());
        values.push(context.rng().next_u64().cast_signed());
        Ok(vec![vec![Change::Reset(report(&values))]])
    }
}

fn schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    }
}

fn report(values: &[i64]) -> Dataset {
    Dataset::new(
        vec![Column::new("value", ColumnValues::I64(values.to_vec()))],
        None,
    )
    .unwrap()
}

fn values(column: &str, values: &[f64]) -> Dataset {
    Dataset::new(
        vec![Column::new(column, ColumnValues::F64(values.to_vec()))],
        None,
    )
    .unwrap()
}

/// Builds a [`Probe`], unless the setting `no` is true.
fn make(settings: &Settings) -> Result<Probe, String> {
    // A `no` that isn't a bool gets the getter's error, which one of the Init cases checks.
    if settings.get("no").is_some() && settings.bool("no")? {
        return Err("the settings say no".into());
    }
    Ok(Probe)
}

/// An Init request with `settings`.
fn init(settings: &Settings) -> Vec<u8> {
    encode_init(&settings.encode().unwrap(), None).unwrap()
}

fn answer(plugin: &mut ComputePlugin, request: &[u8]) -> Response {
    Response::decode(&plugin.answer(request)).unwrap()
}

fn initialized() -> ComputePlugin {
    let mut plugin = ComputePlugin::new(make);
    answer(&mut plugin, &init(&Settings::new()));
    plugin
}

fn update(plugin: &mut ComputePlugin, rng: &Rng, inputs: &[&[Change]]) -> Response {
    let mut rng = rng.clone();
    let mut context = Context::new(Timestamp(9), &mut rng, true);
    answer(plugin, &encode_update(&mut context, inputs, &[]).unwrap())
}

fn error(message: &str) -> Response {
    Response::Error(message.into())
}

#[test]
fn init_builds_the_node_and_answers_with_its_ports() {
    let mut plugin = ComputePlugin::new(make);
    assert_eq!(
        answer(&mut plugin, &init(&Settings::new())),
        Response::Ports {
            inputs: vec![schema("x"), schema("y")],
            outputs: vec![report(&[]).schema()],
            optional_inputs: vec![1],
        }
    );
}

#[test]
fn init_refuses_what_make_refuses_and_other_abi_versions() {
    let other_version = Request::Init {
        abi_version: ABI_VERSION + 1,
        settings: Settings::new().encode().unwrap(),
        orders: None,
    };
    let cases = [
        (
            "make's error",
            init(&Settings::new().with("no", true)),
            "the settings say no".into(),
        ),
        (
            "a getter's error",
            init(&Settings::new().with("no", 1_i64)),
            "the setting `no` must be a bool".into(),
        ),
        (
            "settings that don't decode",
            encode_init(b"", None).unwrap(),
            "couldn't decode the settings: expected settings: a map at byte 0".into(),
        ),
        (
            "another ABI version",
            other_version.encode().unwrap(),
            format!(
                "built for ABI version {ABI_VERSION}, but the host speaks {}",
                ABI_VERSION + 1
            ),
        ),
        (
            "not a request",
            vec![0xc1],
            "couldn't decode the request: expected a request: an array at byte 0".into(),
        ),
    ];
    for (case, request, message) in cases {
        let mut plugin = ComputePlugin::new(make);
        assert_eq!(answer(&mut plugin, &request), error(&message), "{case}");
    }
}

#[test]
fn updates_keep_a_copy_of_each_input_and_pass_the_context_on() {
    let mut plugin = initialized();
    let rng = Rng::new(5);
    let resets = [
        Change::Reset(values("x", &[1.0, 2.0])),
        Change::Reset(values("y", &[3.0])),
    ];
    let mut drawn = rng.clone();
    let first = drawn.next_u64().cast_signed();
    assert_eq!(
        update(&mut plugin, &rng, &[&resets[..1], &resets[1..]]),
        Response::Changes {
            outputs: vec![vec![Change::Reset(report(&[2, 1, 9, 1, first]))]],
            rng: drawn.clone(),
            update_again: false,
        },
        "the node gets both inputs, the time and the host's generator, and the plugin sends \
         the generator back after the draw"
    );

    let append = [Change::Append(values("y", &[4.0, 5.0]))];
    let second = drawn.clone().next_u64().cast_signed();
    let Response::Changes { outputs, .. } = update(&mut plugin, &drawn, &[&[], &append]) else {
        panic!("the second update gets changes");
    };
    assert_eq!(
        outputs,
        [[Change::Reset(report(&[2, 3, 9, 1, second]))]],
        "the plugin applied the append to its copy of `y` and kept `x`"
    );
}

#[test]
fn updates_fail_without_init_a_first_reset_or_the_right_inputs() {
    let rng = Rng::new(0);
    let reset = [Change::Reset(values("x", &[1.0]))];
    let append = [Change::Append(values("y", &[1.0]))];
    let cases: [(&str, ComputePlugin, &[&[Change]], &str); 4] = [
        (
            "no Init",
            ComputePlugin::new(make),
            &[&reset, &reset],
            "Update came before Init",
        ),
        (
            "one input of two",
            initialized(),
            &[&reset],
            "the node has 2 inputs, but the update has changes for 1",
        ),
        (
            "an append first",
            initialized(),
            &[&reset, &append],
            "input 1: the first change must be a reset",
        ),
        (
            "no changes at all on an input",
            initialized(),
            &[&reset, &[]],
            "input 1 has had no reset",
        ),
    ];
    for (case, mut plugin, inputs, message) in cases {
        assert_eq!(update(&mut plugin, &rng, inputs), error(message), "{case}");
    }
}

#[test]
fn outputs_for_answers_with_the_nodes_outputs_for() {
    let mut plugin = initialized();
    let inputs = [schema("a"), schema("b")];
    assert_eq!(
        answer(&mut plugin, &encode_outputs_for(&inputs).unwrap()),
        Response::Outputs(vec![schema("b"), schema("a")])
    );
}

#[test]
fn outputs_for_fails_before_init() {
    let mut plugin = ComputePlugin::new(make);
    assert_eq!(
        answer(&mut plugin, &encode_outputs_for(&[]).unwrap()),
        error("OutputsFor came before Init")
    );
}

#[test]
fn a_compute_plugin_refuses_the_tool_messages() {
    let mut plugin = initialized();
    let request = Request::Draw {
        state: Vec::new(),
        frame: achart_view::Frame {
            x: achart_view::XScale::Time(
                achart_view::TimeScale::new(
                    Timestamp(0),
                    Timestamp(1),
                    achart_view::Span::new(0.0, 1.0),
                )
                .unwrap(),
            ),
            y: achart_view::YScale::Linear(
                achart_view::LinearScale::new(
                    achart_view::Span::new(0.0, 1.0),
                    achart_view::Span::new(0.0, 1.0),
                )
                .unwrap(),
            ),
        },
        look: achart_tools::Look::Plain,
    };
    assert_eq!(
        answer(&mut plugin, &request.encode().unwrap()),
        error("a compute plugin doesn't answer the tool messages")
    );
}

#[test]
fn debug_output_shows_the_node_and_inputs() {
    assert_eq!(
        format!("{:?}", initialized()),
        "ComputePlugin { node: Some(Probe), inputs: [None, None], .. }"
    );
}

/// A node that sends its one input back.
#[derive(Debug)]
struct Echo;

impl Node for Echo {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema("x")]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema("x")]
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let echoed = inputs
            .iter()
            .map(|input| Change::Reset(input.dataset.clone()));
        Ok(vec![echoed.collect()])
    }
}

/// A dataset with one `f64` column `x`, missing where `values` has `None`.
fn gaps(values: &[Option<f64>]) -> Dataset {
    let column = Column::with_validity(
        "x",
        ColumnValues::F64(values.iter().map(|value| value.unwrap_or(0.0)).collect()),
        Validity::from_bools(values.iter().map(Option::is_some)),
    );
    Dataset::new(vec![column], None).unwrap()
}

#[test]
fn missing_values_reach_the_node_and_come_back() {
    let mut plugin = ComputePlugin::new(|_| Ok(Echo));
    answer(&mut plugin, &init(&Settings::new()));
    let rng = Rng::new(0);
    let reset = [Change::Reset(gaps(&[Some(1.0), None]))];
    let Response::Changes { outputs, .. } = update(&mut plugin, &rng, &[&reset]) else {
        panic!("the reset gets changes");
    };
    assert_eq!(outputs, [reset], "the bitmap crossed both ways");
    let append = [Change::Append(gaps(&[None, Some(4.0)]))];
    let Response::Changes { outputs, .. } = update(&mut plugin, &rng, &[&append]) else {
        panic!("the append gets changes");
    };
    assert_eq!(
        outputs,
        [[Change::Reset(gaps(&[Some(1.0), None, None, Some(4.0)]))]],
        "the plugin's copy of the input keeps the missing rows of both changes"
    );
}

#[test]
fn a_result_no_call_waits_for_is_refused() {
    let mut plugin = initialized();
    let results = [CallResult {
        id: 4,
        outcome: Ok(Vec::new()),
    }];
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(9), &mut rng, true);
    let request = encode_update(&mut context, &[&[], &[]], &results);
    assert_eq!(
        answer(&mut plugin, &request.unwrap()),
        error("no host call is waiting for result 4"),
        "no call is pending, so no result is expected"
    );
}

/// Builds a [`Probe`] only for a plugin granted live orders.
fn live_only(_: &Settings) -> Result<Probe, String> {
    match crate::host::orders() {
        Some(Orders::Live) => Ok(Probe),
        granted => Err(format!("granted {granted:?}")),
    }
}

#[test]
fn the_node_can_read_its_granted_orders_when_it_is_built() {
    let settings = Settings::new().encode().unwrap();
    let cases = [
        (None, error("granted None")),
        (Some(Orders::Paper), error("granted Some(Paper)")),
        (
            Some(Orders::Live),
            Response::Ports {
                inputs: vec![schema("x"), schema("y")],
                outputs: vec![report(&[]).schema()],
                optional_inputs: vec![1],
            },
        ),
    ];
    for (orders, expected) in cases {
        let mut plugin = ComputePlugin::new(live_only);
        let request = encode_init(&settings, orders).unwrap();
        assert_eq!(answer(&mut plugin, &request), expected, "{orders:?}");
    }
}

#[test]
fn an_init_for_another_abi_version_grants_nothing() {
    let refused = Request::Init {
        abi_version: ABI_VERSION + 1,
        settings: Settings::new().encode().unwrap(),
        orders: Some(Orders::Live),
    };
    answer(&mut ComputePlugin::new(make), &refused.encode().unwrap());
    assert_eq!(crate::host::orders(), None);
}

/// A source that outputs the time [`Context::load_older`] gives, or nothing.
#[derive(Debug)]
struct Older;

impl Node for Older {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![report(&[]).schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let asked: Vec<i64> = context
            .load_older()
            .map(|from| from.0)
            .into_iter()
            .collect();
        Ok(vec![vec![Change::Reset(report(&asked))]])
    }
}

#[test]
fn the_node_reads_the_time_to_load_older_rows_from() {
    let mut plugin = ComputePlugin::new(|_: &Settings| Ok(Older));
    answer(&mut plugin, &init(&Settings::new()));
    for (load_older, expected, case) in [
        (
            Some(Timestamp(-4)),
            report(&[-4]),
            "the time the host asked for",
        ),
        (None, report(&[]), "no request"),
    ] {
        let mut rng = Rng::new(1);
        let mut context = Context::new(Timestamp(9), &mut rng, false);
        if let Some(from) = load_older {
            context = context.with_load_older(from);
        }
        let request = encode_update(&mut context, &[], &[]).unwrap();
        assert_eq!(
            answer(&mut plugin, &request),
            Response::Changes {
                outputs: vec![vec![Change::Reset(expected)]],
                rng: Rng::new(1),
                update_again: false,
            },
            "{case}"
        );
    }
}

/// A catalog with no ports, whose updates fail with the `market` it was built for, so a test
/// can tell it ran and what it was built with.
#[derive(Debug)]
struct Catalog {
    market: String,
}

impl Node for Catalog {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Err(NodeError {
            message: format!("listing {}", self.market),
        })
    }
}

/// A node with one input and no outputs, which can't be a catalog either.
#[derive(Debug)]
struct Watcher;

impl Node for Watcher {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema("x")]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "`with_catalog` takes a function that can refuse the settings"
)]
fn make_watcher(_settings: &Settings) -> Result<Watcher, String> {
    Ok(Watcher)
}

fn make_catalog(settings: &Settings) -> Result<Catalog, String> {
    Ok(Catalog {
        market: settings.str("market")?.into(),
    })
}

fn init_catalog(settings: &Settings) -> Vec<u8> {
    encode_init_catalog(&settings.encode().unwrap()).unwrap()
}

#[test]
fn init_catalog_builds_the_catalog_and_updates_reach_it() {
    let mut plugin = ComputePlugin::new(make).with_catalog(make_catalog);
    assert_eq!(
        answer(
            &mut plugin,
            &init_catalog(&Settings::new().with("market", "spot"))
        ),
        Response::Ports {
            inputs: Vec::new(),
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        },
        "no ports"
    );
    assert_eq!(
        update(&mut plugin, &Rng::new(1), &[]),
        error("listing spot"),
        "the catalog updates, with no inputs"
    );

    let mut node = ComputePlugin::new(make).with_catalog(make_catalog);
    answer(&mut node, &init(&Settings::new()));
    assert_eq!(
        update(&mut node, &Rng::new(1), &[]),
        error("the node has 2 inputs, but the update has changes for 0"),
        "Init still builds the node"
    );
}

#[test]
fn init_catalog_refuses_a_plugin_without_one_and_a_catalog_with_ports() {
    let other_version = Request::InitCatalog {
        abi_version: ABI_VERSION + 1,
        settings: Settings::new().with("market", "spot").encode().unwrap(),
    };
    let cases = [
        (
            "no catalog",
            ComputePlugin::new(make),
            init_catalog(&Settings::new()),
            "the plugin has no catalog".into(),
        ),
        (
            "a catalog with ports",
            ComputePlugin::new(make).with_catalog(make),
            init_catalog(&Settings::new()),
            "a catalog has no ports".into(),
        ),
        (
            "a catalog with an input",
            ComputePlugin::new(make).with_catalog(make_watcher),
            init_catalog(&Settings::new()),
            "a catalog has no ports".into(),
        ),
        (
            "the catalog's error",
            ComputePlugin::new(make).with_catalog(make_catalog),
            init_catalog(&Settings::new()),
            "the setting `market` is missing".into(),
        ),
        (
            "settings that don't decode",
            ComputePlugin::new(make).with_catalog(make_catalog),
            encode_init_catalog(b"").unwrap(),
            "couldn't decode the settings: expected settings: a map at byte 0".into(),
        ),
        (
            "another ABI version",
            ComputePlugin::new(make).with_catalog(make_catalog),
            other_version.encode().unwrap(),
            format!(
                "built for ABI version {ABI_VERSION}, but the host speaks {}",
                ABI_VERSION + 1
            ),
        ),
    ];
    for (case, mut plugin, request, message) in cases {
        assert_eq!(answer(&mut plugin, &request), error(&message), "{case}");
        assert_eq!(
            update(&mut plugin, &Rng::new(1), &[]),
            error("Update came before Init"),
            "{case}: nothing was built"
        );
    }
}

#[test]
fn a_catalog_has_no_orders_grant() {
    let mut plugin = ComputePlugin::new(make).with_catalog(make_catalog);
    let live = encode_init(&Settings::new().encode().unwrap(), Some(Orders::Live)).unwrap();
    answer(&mut plugin, &live);
    assert_eq!(crate::host::orders(), Some(Orders::Live), "after Init");
    let spot = init_catalog(&Settings::new().with("market", "spot"));
    answer(&mut plugin, &spot);
    assert_eq!(crate::host::orders(), None, "after InitCatalog");
}

fn init_palette(settings: &Settings) -> Vec<u8> {
    encode_init_palette(&settings.encode().unwrap()).unwrap()
}

/// A palette provider with no ports, whose updates fail with its `prefix` setting so a test
/// can tell it ran and what it was built with.
#[derive(Debug)]
struct Provider {
    prefix: String,
}

impl Node for Provider {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Err(NodeError {
            message: format!("answering {}", self.prefix),
        })
    }
}

fn make_provider(settings: &Settings) -> Result<Provider, String> {
    Ok(Provider {
        prefix: settings.str("prefix")?.into(),
    })
}

/// A node with no inputs and one output, which can't be a palette provider either.
#[derive(Debug)]
struct Emits;

impl Node for Emits {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![report(&[]).schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new()])
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "`with_palette` takes a function that can refuse the settings"
)]
fn make_emits(_settings: &Settings) -> Result<Emits, String> {
    Ok(Emits)
}

#[test]
fn init_palette_builds_the_provider_and_updates_reach_it() {
    let mut plugin = ComputePlugin::new(make)
        .with_catalog(make_catalog)
        .with_palette(make_provider);
    assert_eq!(
        answer(
            &mut plugin,
            &init_palette(&Settings::new().with("prefix", "notes"))
        ),
        Response::Ports {
            inputs: Vec::new(),
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        },
        "no ports"
    );
    assert_eq!(
        update(&mut plugin, &Rng::new(1), &[]),
        error("answering notes"),
        "the palette provider updates with no inputs"
    );

    let mut catalog = ComputePlugin::new(make)
        .with_catalog(make_catalog)
        .with_palette(make_provider);
    answer(
        &mut catalog,
        &init_catalog(&Settings::new().with("market", "spot")),
    );
    assert_eq!(
        update(&mut catalog, &Rng::new(1), &[]),
        error("listing spot"),
        "InitCatalog still builds the catalog alongside a palette provider"
    );

    let mut node = ComputePlugin::new(make).with_palette(make_provider);
    answer(&mut node, &init(&Settings::new()));
    assert_eq!(
        update(&mut node, &Rng::new(1), &[]),
        error("the node has 2 inputs, but the update has changes for 0"),
        "Init still builds the node alongside a palette provider"
    );
}

#[test]
fn init_palette_refuses_missing_provider_ports_bad_settings_and_other_abi_versions() {
    let other_version = Request::InitPalette {
        abi_version: ABI_VERSION + 1,
        settings: Settings::new().with("prefix", "notes").encode().unwrap(),
    };
    let cases = [
        (
            "no palette provider",
            ComputePlugin::new(make),
            init_palette(&Settings::new()),
            "the plugin has no palette provider".into(),
        ),
        (
            "a provider with inputs and outputs",
            ComputePlugin::new(make).with_palette(make),
            init_palette(&Settings::new()),
            "a palette provider has no ports".into(),
        ),
        (
            "a provider with an input",
            ComputePlugin::new(make).with_palette(make_watcher),
            init_palette(&Settings::new()),
            "a palette provider has no ports".into(),
        ),
        (
            "a provider with an output",
            ComputePlugin::new(make).with_palette(make_emits),
            init_palette(&Settings::new()),
            "a palette provider has no ports".into(),
        ),
        (
            "the provider's error",
            ComputePlugin::new(make).with_palette(make_provider),
            init_palette(&Settings::new()),
            "the setting `prefix` is missing".into(),
        ),
        (
            "settings that don't decode",
            ComputePlugin::new(make).with_palette(make_provider),
            encode_init_palette(b"").unwrap(),
            "couldn't decode the settings: expected settings: a map at byte 0".into(),
        ),
        (
            "another ABI version",
            ComputePlugin::new(make).with_palette(make_provider),
            other_version.encode().unwrap(),
            format!(
                "built for ABI version {ABI_VERSION}, but the host speaks {}",
                ABI_VERSION + 1
            ),
        ),
    ];
    for (case, mut plugin, request, message) in cases {
        assert_eq!(answer(&mut plugin, &request), error(&message), "{case}");
        assert_eq!(
            update(&mut plugin, &Rng::new(1), &[]),
            error("Update came before Init"),
            "{case}: nothing was built"
        );
    }
}

#[test]
fn a_palette_provider_has_no_orders_grant() {
    let mut plugin = ComputePlugin::new(make).with_palette(make_provider);
    let live = encode_init(&Settings::new().encode().unwrap(), Some(Orders::Live)).unwrap();
    answer(&mut plugin, &live);
    assert_eq!(crate::host::orders(), Some(Orders::Live), "after Init");
    let notes = init_palette(&Settings::new().with("prefix", "notes"));
    answer(&mut plugin, &notes);
    assert_eq!(crate::host::orders(), None, "after InitPalette");
}

#[test]
fn a_compute_plugin_refuses_the_series_messages() {
    let mut plugin = initialized();
    let frame = achart_view::Frame {
        x: achart_view::XScale::Time(
            achart_view::TimeScale::new(
                Timestamp(0),
                Timestamp(1),
                achart_view::Span::new(0.0, 1.0),
            )
            .unwrap(),
        ),
        y: achart_view::YScale::Linear(
            achart_view::LinearScale::new(
                achart_view::Span::new(0.0, 1.0),
                achart_view::Span::new(0.0, 1.0),
            )
            .unwrap(),
        ),
    };
    for request in [
        achart_abi::encode_bind(&[0x80]).unwrap(),
        achart_abi::encode_feed::<Vec<Change>>(&[]).unwrap(),
        achart_abi::encode_draw_series(&[0x80], &frame).unwrap(),
    ] {
        assert_eq!(
            answer(&mut plugin, &request),
            error("a compute plugin doesn't answer the series messages")
        );
    }
}

/// Yields 3 rows across 3 steps, asking to update again on the first two.
#[derive(Debug, Default)]
struct ChunkedSource {
    sent: usize,
}

impl Node for ChunkedSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![report(&[]).schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let row = i64::try_from(self.sent + 1).unwrap();
        let change = if self.sent == 0 {
            Change::Reset(report(&[row]))
        } else {
            Change::Revise {
                rows: self.sent..self.sent,
                with: report(&[row]),
            }
        };
        self.sent += 1;
        if self.sent < 3 {
            context.update_again();
        }
        Ok(vec![vec![change]])
    }
}

#[test]
fn compute_plugin_carries_update_again_in_changes_response() {
    let mut plugin = ComputePlugin::new(|_: &Settings| Ok(ChunkedSource::default()));
    answer(&mut plugin, &init(&Settings::new()));
    let expected = [
        (true, true, Change::Reset(report(&[1]))),
        (
            false,
            true,
            Change::Revise {
                rows: 1..1,
                with: report(&[2]),
            },
        ),
        (
            false,
            false,
            Change::Revise {
                rows: 2..2,
                with: report(&[3]),
            },
        ),
    ];
    for (step, (starting_over, want_again, change)) in expected.into_iter().enumerate() {
        let mut rng = Rng::new(1);
        let mut context = Context::new(Timestamp(10), &mut rng, starting_over);
        let request = encode_update(&mut context, &[], &[]).unwrap();
        assert_eq!(
            answer(&mut plugin, &request),
            Response::Changes {
                outputs: vec![vec![change]],
                rng: Rng::new(1),
                update_again: want_again,
            },
            "step {}",
            step + 1
        );
    }
}

/// Quotes that say what they were built for in their update's error.
#[derive(Debug)]
struct Prices {
    market: String,
}

impl Node for Prices {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Err(NodeError {
            message: format!("quoting {}", self.market),
        })
    }
}

fn make_prices(settings: &Settings) -> Result<Prices, String> {
    Ok(Prices {
        market: settings.str("market")?.into(),
    })
}

#[test]
fn init_quotes_builds_the_quotes_beside_the_catalog() {
    let settings = Settings::new().with("market", "spot");
    let quotes = encode_init_quotes(&settings.encode().unwrap()).unwrap();
    let full = || {
        ComputePlugin::new(make)
            .with_catalog(make_catalog)
            .with_quotes(make_prices)
    };
    let mut plugin = full();
    let no_ports = Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    assert_eq!(answer(&mut plugin, &quotes), no_ports);
    assert_eq!(
        update(&mut plugin, &Rng::new(1), &[]),
        error("quoting spot")
    );
    let mut catalog = full();
    assert_eq!(answer(&mut catalog, &init_catalog(&settings)), no_ports);
    assert_eq!(
        update(&mut catalog, &Rng::new(1), &[]),
        error("listing spot"),
        "InitCatalog still builds the catalog"
    );
}

#[test]
fn init_quotes_refuses_a_plugin_without_them_and_quotes_with_ports() {
    let quotes = encode_init_quotes(&Settings::new().encode().unwrap()).unwrap();
    for (case, mut plugin, message) in [
        (
            "no quotes",
            ComputePlugin::new(make).with_catalog(make_catalog),
            "the plugin has no quotes",
        ),
        (
            "quotes with ports",
            ComputePlugin::new(make).with_quotes(make),
            "a quotes instance has no ports",
        ),
        (
            "the quotes' own error",
            ComputePlugin::new(make).with_quotes(make_prices),
            "the setting `market` is missing",
        ),
    ] {
        assert_eq!(answer(&mut plugin, &quotes), error(message), "{case}");
    }
}
