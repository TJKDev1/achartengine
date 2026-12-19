//! The permissions a plugin instance has: those its manifest asks for and the user approved
//! (DESIGN §8).

use achart_abi::manifest::{Manifest, Orders, Permission};
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

use crate::link::Inbox;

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
    /// `user-hosts` grants the hosts the user named (ADR 0029): a manifest that asks for it gets
    /// one `net` grant of every host in the user's `net` approval, in place of its own `net`
    /// and `user-hosts`, where the first of them is.
    ///
    /// A list with nothing in both grants nothing. Only the first approval of each kind counts.
    #[must_use]
    pub fn new(manifest: &Manifest, approved: &[Permission]) -> Self {
        let user_hosts = manifest.permissions.contains(&Permission::UserHosts);
        let mut net_granted = false;
        let permissions = manifest
            .permissions
            .iter()
            .filter_map(|asked| {
                let named_by_user =
                    user_hosts && matches!(asked, Permission::Net(_) | Permission::UserHosts);
                if !named_by_user {
                    return narrow(asked, approved);
                }
                let first = !mem::replace(&mut net_granted, true);
                first.then(|| user_named(approved)).flatten()
            })
            .collect();
        Self { permissions }
    }

    /// Whether the plugin may do what `needed` describes. A call needs a narrow permission,
    /// such as [`Permission::Net`] with the one host it connects to; it's allowed if the grants
    /// cover all of it.
    #[must_use]
    pub fn allows(&self, needed: &Permission) -> bool {
        narrow(needed, &self.permissions).as_ref() == Some(needed)
    }

    /// The orders the plugin may send, or `None` without the `orders` permission.
    #[must_use]
    pub fn orders(&self) -> Option<Orders> {
        self.permissions.iter().find_map(|permission| {
            if let Permission::Orders(orders) = permission {
                Some(*orders)
            } else {
                None
            }
        })
    }

    /// The permissions granted, at most one of each kind, so the app can show them.
    #[must_use]
    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }

    /// Drops the permissions a palette instance may not use (ADR 0075): `bus`, `clipboard`,
    /// `files: pick` and `read-graph`, so no text reaches the instance except through the
    /// palette's requests.
    pub(crate) fn restrict_for_palette(&mut self) {
        self.permissions.retain(palette_may_hold);
    }
}

/// Whether a palette instance may hold `permission` when the user grants it (ADR 0075).
fn palette_may_hold(permission: &Permission) -> bool {
    match permission {
        Permission::Net(_)
        | Permission::Storage
        | Permission::Secrets(_)
        | Permission::Orders(_)
        | Permission::Notify => true,
        Permission::Bus { .. }
        | Permission::Clipboard
        | Permission::FilesPick
        | Permission::ReadGraph
        | Permission::UserHosts => false,
    }
}

/// A plugin instance's grants, as its services check its calls against them. The check of a
/// catalog or a palette instance also records each permission it refuses, for
/// [`PluginCatalog::refused_permissions`](crate::PluginCatalog::refused_permissions) (ADR 0067)
/// and [`PluginPalette::refused_permissions`](crate::PluginPalette::refused_permissions)
/// (ADR 0075).
#[derive(Clone, Copy, Debug)]
pub(crate) struct GrantCheck<'g> {
    pub(crate) grants: &'g Grants,
    /// Where a catalog's or a palette instance's check records the permissions it refuses.
    /// `None` for every other instance.
    pub(crate) refusals: Option<&'g Inbox>,
    /// Whether the instance is a palette instance, whose check records only the permissions a
    /// grant would let it use.
    pub(crate) palette: bool,
}

impl GrantCheck<'_> {
    /// Whether the plugin may do what `needed` describes, as [`Grants::allows`] says. A check
    /// with `refusals` records `needed` there when the answer is no, unless no grant would let
    /// a palette instance use it.
    pub(crate) fn allows(self, needed: &Permission) -> bool {
        let allowed = self.grants.allows(needed);
        if !allowed
            && let Some(refusals) = self.refusals
            && (!self.palette || palette_may_hold(needed))
        {
            refusals.record_refused_permission(needed);
        }
        allowed
    }
}

/// Grants that record nothing, for the tests of the call checks.
impl<'g> From<&'g Grants> for GrantCheck<'g> {
    fn from(grants: &'g Grants) -> Self {
        Self {
            grants,
            refusals: None,
            palette: false,
        }
    }
}

/// The part of `asked` that the first permission of its kind in `approved` allows, or `None` if
/// `approved` has none of that kind or the part is empty.
fn narrow(asked: &Permission, approved: &[Permission]) -> Option<Permission> {
    // This match lists every kind, so a new one must decide here how it narrows. The lookups
    // inside only pick out the first approval of one kind, which a new kind can't change.
    match asked {
        Permission::Net(hosts) => Some(Permission::Net(in_both(hosts, approved_hosts(approved)?)?)),
        // `Grants::new` turns it into `net`, and no call needs it.
        Permission::UserHosts => None,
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

/// A `net` grant of every host in the user's `net` approval, or `None` if there are none.
fn user_named(approved: &[Permission]) -> Option<Permission> {
    let hosts = approved_hosts(approved)?;
    (!hosts.is_empty()).then(|| Permission::Net(hosts.clone()))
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
