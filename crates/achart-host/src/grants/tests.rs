use achart_abi::manifest::{Manifest, Orders, Permission, Role};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::Grants;

fn manifest(permissions: Vec<Permission>) -> Manifest {
    Manifest {
        id: "test.grants".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions,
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
