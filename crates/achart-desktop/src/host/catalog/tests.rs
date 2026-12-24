use achart_abi::SettingsCodec as _;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use achart_abi::ErrorKind;
use achart_abi::Settings;
use achart_core::{NodeError, Timestamp};
use achart_host::catalog::{CatalogAnswer, CatalogRequest, Problem, SERVICE};
use achart_host::manifest::Permission;
use achart_host::{Reply, StopReason, StopSlot, read_manifest};

use super::CatalogFailed;
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::host::tests::{cached_host, wasm};
use crate::host::{LayerTarget, TargetScope, Variant, YourDefaults};
use crate::net::tests::{http_server, reply, silent_server, wait_for_hang_up};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{Approval, DesktopError, Host};

const CATALOG: &str = "test.catalog";

/// A host with the catalog test plugin loaded, its stores under `folder`, and its catalogs'
/// beside it.
fn host(folder: &Path) -> Host {
    let mut host = cached_host(
        1,
        FileStorage::new(folder, 10_000),
        FileStorage::new(catalogs(folder), 10_000),
    );
    load(&mut host, "achart-test-plugin-catalog");
    host
}

fn catalogs(folder: &Path) -> std::path::PathBuf {
    folder.with_extension("catalogs")
}

fn load(host: &mut Host, package: &str) -> String {
    let wasm = wasm(package);
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap()
}

/// `values` as your defaults at settings version 1, with no variants.
fn yours(values: &Settings) -> YourDefaults<'_> {
    YourDefaults {
        version: 1,
        values,
        variants: &[],
    }
}

/// Your defaults for the catalog test plugin, in `mode`.
fn defaults(mode: &str) -> Settings {
    Settings::new().with("mode", mode)
}

fn ask(host: &Host, query: &str) -> Reply {
    let request = CatalogRequest {
        query: query.into(),
        after: None,
        limit: 50,
    };
    host.bus()
        .call_catalog(CATALOG, SERVICE, request.encode().unwrap())
        .unwrap()
}

fn page_len(reply: &Reply) -> usize {
    let answer = reply.take().expect("an answer").unwrap();
    let CatalogAnswer::Page(page) = CatalogAnswer::decode(&answer.message).unwrap() else {
        panic!("a page");
    };
    page.entries.len()
}

#[test]
fn a_catalog_answers_a_page_within_one_step_of_the_catalogs() {
    let folder = empty_folder("catalog-page");
    let mut host = host(&folder);
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    assert_eq!(host.open_catalogs().collect::<Vec<_>>(), [CATALOG]);
    let reply = ask(&host, "");
    assert_eq!(host.step_catalogs(Timestamp(5)), []);
    assert_eq!(page_len(&reply), 50, "a full first page");
    let reply = ask(&host, "SYM29");
    assert_eq!(host.step_catalogs(Timestamp(6)), []);
    assert_eq!(page_len(&reply), 10);
}

#[test]
fn browsing_reaches_neither_the_graph_nor_the_workspace_store() {
    let folder = empty_folder("catalog-apart");
    let mut host = host(&folder);
    let revision = host.graph().revision();
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    let reply = ask(&host, "SYM");
    let _failed = host.step_catalogs(Timestamp(5));
    assert_eq!(page_len(&reply), 50);
    host.step(Timestamp(6)).unwrap();
    assert_eq!(host.graph().revision(), revision, "no host edit");
    assert!(!host.graph().can_undo(), "nothing to undo");
    assert!(
        host.take_journal()
            .steps
            .iter()
            .all(|step| step.edits.is_empty()),
        "the journal records no edit"
    );
    assert!(
        catalogs(&folder).join(CATALOG).join("store").exists(),
        "the catalog stored in its own folder"
    );
    assert!(
        !folder.join(CATALOG).exists(),
        "and nothing in the workspace's"
    );
}

#[test]
fn closing_the_catalogs_fails_what_they_hold() {
    let folder = empty_folder("catalog-close");
    let mut host = host(&folder);
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    let reply = ask(&host, "");
    host.deliver();
    assert!(host.close_catalog(CATALOG), "it was open");
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    host.close_catalogs();
    assert_eq!(host.open_catalogs().count(), 0);
    let failure = reply.take().expect("a failure").unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Failed);
    let late = ask(&host, "");
    let _failed = host.step_catalogs(Timestamp(5));
    assert!(
        late.take().is_some_and(|answer| answer.is_err()),
        "no catalog serves once closed"
    );
    assert!(!host.close_catalog(CATALOG), "it isn't open");
}

#[test]
fn a_catalog_that_traps_is_closed_and_reported() {
    let folder = empty_folder("catalog-trap");
    let mut host = host(&folder);
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    let reply = ask(&host, "trap");
    let failed = host.step_catalogs(Timestamp(5));
    let [CatalogFailed { plugin, error }] = failed.as_slice() else {
        panic!("one failure, got {failed:?}");
    };
    assert_eq!(plugin, CATALOG);
    assert!(error.message.contains("trapped"), "{error:?}");
    assert_eq!(host.open_catalogs().count(), 0, "it was closed");
    let stopped = host.logs().stopped(CATALOG).unwrap();
    assert_eq!(stopped.reason, StopReason::Crashed, "the log knows why");
    assert_eq!(host.logs().stops()[0].slot, StopSlot::Catalog);
    assert_eq!(
        reply.take().expect("a failure").unwrap_err().message,
        format!("the catalog failed: {}", error.message)
    );
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    assert_eq!(host.logs().stopped(CATALOG), None, "it runs again");
    let reply = ask(&host, "");
    let _failed = host.step_catalogs(Timestamp(6));
    assert_eq!(page_len(&reply), 50, "it opens again");
}

#[test]
fn a_new_build_and_an_unload_forget_why_a_catalog_stopped() {
    let folder = empty_folder("catalog-forget");
    let mut host = host(&folder);
    let rings = rings(&host);
    let trap = |host: &mut Host, now| {
        host.open_catalog(CATALOG, yours(&defaults("symbols")))
            .unwrap();
        let _reply = ask(host, "trap");
        assert_eq!(host.step_catalogs(Timestamp(now)).len(), 1);
        assert!(host.logs().stopped(CATALOG).is_some());
    };
    trap(&mut host, 5);
    let wasm = wasm("achart-test-plugin-catalog");
    let permissions = read_manifest(&wasm).unwrap().permissions;
    let approval = Approval {
        asked: permissions.clone(),
        approved: permissions,
    };
    host.begin_reload(CATALOG, wasm, &approval).unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_ok(), "{finished:?}");
    assert_eq!(host.logs().stopped(CATALOG), None, "the new build");
    assert!(!host.logs().plugin_lines(CATALOG).is_empty());

    trap(&mut host, 6);
    host.unload_plugin(CATALOG).unwrap();
    assert_eq!(host.logs().stopped(CATALOG), None, "unloaded");
    assert!(host.logs().plugin_lines(CATALOG).is_empty());
}

#[test]
fn opening_an_open_catalog_keeps_it() {
    let folder = empty_folder("catalog-twice");
    let mut host = host(&folder);
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    let reply = ask(&host, "");
    host.deliver();
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    let _failed = host.step_catalogs(Timestamp(5));
    assert_eq!(page_len(&reply), 50, "the request it held is answered");
}

#[test]
fn the_host_opens_catalogs_only_for_sources_that_provide_one() {
    let folder = empty_folder("catalog-refused");
    let mut host = host(&folder);
    let filter = host.open_catalog(CATALOG, yours(&defaults("filter")));
    assert!(
        matches!(&filter, Err(DesktopError::Node(NodeError { message }))
            if message == "only a source has a catalog, and the plugin's node has inputs"),
        "{filter:?}"
    );
    let walk = load(&mut host, "achart-test-plugin-random-walk");
    let none = host.open_catalog(&walk, yours(&Settings::new()));
    assert!(
        matches!(&none, Err(DesktopError::Node(NodeError { message }))
            if message == "`test.random-walk` doesn't provide source.catalog"),
        "{none:?}"
    );
    assert!(matches!(
        host.open_catalog("test.missing", yours(&Settings::new())),
        Err(DesktopError::UnknownPlugin(_))
    ));
    assert_eq!(host.open_catalogs().count(), 0);
}

#[test]
fn a_catalog_resolves_the_plugins_your_and_the_workspaces_values() {
    let folder = empty_folder("catalog-settings");
    let mut host = host(&folder);
    let settings = |host: &Host, values: &Settings| {
        Settings::decode(&host.catalog_settings(CATALOG, yours(values)).unwrap()).unwrap()
    };
    let online = defaults("online");
    let newer = YourDefaults {
        version: 2,
        ..yours(&online)
    };
    let resolved = Settings::decode(&host.catalog_settings(CATALOG, newer).unwrap()).unwrap();
    assert_eq!(
        resolved.get("mode"),
        Some(&"symbols".into()),
        "your defaults keep the version they were written for, so the resolver skips newer ones"
    );
    let yours = defaults("online").with("minutes", 15_i64);
    let resolved = settings(&host, &yours);
    assert_eq!(
        resolved.get("mode"),
        Some(&"online".into()),
        "your defaults"
    );
    assert_eq!(
        resolved.get("symbol"),
        Some(&"SYM000".into()),
        "the plugin's"
    );
    let workspace = LayerTarget {
        plugin: CATALOG.into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    };
    host.set_settings_layer(&workspace, &Settings::new().with("minutes", 30_i64))
        .unwrap();
    assert_eq!(
        settings(&host, &yours).get("minutes"),
        Some(&30_i64.into()),
        "the workspace's over yours"
    );
    let defaults_copy = LayerTarget {
        scope: TargetScope::Defaults,
        ..workspace
    };
    host.set_settings_layer(&defaults_copy, &Settings::new().with("symbol", "SYM007"))
        .unwrap();
    let resolved = settings(&host, &yours);
    assert_eq!(
        resolved.get("symbol"),
        Some(&"SYM007".into()),
        "the workspace's copy of your defaults"
    );
    assert_eq!(
        resolved.get("mode"),
        Some(&"symbols".into()),
        "in place of the file's"
    );
}

#[test]
fn a_workspace_with_a_node_of_the_plugin_reads_no_defaults_from_the_file() {
    let folder = empty_folder("catalog-node");
    let mut host = host(&folder);
    host.add_resolved(CATALOG, None, YourDefaults::none())
        .unwrap();
    let resolved = Settings::decode(
        &host
            .catalog_settings(CATALOG, yours(&defaults("online")))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolved.get("mode"),
        Some(&"symbols".into()),
        "its copy, which is empty, stands for your defaults"
    );
}

/// A host with the catalog test plugin loaded with only `approved`, its stores under `folder`.
fn host_approving(folder: &Path, approved: &[Permission]) -> Host {
    let mut host = cached_host(
        1,
        FileStorage::new(folder, 10_000),
        FileStorage::new(catalogs(folder), 10_000),
    );
    host.load_plugin(&wasm("achart-test-plugin-catalog"), approved)
        .unwrap();
    host
}

/// The approval of the catalog's store and of `host`, a server on 127.0.0.1, which the
/// plugin's `user-hosts` takes as its `net` grant.
fn approving(host: &str) -> Vec<Permission> {
    vec![
        Permission::Storage,
        Permission::Net(vec![host.into()]),
        Permission::UserHosts,
    ]
}

/// Your defaults for the online catalog, fetching `url`.
fn online(url: &str) -> Settings {
    defaults("online").with("url", url)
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

#[test]
fn a_catalog_answers_a_page_from_a_server_its_grant_names() {
    let (port, requests) = http_server(vec![reply("200 OK", &[], b"AAA\nBBB\n")]);
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("catalog-net");
    let mut host = host_approving(&folder, &approving(&server));
    let url = format!("http://{server}/list");
    host.open_catalog(CATALOG, yours(&online(&url))).unwrap();
    let reply = ask(&host, "");
    let CatalogAnswer::Page(page) = answer(&mut host, &reply) else {
        panic!("a page");
    };
    let ids: Vec<&str> = page.entries.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(ids, ["AAA", "BBB"], "the symbols in the response");
    let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        request.starts_with(b"GET /list "),
        "{}",
        String::from_utf8_lossy(&request)
    );
}

#[test]
fn a_catalog_without_a_grant_for_the_server_answers_denied() {
    let folder = empty_folder("catalog-net-denied");
    let mut host = host_approving(&folder, &approving("127.0.0.1:1"));
    host.open_catalog(CATALOG, yours(&online("http://127.0.0.1:2/list")))
        .unwrap();
    let reply = ask(&host, "");
    let CatalogAnswer::Problem { problem, message } = answer(&mut host, &reply) else {
        panic!("a refused fetch is a problem");
    };
    assert_eq!(problem, Problem::Denied, "{message}");
    assert!(message.contains("127.0.0.1:2"), "{message}");
}

#[test]
fn a_refused_call_is_reported_until_the_catalogs_next_request() {
    let folder = empty_folder("catalog-net-refused");
    let mut host = host_approving(&folder, &approving("127.0.0.1:1"));
    host.open_catalog(CATALOG, yours(&online("http://127.0.0.1:2/list")))
        .unwrap();
    assert_eq!(host.catalog_refused_permissions(CATALOG), []);
    let reply = ask(&host, "");
    assert!(matches!(
        answer(&mut host, &reply),
        CatalogAnswer::Problem {
            problem: Problem::Denied,
            ..
        }
    ));
    assert_eq!(
        host.catalog_refused_permissions(CATALOG),
        [Permission::Net(vec!["127.0.0.1:2".into()])],
        "the one host the fetch needed"
    );
    let reply = ask(&host, "deny");
    assert!(matches!(
        answer(&mut host, &reply),
        CatalogAnswer::Problem {
            problem: Problem::Denied,
            ..
        }
    ));
    assert_eq!(
        host.catalog_refused_permissions(CATALOG),
        [],
        "the next request clears the refusal, and the plugin's own Denied adds none"
    );
    assert!(host.close_catalog(CATALOG));
    assert_eq!(
        host.catalog_refused_permissions(CATALOG),
        [],
        "a closed catalog has none"
    );
}

#[test]
fn a_catalog_that_claims_denied_without_a_refused_call_reports_none() {
    let folder = empty_folder("catalog-claims-denied");
    let mut host = host(&folder);
    host.open_catalog(CATALOG, yours(&defaults("symbols")))
        .unwrap();
    let reply = ask(&host, "deny");
    assert_eq!(host.step_catalogs(Timestamp(5)), []);
    let answer = CatalogAnswer::decode(&reply.take().expect("an answer").unwrap().message);
    assert!(matches!(
        answer.unwrap(),
        CatalogAnswer::Problem {
            problem: Problem::Denied,
            ..
        }
    ));
    assert_eq!(host.catalog_refused_permissions(CATALOG), []);
}

#[test]
fn a_catalog_whose_fetch_is_granted_reports_no_refusal() {
    let (port, _requests) = http_server(vec![reply("200 OK", &[], b"AAA\n")]);
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("catalog-net-granted");
    let mut host = host_approving(&folder, &approving(&server));
    host.open_catalog(CATALOG, yours(&online(&format!("http://{server}/list"))))
        .unwrap();
    let reply = ask(&host, "");
    assert!(matches!(answer(&mut host, &reply), CatalogAnswer::Page(_)));
    assert_eq!(host.catalog_refused_permissions(CATALOG), []);
}

#[test]
fn closing_a_catalog_closes_its_event_streams() {
    let (port, accepted) = silent_server();
    let server = format!("127.0.0.1:{port}");
    let folder = empty_folder("catalog-net-close");
    let mut host = host_approving(&folder, &approving(&server));
    let url = format!("http://{server}/events");
    host.open_catalog(CATALOG, yours(&online(&url))).unwrap();
    let reply = ask(&host, "stream");
    assert!(matches!(answer(&mut host, &reply), CatalogAnswer::Page(_)));
    let stream = accepted.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(host.close_catalog(CATALOG));
    wait_for_hang_up(stream);
}
