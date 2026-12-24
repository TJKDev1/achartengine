use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use achart_abi::services::{SECTION, StaticProvided, StaticServices};
use achart_abi::{ConnectionState, Settings};
use achart_core::{Licence, LicenceRule, Timestamp};
use achart_host::manifest::Permission;
use achart_host::quotes::{MAX_ENTRIES, QuoteAnswer, QuoteSince};
use achart_host::{LogAuthor, Quoted, StopReason, StopSlot, read_manifest, with_section};
use tungstenite::Message;

use super::{EntryRef, LONGEST_WAIT, QuoteState, QuotesStatus, SECOND, wait_after};
use crate::host::tests::{cached_host, wasm};
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{Approval, Host, Preferences, YourDefaults};

const QUOTES: &str = "test.quotes";
const PACKAGE: &str = "achart-test-plugin-quotes";

/// A host with no plugins, its stores under `folder` and its catalogs' beside it.
fn empty_host(folder: &Path) -> Host {
    cached_host(
        1,
        FileStorage::new(folder, 10_000),
        FileStorage::new(folder.with_extension("catalogs"), 10_000),
    )
}

/// A host with the quotes test plugin loaded with every permission it asks for.
fn host(folder: &Path) -> Host {
    let mut host = empty_host(folder);
    load(&mut host);
    host
}

fn load(host: &mut Host) {
    let wasm = wasm(PACKAGE);
    let asked = read_manifest(&wasm).unwrap().permissions;
    host.load_plugin(&wasm, &asked).unwrap();
}

fn entry(id: &str) -> EntryRef<'_> {
    EntryRef { plugin: QUOTES, id }
}

/// Shows `ids` of the test source and steps at `now`.
fn show(host: &mut Host, ids: &[&str], now: i64) {
    host.set_quoted_entries(ids.iter().map(|id| entry(id)));
    host.step(Timestamp(now)).unwrap();
}

/// The price of `id` and the time of its trade, which the table source sets to its update's.
fn price(host: &Host, id: &str) -> Option<(f64, Option<Timestamp>)> {
    let QuoteState::Answered(Quoted {
        answer: QuoteAnswer::Quote(quote),
        ..
    }) = host.quote(entry(id))
    else {
        return None;
    };
    Some((quote.price, quote.traded_at))
}

fn running(host: &Host) -> bool {
    matches!(host.quotes_status(QUOTES), QuotesStatus::Running(_))
}

/// The error and the retry time of a source that failed.
fn failure(host: &Host) -> (String, i64) {
    let QuotesStatus::Failed { error, retry_at } = host.quotes_status(QUOTES) else {
        panic!("a failure, got {:?}", host.quotes_status(QUOTES));
    };
    (error.message, retry_at.0)
}

fn workspace_layer() -> LayerTarget {
    LayerTarget {
        plugin: QUOTES.into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    }
}

#[test]
fn one_step_quotes_the_entries_on_show_outside_the_graph() {
    let folder = empty_folder("quotes-step");
    let mut host = host(&folder);
    let revision = host.graph().revision();
    assert_eq!(host.quotes_status(QUOTES), QuotesStatus::Idle);
    host.set_quoted_entries([entry("BTC"), entry("ETH"), entry("BTC")]);
    assert_eq!(host.quote(entry("BTC")), QuoteState::Waiting, "not stepped");
    host.step(Timestamp(5)).unwrap();
    let QuoteState::Answered(Quoted { answer, licence }) = host.quote(entry("ETH")) else {
        panic!("a quote");
    };
    let QuoteAnswer::Quote(quote) = answer else {
        panic!("a quote, got {answer:?}");
    };
    assert_eq!((quote.price, quote.decimals), (100.0, 2));
    assert_eq!(quote.change.unwrap().since, QuoteSince::DayBefore);
    assert_eq!(quote.traded_at, Some(Timestamp(5)));
    assert_eq!(licence, Licence::default());
    assert_eq!(price(&host, "BTC"), Some((100.0, Some(Timestamp(5)))));
    assert_eq!(host.quotes_status(QUOTES), QuotesStatus::Running(None));

    assert_eq!(host.graph().revision(), revision, "no host edit");
    assert!(!host.graph().can_undo(), "nothing to undo");
    let journal = host.take_journal();
    assert!(journal.steps.iter().all(|step| step.edits.is_empty()));
    let catalogs = folder.with_extension("catalogs");
    assert!(
        catalogs.join(QUOTES).join("store").exists(),
        "the catalog's"
    );
    assert!(!folder.join(QUOTES).exists(), "not the workspace's");
}

#[test]
fn each_entry_has_its_own_answer() {
    let folder = empty_folder("quotes-answers");
    let mut host = host(&folder);
    let endless = "x".repeat(129);
    let ids = ["BTC", "gone", "keyed", "silent", "other", "", &endless];
    show(&mut host, &ids, 5);
    let answer = |id| match host.quote(entry(id)) {
        QuoteState::Answered(quoted) => Some(quoted.answer),
        QuoteState::Waiting => None,
        QuoteState::Unsupported | QuoteState::PastLimit => panic!("{id} wasn't asked for"),
    };
    assert_eq!(answer("gone"), Some(QuoteAnswer::Unknown));
    let refused = QuoteAnswer::Refused {
        message: "needs a key".into(),
    };
    assert_eq!(answer("keyed"), Some(refused));
    assert_eq!(answer("silent"), None, "the source said nothing");
    assert_eq!(answer("other"), None, "it answered for another entry");
    assert_eq!(answer("nobody asked"), None, "which isn't kept");
    assert_eq!(answer(""), Some(QuoteAnswer::Unknown), "no entry has it");
    assert_eq!(answer(&endless), Some(QuoteAnswer::Unknown));
    assert!(price(&host, "BTC").is_some());
}

#[test]
fn the_app_hears_of_changes_once() {
    let folder = empty_folder("quotes-changed");
    let mut host = host(&folder);
    host.step(Timestamp(0)).unwrap();
    assert!(!host.take_quotes_changed(), "nothing is on show");
    show(&mut host, &["BTC"], 1);
    assert!(host.take_quotes_changed(), "a price came");
    assert!(!host.take_quotes_changed(), "once");
    show(&mut host, &["BTC"], 2);
    assert!(
        !host.take_quotes_changed(),
        "the instance had nothing to do"
    );
    assert_eq!(price(&host, "BTC"), Some((100.0, Some(Timestamp(1)))));
    show(&mut host, &["BTC"], SECOND);
    assert!(!host.take_quotes_changed(), "not a second yet");
    show(&mut host, &["BTC"], 1 + SECOND);
    assert!(host.take_quotes_changed(), "it updates once a second");
    assert_eq!(
        price(&host, "BTC"),
        Some((100.0, Some(Timestamp(1 + SECOND))))
    );
    show(&mut host, &["silent"], 2 + SECOND);
    assert!(host.take_quotes_changed(), "another set");
    show(&mut host, &["silent"], 3 + 2 * SECOND);
    assert!(!host.take_quotes_changed(), "an update without an answer");
    show(&mut host, &["trap"], 4 + 2 * SECOND);
    host.take_quotes_changed();
    show(&mut host, &["trap"], 5 + 2 * SECOND);
    assert!(!host.take_quotes_changed(), "it waits");
    show(&mut host, &[], 6 + 2 * SECOND);
    assert!(host.take_quotes_changed(), "it stopped");
}

#[test]
fn a_source_is_asked_for_at_most_500_entries() {
    let folder = empty_folder("quotes-limit");
    let mut host = host(&folder);
    // In reverse, so the order given decides and not the ids'.
    let ids: Vec<String> = (0..=MAX_ENTRIES).rev().map(|n| format!("{n:03}")).collect();
    let shown: Vec<&str> = ids.iter().chain(&ids).map(String::as_str).collect();
    show(&mut host, &shown, 5);
    assert!(price(&host, "500").is_some(), "the first");
    assert!(price(&host, "001").is_some(), "the 500th");
    assert_eq!(host.quote(entry("000")), QuoteState::PastLimit);
    show(&mut host, &["000"], 6);
    assert!(price(&host, "000").is_some(), "it fits now");
    assert_eq!(host.quote(entry("001")), QuoteState::Waiting, "not on show");
}

#[test]
fn nothing_runs_without_entries() {
    let folder = empty_folder("quotes-idle");
    let mut host = host(&folder);
    show(&mut host, &[], 1);
    assert_eq!(host.quotes_status(QUOTES), QuotesStatus::Idle);
    show(&mut host, &[""], 2);
    assert_eq!(
        host.quotes_status(QUOTES),
        QuotesStatus::Idle,
        "an id no entry can have asks for nothing"
    );
    show(&mut host, &["BTC"], 3);
    assert!(running(&host));
    show(&mut host, &[], 4);
    assert_eq!(host.quotes_status(QUOTES), QuotesStatus::Idle);
    assert_eq!(host.quote(entry("BTC")), QuoteState::Waiting);
}

#[test]
fn each_reason_a_plugin_stops_for_is_known() {
    let folder = empty_folder("quotes-reasons");
    let mut host = host(&folder);
    for (id, reason) in [
        ("trap", StopReason::Crashed),
        ("spin", StopReason::RanTooLong),
        // The test plugins are built without function names, as the guide recommends.
        ("hoard", StopReason::OutOfMemory),
    ] {
        show(&mut host, &[id], 7);
        let stopped = host.logs().stopped(QUOTES).unwrap();
        assert_eq!(stopped.reason, reason, "{id}");
        assert_eq!(host.logs().stops()[0].slot, StopSlot::Quotes);
        let lines = host.logs().plugin_lines(QUOTES);
        let line = lines
            .iter()
            .rfind(|line| line.message == format!("Stopped: {reason}"))
            .unwrap();
        assert_eq!(line.author, LogAuthor::Host, "{id}");
        assert!(line.written_at.is_some() && stopped.at.is_some(), "{id}");
        show(&mut host, &[], 8);
    }
}

#[test]
fn a_source_that_answers_with_an_error_isnt_stopped() {
    let folder = empty_folder("quotes-clean-error");
    let mut host = host(&folder);
    show(&mut host, &["fail"], 7);
    let (error, _) = failure(&host);
    assert_eq!(error, "the entry asks for an error");
    assert_eq!(host.logs().stopped(QUOTES), None);
}

#[test]
fn a_failed_source_waits_longer_each_time() {
    let folder = empty_folder("quotes-retry");
    let mut host = host(&folder);
    let mut now = 7;
    for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
        show(&mut host, &["trap", "BTC"], now);
        let (error, retry_at) = failure(&host);
        assert!(error.contains("trapped"), "{error}");
        assert_eq!(retry_at, now + seconds * SECOND);
        assert_eq!(host.quote(entry("BTC")), QuoteState::Waiting);
        show(&mut host, &["trap", "BTC"], retry_at - 1);
        assert_eq!(failure(&host).1, retry_at, "it isn't tried early");
        now = retry_at;
    }
    let logged = host.logs().take();
    let first = logged
        .iter()
        .find(|line| line.message.starts_with("the quotes stopped, "))
        .expect("a line in the log");
    assert_eq!(first.message, "the quotes stopped, and start again in 1 s");
    assert_eq!(first.author, LogAuthor::Host);
    assert_eq!(first.source.as_ref().unwrap().plugin, QUOTES);
    let error = logged
        .iter()
        .find(|line| line.message.contains("trapped"))
        .expect("the error in the log");
    assert_eq!(error.author, LogAuthor::Plugin, "it may hold its words");

    assert!(host.logs().stopped(QUOTES).is_some(), "while it waits");
    show(&mut host, &["BTC"], now);
    assert!(price(&host, "BTC").is_some(), "it starts again");
    assert_eq!(host.logs().stopped(QUOTES), None);
    show(&mut host, &["trap"], now + 1);
    assert_eq!(
        failure(&host).1,
        now + 1 + LONGEST_WAIT,
        "a short run doesn't start the count over"
    );
    now += 1 + LONGEST_WAIT;
    show(&mut host, &["BTC"], now);
    now += LONGEST_WAIT;
    show(&mut host, &["trap"], now);
    assert_eq!(failure(&host).1, now + SECOND, "a run of a minute does");
}

#[test]
fn a_source_that_spins_fails_or_gives_up_is_stopped() {
    for (id, message) in [
        ("spin", "fuel"),
        ("fail", "the entry asks for an error"),
        (
            "drop",
            "the quotes instance doesn't take the entries to quote",
        ),
    ] {
        let folder = empty_folder(&format!("quotes-stopped-{id}"));
        let mut host = host(&folder);
        show(&mut host, &[id], 5);
        let (error, _) = failure(&host);
        assert!(error.contains(message), "{id}: {error}");
    }
}

#[test]
fn the_wait_doubles_up_to_a_minute() {
    let waits: Vec<i64> = [1, 2, 3, 6, 7, 8, 40, 64, 200, u32::MAX]
        .map(|failures| wait_after(failures) / SECOND)
        .to_vec();
    assert_eq!(waits, [1, 2, 4, 32, 60, 60, 60, 60, 60, 60]);
}

#[test]
fn a_plugin_without_quotes_is_unsupported() {
    let folder = empty_folder("quotes-unsupported");
    let mut host = empty_host(&folder);
    let shown = |plugin| EntryRef { plugin, id: "BTC" };
    let check = |host: &mut Host, plugin| {
        host.set_quoted_entries([shown(plugin)]);
        host.step(Timestamp(5)).unwrap();
        assert_eq!(host.quotes_status(plugin), QuotesStatus::Unsupported);
        assert_eq!(host.quote(shown(plugin)), QuoteState::Unsupported);
    };
    check(&mut host, "test.missing");
    let walk = wasm("achart-test-plugin-random-walk");
    host.load_plugin(&walk, &[]).unwrap();
    check(&mut host, "test.random-walk");
    let later = StaticServices {
        provides: &[StaticProvided {
            name: "source.quotes",
            version: "0.2.0",
        }],
        needs: &[],
    };
    let bytes = with_section(&wasm(PACKAGE), SECTION, &services_section(later)).unwrap();
    host.load_plugin(&bytes, &[]).unwrap();
    check(&mut host, QUOTES);
}

fn services_section(services: StaticServices) -> Vec<u8> {
    // [provides: [[name, version]], needs: []], whose strings are short enough for a fixstr.
    let [provided] = services.provides else {
        panic!("one service");
    };
    let text = |text: &str| {
        let mut bytes = vec![0xa0 | u8::try_from(text.len()).unwrap()];
        bytes.extend(text.as_bytes());
        bytes
    };
    [
        vec![0x92, 0x91, 0x92],
        text(provided.name),
        text(provided.version),
        vec![0x90],
    ]
    .concat()
}

#[test]
fn an_unloaded_source_is_asked_again_once_it_is_back() {
    let folder = empty_folder("quotes-unload");
    let mut host = host(&folder);
    show(&mut host, &["BTC"], 5);
    host.take_quotes_changed();
    host.unload_plugin(QUOTES).unwrap();
    assert!(host.take_quotes_changed(), "before the next step");
    assert_eq!(host.quote(entry("BTC")), QuoteState::Unsupported);
    host.step(Timestamp(6)).unwrap();
    assert_eq!(host.quotes_status(QUOTES), QuotesStatus::Unsupported);
    load(&mut host);
    assert!(host.take_quotes_changed(), "the row waits for a price");
    assert_eq!(host.quote(entry("BTC")), QuoteState::Waiting);
    host.step(Timestamp(7)).unwrap();
    assert_eq!(price(&host, "BTC"), Some((100.0, Some(Timestamp(7)))));
}

/// The plugin in `wasm` with its settings schema's version raised from 1 to 2.
fn at_settings_version_2(wasm: &[u8]) -> Vec<u8> {
    let name = achart_abi::settings_schema::SECTION.as_bytes();
    let schema = wasm
        .windows(name.len())
        .position(|window| window == name)
        .unwrap()
        + name.len();
    let mut upgraded = wasm.to_vec();
    // The schema is an array whose first field is the version.
    assert_eq!(upgraded[schema + 1], 1);
    upgraded[schema + 1] = 2;
    upgraded
}

#[test]
fn a_reload_and_an_upgrade_start_the_quotes_again() {
    let folder = empty_folder("quotes-reload");
    let mut host = host(&folder);
    let bytes = wasm(PACKAGE);
    let asked = read_manifest(&bytes).unwrap().permissions;
    let approval = Approval {
        approved: asked.clone(),
        asked,
    };
    show(&mut host, &["trap"], 5);
    failure(&host);
    let (rang, rings) = mpsc::channel();
    host.network_wake().set(move || {
        let _gone = rang.send(());
    });
    let upgrade = at_settings_version_2(&bytes);
    for (now, module) in [(6, bytes), (7, upgrade)] {
        host.begin_reload(QUOTES, module, &approval).unwrap();
        let mut finished = Vec::new();
        // At most 20 seconds, for a busy machine.
        for _ in 0..400 {
            finished = host.finish_loads();
            if !finished.is_empty() {
                break;
            }
            let _quiet = rings.recv_timeout(Duration::from_millis(50));
        }
        let [loaded] = finished.as_slice() else {
            panic!("one reload, got {finished:?}");
        };
        assert!(loaded.result.is_ok(), "{loaded:?}");
        assert_eq!(
            host.quotes_status(QUOTES),
            QuotesStatus::Idle,
            "the old instance and its wait are gone"
        );
        show(&mut host, &["BTC"], now);
        assert_eq!(price(&host, "BTC"), Some((100.0, Some(Timestamp(now)))));
    }
}

#[test]
fn a_change_of_settings_starts_the_quotes_again() {
    let folder = empty_folder("quotes-settings");
    let mut host = host(&folder);
    let _none = host.set_preferences(Preferences::empty(folder.join("preferences.toml")));
    host.set_your_defaults(QUOTES, &Variant::All, &[("price", Some(200_i64.into()))])
        .unwrap();
    show(&mut host, &["BTC"], 5);
    assert_eq!(
        price(&host, "BTC"),
        Some((200.0, Some(Timestamp(5)))),
        "your defaults, as a catalog resolves them"
    );
    host.set_settings_layer(&workspace_layer(), &Settings::new().with("price", 300_i64))
        .unwrap();
    show(&mut host, &["BTC"], 6);
    assert_eq!(price(&host, "BTC"), Some((300.0, Some(Timestamp(6)))));
}

#[test]
fn new_settings_are_reported_and_end_a_wait() {
    let folder = empty_folder("quotes-settings-wait");
    let mut host = host(&folder);
    let set_price = |host: &mut Host, price: i64| {
        host.set_settings_layer(&workspace_layer(), &Settings::new().with("price", price))
            .unwrap();
    };
    show(&mut host, &["silent"], 5);
    host.take_quotes_changed();
    set_price(&mut host, 200);
    show(&mut host, &["silent"], 6);
    assert!(
        host.take_quotes_changed(),
        "the old answers are gone, though the status is the same"
    );
    show(&mut host, &["silent"], 7);
    assert!(!host.take_quotes_changed(), "once");

    show(&mut host, &["trap"], 8);
    show(&mut host, &["trap"], 8 + SECOND);
    assert_eq!(failure(&host).1, 8 + 3 * SECOND, "the second failure");
    set_price(&mut host, 300);
    show(&mut host, &["trap"], 9 + SECOND);
    assert_eq!(
        failure(&host).1,
        9 + 2 * SECOND,
        "it was tried at once, and the count starts over"
    );
}

#[test]
fn settings_that_dont_resolve_are_a_failure() {
    let folder = empty_folder("quotes-no-schema");
    let mut host = empty_host(&folder);
    // A plugin without a settings schema, which the SDK wouldn't let provide quotes.
    let services = StaticServices {
        provides: &[StaticProvided {
            name: "source.quotes",
            version: "0.1.0",
        }],
        needs: &[],
    };
    let listener = wasm("achart-test-plugin-listener");
    let bytes = with_section(&listener, SECTION, &services_section(services)).unwrap();
    let id = host.load_plugin(&bytes, &[]).unwrap();
    host.set_quoted_entries([EntryRef {
        plugin: &id,
        id: "BTC",
    }]);
    host.step(Timestamp(5)).unwrap();
    let status = host.quotes_status(&id);
    assert!(
        matches!(&status, QuotesStatus::Failed { retry_at, .. } if retry_at.0 == 5 + SECOND),
        "{status:?}"
    );
}

#[test]
fn a_long_error_is_cut_to_a_kilobyte() {
    let folder = empty_folder("quotes-loud");
    let mut host = host(&folder);
    show(&mut host, &["loud"], 5);
    let (error, _) = failure(&host);
    assert_eq!(error, "é".repeat(512), "1 KiB of the 2 MiB");
}

/// A server that quotes over `WebSocket`s, which passes the test each message it gets, and
/// `closed` when a connection ends. It answers `+` and an id with a price of 10, and ends the
/// connection after `+hangup`.
fn quote_server() -> (u16, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sent, messages) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut socket = tungstenite::accept(stream.unwrap()).unwrap();
            let _gone = sent.send("opened".into());
            while let Ok(message) = socket.read() {
                let Message::Text(text) = message else {
                    continue;
                };
                let _gone = sent.send(text.to_string());
                if text.as_str() == "+hangup" {
                    break;
                }
                if let Some(id) = text.strip_prefix('+') {
                    let _closed = socket.send(Message::text(format!("{id} 10")));
                }
            }
            drop(socket);
            let _gone = sent.send("closed".into());
        }
    });
    (port, messages)
}

/// What approves the store and `server`, which the plugin's `user-hosts` takes as its grant.
fn approving(server: &str) -> Vec<Permission> {
    vec![
        Permission::Storage,
        Permission::Net(vec![server.into()]),
        Permission::UserHosts,
    ]
}

/// A host whose test source quotes from the server at `port`.
fn online_host(folder: &Path, port: u16, approved: &[Permission]) -> Host {
    let mut host = empty_host(folder);
    host.load_plugin(&wasm(PACKAGE), approved).unwrap();
    let online = Settings::new()
        .with("mode", "online")
        .with("url", format!("ws://127.0.0.1:{port}/"));
    host.set_settings_layer(&workspace_layer(), &online)
        .unwrap();
    host
}

/// Steps `host` with `now` moving on by a millisecond, as the network wakes it, until `done`.
fn step_until(host: &mut Host, now: &mut i64, done: impl Fn(&Host) -> bool) {
    let (rang, rings) = mpsc::channel();
    host.network_wake().set(move || {
        let _gone = rang.send(());
    });
    // 200 waits of at most 50 ms: 10 seconds.
    for _ in 0..200 {
        *now += 1_000_000;
        host.step(Timestamp(*now)).unwrap();
        if done(host) {
            return;
        }
        let _quiet = rings.recv_timeout(Duration::from_millis(50));
    }
    panic!("not in time: {:?}", host.quotes_status(QUOTES));
}

fn next(messages: &Receiver<String>) -> String {
    messages.recv_timeout(Duration::from_secs(5)).unwrap()
}

#[test]
fn a_source_quotes_every_entry_over_one_connection() {
    let (port, messages) = quote_server();
    let folder = empty_folder("quotes-online");
    let approved = approving(&format!("127.0.0.1:{port}"));
    let mut host = online_host(&folder, port, &approved);
    let mut now = 0;
    host.set_quoted_entries([entry("BTC"), entry("ETH")]);
    host.step(Timestamp(now)).unwrap();
    assert_eq!(
        host.quotes_status(QUOTES),
        QuotesStatus::Running(Some(ConnectionState::Connecting))
    );
    let quoted = |id: &'static str| move |host: &Host| price(host, id).is_some();
    step_until(&mut host, &mut now, |host| {
        quoted("BTC")(host) && quoted("ETH")(host)
    });
    assert_eq!(
        host.quotes_status(QUOTES),
        QuotesStatus::Running(Some(ConnectionState::Connected))
    );
    let QuoteState::Answered(Quoted { licence, .. }) = host.quote(entry("BTC")) else {
        panic!("a quote");
    };
    assert_eq!(licence.redistribute, LicenceRule::Forbidden, "the feed's");
    assert_eq!([next(&messages), next(&messages)], ["opened", "+BTC"]);
    assert_eq!(next(&messages), "+ETH");

    host.set_quoted_entries([entry("ETH"), entry("SOL")]);
    step_until(&mut host, &mut now, quoted("SOL"));
    assert_eq!([next(&messages), next(&messages)], ["+SOL", "-BTC"]);
    assert!(
        quoted("ETH")(&host),
        "it stayed on show, so it stays quoted"
    );
    host.set_quoted_entries([]);
    host.step(Timestamp(now)).unwrap();
    assert_eq!(next(&messages), "closed", "with the last entry");
}

#[test]
fn a_lost_connection_keeps_the_quotes_and_opens_again() {
    let (port, messages) = quote_server();
    let folder = empty_folder("quotes-reconnect");
    let approved = approving(&format!("127.0.0.1:{port}"));
    let mut host = online_host(&folder, port, &approved);
    let mut now = 0;
    host.set_quoted_entries([entry("BTC")]);
    step_until(&mut host, &mut now, |host| price(host, "BTC").is_some());
    host.set_quoted_entries([entry("BTC"), entry("hangup")]);
    let state = |host: &Host, state| host.quotes_status(QUOTES) == QuotesStatus::Running(state);
    step_until(&mut host, &mut now, |host| {
        state(host, Some(ConnectionState::Reconnecting))
    });
    assert!(price(&host, "BTC").is_some(), "the last price stays");
    host.set_quoted_entries([entry("BTC")]);
    now += 2 * SECOND;
    step_until(&mut host, &mut now, |host| {
        state(host, Some(ConnectionState::Connected))
    });
    let seen: Vec<String> = (0..6).map(|_| next(&messages)).collect();
    assert_eq!(
        seen,
        ["opened", "+BTC", "+hangup", "closed", "opened", "+BTC"],
        "the new connection subscribes to the whole set"
    );
}

#[test]
fn revoked_grants_close_the_connection_at_once() {
    let (port, messages) = quote_server();
    let folder = empty_folder("quotes-revoked");
    let approved = approving(&format!("127.0.0.1:{port}"));
    let mut host = online_host(&folder, port, &approved);
    let mut now = 0;
    host.set_quoted_entries([entry("BTC")]);
    step_until(&mut host, &mut now, |host| price(host, "BTC").is_some());
    host.set_approval(QUOTES, &[Permission::Storage, Permission::UserHosts])
        .unwrap();
    assert_eq!(host.quotes_status(QUOTES), QuotesStatus::Idle);
    let seen = [next(&messages), next(&messages), next(&messages)];
    assert_eq!(seen, ["opened", "+BTC", "closed"], "before the next step");
    host.step(Timestamp(now)).unwrap();
    let (error, _) = failure(&host);
    assert!(
        error.contains(&format!("127.0.0.1:{port}")),
        "the instance has the plugin's grants and no more: {error}"
    );
    host.set_approval(QUOTES, &approved).unwrap();
    step_until(&mut host, &mut now, |host| price(host, "BTC").is_some());
}

#[test]
fn an_unload_closes_the_connection_at_once() {
    type Unload = fn(&mut Host);
    let unloads: [(&str, Unload); 2] = [
        ("unload", |host| {
            host.unload_plugin(QUOTES).unwrap();
        }),
        ("keep", |host| {
            host.unload_plugin_keeping(QUOTES).unwrap();
        }),
    ];
    for (case, unload) in unloads {
        let (port, messages) = quote_server();
        let folder = empty_folder(&format!("quotes-close-{case}"));
        let approved = approving(&format!("127.0.0.1:{port}"));
        let mut host = online_host(&folder, port, &approved);
        let mut now = 0;
        host.set_quoted_entries([entry("BTC")]);
        step_until(&mut host, &mut now, |host| price(host, "BTC").is_some());
        unload(&mut host);
        let seen = [next(&messages), next(&messages), next(&messages)];
        assert_eq!(seen, ["opened", "+BTC", "closed"], "{case}, without a step");
    }
}

#[test]
fn quotes_and_a_catalog_run_side_by_side() {
    let folder = empty_folder("quotes-catalog");
    let mut host = host(&folder);
    host.open_catalog(QUOTES, YourDefaults::none()).unwrap();
    show(&mut host, &["trap"], 5);
    failure(&host);
    assert_eq!(host.step_catalogs(Timestamp(6)), []);
    assert_eq!(host.open_catalogs().collect::<Vec<_>>(), [QUOTES]);
    host.close_catalogs();
    show(&mut host, &["BTC"], 5 + SECOND);
    assert!(price(&host, "BTC").is_some());
}
