use std::fs;

use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{LayerScope, SettingsLayer, Walked};
use achart_host::MAX_LAYER_BYTES;

use super::{AppState, AppStateError, key};
use crate::host::tests::host;
use crate::tests::empty_folder;
use crate::{Host, LayerTarget, WORKSPACE_FILE};

const NAME: &str = "achart-app.watchlist";
/// MessagePack never uses this byte, so a value of it is no settings map.
const NOT_MESSAGEPACK: u8 = 0xC1;

fn value(symbol: &str) -> Vec<u8> {
    Settings::new().with("000", symbol).encode().unwrap()
}

fn set(host: &mut Host, version: u32, symbol: &str) {
    host.set_app_state(NAME, version, value(symbol)).unwrap();
}

fn read(host: &Host) -> Option<(u32, Vec<u8>)> {
    host.app_state(NAME)
        .map(|AppState { version, value }| (version, value.to_vec()))
}

fn walk(walked: Result<Walked, achart_core::UndoError>) {
    assert!(matches!(walked.unwrap(), Walked::Step { .. }));
}

#[test]
fn an_edit_is_an_undo_step_that_a_saved_workspace_keeps() {
    let folder = empty_folder("app-state-saved");
    let mut saved = host(&folder.join("stores"));
    set(&mut saved, 1, "BTC");
    set(&mut saved, 2, "ETH");
    saved
        .set_app_state("other", 1, vec![NOT_MESSAGEPACK])
        .unwrap();
    saved.save_workspace(&folder, &[]).unwrap();
    let text = fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    assert!(text.contains("\"000\": \"ETH\""), "readable: {text}");

    let mut reopened = host(&folder.join("other-stores"));
    let opened = reopened.open_workspace(&folder).unwrap();
    assert!(opened.migrated_layers.is_empty(), "no plugin's settings");
    assert_eq!(opened.history_dropped, None);
    assert_eq!(
        reopened.app_state("other").unwrap().value,
        [NOT_MESSAGEPACK]
    );
    assert_eq!(read(&reopened), Some((2, value("ETH"))));
    walk(reopened.undo());
    assert_eq!(reopened.app_state("other"), None);
    walk(reopened.undo());
    assert_eq!(
        read(&reopened),
        Some((1, value("BTC"))),
        "the older version"
    );
    walk(reopened.undo());
    assert_eq!(read(&reopened), None);
    walk(reopened.redo());
    assert_eq!(read(&reopened), Some((1, value("BTC"))));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_state_joins_the_open_group_and_an_unchanged_one_adds_no_step() {
    let folder = empty_folder("app-state-group");
    let mut host = host(&folder);
    host.graph_mut().begin_group();
    set(&mut host, 1, "BTC");
    host.set_app_state("other", 1, Vec::new()).unwrap();
    host.graph_mut().end_group();
    set(&mut host, 1, "BTC");
    walk(host.undo());
    assert_eq!((read(&host), host.app_state("other")), (None, None));
    assert!(!host.graph().can_undo());
}

#[test]
fn removing_a_state_is_an_undo_step() {
    let mut host = host(&empty_folder("app-state-remove"));
    assert_eq!(host.remove_app_state(NAME, 1), Ok(false));
    set(&mut host, 1, "BTC");
    assert_eq!(host.remove_app_state(NAME, 1), Ok(true));
    assert_eq!(read(&host), None);
    walk(host.undo());
    assert_eq!(read(&host), Some((1, value("BTC"))));
}

#[test]
fn a_newer_apps_state_is_read_and_never_changed() {
    let mut host = host(&empty_folder("app-state-newer"));
    set(&mut host, 3, "NEW");
    let newer = AppStateError::Newer {
        name: NAME.into(),
        version: 3,
    };
    assert_eq!(
        host.set_app_state(NAME, 2, value("OLD")),
        Err(newer.clone())
    );
    assert_eq!(host.remove_app_state(NAME, 2), Err(newer));
    assert_eq!(read(&host), Some((3, value("NEW"))));
    // An undo isn't an edit of this app's, so it goes through (ADR 0097).
    walk(host.undo());
    assert_eq!(read(&host), None);
    walk(host.redo());
    set(&mut host, 3, "SAME");
    set(&mut host, 4, "NEXT");
    assert_eq!(read(&host), Some((4, value("NEXT"))));
}

#[test]
fn a_bad_name_or_a_large_value_is_refused() {
    let mut host = host(&empty_folder("app-state-refused"));
    for name in ["", "Watchlist", "a b", &"a".repeat(65)] {
        let refused = host.set_app_state(name, 1, Vec::new());
        assert_eq!(refused, Err(AppStateError::Name(name.into())));
    }
    let most = vec![0; MAX_LAYER_BYTES];
    host.set_app_state(NAME, 1, most.clone()).unwrap();
    let mut more = most.clone();
    more.push(0);
    assert_eq!(
        host.set_app_state(NAME, 1, more),
        Err(AppStateError::TooLarge {
            len: MAX_LAYER_BYTES + 1
        })
    );
    assert_eq!(read(&host), Some((1, most)));
}

#[test]
fn each_error_has_its_message() {
    let cases = [
        (
            AppStateError::Name("A".into()),
            "`A` can't name an app's state: use 1 to 64 lowercase letters, digits, `.`, `-` and `_`",
        ),
        (
            AppStateError::Newer {
                name: "a".into(),
                version: 3,
            },
            "a newer app wrote `a` at version 3, so an edit would lose it",
        ),
        (
            AppStateError::TooLarge { len: 65_537 },
            "the state takes 65537 bytes, more than the 65536 it may",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn a_state_is_no_plugins_settings() {
    let key = key(NAME);
    assert_eq!(key, b"10:achart.app,5:state,20:achart-app.watchlist,");
    assert!(LayerTarget::from_key(&key, LayerScope::Workspace).is_none());
}

/// How an app takes over a layer it wrote under a key of its own (ADR 0097).
#[test]
fn a_raw_layer_moves_in_the_repair_of_the_open() {
    const RAW: &[u8] = b"achart.watchlist";
    let folder = empty_folder("app-state-raw");
    let mut host = host(&folder.join("stores"));
    let layer = SettingsLayer {
        scope: LayerScope::Workspace,
        version: 1,
        values: value("BTC"),
    };
    host.graph_mut().set_layer(RAW.to_vec(), layer).unwrap();
    // Forget the step that set the raw layer: the repair would drop it and those before it.
    host.graph_mut().set_undo_limit(0);
    host.graph_mut().set_undo_limit(10);
    host.set_app_state("other", 1, vec![1]).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    host.open_workspace(&folder).unwrap();

    host.graph_mut().begin_repair().unwrap();
    let raw = host.graph_mut().remove_layer(RAW).unwrap();
    host.set_app_state(NAME, raw.version, raw.values).unwrap();
    host.graph_mut().end_repair();

    assert_eq!(read(&host), Some((1, value("BTC"))));
    assert_eq!(host.graph().layer(RAW), None);
    walk(host.undo());
    assert_eq!(host.app_state("other"), None, "the saved step undoes");
    assert_eq!(read(&host), Some((1, value("BTC"))), "the move doesn't");
    fs::remove_dir_all(folder).unwrap();
}
