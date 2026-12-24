use std::path::Path;

use achart_abi::services::{Provided, Version};
use achart_abi::{ErrorKind, Settings};
use achart_core::Licence;
use achart_core::Timestamp;
use achart_host::manifest::Permission;
use achart_host::palette::{ASK_SERVICE, Problem, SEARCH_SERVICE, SearchAnswer, SearchRequest};
use achart_host::{Reply, StopReason, StopSlot, read_manifest};

use crate::host::tests::{cached_host, wasm};
use crate::host::{CatalogRestart, YourDefaults};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{DesktopError, Host};

const PALETTE: &str = "test.palette";

/// A host with the palette test plugin loaded with `approved`, its stores under `folder`.
fn host(folder: &Path, approved: &[Permission]) -> Host {
    let mut host = cached_host(
        1,
        FileStorage::new(folder, 10_000),
        FileStorage::new(folder.with_extension("catalogs"), 10_000),
    );
    let wasm = wasm("achart-test-plugin-palette");
    host.load_plugin(&wasm, approved).unwrap();
    host
}

/// Your defaults for the palette test plugin, in `mode`.
fn defaults(mode: &str) -> Settings {
    Settings::new().with("mode", mode)
}

fn yours(values: &Settings) -> YourDefaults<'_> {
    YourDefaults {
        version: 1,
        values,
        variants: &[],
    }
}

fn search(host: &Host, query: &str) -> Reply {
    let request = SearchRequest {
        query: query.into(),
        scope: None,
        limit: 20,
    };
    host.bus()
        .call_palette(
            PALETTE,
            SEARCH_SERVICE,
            request.encode().unwrap(),
            Licence::default(),
        )
        .unwrap()
}

fn answer(reply: &Reply) -> SearchAnswer {
    let answer = reply.take().expect("an answer").unwrap();
    SearchAnswer::decode(&answer.message).unwrap()
}

#[test]
fn the_host_lists_the_plugins_that_serve_the_palette() {
    let folder = empty_folder("palette-providers");
    let host = host(&folder, &[]);
    let providers = host.palette_providers();
    assert_eq!(providers.len(), 1);
    let provider = &providers[0];
    assert_eq!(provider.plugin_id, PALETTE);
    assert!(provider.search && provider.ask, "it serves both contracts");
    let manifest = read_manifest(&wasm("achart-test-plugin-palette")).unwrap();
    assert_eq!(provider.name, manifest.display_name());
    assert_eq!(provider.manifest, manifest);
    assert!(
        provider.commands.iter().any(|command| command.id == "jump"),
        "with its commands, which its rows run"
    );
}

#[test]
fn an_instance_answers_while_running_and_fails_what_it_holds_when_stopped() {
    let folder = empty_folder("palette-instance");
    let mut host = host(&folder, &[]);
    host.open_palette_provider(PALETTE, yours(&defaults("local")))
        .unwrap();
    assert_eq!(
        host.running_palette_providers().collect::<Vec<_>>(),
        [PALETTE]
    );
    let reply = search(&host, "jump");
    assert_eq!(host.step_palette_providers(Timestamp(5)), []);
    let SearchAnswer::Rows(rows) = answer(&reply) else {
        panic!("rows");
    };
    assert!(!rows.is_empty(), "a running instance answers");

    let held = search(&host, "jump");
    host.deliver();
    host.close_palette_providers();
    assert_eq!(host.running_palette_providers().count(), 0);
    let failure = held.take().expect("a failure").unwrap_err();
    assert_eq!(
        failure.kind,
        ErrorKind::Failed,
        "stopping fails what it held"
    );
    let late = search(&host, "jump");
    let _failed = host.step_palette_providers(Timestamp(6));
    assert!(
        late.take().expect("a failure").is_err(),
        "no instance serves once the palette closed"
    );
}

#[test]
fn a_trapped_instance_is_stopped_and_returned() {
    let folder = empty_folder("palette-trap");
    let mut host = host(&folder, &[]);
    host.open_palette_provider(PALETTE, yours(&defaults("local")))
        .unwrap();
    let reply = search(&host, "trap");
    let failed = host.step_palette_providers(Timestamp(5));
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].plugin, PALETTE);
    assert_eq!(host.running_palette_providers().count(), 0);
    assert!(reply.take().expect("a failure").is_err());
    let stopped = host.logs().stopped(PALETTE).unwrap();
    assert_eq!(stopped.reason, StopReason::Crashed);
    assert_eq!(host.logs().stops()[0].slot, StopSlot::Palette);
    let lines = host.logs().plugin_lines(PALETTE);
    assert_eq!(lines.last().unwrap().message, "Stopped: crashed");
}

#[test]
fn a_refused_call_is_recorded_and_a_claimed_denial_is_not() {
    let folder = empty_folder("palette-refused");
    let mut host = host(&folder, &[]);
    host.open_palette_provider(PALETTE, yours(&defaults("local")))
        .unwrap();
    let claimed = search(&host, "denied");
    let _failed = host.step_palette_providers(Timestamp(5));
    assert!(matches!(
        answer(&claimed),
        SearchAnswer::Problem {
            problem: Problem::Denied,
            ..
        }
    ));
    assert_eq!(
        host.palette_refused_permissions(PALETTE),
        [],
        "a Denied the host didn't cause"
    );

    host.close_palette_providers();
    host.open_palette_provider(PALETTE, yours(&defaults("online")))
        .unwrap();
    let refused = search(&host, "btc");
    let _failed = host.step_palette_providers(Timestamp(6));
    assert!(matches!(
        answer(&refused),
        SearchAnswer::Problem {
            problem: Problem::Denied,
            ..
        }
    ));
    assert!(
        matches!(
            host.palette_refused_permissions(PALETTE).as_slice(),
            [Permission::Net(_)]
        ),
        "the host refused its network call"
    );
}

#[test]
fn new_grants_start_a_running_instance_again() {
    let folder = empty_folder("palette-regrant");
    let mut host = host(&folder, &[]);
    let regranted = host.set_approval(PALETTE, &[Permission::Storage]).unwrap();
    assert_eq!(regranted.palette, CatalogRestart::NotOpen, "none running");
    host.open_palette_provider(PALETTE, yours(&defaults("local")))
        .unwrap();
    let held = search(&host, "jump");
    host.deliver();
    let regranted = host.set_approval(PALETTE, &[]).unwrap();
    assert_eq!(regranted.palette, CatalogRestart::Restarted);
    assert!(
        held.take().expect("a failure").is_err(),
        "the old one's request failed"
    );
    let reply = search(&host, "jump");
    let _failed = host.step_palette_providers(Timestamp(5));
    assert!(
        matches!(answer(&reply), SearchAnswer::Rows(_)),
        "the new one serves"
    );
}

#[test]
fn unloading_stops_the_instance() {
    let folder = empty_folder("palette-unload");
    let mut host = host(&folder, &[]);
    host.open_palette_provider(PALETTE, yours(&defaults("local")))
        .unwrap();
    host.unload_plugin(PALETTE).unwrap();
    assert_eq!(host.running_palette_providers().count(), 0);
    assert!(host.palette_providers().is_empty());
}

#[test]
fn only_a_loaded_provider_starts() {
    let folder = empty_folder("palette-unknown");
    let mut host = host(&folder, &[]);
    assert!(matches!(
        host.open_palette_provider("test.nothing", yours(&Settings::new())),
        Err(DesktopError::UnknownPlugin(_))
    ));
    let wasm = wasm("achart-test-plugin-catalog");
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap();
    assert!(matches!(
        host.open_palette_provider("test.catalog", yours(&Settings::new())),
        Err(DesktopError::Node(_))
    ));
    assert_eq!(host.running_palette_providers().count(), 0);
}

/// Makes the loaded palette test plugin provide only `provides`.
fn provide(host: &mut Host, provides: Vec<Provided>) {
    host.plugins
        .get_mut(PALETTE)
        .expect("the palette test plugin is loaded")
        .services
        .provides = provides;
}

fn provided(name: &str, minor: u64) -> Provided {
    Provided {
        name: name.into(),
        version: Version::new(0, minor, 0),
    }
}

#[test]
fn a_plugin_that_serves_one_contract_is_listed_for_that_one() {
    let folder = empty_folder("palette-one-contract");
    let mut host = host(&folder, &[]);
    provide(&mut host, vec![provided(SEARCH_SERVICE, 1)]);
    let listed: Vec<(bool, bool)> = host
        .palette_providers()
        .iter()
        .map(|provider| (provider.search, provider.ask))
        .collect();
    assert_eq!(listed, [(true, false)], "search only");
    // The plugin itself registers Ask too, so its instance may still fail, but not on the
    // host's check that it serves a contract.
    let started = host.open_palette_provider(PALETTE, yours(&defaults("local")));
    assert!(
        !matches!(&started, Err(DesktopError::Node(error)) if error.message.contains("serves neither")),
        "serving one contract passes the host's check, got {started:?}"
    );
    host.close_palette_providers();
    provide(&mut host, vec![provided(ASK_SERVICE, 2)]);
    let listed: Vec<(bool, bool)> = host
        .palette_providers()
        .iter()
        .map(|provider| (provider.search, provider.ask))
        .collect();
    assert_eq!(listed, [(false, true)], "Ask only");
}

#[test]
fn a_plugin_built_for_another_contract_version_does_not_start() {
    let folder = empty_folder("palette-other-version");
    let mut host = host(&folder, &[]);
    provide(
        &mut host,
        // Ask 0.1 is from before the plugin command step (#512).
        vec![provided(SEARCH_SERVICE, 2), provided(ASK_SERVICE, 1)],
    );
    assert!(host.palette_providers().is_empty(), "not listed");
    let started = host.open_palette_provider(PALETTE, yours(&defaults("local")));
    assert!(
        matches!(&started, Err(DesktopError::Node(error)) if error.message.contains("serves neither")),
        "refused before it starts, got {started:?}"
    );
    assert_eq!(host.running_palette_providers().count(), 0);
}

#[test]
fn a_palette_instance_keeps_what_it_stores() {
    let folder = empty_folder("palette-store");
    let mut host = host(&folder, &[Permission::Storage]);
    host.open_palette_provider(PALETTE, yours(&defaults("local")))
        .unwrap();
    assert!(
        !host
            .palette_storage
            .borrow()
            .backend()
            .keys(PALETTE)
            .is_empty(),
        "the store has room for what it wrote on InitPalette"
    );
    assert!(
        !folder.join(PALETTE).exists(),
        "and none of it went to the nodes' store"
    );
}
