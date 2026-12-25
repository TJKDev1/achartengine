use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use achart_abi::{ErrorKind, Settings, SettingsCodec as _};
use achart_core::{HostEdit, InputPort, NodeId, OutputPort, Timestamp};
use achart_host::Reply;
use achart_host::catalog::{CatalogAnswer, CatalogRequest, Problem, SERVICE};
use achart_host::manifest::Permission;

use super::{CatalogRestart, NotRestarted, Regranted, downstream};
use crate::host::YourDefaults;
use crate::host::tests::test_broker::add_viewer;
use crate::host::tests::{cached_host, wasm};
use crate::net::tests::{http_server, read_request, reply, silent_server};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{DesktopError, Host};

const CATALOG: &str = "test.catalog";

/// A host with the catalog test plugin loaded with `approved`, its nodes' stores under
/// `folder` and its catalog's beside it.
fn host(folder: &Path, approved: &[Permission]) -> Host {
    let mut host = cached_host(
        1,
        FileStorage::new(folder, 10_000),
        FileStorage::new(folder.with_extension("catalogs"), 10_000),
    );
    host.load_plugin(&wasm("achart-test-plugin-catalog"), approved)
        .unwrap();
    host
}

/// The store of the plugin's nodes under `folder`.
fn node_store(folder: &Path) -> PathBuf {
    folder.join(CATALOG).join("store")
}

/// The catalog's store and `server`, which the plugin's `user-hosts` takes as its `net` grant.
fn approving(server: &str) -> Vec<Permission> {
    vec![
        Permission::Storage,
        Permission::Net(vec![server.into()]),
        Permission::UserHosts,
    ]
}

/// What [`approving`] allows, less the server.
fn offline() -> Vec<Permission> {
    vec![Permission::Storage, Permission::UserHosts]
}

/// Opens the catalog in `mode`, fetching `url` if it's online.
fn open(host: &mut Host, mode: &str, url: &str) {
    let values = Settings::new().with("mode", mode).with("url", url);
    let yours = YourDefaults {
        version: 1,
        values: &values,
        variants: &[],
    };
    host.open_catalog(CATALOG, yours).unwrap();
}

fn ask(host: &Host, query: &str, after: Option<Vec<u8>>) -> Reply {
    let request = CatalogRequest {
        query: query.into(),
        after,
        limit: 50,
    };
    host.bus()
        .call_catalog(CATALOG, SERVICE, request.encode().unwrap())
        .unwrap()
}

/// Steps the catalogs as the network's wake rings, as the event loop does, until `reply` has
/// its answer.
fn answer(host: &mut Host, reply: &Reply) -> CatalogAnswer {
    let (rang, rings) = mpsc::channel();
    host.network_wake().set(move || {
        let _gone = rang.send(());
    });
    // 100 waits of at most 50 ms: 5 seconds.
    for now in 1..=100 {
        assert_eq!(host.step_catalogs(Timestamp(now)), []);
        if let Some(answer) = reply.take() {
            return CatalogAnswer::decode(&answer.unwrap().message).unwrap();
        }
        let _quiet = rings.recv_timeout(Duration::from_millis(50));
    }
    panic!("the catalog didn't answer in time");
}

/// The ids of a page's entries, and its cursor.
fn page(answer: CatalogAnswer) -> (Vec<String>, Option<Vec<u8>>) {
    let CatalogAnswer::Page(page) = answer else {
        panic!("a page, got {answer:?}");
    };
    let ids = page.entries.into_iter().map(|entry| entry.id).collect();
    (ids, page.next)
}

fn problem(answer: &CatalogAnswer) -> Problem {
    let CatalogAnswer::Problem { problem, .. } = answer else {
        panic!("a problem, got {answer:?}");
    };
    *problem
}

fn restarted_catalog() -> Regranted {
    Regranted {
        catalog: CatalogRestart::Restarted,
        ..Regranted::default()
    }
}

#[test]
fn narrowing_refuses_the_catalogs_next_call() {
    let (port, _requests) = http_server(vec![reply("200 OK", &[], b"AAA\n")]);
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("approval-narrow");
    let mut host = host(&folder, &approving(&server));
    open(&mut host, "online", &format!("http://{server}/list"));
    let first = ask(&host, "", None);
    assert_eq!(page(answer(&mut host, &first)).0, ["AAA"], "granted");
    let revision = host.graph().revision();
    assert_eq!(
        host.set_approval(CATALOG, &offline()).unwrap(),
        restarted_catalog()
    );
    assert!(
        !host
            .grants(CATALOG)
            .unwrap()
            .permissions()
            .iter()
            .any(|permission| matches!(permission, Permission::Net(_))),
        "no net grant"
    );
    assert_eq!(host.graph().revision(), revision, "no node to restart");
    let next = ask(&host, "", None);
    assert_eq!(problem(&answer(&mut host, &next)), Problem::Denied);
}

#[test]
fn widening_allows_the_catalogs_next_call() {
    let (port, _requests) = http_server(vec![reply("200 OK", &[], b"AAA\n")]);
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("approval-widen");
    let mut host = host(&folder, &offline());
    open(&mut host, "online", &format!("http://{server}/list"));
    let first = ask(&host, "", None);
    assert_eq!(problem(&answer(&mut host, &first)), Problem::Denied);
    assert_eq!(
        host.catalog_refused_permissions(CATALOG),
        [Permission::Net(vec![server.clone()])],
        "the host refused the old catalog's fetch"
    );
    assert_eq!(
        host.set_approval(CATALOG, &approving(&server)).unwrap(),
        restarted_catalog()
    );
    assert_eq!(
        host.catalog_refused_permissions(CATALOG),
        [],
        "the restarted catalog has refused nothing"
    );
    let next = ask(&host, "", None);
    assert_eq!(page(answer(&mut host, &next)).0, ["AAA"], "granted now");
}

#[test]
fn a_response_that_arrives_after_narrowing_reaches_no_catalog() {
    let (port, accepted) = silent_server();
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("approval-in-flight");
    let mut host = host(&folder, &approving(&server));
    open(&mut host, "online", &format!("http://{server}/list"));
    let pending = ask(&host, "", None);
    assert_eq!(host.step_catalogs(Timestamp(1)), []);
    let mut stream = accepted.recv_timeout(Duration::from_secs(5)).unwrap();
    let _request = read_request(&mut stream);
    host.set_approval(CATALOG, &offline()).unwrap();
    host.deliver();
    assert!(
        pending.take().is_none(),
        "the old catalog's fetch holds its request until it finishes"
    );

    let (rang, rings) = mpsc::channel();
    host.network_wake().set(move || {
        let _gone = rang.send(());
    });
    stream.write_all(&reply("200 OK", &[], b"AAA\n")).unwrap();
    rings
        .recv_timeout(Duration::from_secs(5))
        .expect("the response reaches the network");
    assert_eq!(host.step_catalogs(Timestamp(2)), []);
    let failure = pending.take().expect("a failure").unwrap_err();
    assert_eq!(
        failure.kind,
        ErrorKind::Failed,
        "the response went to no instance, so the request failed: {failure:?}"
    );
    let catalog = &host.catalogs.get(CATALOG).unwrap().catalog;
    assert!(
        !catalog.has_work(),
        "the response is no result of the new catalog's"
    );
    let next = ask(&host, "", None);
    assert_eq!(problem(&answer(&mut host, &next)), Problem::Denied);
    assert!(
        accepted.try_recv().is_err(),
        "the new catalog sent nothing to the server"
    );
}

#[test]
fn a_restarted_catalog_answers_the_first_page_again() {
    let folder = empty_folder("approval-first-page");
    let mut host = host(&folder, &offline());
    open(&mut host, "symbols", "");
    let first = ask(&host, "", None);
    let (ids, next) = page(answer(&mut host, &first));
    assert_eq!(ids.first().map(String::as_str), Some("SYM000"));
    let second = ask(&host, "", next);
    host.deliver();
    assert!(host.restart_catalog(CATALOG).unwrap(), "it was open");
    let failure = second.take().expect("a failure").unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Failed, "what the old one held");
    let again = ask(&host, "", None);
    assert_eq!(
        page(answer(&mut host, &again)).0,
        ids,
        "the same first page"
    );
}

#[test]
fn restarting_a_catalog_that_isnt_open_does_nothing() {
    let folder = empty_folder("approval-closed");
    let mut host = host(&folder, &offline());
    assert!(!host.restart_catalog(CATALOG).unwrap(), "it wasn't open");
    assert_eq!(host.open_catalogs().count(), 0);
}

#[test]
fn the_same_grants_restart_nothing() {
    let folder = empty_folder("approval-same");
    let mut host = host(&folder, &offline());
    open(&mut host, "symbols", "");
    let node = add(&mut host, "symbols");
    let pending = ask(&host, "", None);
    host.deliver();
    let revision = host.graph().revision();
    // Approving a secret the manifest doesn't ask for grants nothing more.
    let mut more = offline();
    more.push(Permission::Secrets(vec!["key".into()]));
    assert_eq!(
        host.set_approval(CATALOG, &more).unwrap(),
        Regranted::default()
    );
    assert_eq!(host.graph().revision(), revision, "no restart");
    assert!(host.graph().descriptions().any(|(id, _)| id == node));
    assert_eq!(host.step_catalogs(Timestamp(1)), []);
    assert!(
        pending.take().is_some_and(|answer| answer.is_ok()),
        "the catalog answers what it held"
    );
}

/// Feeds `from`'s output into `to`'s input.
fn wire(host: &mut Host, from: NodeId, to: NodeId) {
    host.graph_mut()
        .connect(
            OutputPort {
                node: from,
                port: 0,
            },
            InputPort { node: to, port: 0 },
        )
        .unwrap();
}

/// Adds a node of the plugin in `mode`, and steps the graph so its store call finishes.
fn add(host: &mut Host, mode: &str) -> NodeId {
    let settings = Settings::new()
        .with("mode", mode)
        .with("symbol", "SYM000")
        .with("url", "https://symbols.example.com/list")
        .with("minutes", 1_i64)
        .encode()
        .unwrap();
    let node = host
        .add_node(CATALOG, settings, YourDefaults::none())
        .unwrap();
    host.step(Timestamp(1)).unwrap();
    node
}

#[test]
fn widening_builds_the_nodes_again_with_the_new_grants() {
    let folder = empty_folder("approval-nodes-widen");
    let mut host = host(&folder, &[]);
    let node = add(&mut host, "symbols");
    assert!(!node_store(&folder).exists(), "refused a store");
    let regranted = host.set_approval(CATALOG, &[Permission::Storage]).unwrap();
    assert_eq!(
        regranted,
        Regranted {
            restarted: vec![node],
            ..Regranted::default()
        }
    );
    host.step(Timestamp(2)).unwrap();
    assert!(node_store(&folder).exists(), "the new node stored");
    let name = host.manifest(CATALOG).unwrap().display_name().to_owned();
    assert_eq!(
        host.graph().undo_label(),
        Some(format!("Restart {name}").as_str())
    );
}

#[test]
fn narrowing_builds_the_nodes_again_without_the_grant() {
    let folder = empty_folder("approval-nodes-narrow");
    let mut host = host(&folder, &[Permission::Storage]);
    let node = add(&mut host, "symbols");
    assert!(node_store(&folder).exists(), "allowed a store");
    std::fs::remove_dir_all(folder.join(CATALOG)).unwrap();
    let regranted = host.set_approval(CATALOG, &[]).unwrap();
    assert_eq!(regranted.restarted, [node]);
    host.step(Timestamp(2)).unwrap();
    assert!(
        !node_store(&folder).exists(),
        "the new node's store refused"
    );
}

#[test]
fn a_chain_of_the_plugins_nodes_starts_again_once() {
    let folder = empty_folder("approval-chain");
    let mut host = host(&folder, &[]);
    // The filter comes first in id order, so going by id would build it twice.
    let filter = add(&mut host, "filter");
    let source = add(&mut host, "symbols");
    wire(&mut host, source, filter);
    let _before = host.take_journal();
    let regranted = host.set_approval(CATALOG, &[Permission::Storage]).unwrap();
    assert_eq!(regranted.restarted, [filter, source]);
    host.step(Timestamp(2)).unwrap();
    let restarts: Vec<HostEdit> = host
        .take_journal()
        .steps
        .into_iter()
        .flat_map(|step| step.edits)
        .filter(|edit| matches!(edit, HostEdit::Restart { .. }))
        .collect();
    assert_eq!(
        restarts,
        [HostEdit::Restart { node: source }],
        "one restart from the source builds the filter too"
    );
    assert!(
        host.graph()
            .connections(filter)
            .iter()
            .any(|connection| connection.from.node == source),
        "still wired"
    );
}

#[test]
fn a_panel_isnt_built_again_with_what_it_shows() {
    let mut host = host(&empty_folder("approval-viewed"), &[]);
    let source = add(&mut host, "symbols");
    let graph = host.graph_mut();
    let panel = add_viewer(graph, &[source.output(0)]);
    graph
        .connect_view(source.output(0), panel.input(0))
        .unwrap();
    // As `Graph::restart` does, so a panel of the same plugin gets a restart of its own.
    assert_eq!(downstream(graph, source), BTreeSet::from([source]));
    graph.connect(source.output(0), panel.input(0)).unwrap();
    assert_eq!(downstream(graph, source), BTreeSet::from([source, panel]));
}

#[test]
fn only_the_node_that_doesnt_start_again_is_removed() {
    let folder = empty_folder("approval-removed");
    let mut host = host(&folder, &[Permission::Storage]);
    let source = add(&mut host, "symbols");
    let stored = add(&mut host, "stored");
    wire(&mut host, source, stored);
    let regranted = host.set_approval(CATALOG, &[]).unwrap();
    assert_eq!(regranted.restarted, [source], "the source starts again");
    host.step(Timestamp(2)).unwrap();
    let edits: Vec<HostEdit> = host
        .take_journal()
        .steps
        .into_iter()
        .flat_map(|step| step.edits)
        .filter(|edit| matches!(edit, HostEdit::Remove { .. } | HostEdit::Restart { .. }))
        .collect();
    assert_eq!(
        edits,
        [
            HostEdit::Remove { node: stored },
            HostEdit::Restart { node: source }
        ],
        "the filter goes, then the source is built again without it"
    );
    let [NotRestarted { node, error }] = regranted.removed.as_slice() else {
        panic!("one node removed, got {regranted:?}");
    };
    assert_eq!(*node, stored);
    assert!(error.to_string().contains("storage"), "{error}");
    let nodes: Vec<NodeId> = host.graph().descriptions().map(|(id, _)| id).collect();
    assert_eq!(nodes, [source], "the filter that needs its store is gone");
}

#[test]
fn an_unknown_plugin_is_refused() {
    let folder = empty_folder("approval-unknown");
    let mut host = host(&folder, &[]);
    assert!(matches!(
        host.set_approval("test.missing", &[]),
        Err(DesktopError::UnknownPlugin(id)) if id == "test.missing"
    ));
}
