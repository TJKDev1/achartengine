use achart_abi::Services;
use achart_abi::services::{Needed, Provided, Version, VersionRange};
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{Dependent, NeedProblem, Provider, ServiceRegistry, UnmetNeed};

fn provides(list: &[(&str, &str)]) -> Services {
    Services {
        provides: list
            .iter()
            .map(|&(name, version)| Provided {
                name: name.into(),
                version: Version::parse(version).unwrap(),
            })
            .collect(),
        needs: Vec::new(),
    }
}

fn need(name: &str, range: &str) -> Needed {
    Needed {
        name: name.into(),
        range: VersionRange::parse(range).unwrap(),
    }
}

fn needs(list: &[(&str, &str)]) -> Services {
    Services {
        provides: Vec::new(),
        needs: list
            .iter()
            .map(|&(name, range)| need(name, range))
            .collect(),
    }
}

fn provider(plugin: &str, version: &str) -> Provider {
    Provider {
        plugin: plugin.into(),
        version: Version::parse(version).unwrap(),
    }
}

#[test]
fn a_need_resolves_to_the_highest_version_its_range_takes() {
    let mut registry = ServiceRegistry::default();
    registry.install("p.a", provides(&[("search", "1.2.0")]));
    registry.install("p.b", provides(&[("search", "1.4.1")]));
    registry.install("p.c", provides(&[("search", "2.0.0")]));
    registry.install(
        "p.d",
        provides(&[("search", "1.1.0"), ("calendar", "9.0.0")]),
    );
    for (range, expected) in [
        ("^1", provider("p.b", "1.4.1")),
        ("^1.2, <1.4", provider("p.a", "1.2.0")),
        ("*", provider("p.c", "2.0.0")),
        ("~1.1", provider("p.d", "1.1.0")),
    ] {
        assert_eq!(
            registry.resolve("p.x", &need("search", range), None),
            Ok(expected),
            "{range}"
        );
    }
}

#[test]
fn equal_versions_go_to_the_first_id_whatever_the_install_order() {
    for order in [["p.b", "p.a"], ["p.a", "p.b"]] {
        let mut registry = ServiceRegistry::default();
        for plugin in order {
            registry.install(plugin, provides(&[("search", "1.0.0")]));
        }
        assert_eq!(
            registry.resolve("p.x", &need("search", "^1"), None),
            Ok(provider("p.a", "1.0.0")),
            "installed as {order:?}"
        );
    }
}

#[test]
fn an_unmet_need_says_whether_the_service_is_missing_or_too_old() {
    let mut registry = ServiceRegistry::default();
    assert_eq!(
        registry.resolve("p.x", &need("search", "^1"), None),
        Err(NeedProblem::Missing)
    );
    registry.install("p.b", provides(&[("search", "0.9.0")]));
    registry.install("p.a", provides(&[("search", "2.1.0")]));
    assert_eq!(
        registry.resolve("p.x", &need("search", "^1"), None),
        Err(NeedProblem::Incompatible {
            offered: vec![provider("p.a", "2.1.0"), provider("p.b", "0.9.0")],
        }),
        "listed in id order"
    );
}

#[test]
fn a_need_never_resolves_to_its_own_plugin_or_the_one_left_out() {
    let mut registry = ServiceRegistry::default();
    registry.install("p.a", provides(&[("search", "1.0.0")]));
    assert_eq!(
        registry.resolve("p.a", &need("search", "^1"), None),
        Err(NeedProblem::Missing),
        "itself"
    );
    assert_eq!(
        registry.resolve("p.x", &need("search", "^1"), Some("p.a")),
        Err(NeedProblem::Missing),
        "left out"
    );
}

#[test]
fn unmet_needs_list_every_plugin_by_id() {
    let mut registry = ServiceRegistry::default();
    registry.install("p.z", needs(&[("search", "^1"), ("calendar", "^2")]));
    registry.install("p.y", needs(&[("calendar", "^1")]));
    registry.install("p.c", provides(&[("calendar", "1.5.0")]));
    let unmet = registry.unmet_needs();
    assert_eq!(
        unmet,
        [
            UnmetNeed {
                plugin: "p.z".into(),
                need: need("search", "^1"),
                problem: NeedProblem::Missing,
            },
            UnmetNeed {
                plugin: "p.z".into(),
                need: need("calendar", "^2"),
                problem: NeedProblem::Incompatible {
                    offered: vec![provider("p.c", "1.5.0")],
                },
            },
        ],
        "p.y's need is met"
    );
    assert_eq!(registry.unmet_needs_of("p.y"), []);
    assert_eq!(registry.unmet_needs_of("p.z"), unmet);
    assert_eq!(registry.unmet_needs_of("p.none"), [], "not installed");
    assert_eq!(
        unmet.iter().map(ToString::to_string).collect::<Vec<_>>(),
        [
            "`p.z` needs `search` ^1, which no installed plugin provides",
            "`p.z` needs `calendar` ^2, but the installed plugins provide only 1.5.0 in `p.c`",
        ]
    );
    registry.install("p.d", provides(&[("calendar", "1.6.0")]));
    assert_eq!(
        registry
            .unmet_needs_of("p.z")
            .last()
            .map(ToString::to_string)
            .as_deref(),
        Some(
            "`p.z` needs `calendar` ^2, but the installed plugins provide only 1.5.0 in `p.c`, \
             1.6.0 in `p.d`"
        ),
        "a comma between providers"
    );
}

#[test]
fn installing_again_replaces_and_removing_forgets() {
    let mut registry = ServiceRegistry::default();
    registry.install("p.y", needs(&[("search", "^2")]));
    registry.install("p.a", provides(&[("search", "1.0.0")]));
    assert_eq!(registry.unmet_needs().len(), 1);
    registry.install("p.a", provides(&[("search", "2.0.0")]));
    assert_eq!(registry.unmet_needs(), [], "the new version meets it");
    registry.remove("p.a");
    assert_eq!(
        registry
            .unmet_needs_of("p.y")
            .first()
            .map(|unmet| &unmet.problem),
        Some(&NeedProblem::Missing)
    );
}

#[test]
fn dependents_are_the_needs_a_provider_meets_with_their_fallbacks() {
    let mut registry = ServiceRegistry::default();
    registry.install(
        "p.new",
        provides(&[("search", "1.4.0"), ("calendar", "1.0.0")]),
    );
    registry.install("p.old", provides(&[("search", "1.1.0")]));
    registry.install("p.x", needs(&[("search", "^1.2"), ("calendar", "^1")]));
    registry.install("p.y", needs(&[("search", "^1")]));
    registry.install("p.z", needs(&[("search", "=1.1")]));
    assert_eq!(
        registry.dependents("p.new"),
        [
            Dependent {
                plugin: "p.x".into(),
                need: need("search", "^1.2"),
                fallback: None,
            },
            Dependent {
                plugin: "p.x".into(),
                need: need("calendar", "^1"),
                fallback: None,
            },
            Dependent {
                plugin: "p.y".into(),
                need: need("search", "^1"),
                fallback: Some(provider("p.old", "1.1.0")),
            },
        ],
        "p.z's need resolves to p.old"
    );
    assert_eq!(
        registry.dependents("p.old"),
        [Dependent {
            plugin: "p.z".into(),
            need: need("search", "=1.1"),
            fallback: None,
        }]
    );
    assert_eq!(registry.dependents("p.x"), [], "it provides nothing");
}
