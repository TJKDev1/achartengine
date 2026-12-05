//! The permissions a plugin instance has: those its manifest asks for and the user approved
//! (DESIGN §8).

use achart_abi::manifest::{Manifest, Orders, Permission};
use alloc::string::String;
use alloc::vec::Vec;

/// The permissions a plugin instance runs with. Give them to its
/// [`HostServices`](crate::HostServices), which refuses a host call they don't allow with
/// [`ErrorKind::Denied`](achart_abi::ErrorKind::Denied).
///
/// The user may approve fewer permissions than a plugin asks for, and the plugin still runs:
/// it learns of each missing one when a call needs it, and can carry on without it. A plugin
/// gets nothing its manifest doesn't ask for, whatever the user approved, so the manifest the
/// user reviewed at install bounds what the plugin can do.
///
/// The default grants nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// At most one of each kind, in the manifest's order.
    permissions: Vec<Permission>,
}

impl Grants {
    /// What a plugin with `manifest` may do when the user approved `approved`: each permission
    /// both ask for, narrowed to what both allow. Net hosts, secret names and bus topics are the
    /// ones in both lists, and `orders` is paper unless both say live.
    ///
    /// A manifest that asks for [`Permission::UserHosts`] gets every host of the user's `net`
    /// approval, since the user named them (ADR 0029). They're granted as
    /// [`Permission::Net`], in place of the manifest's `net` if it has one, or else where it
    /// asks for `user-hosts`.
    ///
    /// A list with nothing in both grants nothing. Only the first approval of each kind counts.
    #[must_use]
    pub fn new(manifest: &Manifest, approved: &[Permission]) -> Self {
        let hosts = if manifest.permissions.contains(&Permission::UserHosts) {
            Hosts::UserNamed {
                manifest_has_net: manifest
                    .permissions
                    .iter()
                    .any(|asked| matches!(asked, Permission::Net(_))),
            }
        } else {
            Hosts::Listed
        };
        Self {
            permissions: manifest
                .permissions
                .iter()
                .filter_map(|asked| narrow(asked, approved, hosts))
                .collect(),
        }
    }

    /// Whether the plugin may do what `needed` describes. A call needs a narrow permission,
    /// such as [`Permission::Net`] with the one host it connects to; it's allowed if the grants
    /// cover all of it.
    #[must_use]
    pub fn allows(&self, needed: &Permission) -> bool {
        narrow(needed, &self.permissions, Hosts::Listed).as_ref() == Some(needed)
    }

    /// The permissions granted, at most one of each kind, so the app can show them.
    #[must_use]
    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }
}

/// Which hosts a `net` grant may hold.
#[derive(Clone, Copy)]
enum Hosts {
    /// Those the manifest lists.
    Listed,
    /// Any the user approves, since the manifest asks for `user-hosts`. They go to the
    /// manifest's `net`, if it has one.
    UserNamed { manifest_has_net: bool },
}

/// The part of `asked` that the first permission of its kind in `approved` allows, or `None` if
/// `approved` has none of that kind or the part is empty.
fn narrow(asked: &Permission, approved: &[Permission], hosts: Hosts) -> Option<Permission> {
    // This match lists every kind, so a new one must decide here how it narrows. The lookups
    // inside only pick out the first approval of one kind, which a new kind can't change.
    match asked {
        Permission::Net(listed) => {
            let approved = approved_hosts(approved)?;
            match hosts {
                Hosts::Listed => Some(Permission::Net(in_both(listed, approved)?)),
                Hosts::UserNamed { .. } => user_named(approved),
            }
        }
        Permission::UserHosts => match hosts {
            Hosts::UserNamed {
                manifest_has_net: false,
            } => user_named(approved_hosts(approved)?),
            Hosts::UserNamed {
                manifest_has_net: true,
            }
            | Hosts::Listed => None,
        },
        Permission::Secrets(names) => {
            let approved = approved.iter().find_map(|permission| {
                if let Permission::Secrets(names) = permission {
                    Some(names)
                } else {
                    None
                }
            })?;
            Some(Permission::Secrets(in_both(names, approved)?))
        }
        Permission::Bus { publish, subscribe } => narrow_bus(publish, subscribe, approved),
        Permission::Orders(asked) => {
            let approved = approved.iter().find_map(|permission| {
                if let Permission::Orders(orders) = permission {
                    Some(*orders)
                } else {
                    None
                }
            })?;
            Some(Permission::Orders(match (asked, approved) {
                (Orders::Live, Orders::Live) => Orders::Live,
                (Orders::Paper, Orders::Paper | Orders::Live) | (Orders::Live, Orders::Paper) => {
                    Orders::Paper
                }
            }))
        }
        // Permissions without a list are approved or not.
        Permission::Storage
        | Permission::ReadGraph
        | Permission::Notify
        | Permission::Clipboard
        | Permission::FilesPick => approved.contains(asked).then(|| asked.clone()),
    }
}

/// The topics of each list that the first `bus` in `approved` also has, or `None` if both
/// lists come out empty.
fn narrow_bus(
    publish: &[String],
    subscribe: &[String],
    approved: &[Permission],
) -> Option<Permission> {
    let (approved_publish, approved_subscribe) = approved.iter().find_map(|permission| {
        if let Permission::Bus { publish, subscribe } = permission {
            Some((publish, subscribe))
        } else {
            None
        }
    })?;
    let publish = in_both(publish, approved_publish).unwrap_or_default();
    let subscribe = in_both(subscribe, approved_subscribe).unwrap_or_default();
    (!(publish.is_empty() && subscribe.is_empty()))
        .then_some(Permission::Bus { publish, subscribe })
}

/// The hosts of the first `net` in `approved`.
fn approved_hosts(approved: &[Permission]) -> Option<&Vec<String>> {
    approved.iter().find_map(|permission| {
        if let Permission::Net(hosts) = permission {
            Some(hosts)
        } else {
            None
        }
    })
}

/// A `net` grant of the hosts the user named, or `None` if they named none.
fn user_named(hosts: &[String]) -> Option<Permission> {
    (!hosts.is_empty()).then(|| Permission::Net(hosts.to_vec()))
}

/// The strings of `asked` that `approved` also has, in `asked`'s order, or `None` if there are
/// none.
fn in_both(asked: &[String], approved: &[String]) -> Option<Vec<String>> {
    let both: Vec<String> = asked
        .iter()
        .filter(|item| approved.contains(item))
        .cloned()
        .collect();
    (!both.is_empty()).then_some(both)
}

#[cfg(test)]
mod tests;
