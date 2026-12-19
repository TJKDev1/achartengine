use achart_host_wasmtime::testing::catalog::{
    CatalogAnswer, CatalogRequest, MAX_PAGE_ENTRIES, Page, Problem,
};
use achart_host_wasmtime::testing::{
    Permission, Reply, TestCatalog, TestHost, plugin_catalog_in, plugin_node_in,
};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec as _;
use achart_sdk::core::Timestamp;
use achart_sdk::host::{ErrorKind, HostError, HttpResponse};

const FUEL: u64 = 100_000_000;
const PLUGIN: &str = "test.catalog";

fn settings(mode: &str) -> Vec<u8> {
    Settings::new()
        .with("mode", mode)
        .with("symbol", "SYM000")
        .with("url", "https://symbols.example.com/list")
        .with("minutes", 1_i64)
        .encode()
        .unwrap()
}

fn wasm() -> Vec<u8> {
    achart_host_wasmtime::build_plugin!().unwrap()
}

/// A catalog in a host, stepped as an app steps it.
struct Run {
    host: TestHost,
    catalog: TestCatalog,
    now: i64,
}

impl Run {
    fn new(host: TestHost, mode: &str) -> Self {
        let catalog = plugin_catalog_in(&host, &wasm(), &settings(mode), FUEL, 11).unwrap();
        Self {
            host,
            catalog,
            now: 0,
        }
    }

    /// Sends `request` to the catalog, for the next delivery.
    fn send(&self, request: &CatalogRequest) -> Reply {
        let bytes = request.encode().unwrap();
        self.host
            .bus
            .call_catalog(PLUGIN, achart_sdk::catalog::SERVICE, bytes)
            .unwrap()
    }

    /// Delivers the bus, updates the catalog if something waits for it, and delivers again,
    /// as an app's step does twice. Returns what the update reported.
    fn step(&mut self) -> Result<(), String> {
        let _unreached = self.host.bus.deliver();
        let mut outcome = Ok(());
        if self.catalog.has_work() {
            self.now += 1;
            outcome = self
                .catalog
                .update(Timestamp(self.now))
                .map_err(|error| error.message);
        }
        let _unreached = self.host.bus.deliver();
        outcome
    }

    /// The catalog's answer to `request`.
    fn ask(&mut self, request: &CatalogRequest) -> CatalogAnswer {
        let reply = self.send(request);
        self.step().unwrap();
        let answer = reply.take().expect("an answer after the step").unwrap();
        CatalogAnswer::decode(&answer.message).unwrap()
    }

    /// Every page of `query`, by `limit`.
    fn pages(&mut self, query: &str, limit: u32) -> Vec<Page> {
        let mut pages = Vec::new();
        let mut after = None;
        loop {
            let request = CatalogRequest {
                query: query.into(),
                after,
                limit,
            };
            let CatalogAnswer::Page(page) = self.ask(&request) else {
                panic!("the catalog answers {query:?} with a page");
            };
            page.check_limit(&request).unwrap();
            assert!(pages.len() < 100, "the catalog keeps giving a next page");
            after = page.next.clone();
            pages.push(page);
            if after.is_none() {
                return pages;
            }
        }
    }
}

fn ids(pages: &[Page]) -> Vec<String> {
    pages
        .iter()
        .flat_map(|page| page.entries.iter().map(|entry| entry.id.clone()))
        .collect()
}

#[test]
fn the_app_pages_through_three_hundred_symbols_by_fifty() {
    let mut run = Run::new(TestHost::default(), "symbols");
    let pages = run.pages("", MAX_PAGE_ENTRIES);
    let sizes: Vec<usize> = pages.iter().map(|page| page.entries.len()).collect();
    assert_eq!(sizes, [50; 6], "six full pages");
    let expected: Vec<String> = (0..300).map(|index| format!("SYM{index:03}")).collect();
    assert_eq!(ids(&pages), expected, "every symbol once, in order");
    let first = pages.first().and_then(|page| page.entries.first()).unwrap();
    assert_eq!(first.title, "SYM000/USD");
    assert_eq!(
        first.node_settings(Some(1)),
        Some(
            Settings::new()
                .with("symbol", "SYM000")
                .with("minutes", 5_i64)
        ),
        "the 5-minute timeframe's values over the entry's"
    );
}

#[test]
fn a_search_pages_through_what_matches() {
    let mut run = Run::new(TestHost::default(), "symbols");
    let pages = run.pages("sym1", MAX_PAGE_ENTRIES);
    assert_eq!(pages.len(), 2, "100 matches in two pages");
    let expected: Vec<String> = (100..200).map(|index| format!("SYM{index:03}")).collect();
    assert_eq!(ids(&pages), expected);
    let pages = run.pages("SYM25", 3);
    assert_eq!(pages.len(), 4, "10 matches by 3");
    assert_eq!(ids(&pages).len(), 10);
    assert_eq!(ids(&run.pages("nothing", 50)), Vec::<String>::new());
}

#[test]
fn a_catalog_keeps_its_own_store_and_the_check_stores_nothing() {
    let host = TestHost::default();
    let _run = Run::new(host.clone(), "symbols");
    assert_eq!(
        host.catalog_storage.borrow().keys(PLUGIN),
        ["listed"],
        "the catalog's store has what it stored, and nothing from checking its node"
    );
    assert_eq!(
        host.storage.borrow().keys(PLUGIN),
        Vec::<String>::new(),
        "the nodes' store is untouched"
    );
    let (_node, _link) = plugin_node_in(&host, &wasm(), &settings("symbols"), FUEL).unwrap();
    assert_eq!(
        host.storage.borrow().keys(PLUGIN),
        ["node"],
        "a node stores in the nodes' store"
    );
}

#[test]
fn a_catalog_without_its_net_grant_answers_denied() {
    let host = TestHost {
        approved: Some(vec![Permission::Storage]),
        ..TestHost::default()
    };
    let mut run = Run::new(host, "online");
    let request = CatalogRequest {
        query: String::new(),
        after: None,
        limit: 20,
    };
    let CatalogAnswer::Problem { problem, message } = run.ask(&request) else {
        panic!("a refused fetch is a problem");
    };
    assert_eq!(problem, Problem::Denied);
    assert!(
        message.contains("symbols.example.com"),
        "the message names the host: {message}"
    );
}

#[test]
fn the_query_deny_gets_denied_without_a_host_call_in_both_catalogs() {
    for mode in ["symbols", "online"] {
        let mut run = Run::new(TestHost::default(), mode);
        let request = CatalogRequest {
            query: "deny".into(),
            after: None,
            limit: 20,
        };
        let answer = run.ask(&request);
        assert_eq!(
            answer,
            CatalogAnswer::Problem {
                problem: Problem::Denied,
                message: "the plugin says so".into(),
            },
            "{mode}"
        );
        assert_eq!(
            run.catalog.refused_permissions(),
            [],
            "{mode}: the host refused nothing"
        );
    }
}

#[test]
fn an_online_catalog_answers_a_page_of_the_symbols_its_server_lists() {
    let host = TestHost::default();
    let url = "https://symbols.example.com/list";
    host.net.borrow_mut().respond(
        url,
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"AAA\n\nBBB\n".to_vec(),
        }),
    );
    let mut run = Run::new(host.clone(), "online");
    let reply = run.send(&CatalogRequest {
        query: String::new(),
        after: None,
        limit: 20,
    });
    // The first step sends the fetch, and the second answers from its response.
    run.step().unwrap();
    run.step().unwrap();
    let answer = reply.take().expect("an answer").unwrap();
    let CatalogAnswer::Page(page) = CatalogAnswer::decode(&answer.message).unwrap() else {
        panic!("a page");
    };
    assert_eq!(ids(&[page]), ["AAA", "BBB"], "each line but the empty one");
    let mut net = host.net.borrow_mut();
    assert_eq!(net.sent().len(), 1, "it fetched the list");
    assert!(net.event_streams().is_empty(), "and opened no event stream");
}

#[test]
fn an_online_catalog_opens_an_event_stream_for_the_query_stream() {
    let host = TestHost::default();
    let mut run = Run::new(host.clone(), "online");
    let request = CatalogRequest {
        query: "stream".into(),
        after: None,
        limit: 20,
    };
    let CatalogAnswer::Page(page) = run.ask(&request) else {
        panic!("a page");
    };
    assert!(page.entries.is_empty());
    let mut net = host.net.borrow_mut();
    assert_eq!(net.event_streams().len(), 1, "it opened a stream");
    assert!(net.sent().is_empty(), "and fetched nothing");
}

#[test]
fn the_host_opens_no_catalog_for_a_plugin_whose_node_has_an_input() {
    let refused =
        plugin_catalog_in(&TestHost::default(), &wasm(), &settings("filter"), FUEL, 1).unwrap_err();
    assert_eq!(
        refused.message,
        "only a source has a catalog, and the plugin's node has inputs"
    );
}

#[test]
fn a_trap_mid_request_fails_what_the_catalog_hasnt_answered() {
    let mut run = Run::new(TestHost::default(), "symbols");
    let request = |query: &str| CatalogRequest {
        query: query.into(),
        after: None,
        limit: 5,
    };
    let answered = run.send(&request("SYM"));
    let trapped = run.send(&request("trap"));
    let error = run.step().unwrap_err();
    assert!(error.contains("trapped"), "{error}");
    let page = answered.take().expect("the first answer came").unwrap();
    assert!(matches!(
        CatalogAnswer::decode(&page.message),
        Ok(CatalogAnswer::Page(_))
    ));
    assert_eq!(
        trapped.take(),
        Some(Err(HostError {
            kind: ErrorKind::Failed,
            message: format!("the catalog failed: {error}"),
        })),
        "the request it trapped on fails with why"
    );
    assert!(
        !run.catalog.has_work(),
        "a failed catalog waits for nothing"
    );
    let later = run.send(&request("SYM"));
    assert!(run.step().is_ok(), "the failed catalog isn't run");
    assert!(
        later.take().is_some_and(|answer| answer.is_err()),
        "a later request finds no catalog serving"
    );
}

#[test]
fn the_source_outputs_bars_and_the_filter_reads_them() {
    use achart_sdk::core::{ColumnSpec, ColumnType, Schema};
    let bars = Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    };
    let host = TestHost::default();
    let (source, _link) = plugin_node_in(&host, &wasm(), &settings("symbols"), FUEL).unwrap();
    assert_eq!(source.inputs(), []);
    assert_eq!(source.outputs(), std::slice::from_ref(&bars));
    let (filter, _link) = plugin_node_in(&host, &wasm(), &settings("filter"), FUEL).unwrap();
    assert_eq!(filter.inputs(), std::slice::from_ref(&bars));
    assert_eq!(filter.outputs(), [bars]);
}

#[test]
fn a_source_node_runs_in_a_graph() {
    use achart_sdk::core::{Graph, NodeDescription};
    let (node, _link) =
        plugin_node_in(&TestHost::default(), &wasm(), &settings("symbols"), FUEL).unwrap();
    let mut graph = Graph::with_seed(1);
    let description = NodeDescription {
        kind: PLUGIN.into(),
        settings: settings("symbols"),
        settings_version: 1,
    };
    let source = graph.add_node(node, description);
    assert!(graph.wake(source));
    graph.step(Timestamp(1)).unwrap();
    assert!(
        graph.output(source.output(0)).is_none(),
        "it outputs nothing"
    );
}
