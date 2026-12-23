//! Plugin permission policy for the command palette (ADR 0075, DESIGN §8).
//!
//! Grants can change while text a plugin received sits in its store, so the palette decides from
//! the plugin's [`Manifest`] what it could ever be granted rather than its current grants.

use achart_abi::commands::Command;
use achart_abi::manifest::{Manifest, Permission};

#[cfg(test)]
mod tests;

/// Why a plugin is not contained under ADR 0075's allow-list.
///
/// Ordered from highest to lowest rejection priority (`Orders` < `Secrets` < `Network` <
/// `Permission`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContainmentReason {
    /// The manifest asks for `orders`, paper or live.
    Orders,
    /// The manifest asks for `secrets`.
    Secrets,
    /// The manifest asks for `net` or `user-hosts`.
    Network,
    /// The manifest asks for another permission outside the allow-list, such as `clipboard`,
    /// `files-pick`, `read-graph`, `notify`, or publishing on a bus topic.
    Permission,
}

impl ContainmentReason {
    /// A short reason of one to three words for a greyed plan step (ADR 0075).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Orders => "No orders",
            Self::Secrets => "No secrets",
            Self::Network => "No network",
            Self::Permission => "Not contained",
        }
    }
}

/// Whether `manifest` asks for network access (`net` or `user-hosts`), whatever the user granted.
#[must_use]
pub fn has_network(manifest: &Manifest) -> bool {
    manifest
        .permissions
        .iter()
        .any(|permission| match permission {
            Permission::Net(_) | Permission::UserHosts => true,
            Permission::Storage
            | Permission::Secrets(_)
            | Permission::Orders(_)
            | Permission::ReadGraph
            | Permission::Notify
            | Permission::Clipboard
            | Permission::FilesPick
            | Permission::Bus { .. } => false,
        })
}

/// Whether `manifest` is contained under ADR 0075's allow-list: it asks for no permission except
/// `storage` and `bus` subscriptions with no topic to publish on.
///
/// Plans, live previews, and Ask context inputs use this allow-list so any permission added to
/// ADR 0012 later stays out until a record lets it in.
#[must_use]
pub fn is_contained(manifest: &Manifest) -> bool {
    containment_rejection(manifest).is_none()
}

/// Whether a plugin with `manifest` may run as the preview of a row the user has only selected
/// (#849): it asks for nothing but bus subscriptions.
///
/// This is stricter than [`is_contained`], which a form's preview needs: a plugin with `storage`
/// could write to its store, which taking the preview back doesn't undo.
#[must_use]
pub fn previews_before_a_pick(manifest: &Manifest) -> bool {
    manifest
        .permissions
        .iter()
        .all(|permission| match permission {
            Permission::Bus { publish, .. } => publish.is_empty(),
            Permission::Net(_)
            | Permission::Storage
            | Permission::Secrets(_)
            | Permission::Orders(_)
            | Permission::ReadGraph
            | Permission::Notify
            | Permission::Clipboard
            | Permission::FilesPick
            | Permission::UserHosts => false,
        })
}

/// Why `manifest` fails the containment allow-list, or `None` if it is contained.
///
/// When a manifest asks for several disallowed permissions, orders take precedence over secrets,
/// secrets over network, and network over any other disallowed permission.
#[must_use]
pub fn containment_rejection(manifest: &Manifest) -> Option<ContainmentReason> {
    let mut worst: Option<ContainmentReason> = None;
    for permission in &manifest.permissions {
        let reason = match permission {
            Permission::Orders(_) => Some(ContainmentReason::Orders),
            Permission::Secrets(_) => Some(ContainmentReason::Secrets),
            Permission::Net(_) | Permission::UserHosts => Some(ContainmentReason::Network),
            Permission::Bus { publish, .. } if !publish.is_empty() => {
                Some(ContainmentReason::Permission)
            }
            Permission::ReadGraph
            | Permission::Notify
            | Permission::Clipboard
            | Permission::FilesPick => Some(ContainmentReason::Permission),
            Permission::Storage | Permission::Bus { .. } => None,
        };
        if let Some(reason) = reason {
            worst = Some(worst.map_or(reason, |cur| cur.min(reason)));
        }
    }
    worst
}

/// Whether `manifest` is sensitive: it asks for `orders` (paper or live) or `secrets`, whatever
/// the user granted. Every command of a sensitive plugin is sensitive (ADR 0075).
#[must_use]
pub fn is_sensitive_plugin(manifest: &Manifest) -> bool {
    manifest
        .permissions
        .iter()
        .any(|permission| match permission {
            Permission::Orders(_) | Permission::Secrets(_) => true,
            Permission::Net(_)
            | Permission::Storage
            | Permission::ReadGraph
            | Permission::Notify
            | Permission::Clipboard
            | Permission::FilesPick
            | Permission::Bus { .. }
            | Permission::UserHosts => false,
        })
}

/// Whether `command` is sensitive, either by its own flag or because its owning plugin's manifest
/// asks for `orders` or `secrets`.
#[must_use]
pub fn is_sensitive_command(command: &Command, plugin_manifest: Option<&Manifest>) -> bool {
    command.flags.sensitive || plugin_manifest.is_some_and(is_sensitive_plugin)
}
