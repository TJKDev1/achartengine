use achart_abi::manifest::{Manifest, Orders, Permission, Role};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{GrantCheck, Grants};
use crate::link::Inbox;

fn manifest(permissions: Vec<Permission>) -> Manifest {
    Manifest {
        id: "test.grants".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions,
        name: None,
        icon: None,
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| String::from(*item)).collect()
}

fn net(hosts: &[&str]) -> Permission {
    Permission::Net(strings(hosts))
}

fn secrets(names: &[&str]) -> Permission {
    Permission::Secrets(strings(names))
}

/// One of every kind that has no list.
fn flags() -> [Permission; 5] {
    [
        Permission::Storage,
        Permission::ReadGraph,
        Permission::Notify,
        Permission::Clipboard,
        Permission::FilesPick,
    ]
}

#[test]
fn the_default_grants_nothing() {
    let grants = Grants::default();
    assert!(grants.permissions().is_empty());
    for needed in flags() {
        assert!(!grants.allows(&needed), "{needed:?}");
    }
    assert!(!grants.allows(&net(&["example.com"])));
}

#[test]
fn a_permission_needs_both_the_manifest_and_the_user() {
    for permission in flags() {
        let asked = manifest(vec![permission.clone()]);
        let both = Grants::new(&asked, core::slice::from_ref(&permission));
        assert!(
            both.allows(&permission),
            "asked and approved: {permission:?}"
        );
        assert_eq!(both.permissions(), core::slice::from_ref(&permission));

        let not_approved = Grants::new(&asked, &[]);
        assert!(
            !not_approved.allows(&permission),
            "asked, not approved: {permission:?}"
        );

        let not_asked = Grants::new(&manifest(Vec::new()), core::slice::from_ref(&permission));
        assert!(
            !not_asked.allows(&permission),
            "approved, not asked: {permission:?}"
        );
        assert!(not_asked.permissions().is_empty());
    }
}

#[test]
fn a_flag_grants_only_its_own_kind() {
    let grants = Grants::new(&manifest(flags().to_vec()), &[Permission::Notify]);
    assert_eq!(grants.permissions(), [Permission::Notify]);
    for needed in flags() {
        assert_eq!(
            grants.allows(&needed),
            needed == Permission::Notify,
            "{needed:?}"
        );
    }
}

#[test]
fn partial_approval_keeps_the_rest() {
    let asked = manifest(vec![
        Permission::Storage,
        net(&["a.example"]),
        Permission::Notify,
    ]);
    let grants = Grants::new(&asked, &[Permission::Notify, Permission::Storage]);
    assert_eq!(
        grants.permissions(),
        [Permission::Storage, Permission::Notify],
        "in the manifest's order, without the network"
    );
    assert!(!grants.allows(&net(&["a.example"])));
}

#[test]
fn hosts_and_secret_names_are_the_ones_in_both_lists() {
    let asked = manifest(vec![
        net(&["a.example", "b.example", "c.example"]),
        secrets(&["key", "token"]),
    ]);
    let grants = Grants::new(
        &asked,
        &[
            net(&["c.example", "z.example", "a.example"]),
            secrets(&["token"]),
        ],
    );
    assert_eq!(
        grants.permissions(),
        [net(&["a.example", "c.example"]), secrets(&["token"])],
        "the manifest's order, nothing only one side has"
    );
    assert!(grants.allows(&net(&["a.example"])));
    assert!(grants.allows(&net(&["c.example", "a.example"])));
    assert!(!grants.allows(&net(&["b.example"])), "not approved");
    assert!(!grants.allows(&net(&["z.example"])), "not asked for");
    assert!(
        !grants.allows(&net(&["a.example", "b.example"])),
        "every host must be granted"
    );
    assert!(grants.allows(&secrets(&["token"])));
    assert!(!grants.allows(&secrets(&["key"])));
}

#[test]
fn a_list_with_nothing_in_both_grants_nothing() {
    let asked = manifest(vec![net(&["a.example"]), secrets(&["key"])]);
    let grants = Grants::new(&asked, &[net(&["b.example"]), secrets(&[])]);
    assert!(grants.permissions().is_empty());
    assert!(!grants.allows(&net(&[])), "an empty need isn't granted");
    assert!(!grants.allows(&secrets(&[])));
}

#[test]
fn orders_are_paper_unless_both_say_live() {
    let cases = [
        (Orders::Paper, Orders::Paper, Orders::Paper),
        (Orders::Paper, Orders::Live, Orders::Paper),
        (Orders::Live, Orders::Paper, Orders::Paper),
        (Orders::Live, Orders::Live, Orders::Live),
    ];
    for (asked, approved, granted) in cases {
        let grants = Grants::new(
            &manifest(vec![Permission::Orders(asked)]),
            &[Permission::Orders(approved)],
        );
        assert_eq!(
            grants.permissions(),
            [Permission::Orders(granted)],
            "asked {asked:?}, approved {approved:?}"
        );
        assert!(grants.allows(&Permission::Orders(Orders::Paper)));
        assert_eq!(
            grants.allows(&Permission::Orders(Orders::Live)),
            granted == Orders::Live,
            "live needs live: asked {asked:?}, approved {approved:?}"
        );
    }
}

#[test]
fn only_the_first_approval_of_a_kind_counts() {
    let asked = manifest(vec![net(&["a.example", "b.example"])]);
    let grants = Grants::new(&asked, &[net(&["a.example"]), net(&["b.example"])]);
    assert_eq!(grants.permissions(), [net(&["a.example"])]);
}

fn bus(publish: &[&str], subscribe: &[&str]) -> Permission {
    Permission::Bus {
        publish: strings(publish),
        subscribe: strings(subscribe),
    }
}

#[test]
fn bus_topics_are_the_ones_in_both_lists_of_each_kind() {
    let asked = manifest(vec![bus(&["alert", "orders"], &["selection", "crosshair"])]);
    let grants = Grants::new(&asked, &[bus(&["orders", "news"], &["crosshair", "alert"])]);
    assert_eq!(grants.permissions(), [bus(&["orders"], &["crosshair"])]);
    assert!(grants.allows(&bus(&["orders"], &[])));
    assert!(grants.allows(&bus(&[], &["crosshair"])));
    assert!(!grants.allows(&bus(&["alert"], &[])), "not approved");
    assert!(
        !grants.allows(&bus(&[], &["orders"])),
        "approved for publishing only"
    );
    assert!(
        !grants.allows(&bus(&[], &[])),
        "an empty need isn't granted"
    );
}

#[test]
fn a_bus_grant_may_have_one_list_empty() {
    let asked = manifest(vec![bus(&["alert"], &["selection"])]);
    let publish_only = Grants::new(&asked, &[bus(&["alert"], &[])]);
    assert_eq!(publish_only.permissions(), [bus(&["alert"], &[])]);
    let nothing = Grants::new(&asked, &[bus(&["news"], &["news"])]);
    assert!(nothing.permissions().is_empty(), "no topic in both");
}

#[test]
fn user_hosts_grant_the_hosts_the_user_named() {
    let asked = manifest(vec![Permission::Storage, Permission::UserHosts]);
    let grants = Grants::new(
        &asked,
        &[
            Permission::Storage,
            net(&["hooks.example.com", "my.server"]),
        ],
    );
    assert_eq!(
        grants.permissions(),
        [
            Permission::Storage,
            net(&["hooks.example.com", "my.server"])
        ],
        "net, where the manifest asks for user-hosts"
    );
    assert!(grants.allows(&net(&["my.server"])));
    assert!(!grants.allows(&net(&["other.example"])));
    assert!(
        !grants.allows(&Permission::UserHosts),
        "only net is granted"
    );
}

#[test]
fn user_hosts_join_the_manifest_s_own_net() {
    let asked = manifest(vec![
        net(&["a.example", "b.example"]),
        Permission::UserHosts,
    ]);
    let grants = Grants::new(&asked, &[net(&["b.example", "my.server"])]);
    assert_eq!(
        grants.permissions(),
        [net(&["b.example", "my.server"])],
        "one net, without the listed host the user didn't approve"
    );
}

#[test]
fn user_hosts_grant_nothing_without_a_host() {
    let asked = manifest(vec![Permission::UserHosts]);
    assert!(Grants::new(&asked, &[]).permissions().is_empty());
    assert!(Grants::new(&asked, &[net(&[])]).permissions().is_empty());
    let unasked = Grants::new(&manifest(Vec::new()), &[net(&["my.server"])]);
    assert!(
        unasked.permissions().is_empty(),
        "the manifest must ask for user-hosts"
    );
}

#[test]
fn for_palette_drops_bus_clipboard_files_and_read_graph_and_keeps_the_rest() {
    let all = vec![
        net(&["api.example.com"]),
        Permission::Storage,
        secrets(&["api_key"]),
        Permission::Orders(Orders::Paper),
        Permission::Notify,
        bus(&["alert"], &["crosshair"]),
        Permission::Clipboard,
        Permission::FilesPick,
        Permission::ReadGraph,
    ];
    let mut grants = Grants::new(&manifest(all.clone()), &all);
    grants.restrict_for_palette();
    assert_eq!(
        grants.permissions(),
        [
            net(&["api.example.com"]),
            Permission::Storage,
            secrets(&["api_key"]),
            Permission::Orders(Orders::Paper),
            Permission::Notify,
        ],
        "keeps net, storage, secrets, orders and notify"
    );
    assert!(!grants.allows(&bus(&["alert"], &[])), "bus publish dropped");
    assert!(
        !grants.allows(&bus(&[], &["crosshair"])),
        "bus subscribe dropped"
    );
    assert!(!grants.allows(&Permission::Clipboard), "clipboard dropped");
    assert!(!grants.allows(&Permission::FilesPick), "files dropped");
    assert!(!grants.allows(&Permission::ReadGraph), "read-graph dropped");
}

#[test]
fn a_palette_instances_check_records_only_what_a_grant_would_allow() {
    let mut grants = Grants::new(
        &manifest(vec![Permission::Clipboard]),
        &[Permission::Clipboard],
    );
    grants.restrict_for_palette();
    let inbox = Inbox::default();
    let check = GrantCheck {
        grants: &grants,
        refusals: Some(&inbox),
        palette: true,
    };
    assert!(!check.allows(&Permission::Clipboard));
    assert!(!check.allows(&Permission::ReadGraph));
    assert_eq!(
        inbox.refused_permissions(),
        [],
        "no grant lets a palette instance read the clipboard or the graph"
    );
    assert!(!check.allows(&net(&["a.example"])));
    assert_eq!(inbox.refused_permissions(), [net(&["a.example"])]);
}

#[test]
fn a_catalogs_check_records_each_refused_permission_once_and_stops_at_sixteen() {
    let grants = Grants::new(&manifest(vec![net(&["a.example"])]), &[net(&["a.example"])]);
    let inbox = Inbox::default();
    let check = GrantCheck {
        grants: &grants,
        refusals: Some(&inbox),
        palette: false,
    };
    assert!(check.allows(&net(&["a.example"])));
    assert_eq!(
        inbox.refused_permissions(),
        [],
        "an allowed call isn't a refusal"
    );
    assert!(!check.allows(&Permission::Storage));
    assert!(!check.allows(&net(&["b.example"])));
    assert!(!check.allows(&Permission::Storage));
    assert_eq!(
        inbox.refused_permissions(),
        [Permission::Storage, net(&["b.example"])],
        "each once, in the order of its first refusal"
    );
    for host in 0..20 {
        assert!(!check.allows(&net(&[&alloc::format!("{host}.example")])));
    }
    assert_eq!(inbox.refused_permissions().len(), 16);
}

#[test]
fn a_check_without_an_inbox_refuses_as_the_grants_do() {
    let grants = Grants::new(&manifest(vec![net(&["a.example"])]), &[net(&["a.example"])]);
    let check = GrantCheck::from(&grants);
    assert!(check.refusals.is_none());
    assert!(check.allows(&net(&["a.example"])));
    assert!(!check.allows(&net(&["b.example"])));
}
