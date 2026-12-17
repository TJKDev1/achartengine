use alloc::string::String;
use alloc::vec;

use achart_abi::manifest::Permission;
use achart_abi::palette::Scope;
use achart_core::Timestamp;

use super::*;
use crate::routing::CATALOG_WAIT_TIMEOUT_NANOS;
use crate::test_support::manifest_with;

#[test]
fn enter_runs_immediately_when_empty_query_moved_selection_or_no_pending() {
    let mut wait = CatalogWait::new();
    let t0 = Timestamp(10_000);
    assert_eq!(wait.pending_count(), 0, "starts with zero pending");
    assert!(!wait.is_waiting(), "starts idle");
    assert_eq!(wait.wait(), None, "no wait struct initially");

    assert_eq!(
        wait.on_enter(t0, SelectionState::Default, QueryState::NonEmpty),
        EnterDecision::RunNow,
        "no pending catalogs runs immediately"
    );

    wait.start_query(vec![String::from("cat.a")]);
    assert_eq!(wait.pending_count(), 1, "one pending catalog tracked");
    assert_eq!(
        wait.on_enter(t0, SelectionState::Default, QueryState::Empty),
        EnterDecision::RunNow,
        "empty query never waits"
    );
    assert_eq!(
        wait.on_enter(t0, SelectionState::UserMoved, QueryState::NonEmpty),
        EnterDecision::RunNow,
        "moved selection never waits"
    );
    assert!(!wait.is_waiting(), "still not waiting after RunNow");
}

#[test]
fn enter_waits_for_all_pending_catalogs_then_runs_first() {
    let mut wait = CatalogWait::new();
    let t0 = Timestamp(5_000_000_000);
    wait.start_query(vec![String::from("cat.a"), String::from("cat.b")]);

    let expected_deadline = Timestamp(t0.0 + CATALOG_WAIT_TIMEOUT_NANOS);
    assert_eq!(
        wait.on_enter(t0, SelectionState::Default, QueryState::NonEmpty),
        EnterDecision::Waiting {
            deadline: expected_deadline,
        },
        "Enter enters 1.5s wait while catalogs load"
    );
    assert!(wait.is_waiting(), "wait is active");
    assert_eq!(
        wait.wait(),
        Some(EnterWait {
            started_at: t0,
            deadline: expected_deadline,
        }),
        "wait exposes started_at and deadline"
    );
    let later = Timestamp(t0.0 + 500_000_000);
    assert_eq!(
        wait.on_enter(later, SelectionState::Default, QueryState::NonEmpty),
        EnterDecision::Waiting {
            deadline: expected_deadline,
        },
        "repeated Enter keeps the original deadline instead of extending it"
    );
    assert_eq!(
        wait.wait(),
        Some(EnterWait {
            started_at: t0,
            deadline: expected_deadline,
        }),
        "repeated Enter preserves original started_at"
    );

    assert_eq!(
        wait.on_catalog_answered("cat.a"),
        WaitResolution::StillWaiting,
        "one catalog remaining keeps waiting"
    );
    assert_eq!(wait.pending_count(), 1, "pending count decremented");
    assert_eq!(
        wait.on_catalog_answered("cat.b"),
        WaitResolution::RunFirst,
        "last catalog answering resolves wait to RunFirst"
    );
    assert!(!wait.is_waiting(), "wait clears after resolving");
    assert_eq!(
        wait.on_catalog_answered("cat.c"),
        WaitResolution::Idle,
        "subsequent answers return Idle"
    );
}

#[test]
fn tick_resolves_at_exact_deadline_and_cancel_stops_wait() {
    let mut wait = CatalogWait::new();
    let t0 = Timestamp(1_000);
    wait.start_query(vec![String::from("cat.slow")]);
    assert_eq!(
        wait.on_tick(t0),
        WaitResolution::Idle,
        "tick while idle returns Idle"
    );

    let deadline = Timestamp(t0.0 + CATALOG_WAIT_TIMEOUT_NANOS);
    let _decision = wait.on_enter(t0, SelectionState::Default, QueryState::NonEmpty);
    assert_eq!(
        wait.on_tick(Timestamp(deadline.0 - 1)),
        WaitResolution::StillWaiting,
        "1 ns before deadline stays waiting"
    );
    assert_eq!(
        wait.on_tick(deadline),
        WaitResolution::RunFirst,
        "at exact deadline resolves to RunFirst"
    );
    assert!(!wait.is_waiting(), "wait clears on timeout");

    // Cancel path and reset path.
    wait.start_query(vec![String::from("cat.slow")]);
    assert!(!wait.cancel(), "cancel when not waiting returns false");
    let _decision = wait.on_enter(t0, SelectionState::Default, QueryState::NonEmpty);
    assert!(wait.cancel(), "cancel when waiting returns true");
    assert!(!wait.is_waiting(), "cancel clears wait");
    assert_eq!(
        wait.on_tick(deadline),
        WaitResolution::Idle,
        "cancelled wait does not fire on tick"
    );

    wait.reset();
    assert_eq!(wait.pending_count(), 0, "reset clears pending set");
}

#[test]
fn catalog_queries_excludes_networked_catalogs_outside_symbol_scope() {
    let local = manifest_with("local.files", vec![Permission::Storage]);
    let remote = manifest_with(
        "remote.ex",
        vec![Permission::Net(vec![String::from("api.ex.com")])],
    );
    let catalogs = [("local.files", &local), ("remote.ex", &remote)];

    let unscoped = catalog_queries(catalogs, None, "btc 4h");
    assert_eq!(
        unscoped,
        vec![(String::from("local.files"), String::from("btc"))],
        "outside `@`, only local catalogs get the extracted symbol word"
    );

    let scoped = catalog_queries(catalogs, Some(Scope::Symbols), "btc usdt");
    assert_eq!(
        scoped,
        vec![
            (String::from("local.files"), String::from("btc usdt")),
            (String::from("remote.ex"), String::from("btc usdt")),
        ],
        "inside `@`, both local and networked catalogs get the full query"
    );
}

#[test]
fn on_enter_at_or_past_deadline_runs_now_and_clears_wait() {
    let mut wait = CatalogWait::new();
    wait.start_query([String::from("local.files")]);
    let t0 = Timestamp(10_000);
    let expected_deadline = Timestamp(t0.0 + CATALOG_WAIT_TIMEOUT_NANOS);
    assert_eq!(
        wait.on_enter(t0, SelectionState::Default, QueryState::NonEmpty),
        EnterDecision::Waiting {
            deadline: expected_deadline,
        },
        "first Enter starts waiting until deadline"
    );
    assert_eq!(
        wait.on_enter(
            expected_deadline,
            SelectionState::Default,
            QueryState::NonEmpty,
        ),
        EnterDecision::RunNow,
        "Enter at exact deadline runs immediately without waiting on on_tick"
    );
    assert!(!wait.is_waiting(), "wait clears when Enter expires it");
}
