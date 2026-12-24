//! App data: what the app hands a panel to show without an edit of the graph (ADR 0102).

use std::fmt::Write as _;

use achart_abi::panel::{AppData, Event, MAX_APP_DATA_BYTES, View};
use achart_core::{Licence, LicenceRule, NodeDescription, NodeId, Timestamp, WindowId};
use achart_draw::input::{Button, Input, Modifiers, PointerAction, PointerEvent};
use achart_draw::theme::{Mode, Theme};
use achart_draw::{Command, Point};
use achart_host::quotes::QuoteAnswer;
use achart_host::read_manifest;

use super::{PanelDataError, PanelFrame, PanelTheme};
use crate::host::tests::{host, no_settings, wasm};
use crate::tests::empty_folder;
use crate::{EntryRef, Host, QuoteState, YourDefaults};

const FREE: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Allowed,
};

const KEEP_IN_THE_APP: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

const VIEW: View = View {
    width: 200.0,
    height: 100.0,
    step: 1,
    focused: false,
};

/// A host with the test panel open.
fn panel(test: &str) -> (Host, NodeId) {
    let mut host = host(&empty_folder(test));
    load(&mut host, "achart-test-plugin-quote-list");
    let window = WindowId(4);
    assert!(host.graph_mut().add_window(window));
    let node = host
        .add_panel("test.quote-list", no_settings(), window)
        .unwrap();
    (host, node)
}

fn load(host: &mut Host, package: &str) {
    let wasm = wasm(package);
    let asked = read_manifest(&wasm).unwrap().permissions;
    host.load_plugin(&wasm, &asked).unwrap();
}

fn rows(text: &str) -> AppData {
    AppData {
        name: "test.rows.1".into(),
        data: text.as_bytes().to_vec(),
    }
}

/// The panel's title, which counts the data it took, and the lines it draws.
fn shown(host: &mut Host, node: NodeId) -> (String, Vec<String>) {
    let theme = PanelTheme::of(&Theme::new(Mode::Dark), host.measure_generation());
    let Some(PanelFrame::Drawn { viewed, .. }) = host.panel_frame(node, &theme, VIEW) else {
        panic!("a panel that draws");
    };
    let lines = viewed
        .commands
        .iter()
        .filter_map(|command| {
            let Command::Text { content, .. } = command else {
                return None;
            };
            Some(content.clone())
        })
        .collect();
    (viewed.title.clone(), lines)
}

fn press(host: &mut Host, node: NodeId) {
    let event = Event::Input(Input::Pointer(PointerEvent {
        point: Point::new(1.0, 1.0),
        action: PointerAction::Pressed(Button::Primary),
        modifiers: Modifiers::default(),
    }));
    assert!(host.panel_input(node, event).unwrap().used);
}

#[test]
fn a_panel_shows_what_the_app_sets_without_an_edit() {
    let (mut host, node) = panel("panel-data");
    host.step(Timestamp(1)).unwrap();
    host.take_journal();
    let revision = host.graph().revision();
    assert_eq!(shown(&mut host, node).0, "0", "nothing was set");
    assert_eq!(
        host.set_panel_data(node, rows("BTC 1\nETH 2"), FREE),
        Ok(true)
    );
    let first = ("1".to_owned(), vec!["BTC 1".to_owned(), "ETH 2".to_owned()]);
    assert_eq!(shown(&mut host, node), first);
    assert_eq!(
        host.set_panel_data(node, rows("BTC 1\nETH 2"), FREE),
        Ok(false),
        "the same rows"
    );
    assert_eq!(shown(&mut host, node), first, "they aren't sent again");
    assert_eq!(host.set_panel_data(node, rows("BTC 3"), FREE), Ok(true));
    assert_eq!(
        shown(&mut host, node),
        ("2".to_owned(), vec!["BTC 3".to_owned()])
    );

    assert_eq!(host.graph().revision(), revision, "no edit");
    host.step(Timestamp(2)).unwrap();
    let journal = host.take_journal();
    assert!(journal.steps.iter().all(|step| step.edits.is_empty()));
}

#[test]
fn an_input_acts_on_the_newest_data() {
    let (mut host, node) = panel("panel-data-input");
    shown(&mut host, node);
    host.set_panel_data(node, rows("BTC 1"), KEEP_IN_THE_APP)
        .unwrap();
    press(&mut host, node);
    let (title, lines) = shown(&mut host, node);
    assert_eq!(lines, ["BTC 1"]);
    assert!(
        title.starts_with("1: the node has read rows whose licence forbids sending them"),
        "the panel had the rows, and their licence, before the press: {title}"
    );
}

/// What the host answers the panel when it fetches after a press.
fn answer_to_press(host: &mut Host, node: NodeId) -> String {
    press(host, node);
    let (title, _) = shown(host, node);
    title.split_once(": ").unwrap().1.to_owned()
}

const REFUSED: &str = "the node has read rows whose licence forbids sending them outside the app";

#[test]
fn a_licence_holds_for_the_instance_that_read_the_data() {
    let (mut host, node) = panel("panel-data-licence");
    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    assert_eq!(answer_to_press(&mut host, node), "took the call");
    host.set_panel_data(node, rows("ETH 2"), KEEP_IN_THE_APP)
        .unwrap();
    host.set_panel_data(node, rows("mine"), FREE).unwrap();
    assert_eq!(
        answer_to_press(&mut host, node),
        "took the call",
        "rows the panel never got leave it free"
    );
    host.set_panel_data(node, rows("ETH 2"), KEEP_IN_THE_APP)
        .unwrap();
    shown(&mut host, node);
    host.set_panel_data(node, rows("mine"), FREE).unwrap();
    assert_eq!(
        answer_to_press(&mut host, node),
        REFUSED,
        "it may still hold the rows"
    );
}

#[test]
fn a_stricter_licence_reaches_data_the_panel_has() {
    let (mut host, node) = panel("panel-data-stricter");
    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    shown(&mut host, node);
    assert_eq!(
        host.set_panel_data(node, rows("BTC 1"), KEEP_IN_THE_APP),
        Ok(false),
        "the data is the same"
    );
    host.set_panel_data(node, rows("mine"), FREE).unwrap();
    assert_eq!(answer_to_press(&mut host, node), REFUSED);
    let (mut host, node) = panel("panel-data-stricter-unsent");
    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    host.set_panel_data(node, rows("BTC 1"), KEEP_IN_THE_APP)
        .unwrap();
    assert_eq!(
        answer_to_press(&mut host, node),
        REFUSED,
        "the rows go out under the later licence"
    );
}

#[test]
fn another_workspace_or_plugin_doesnt_get_the_data() {
    let folder = empty_folder("panel-data-saved");
    let (mut host, node) = panel("panel-data-workspace");
    host.save_workspace(&folder, &[]).unwrap();
    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    host.open_workspace(&folder).unwrap();
    assert!(host.is_panel(node), "the workspace has a panel by that id");
    assert_eq!(shown(&mut host, node).0, "0", "which was handed nothing");

    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    load(&mut host, "achart-test-plugin-panel");
    let other = NodeDescription {
        kind: "test.panel".into(),
        settings: no_settings(),
        settings_version: 1,
    };
    host.replace(node, other).unwrap();
    shown(&mut host, node);
    let usage = host.meter(node).unwrap().take_panel().unwrap();
    assert_eq!(usage.app_data.count, 0, "it was for the other plugin");
}

#[test]
fn a_trap_while_it_takes_data_fails_the_panel() {
    let (mut host, node) = panel("panel-data-trap");
    let trap = AppData {
        name: "test.trap.1".into(),
        data: Vec::new(),
    };
    host.set_panel_data(node, trap, FREE).unwrap();
    let theme = PanelTheme::of(&Theme::new(Mode::Dark), host.measure_generation());
    let frame = host.panel_frame(node, &theme, VIEW).unwrap();
    assert!(matches!(frame, PanelFrame::Failed { plugin, .. } if plugin == "test.quote-list"));
}

#[test]
fn a_panel_built_anew_gets_its_data_again() {
    let (mut host, node) = panel("panel-data-restart");
    host.set_panel_data(node, rows("BTC 1"), KEEP_IN_THE_APP)
        .unwrap();
    shown(&mut host, node);
    host.restart(node).unwrap();
    assert_eq!(
        shown(&mut host, node),
        ("1".to_owned(), vec!["BTC 1".to_owned()]),
        "a new instance"
    );
    press(&mut host, node);
    assert!(shown(&mut host, node).0.contains("licence forbids"));
}

#[test]
fn a_closed_panels_data_is_forgotten() {
    let (mut host, node) = panel("panel-data-closed");
    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    assert!(host.graph_mut().remove(node));
    host.step(Timestamp(1)).unwrap();
    assert_eq!(
        host.set_panel_data(node, rows("BTC 1"), FREE),
        Err(PanelDataError::NotAPanel)
    );
    let _walked = host.undo().unwrap();
    assert_eq!(shown(&mut host, node).1, Vec::<String>::new());
    assert_eq!(
        host.set_panel_data(node, rows("BTC 1"), FREE),
        Ok(true),
        "the app sets it again"
    );
    assert_eq!(shown(&mut host, node).1, ["BTC 1"]);
}

#[test]
fn the_host_refuses_data_a_panel_cant_get() {
    let (mut host, node) = panel("panel-data-refused");
    let named = |name: &str| AppData {
        name: name.into(),
        data: Vec::new(),
    };
    for name in ["", "Rows", &"a".repeat(65)] {
        assert_eq!(
            host.set_panel_data(node, named(name), FREE),
            Err(PanelDataError::BadName),
            "{name}"
        );
    }
    let sized = |len| rows(&" ".repeat(len));
    assert_eq!(
        host.set_panel_data(node, sized(MAX_APP_DATA_BYTES + 1), FREE),
        Err(PanelDataError::TooLarge)
    );
    assert_eq!(shown(&mut host, node).0, "0", "it got none of them");
    assert_eq!(
        host.set_panel_data(node, sized(MAX_APP_DATA_BYTES), FREE),
        Ok(true)
    );
    assert_eq!(shown(&mut host, node).0, "1");
    load(&mut host, "achart-test-plugin-counter");
    let counter = host
        .add_node("test.counter", no_settings(), YourDefaults::none())
        .unwrap();
    assert_eq!(
        host.set_panel_data(counter, rows(""), FREE),
        Err(PanelDataError::NotAPanel)
    );
    for (error, text) in [
        (PanelDataError::NotAPanel, "isn't a panel"),
        (PanelDataError::BadName, "1 to 64 bytes"),
        (PanelDataError::TooLarge, "at most 262144 bytes"),
    ] {
        assert!(error.to_string().contains(text), "{error}");
    }
}

#[test]
fn data_a_panel_cant_read_leaves_it_as_it_was() {
    let (mut host, node) = panel("panel-data-unread");
    host.set_panel_data(node, rows("BTC 1"), FREE).unwrap();
    let before = shown(&mut host, node);
    let damaged = AppData {
        data: vec![0xff],
        ..rows("")
    };
    host.set_panel_data(node, damaged, FREE).unwrap();
    assert_eq!(shown(&mut host, node), before, "the error harms nothing");
    let other = AppData {
        name: "test.other.1".into(),
        data: Vec::new(),
    };
    host.set_panel_data(node, other, FREE).unwrap();
    assert_eq!(shown(&mut host, node), before, "a name it doesn't know");
}

#[test]
fn a_panel_makes_no_calls_while_it_takes_data() {
    let (mut host, node) = panel("panel-data-calls");
    let probe = AppData {
        name: "test.probe.1".into(),
        data: Vec::new(),
    };
    host.set_panel_data(node, probe, FREE).unwrap();
    assert_eq!(
        shown(&mut host, node).0,
        "0: a panel makes only log, measure and `can_order` calls while it lays out, draws or takes app data"
    );
}

/// What an app's watchlist does in each step: quote its rows, and hand them to its panel.
#[test]
fn a_watchlist_shows_quotes_from_a_source() {
    let (mut host, node) = panel("panel-data-watchlist");
    load(&mut host, "achart-test-plugin-quotes");
    let ids = ["BTC", "gone"];
    let entry = |id| EntryRef {
        plugin: "test.quotes",
        id,
    };
    host.set_quoted_entries(ids.map(entry));
    host.step(Timestamp(1)).unwrap();
    assert!(host.take_quotes_changed());
    let mut text = String::new();
    let mut licence = FREE;
    for id in ids {
        match host.quote(entry(id)) {
            QuoteState::Answered(quoted) => {
                licence = licence.and(quoted.licence);
                match quoted.answer {
                    QuoteAnswer::Quote(quote) => {
                        let decimals = usize::from(quote.decimals);
                        let percent = quote.change_percent().unwrap();
                        writeln!(text, "{id} {:.decimals$} {percent:+.2}%", quote.price).unwrap();
                    }
                    QuoteAnswer::Unknown | QuoteAnswer::Refused { .. } => {
                        writeln!(text, "{id} -").unwrap();
                    }
                }
            }
            QuoteState::Unsupported | QuoteState::Waiting | QuoteState::PastLimit => {
                panic!("{id} has an answer");
            }
        }
    }
    assert_eq!(host.set_panel_data(node, rows(&text), licence), Ok(true));
    assert_eq!(shown(&mut host, node).1, ["BTC 100.00 +1.01%", "gone -"]);
}
