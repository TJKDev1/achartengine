//! What the user approved for an installed plugin, and the file that keeps it (DESIGN §8,
//! ADR 0059).

use core::fmt;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::mem;
use std::path::Path;

use achart_host::Grants;
use achart_host::manifest::{Manifest, Orders, Permission, valid_id};

/// The longest `net` host a plugin may ask for or the user may name, in bytes: a 253-byte host
/// name, a colon and a 5-digit port.
pub const MAX_HOST_LEN: usize = 259;

/// The largest grants file the desktop reads: 1 MiB, far more than a manifest's permissions
/// take, so a damaged or planted file can't fill memory.
pub(crate) const MAX_GRANTS_FILE_BYTES: u64 = 1 << 20;

/// The first line of a grants file: what it is and its format version.
const HEADER: &str = "achart-grants 1";
/// The name of a plugin's grants file in its folder.
const GRANTS_FILE: &str = "grants";
/// What the grants file is written to first, then renamed over [`GRANTS_FILE`], so a crash
/// leaves the old grants or the new ones.
const PARTIAL_FILE: &str = "grants.partial";

/// What the user decided about a plugin's permissions, which the desktop keeps per plugin.
///
/// `asked` is what the plugin's manifest asked for when the user decided, so the desktop can
/// tell when an upgrade asks for more ([`newly_asked`](Self::newly_asked)). `approved` is what
/// the user allowed, in the form [`Grants::new`] takes: the hosts the user named for
/// `user-hosts` are in its `net` permission, and a plugin that asks for live orders but was
/// allowed paper has `orders: paper`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Approval {
    /// The permissions the manifest asked for when the user decided, at most one of each kind.
    pub asked: Vec<Permission>,
    /// The permissions the user approved, at most one of each kind.
    pub approved: Vec<Permission>,
}

impl Approval {
    /// The grants a plugin with `manifest` runs with: what both the manifest and the user's
    /// approval allow. After an upgrade that asks for more, that is still only what the user
    /// approved before, until they decide again.
    #[must_use]
    pub fn grants(&self, manifest: &Manifest) -> Grants {
        Grants::new(manifest, &self.approved)
    }

    /// The parts of what `manifest` asks for that [`asked`](Self::asked) didn't: a new kind of
    /// permission, new hosts, secrets or topics in a list, or live orders where paper was
    /// asked for. Empty when the user has decided on everything the plugin asks for; otherwise
    /// the user is asked again.
    #[must_use]
    pub fn newly_asked(&self, manifest: &Manifest) -> Vec<Permission> {
        manifest
            .permissions
            .iter()
            .filter_map(|permission| beyond(permission, &self.asked))
            .collect()
    }

    /// The text of a grants file that keeps the approval for `module`.
    ///
    /// The file is a line `achart-grants 1`, a line `module <length> <hash>` naming the module
    /// it was written for, then a line `asked <permission>` for each asked permission and a
    /// line `approved <permission>` for each approved one. A permission is its name from
    /// DESIGN §8 and its list, separated by spaces: `net api.example.com`, `orders live`,
    /// `bus crosshair.1 | alerts`, where `|` ends the topics it publishes.
    pub(crate) fn encode(&self, module: ModuleStamp) -> String {
        let mut text = format!("{HEADER}\nmodule {} {:016x}\n", module.length, module.hash);
        for (word, list) in [("asked", &self.asked), ("approved", &self.approved)] {
            for permission in list {
                text.push_str(word);
                text.push(' ');
                text.push_str(&permission_words(permission));
                text.push('\n');
            }
        }
        text
    }

    /// The module and the approval in the text of a grants file, as
    /// [`encode`](Self::encode) writes it.
    ///
    /// # Errors
    ///
    /// [`DamagedGrants`] with the first line that isn't one `encode` writes: a wrong header or
    /// module line, a permission it doesn't know, a host that [`valid_host`] refuses, a secret
    /// or topic that isn't a valid id, or a second permission of one kind in a list.
    pub(crate) fn decode(text: &str) -> Result<(ModuleStamp, Self), DamagedGrants> {
        let mut lines = text.lines().enumerate();
        if lines.next().map(|(_, line)| line) != Some(HEADER) {
            return Err(DamagedGrants::at(
                0,
                "the file doesn't start with `achart-grants 1`",
            ));
        }
        let module = lines
            .next()
            .and_then(|(_, line)| parse_module(line))
            .ok_or(DamagedGrants::at(
                1,
                "the second line isn't `module <length> <hash>`",
            ))?;
        let mut approval = Self::default();
        for (index, line) in lines {
            let damaged = |reason| DamagedGrants::at(index, reason);
            let (list, words) = if let Some(words) = line.strip_prefix("asked ") {
                (&mut approval.asked, words)
            } else if let Some(words) = line.strip_prefix("approved ") {
                (&mut approval.approved, words)
            } else {
                return Err(damaged("a line starts with neither `asked` nor `approved`"));
            };
            let permission = parse_permission(words).map_err(damaged)?;
            let kind = mem::discriminant(&permission);
            if list.iter().any(|other| mem::discriminant(other) == kind) {
                return Err(damaged("a list has two permissions of one kind"));
            }
            list.push(permission);
        }
        Ok((module, approval))
    }
}

/// Which module a grants file was written for: its length and its 64-bit FNV-1a hash.
///
/// An install writes the module and then the grants, and a crash or a failed write between the
/// two would otherwise leave one install's module with another's grants. A grants file whose
/// stamp isn't the module's grants nothing. The hash only tells two installs apart; it isn't a
/// check against tampering, since anyone who can write the module can write the grants too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModuleStamp {
    length: u64,
    hash: u64,
}

impl ModuleStamp {
    /// The stamp of the module `wasm`.
    pub(crate) fn of(wasm: &[u8]) -> Self {
        const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let hash = wasm.iter().fold(OFFSET_BASIS, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(PRIME)
        });
        Self {
            length: u64::try_from(wasm.len()).unwrap_or(u64::MAX),
            hash,
        }
    }
}

/// The stamp in a grants file's `module <length> <hash>` line, or `None` if it isn't one.
fn parse_module(line: &str) -> Option<ModuleStamp> {
    let mut words = line.strip_prefix("module ")?.split(' ');
    let (length, hash) = (words.next()?, words.next()?);
    // Only the digits `encode` writes, so a file reads one way.
    let decimal = length.bytes().all(|byte| byte.is_ascii_digit());
    let hex = hash.len() == 16
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if words.next().is_some() || !decimal || !hex {
        return None;
    }
    Some(ModuleStamp {
        length: length.parse().ok()?,
        hash: u64::from_str_radix(hash, 16).ok()?,
    })
}

/// Why a grants file doesn't read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DamagedGrants {
    /// The line that doesn't read, counting from 1.
    pub line: usize,
    /// What is wrong with it.
    pub reason: &'static str,
}

impl DamagedGrants {
    fn at(index: usize, reason: &'static str) -> Self {
        Self {
            line: index + 1,
            reason,
        }
    }
}

impl fmt::Display for DamagedGrants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

impl std::error::Error for DamagedGrants {}

/// Whether `host` may be a `net` host in a manifest or one the user names: 1 to
/// [`MAX_HOST_LEN`] bytes of lower-case ASCII letters, digits, `-`, `.`, `:`, `[` and `]`.
///
/// A port after the host, if any, must be one a request's URL can name: 1 to 65535 without
/// leading zeros, and not 443 on a host other than this computer. A URL on HTTPS's or WSS's
/// default port names no port, and only this computer may be reached over plain HTTP or WS.
///
/// A host outside these could never match a request's URL, whose host `achart-host` turns to
/// lower case (ADR 0022), and could show the user something other than what it grants, such
/// as a line break followed by another host.
#[must_use]
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= MAX_HOST_LEN
        && host.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-.:[]".contains(&byte)
        })
        && port_can_match(host)
}

/// Whether `name`, a host without a port, is this computer, which plain HTTP and WS may reach
/// (ADR 0022).
pub(crate) fn is_this_computer(name: &str) -> bool {
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

/// Whether the port `host` names, if it names one, is one a request's URL can reach it on.
fn port_can_match(host: &str) -> bool {
    // The port's colon comes after an IPv6 address's closing bracket, so the search starts
    // there; the bracket itself isn't a colon.
    let after_name = host.rfind(']').unwrap_or(0);
    let Some(colon) = host
        .get(after_name..)
        .and_then(|rest| rest.find(':'))
        .map(|colon| after_name + colon)
    else {
        return true;
    };
    let (Some(name), Some(port)) = (host.get(..colon), host.get(colon + 1..)) else {
        return false;
    };
    // A URL's port `08080` is 8080, which the host names without the zero. `parse` also takes
    // a leading `+`, which `valid_host`'s characters leave out.
    if port.starts_with('0') {
        return false;
    }
    match port.parse::<u16>() {
        Ok(443) => is_this_computer(name),
        Ok(_) => true,
        Err(_) => false,
    }
}

/// The module and approval in `folder`'s grants file, or `None` if it has none, which means
/// the user hasn't decided yet.
pub(crate) fn load(folder: &Path) -> Result<Option<(ModuleStamp, Approval)>, GrantsFileError> {
    let path = folder.join(GRANTS_FILE);
    let text = match read_limited(&path, MAX_GRANTS_FILE_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(GrantsFileError::Io(error)),
    };
    let text = String::from_utf8(text).map_err(|_not_utf8| {
        GrantsFileError::Damaged(DamagedGrants {
            line: 1,
            reason: "the file isn't UTF-8",
        })
    })?;
    Approval::decode(&text)
        .map(Some)
        .map_err(GrantsFileError::Damaged)
}

/// Writes `approval` for `module` to `folder`'s grants file, through a file beside it that is
/// flushed and renamed over it, as [`FileStorage`](crate::FileStorage) writes a store. A
/// failed write removes the file beside it.
pub(crate) fn save(folder: &Path, module: ModuleStamp, approval: &Approval) -> io::Result<()> {
    let partial = folder.join(PARTIAL_FILE);
    replace_with(
        &partial,
        &folder.join(GRANTS_FILE),
        approval.encode(module).as_bytes(),
    )
}

/// Writes `bytes` to `partial`, flushes it and renames it over `path`. If any step fails,
/// `partial` is removed, so a failed write of a large module doesn't stay on disk.
pub(crate) fn replace_with(partial: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    // A leftover name may link to a file outside the install. Never truncate its target.
    if let Err(why) = fs::remove_file(partial)
        && why.kind() != io::ErrorKind::NotFound
    {
        return Err(why);
    }
    let mut file = fs::File::create_new(partial)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let written = written.and_then(|()| fs::rename(partial, path));
    if written.is_err() {
        // The write already failed; that error says more than one from cleaning up.
        let _ignored = fs::remove_file(partial);
    }
    written
}

/// Why a grants file couldn't be read.
#[derive(Debug)]
pub(crate) enum GrantsFileError {
    Io(io::Error),
    Damaged(DamagedGrants),
}

/// Reads the file at `path`, or fails with [`io::ErrorKind::FileTooLarge`] if it holds more
/// than `limit` bytes. It reads at most one byte past the limit, so a file that grows while
/// it's read can't fill memory.
pub(crate) fn read_limited(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if !u64::try_from(bytes.len()).is_ok_and(|len| len <= limit) {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("{} is larger than {limit} bytes", path.display()),
        ));
    }
    Ok(bytes)
}

/// The part of `asked` that the permission of its kind in `before` didn't ask for, or `None`
/// if `before` asked for all of it. A list that asks for nothing grants nothing, so it's never
/// new.
pub(crate) fn beyond(asked: &Permission, before: &[Permission]) -> Option<Permission> {
    match asked {
        Permission::Net(hosts) => {
            let before = before.iter().find_map(|permission| {
                if let Permission::Net(hosts) = permission {
                    Some(hosts.as_slice())
                } else {
                    None
                }
            });
            not_in(hosts, before.unwrap_or_default()).map(Permission::Net)
        }
        Permission::Secrets(names) => {
            let before = before.iter().find_map(|permission| {
                if let Permission::Secrets(names) = permission {
                    Some(names.as_slice())
                } else {
                    None
                }
            });
            not_in(names, before.unwrap_or_default()).map(Permission::Secrets)
        }
        Permission::Bus { publish, subscribe } => {
            let (before_publish, before_subscribe) = before
                .iter()
                .find_map(|permission| {
                    if let Permission::Bus { publish, subscribe } = permission {
                        Some((publish.as_slice(), subscribe.as_slice()))
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            let publish = not_in(publish, before_publish).unwrap_or_default();
            let subscribe = not_in(subscribe, before_subscribe).unwrap_or_default();
            (!(publish.is_empty() && subscribe.is_empty()))
                .then_some(Permission::Bus { publish, subscribe })
        }
        Permission::Orders(orders) => {
            let before = before.iter().find_map(|permission| {
                if let Permission::Orders(orders) = permission {
                    Some(*orders)
                } else {
                    None
                }
            });
            match (orders, before) {
                (Orders::Paper, Some(Orders::Paper | Orders::Live))
                | (Orders::Live, Some(Orders::Live)) => None,
                (Orders::Live, Some(Orders::Paper)) | (Orders::Paper | Orders::Live, None) => {
                    Some(asked.clone())
                }
            }
        }
        Permission::Storage
        | Permission::ReadGraph
        | Permission::Notify
        | Permission::Clipboard
        | Permission::FilesPick
        | Permission::UserHosts => (!before.contains(asked)).then(|| asked.clone()),
    }
}

/// The items of `asked` that aren't in `before`, or `None` if there are none.
fn not_in(asked: &[String], before: &[String]) -> Option<Vec<String>> {
    let new: Vec<String> = asked
        .iter()
        .filter(|item| !before.contains(item))
        .cloned()
        .collect();
    (!new.is_empty()).then_some(new)
}

/// A permission as the words of a grants file line, after `asked` or `approved`.
fn permission_words(permission: &Permission) -> String {
    let with_list = |name: &str, items: &[String]| {
        let mut words = String::from(name);
        for item in items {
            words.push(' ');
            words.push_str(item);
        }
        words
    };
    match permission {
        Permission::Net(hosts) => with_list("net", hosts),
        Permission::Storage => "storage".into(),
        Permission::Secrets(names) => with_list("secrets", names),
        Permission::Orders(Orders::Paper) => "orders paper".into(),
        Permission::Orders(Orders::Live) => "orders live".into(),
        Permission::ReadGraph => "read-graph".into(),
        Permission::Notify => "notify".into(),
        Permission::Clipboard => "clipboard".into(),
        Permission::FilesPick => "files-pick".into(),
        Permission::Bus { publish, subscribe } => {
            let mut words = with_list("bus", publish);
            words.push_str(" |");
            for topic in subscribe {
                words.push(' ');
                words.push_str(topic);
            }
            words
        }
        Permission::UserHosts => "user-hosts".into(),
    }
}

/// The permission in the words after `asked` or `approved`, or why they aren't one.
fn parse_permission(words: &str) -> Result<Permission, &'static str> {
    let mut words = words.split(' ');
    let name = words.next().unwrap_or_default();
    let rest: Vec<&str> = words.collect();
    let none = |permission: Permission| {
        if rest.is_empty() {
            Ok(permission)
        } else {
            Err("a permission without a list has words after it")
        }
    };
    match name {
        "net" => list(&rest, valid_host, "a host isn't one a grant can name").map(Permission::Net),
        "storage" => none(Permission::Storage),
        "secrets" => {
            list(&rest, valid_id, "a secret's name isn't a valid id").map(Permission::Secrets)
        }
        "orders" => match rest.as_slice() {
            ["paper"] => Ok(Permission::Orders(Orders::Paper)),
            ["live"] => Ok(Permission::Orders(Orders::Live)),
            _ => Err("orders must be `paper` or `live`"),
        },
        "read-graph" => none(Permission::ReadGraph),
        "notify" => none(Permission::Notify),
        "clipboard" => none(Permission::Clipboard),
        "files-pick" => none(Permission::FilesPick),
        "bus" => {
            let bar = rest
                .iter()
                .position(|word| *word == "|")
                .ok_or("a bus permission has no `|` between its lists")?;
            let (publish, subscribe) = rest.split_at(bar);
            let invalid = "a topic isn't a valid id";
            Ok(Permission::Bus {
                publish: list(publish, valid_id, invalid)?,
                subscribe: list(subscribe.get(1..).unwrap_or_default(), valid_id, invalid)?,
            })
        }
        "user-hosts" => none(Permission::UserHosts),
        _ => Err("a permission isn't one DESIGN §8 lists"),
    }
}

/// `words` as a list, if each passes `valid`.
fn list(
    words: &[&str],
    valid: fn(&str) -> bool,
    invalid: &'static str,
) -> Result<Vec<String>, &'static str> {
    words
        .iter()
        .map(|word| {
            if valid(word) {
                Ok((*word).to_owned())
            } else {
                Err(invalid)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
