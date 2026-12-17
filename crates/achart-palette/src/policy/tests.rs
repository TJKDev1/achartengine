use alloc::string::String;
use alloc::vec;

use achart_abi::commands::CommandFlags;
use achart_abi::manifest::{Orders, Permission};

use super::*;
use crate::test_support::{command_with, manifest_with};

#[test]
fn network_detection_covers_net_and_user_hosts_only() {
    let local = manifest_with(
        "local.ind",
        vec![
            Permission::Storage,
            Permission::ReadGraph,
            Permission::Notify,
            Permission::Clipboard,
            Permission::FilesPick,
            Permission::Secrets(vec![String::from("k")]),
            Permission::Orders(Orders::Paper),
            Permission::Bus {
                publish: vec![String::from("t")],
                subscribe: vec![String::from("s")],
            },
        ],
    );
    assert!(
        !has_network(&local),
        "non-network permissions must not report network access"
    );

    let net = manifest_with(
        "net.src",
        vec![Permission::Net(vec![String::from("api.example.com")])],
    );
    assert!(has_network(&net), "Permission::Net must report network");

    let user_hosts = manifest_with("hook.sink", vec![Permission::UserHosts]);
    assert!(
        has_network(&user_hosts),
        "Permission::UserHosts must report network"
    );
}

#[test]
fn containment_allow_list_accepts_only_empty_storage_and_subscribe_only_bus() {
    let empty = manifest_with("pure.sma", vec![]);
    assert!(is_contained(&empty), "no permissions is contained");
    assert_eq!(containment_rejection(&empty), None, "no rejection reason");

    let storage_and_sub = manifest_with(
        "sub.ind",
        vec![
            Permission::Storage,
            Permission::Bus {
                publish: vec![],
                subscribe: vec![String::from("crosshair")],
            },
        ],
    );
    assert!(
        is_contained(&storage_and_sub),
        "storage + subscribe-only bus stays contained"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one short case per disallowed permission"
)]
fn containment_rejects_every_disallowed_permission_with_short_label() {
    let cases = [
        (
            Permission::Orders(Orders::Paper),
            ContainmentReason::Orders,
            "No orders",
        ),
        (
            Permission::Orders(Orders::Live),
            ContainmentReason::Orders,
            "No orders",
        ),
        (
            Permission::Secrets(vec![String::from("tok")]),
            ContainmentReason::Secrets,
            "No secrets",
        ),
        (
            Permission::Net(vec![String::from("a.com")]),
            ContainmentReason::Network,
            "No network",
        ),
        (
            Permission::UserHosts,
            ContainmentReason::Network,
            "No network",
        ),
        (
            Permission::Bus {
                publish: vec![String::from("a")],
                subscribe: vec![],
            },
            ContainmentReason::Permission,
            "Not contained",
        ),
        (
            Permission::ReadGraph,
            ContainmentReason::Permission,
            "Not contained",
        ),
        (
            Permission::Notify,
            ContainmentReason::Permission,
            "Not contained",
        ),
        (
            Permission::Clipboard,
            ContainmentReason::Permission,
            "Not contained",
        ),
        (
            Permission::FilesPick,
            ContainmentReason::Permission,
            "Not contained",
        ),
    ];
    for (perm, expected, label) in cases {
        let m = manifest_with("p.test", vec![perm]);
        assert!(!is_contained(&m), "disallowed permission is not contained");
        assert_eq!(
            containment_rejection(&m),
            Some(expected),
            "rejection matches"
        );
        assert_eq!(expected.label(), label, "reason label matches ADR 0075");
    }
}

#[test]
fn containment_rejection_orders_priority_regardless_of_manifest_order() {
    let all = manifest_with(
        "all.perms",
        vec![
            Permission::Clipboard,
            Permission::UserHosts,
            Permission::Secrets(vec![String::from("api")]),
            Permission::Orders(Orders::Paper),
        ],
    );
    assert_eq!(
        containment_rejection(&all),
        Some(ContainmentReason::Orders),
        "orders takes precedence over secrets, network and other permissions"
    );

    let reverse = manifest_with(
        "rev.perms",
        vec![
            Permission::Orders(Orders::Live),
            Permission::Secrets(vec![String::from("api")]),
            Permission::Net(vec![String::from("x.com")]),
            Permission::Notify,
        ],
    );
    assert_eq!(
        containment_rejection(&reverse),
        Some(ContainmentReason::Orders),
        "priority stays orders even when listed first"
    );

    let secrets_and_net = manifest_with(
        "sec.net",
        vec![
            Permission::Net(vec![String::from("x.com")]),
            Permission::Secrets(vec![String::from("api")]),
            Permission::ReadGraph,
        ],
    );
    assert_eq!(
        containment_rejection(&secrets_and_net),
        Some(ContainmentReason::Secrets),
        "secrets takes precedence over network and general permissions"
    );

    let net_and_clip = manifest_with(
        "net.clip",
        vec![Permission::Clipboard, Permission::UserHosts],
    );
    assert_eq!(
        containment_rejection(&net_and_clip),
        Some(ContainmentReason::Network),
        "network takes precedence over general permissions"
    );
}

#[test]
fn sensitive_plugin_and_command_checks() {
    let paper = manifest_with("p.paper", vec![Permission::Orders(Orders::Paper)]);
    let live = manifest_with("p.live", vec![Permission::Orders(Orders::Live)]);
    let secrets = manifest_with("p.sec", vec![Permission::Secrets(vec![String::from("k")])]);
    let net_only = manifest_with(
        "p.net",
        vec![
            Permission::Net(vec![String::from("x.com")]),
            Permission::Storage,
            Permission::ReadGraph,
            Permission::Notify,
            Permission::Clipboard,
            Permission::FilesPick,
            Permission::UserHosts,
            Permission::Bus {
                publish: vec![String::from("a")],
                subscribe: vec![String::from("b")],
            },
        ],
    );
    assert!(is_sensitive_plugin(&paper), "paper orders is sensitive");
    assert!(is_sensitive_plugin(&live), "live orders is sensitive");
    assert!(is_sensitive_plugin(&secrets), "secrets is sensitive");
    assert!(
        !is_sensitive_plugin(&net_only),
        "network and non-order/secret permissions are not sensitive"
    );

    let plain_cmd = command_with("cmd.plain", "Plain", CommandFlags::default());
    let sens_cmd = command_with(
        "cmd.sens",
        "Danger",
        CommandFlags {
            sensitive: true,
            ..CommandFlags::default()
        },
    );
    assert!(
        !is_sensitive_command(&plain_cmd, None),
        "plain app command is not sensitive"
    );
    assert!(
        is_sensitive_command(&sens_cmd, None),
        "sensitive flag makes app command sensitive"
    );
    assert!(
        is_sensitive_command(&plain_cmd, Some(&paper)),
        "command of sensitive plugin is sensitive even without flag"
    );
    assert!(
        !is_sensitive_command(&plain_cmd, Some(&net_only)),
        "plain command of non-sensitive plugin is not sensitive"
    );
}
