//! Permissions in words a user understands (DESIGN §8).

use achart_host::manifest::{Orders, Permission};

use crate::grants_file::is_this_computer;

/// A permission as the trust screens show it: one line that says what the plugin may do, and
/// lines under it with the hosts, keys or topics it covers and what they mean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionText {
    /// What the plugin may do, such as "Connect to these servers".
    pub summary: String,
    /// The lines under the summary.
    pub details: Vec<String>,
}

/// `permission` in words a user understands.
#[must_use]
pub fn describe(permission: &Permission) -> PermissionText {
    match permission {
        Permission::Net(hosts) => net(hosts),
        Permission::Storage => text(
            "Keep its own data on this computer",
            &["Only this plugin can read it."],
        ),
        Permission::Secrets(names) => {
            let mut details =
                vec!["It can sign requests with them, but never sees the keys themselves.".into()];
            details.extend(names.iter().map(|name| format!("Key: {name}")));
            PermissionText {
                summary: "Use keys you saved, such as an exchange's API keys".into(),
                details,
            }
        }
        Permission::Orders(Orders::Paper) => text(
            "Send paper orders",
            &["Paper orders are simulated and trade no real money."],
        ),
        Permission::Orders(Orders::Live) => text(
            "Send live orders that trade with real money",
            &[
                "You confirm this again before it's allowed, or you can allow paper orders only.",
                "A broker passes its orders on only while you have armed it.",
            ],
        ),
        Permission::ReadGraph => text(
            "Read the data of every chart and indicator",
            &["Without it, a plugin reads only what you connect to it."],
        ),
        Permission::Notify => text("Show notifications and play sounds", &[]),
        Permission::Clipboard => text("Read and change the clipboard", &[]),
        Permission::FilesPick => text(
            "Open files you choose",
            &["It sees only the files you pick in a dialog."],
        ),
        Permission::Bus { publish, subscribe } => bus(publish, subscribe),
        Permission::UserHosts => text(
            "Connect to servers you name",
            &[
                "You choose the servers, such as the one a webhook goes to.",
                "It can send what it reads, including chart data, to them.",
            ],
        ),
    }
}

/// `permission` as a plugin's page shows it: what the plugin may do, and the servers, keys or
/// topics it covers, without the explanations the user decides by in a prompt.
pub(super) fn describe_briefly(permission: &Permission) -> PermissionText {
    let mut text = describe(permission);
    match permission {
        Permission::Net(hosts) => {
            text.details = hosts.iter().map(|host| brief_host(host)).collect();
        }
        Permission::Storage
        | Permission::Secrets(_)
        | Permission::Orders(_)
        | Permission::ReadGraph
        | Permission::Notify
        | Permission::Clipboard
        | Permission::FilesPick
        | Permission::Bus { .. }
        | Permission::UserHosts => {
            let explained = explanations(permission).min(text.details.len());
            text.details.drain(..explained);
        }
    }
    text
}

/// How many of the details [`describe`] gives for `permission` explain it. The ones after them
/// have the names of servers, keys or topics.
pub(super) const fn explanations(permission: &Permission) -> usize {
    match permission {
        Permission::Net(_) | Permission::Secrets(_) => 1,
        Permission::Bus { .. } => 0,
        Permission::Storage
        | Permission::Orders(_)
        | Permission::ReadGraph
        | Permission::Notify
        | Permission::Clipboard
        | Permission::FilesPick
        | Permission::UserHosts => usize::MAX,
    }
}

/// `host` as the manifest has it, with its port if it names one, and whether it is this computer.
fn brief_host(host: &str) -> String {
    let (name, _) = split_port(host);
    if is_this_computer(name) {
        format!("{host} (this computer)")
    } else {
        host.to_owned()
    }
}

/// What a `net` host means: its name, the port if it isn't the scheme's default, and whether
/// it is this computer, where plain HTTP is allowed (ADR 0022).
#[must_use]
pub fn describe_host(host: &str) -> String {
    let (name, port) = split_port(host);
    let local = is_this_computer(name);
    match (local, port) {
        (true, Some(port)) => format!("{name}, port {port}: a program on this computer"),
        (true, None) => format!("{name}: a program on this computer"),
        (false, Some(port)) => format!("{name}, port {port}, encrypted"),
        (false, None) => format!("{name}, encrypted"),
    }
}

fn net(hosts: &[String]) -> PermissionText {
    let mut details = Vec::with_capacity(hosts.len() + 1);
    details.push("It can send what it reads, including chart data, to them.".into());
    details.extend(hosts.iter().map(|host| describe_host(host)));
    PermissionText {
        summary: "Connect to these servers, and no others".into(),
        details,
    }
}

fn bus(publish: &[String], subscribe: &[String]) -> PermissionText {
    let mut details = Vec::new();
    if !publish.is_empty() {
        details.push(format!("Sends on: {}", publish.join(", ")));
    }
    if !subscribe.is_empty() {
        details.push(format!("Listens to: {}", subscribe.join(", ")));
    }
    PermissionText {
        summary: "Exchange messages with other plugins".into(),
        details,
    }
}

fn text(summary: &str, details: &[&str]) -> PermissionText {
    PermissionText {
        summary: summary.into(),
        details: details.iter().map(|&detail| detail.into()).collect(),
    }
}

/// Splits `host:port` into the host and the port, or returns `host` alone when it names no
/// port. An IPv6 address is in brackets, so its colons aren't a port's.
fn split_port(host: &str) -> (&str, Option<&str>) {
    // The port's colon comes after an IPv6 address's closing bracket.
    let after_name = host.rfind(']').unwrap_or(0);
    match host.get(after_name..).and_then(|rest| rest.find(':')) {
        Some(colon) => {
            let colon = after_name + colon;
            (
                host.get(..colon).unwrap_or(host),
                host.get(colon + 1..).filter(|port| !port.is_empty()),
            )
        }
        None => (host, None),
    }
}

#[cfg(test)]
mod tests;
