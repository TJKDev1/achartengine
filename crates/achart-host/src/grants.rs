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
    /// both ask for, narrowed to what both allow. Net hosts and secret names are the ones in
    /// both lists, and `orders` is paper unless both say live.
    ///
    /// A list with nothing in both grants nothing. Only the first approval of each kind counts.
    #[must_use]
    pub fn new(manifest: &Manifest, approved: &[Permission]) -> Self {
        Self {
            permissions: manifest
                .permissions
                .iter()
                .filter_map(|asked| narrow(asked, approved))
                .collect(),
        }
    }

    /// Whether the plugin may do what `needed` describes. A call needs a narrow permission,
    /// such as [`Permission::Net`] with the one host it connects to; it's allowed if the grants
    /// cover all of it.
    #[must_use]
    pub fn allows(&self, needed: &Permission) -> bool {
        narrow(needed, &self.permissions).as_ref() == Some(needed)
    }

    /// The permissions granted, at most one of each kind, so the app can show them.
    #[must_use]
    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }
}

/// The part of `asked` that the first permission of its kind in `approved` allows, or `None` if
/// `approved` has none of that kind or the part is empty.
fn narrow(asked: &Permission, approved: &[Permission]) -> Option<Permission> {
    // This match lists every kind, so a new one must decide here how it narrows. The lookups
    // inside only pick out the first approval of one kind, which a new kind can't change.
    match asked {
        Permission::Net(hosts) => {
            let approved = approved.iter().find_map(|permission| {
                if let Permission::Net(hosts) = permission {
                    Some(hosts)
                } else {
                    None
                }
            })?;
            Some(Permission::Net(in_both(hosts, approved)?))
        }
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
