use std::collections::{BTreeMap, BTreeSet};
use std::net::TcpListener;

use achart_abi::manifest::Permission;
use achart_abi::{Settings, SettingsCodec};
use achart_chart::testing;
use achart_core::{HostEdit, NodeId, Timestamp};

use super::{HeaviestUpdate, Shown};
use crate::host::tests::{add, host, no_settings, wake_and_step, wasm};
use crate::net::{Network, Tuning, Wake};
use crate::tests::empty_folder;
use crate::{FUEL_PER_REQUEST, Host, MAX_LOADED_ROWS, YourDefaults};

const SECOND: i64 = 1_000_000_000;

/// Charts that show times from `from`. No range is given, so they never count as moved.
fn shown(from: i64) -> Shown {
    Shown {
        from: Timestamp(from),
        ranges: BTreeMap::new(),
    }
}

#[test]
fn a_plugin_isnt_asked_again_while_it_fetches() {
    let mut host = host(&empty_folder("older-fetching"));
    // Every request goes to this proxy, which never answers, so the plugin's fetch stays open.
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    *host.network.borrow_mut() = Network::new(
        Tuning::DESKTOP,
        Some(ureq::Proxy::new(&address).unwrap()),
        Wake::default(),
    );
    let node = add(&mut host, "achart-test-plugin-history");
    // The plugin sends one bar, at the time of its first step.
    wake_and_step(&mut host, node, 100 * SECOND);
    assert!(
        host.ask_for_older(node, shown(40 * SECOND)),
        "the first request"
    );
    host.step(Timestamp(101 * SECOND)).unwrap();
    assert!(
        host.links[&node].link.awaits_results(),
        "the plugin started its fetch"
    );
    host.step(Timestamp(110 * SECOND)).unwrap();
    assert!(
        !host.ask_for_older(node, shown(40 * SECOND)),
        "its rows are still on their way"
    );
}

/// A host with a source of `rows` rows 10 ns apart behind an SMA over `period`, stepped once.
fn with_sma(test: &str, rows: i64, period: i64) -> (Host, NodeId, NodeId) {
    let mut host = host(&empty_folder(test));
    let plugin = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let settings = Settings::new()
        .with("column", "close")
        .with("period", period);
    let sma = host
        .add_node(&plugin, settings.encode().unwrap(), YourDefaults::none())
        .unwrap();
    let times = (0..rows).map(|row| row * 10).collect();
    let source = testing::rows(host.graph_mut(), times).unwrap();
    host.graph_mut()
        .connect(source.output(0), sma.input(0))
        .unwrap();
    host.step(Timestamp(0)).unwrap();
    (host, source, sma)
}

/// The time the source of `host` was asked for rows from.
fn asked_from(host: &mut Host, source: NodeId) -> Option<i64> {
    host.take_journal();
    host.ask_for_older(source, shown(-1)).then_some(())?;
    host.step(Timestamp(0)).unwrap();
    let journal = host.take_journal();
    let mut edits = journal.steps.iter().flat_map(|step| &step.edits);
    edits.find_map(|edit| {
        if let HostEdit::LoadOlder { from, .. } = edit {
            Some(from.0)
        } else {
            None
        }
    })
}

#[test]
fn a_page_leaves_the_indicators_behind_a_source_enough_fuel() {
    let (mut host, source, sma) = with_sma("older-fuel", 2_000, 20);
    let measured = host.older.heaviest[&sma].clone();
    assert_eq!(measured.rows, 2_000, "the update that worked out every row");
    assert!(measured.fuel > 1_000_000, "{measured:?}");
    let mut asked_at = |fuel: u64| {
        host.older.requests.clear();
        host.older.heaviest.insert(
            sma,
            HeaviestUpdate {
                fuel,
                ..measured.clone()
            },
        );
        asked_from(&mut host, source)
    };
    assert_eq!(
        asked_at(FUEL_PER_REQUEST / 2),
        Some(-10_000),
        "fuel for 3,000 rows, so a whole page"
    );
    assert_eq!(
        asked_at(FUEL_PER_REQUEST / 10 * 6),
        Some(-5_000),
        "fuel for 2,500 rows, so 500 more"
    );
    assert_eq!(
        asked_at(FUEL_PER_REQUEST / 100 * 73),
        None,
        "fuel for 2,054 rows, so too few more to ask for"
    );
    host.older.requests.clear();
    host.graph_mut().remove(sma);
    assert_eq!(
        asked_from(&mut host, source),
        Some(-10_000),
        "with no indicator behind it there is room"
    );
}

#[test]
fn a_plugin_that_failed_is_asked_again_once_it_is_built_again() {
    let mut host = host(&empty_folder("older-rebuilt"));
    // Without the network its fetch fails, and so does its update.
    let wasm = wasm("achart-test-plugin-history");
    let plugin = host.load_plugin(&wasm, &[Permission::Storage]).unwrap();
    let node = host
        .add_node(&plugin, no_settings(), YourDefaults::none())
        .unwrap();
    wake_and_step(&mut host, node, 100 * SECOND);
    assert!(
        host.ask_for_older(node, shown(40 * SECOND)),
        "the first request"
    );
    assert!(host.step(Timestamp(101 * SECOND)).is_err(), "it fails");
    host.graph_mut().wake(node);
    // It starts over, with a bar at a later time.
    host.step(Timestamp(110 * SECOND)).unwrap();
    assert!(
        !host.ask_for_older(node, shown(40 * SECOND)),
        "not after a failure"
    );

    host.with_factory(|graph, factory| graph.restart(node, factory))
        .unwrap();
    host.step(Timestamp(120 * SECOND)).unwrap();
    assert!(host.ask_for_older(node, shown(40 * SECOND)), "a new build");
}

#[test]
fn an_indicator_added_to_a_full_source_has_fuel_for_it() {
    let rows = i64::try_from(MAX_LOADED_ROWS).unwrap();
    let (host, _, sma) = with_sma("older-added", rows, 200);
    let fuel = host.older.heaviest[&sma].fuel;
    assert!(fuel < FUEL_PER_REQUEST / 4 * 3, "it took {fuel}");
}

#[test]
fn an_indicator_that_already_failed_doesnt_hold_the_others_back() {
    let (mut host, source, sma) = with_sma("older-failed-indicator", 2_000, 20);
    if let Some(update) = host.older.heaviest.get_mut(&sma) {
        update.fuel = FUEL_PER_REQUEST;
    }
    assert_eq!(asked_from(&mut host, source), None, "it still works");
    host.note_fuel(Timestamp(0), &BTreeSet::from([sma]));
    assert_eq!(asked_from(&mut host, source), Some(-10_000), "it failed");
}
