use super::{HandOrderError, PanelConnectError, word_for};
use crate::host::tests::sources;

#[test]
fn a_panel_hears_a_word_for_each_reason() {
    use HandOrderError as Error;
    let words = [
        (Error::PanelDisconnected, "not-connected"),
        (Error::NoSuchBroker, "broker-changed"),
        (Error::BrokerGone, "broker-changed"),
        (Error::BrokerChanged, "broker-changed"),
        (Error::TakesNone, "not-ready"),
        (Error::Live, "not-ready"),
        (Error::InputTaken, "not-ready"),
        (Error::OtherColumns, "not-ready"),
        (Error::NotConnected, "not-ready"),
        (Error::FeedsOthers, "not-ready"),
        (Error::NotReady, "not-ready"),
        (Error::NotANumber, "invalid"),
        (Error::NoSize, "invalid"),
        (Error::WrongSide, "invalid"),
        (Error::StopLossOnClosing, "invalid"),
        (Error::TargetOnClosing, "invalid"),
        (Error::UnknownOrder, "no-such-order"),
        (Error::StrategyOrder, "strategy"),
        (Error::NothingHeld, "nothing-held"),
        (Error::PositionUnsure, "unsure"),
        (Error::PositionNotTold, "unsure"),
        (Error::TooManyWaiting, "too-many"),
        (Error::TooLate, "late"),
        (Error::CancelsStop, "not-answered"),
        (Error::ReplacesStop, "not-answered"),
        (Error::QuestionOver, "not-answered"),
    ];
    for (error, word) in words {
        assert_eq!(word_for(error), word, "{error:?}");
    }
}

#[test]
fn each_reason_not_to_connect_says_what_is_wrong() {
    let broker = PanelConnectError::Broker(HandOrderError::Live).to_string();
    assert!(
        broker.contains(&HandOrderError::Live.to_string()),
        "{broker}"
    );
    let panel = PanelConnectError::NotAPanel.to_string();
    let permission = PanelConnectError::NoPermission.to_string();
    assert!(panel.contains("panel") && permission.contains("permission"));
}

/// Only the app connects a panel, takes what it requests and answers for the user. Nothing in this
/// crate does it for a plugin, a command, a plan or the developer channel.
#[test]
fn nothing_in_the_crate_connects_a_panel_or_answers_for_the_user() {
    let calls = [
        "choose_broker(",
        "connect_panel_to_broker(",
        "carry_out_panel_orders(",
        "remove_asked_stop(",
        "keep_asked_stop(",
    ];
    for call in calls {
        let found = sources();
        let callers = found.iter().filter(|(_, text)| text.contains(call));
        let mut is_defined = false;
        for (path, _) in callers {
            is_defined |= !path.ends_with("tests.rs");
            let may = ["/src/host/panel_orders", "tests.rs"];
            assert!(may.iter().any(|part| path.contains(part)), "{call} {path}");
        }
        assert!(is_defined, "{call}");
    }
}
