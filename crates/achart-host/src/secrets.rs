//! The user's secrets, which the host puts into a plugin's requests without the plugin seeing
//! them, behind the `secrets` permission (DESIGN §8, ADR 0026): the [`SecretBackend`] the app
//! implements, and the uses' checks, which [`HostServices`](crate::HostServices) lists.

use achart_abi::manifest::Permission;
use achart_abi::{
    ErrorKind, HostError, KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse, Signature,
};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Sha256, Sha512};

use crate::Url;
use crate::grants::GrantCheck;
use crate::net::{check_header, malformed};

mod encoding;

/// Where the app keeps the secrets the user entered, which every plugin granted a secret's name
/// may use (ADR 0026). The desktop app keeps them in the OS keychain.
///
/// The host asks for a secret while it answers a plugin's call, so the backend answers at once:
/// an app that unlocks a keychain does so before plugins run.
pub trait SecretBackend {
    /// The secret the user set under `name`, or `None` if there's none.
    fn secret(&self, name: &str) -> Option<Secret>;
}

/// A secret the user entered: its value, what it may be used for, and where it may go.
///
/// Its `Debug` doesn't show the value, so logging a secret can't leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    /// The value, as the user entered it.
    pub value: String,
    /// What the host may do with it.
    pub kind: SecretKind,
    /// The hosts its value or signatures may go to, as a `net` grant names them:
    /// `api.example.com` for the scheme's default port, and `api.example.com:8443` for another.
    pub hosts: Vec<String>,
}

/// What the host may do with a [`Secret`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// Sent as it is, such as a bearer token or an API key's id, or signed as part of a
    /// message. A server that echoes a request can show it to the plugin.
    Token,
    /// Only ever the key of an HMAC, such as an exchange's API secret. It's never sent.
    SigningKey,
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secret")
            .field("value", &"<hidden>")
            .field("kind", &self.kind)
            .field("hosts", &self.hosts)
            .finish()
    }
}

/// A [`SecretBackend`] holding secrets set beforehand, for tests.
#[derive(Debug, Default)]
pub struct CannedSecrets {
    secrets: BTreeMap<String, Secret>,
}

impl CannedSecrets {
    /// A backend with no secrets.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the secret `name` to `secret`, in place of any it had.
    pub fn set(&mut self, name: &str, secret: Secret) {
        self.secrets.insert(name.into(), secret);
    }
}

impl SecretBackend for CannedSecrets {
    fn secret(&self, name: &str) -> Option<Secret> {
        self.secrets.get(name).cloned()
    }
}

/// The parts of a call that its secrets may go into, `None` for a part the call doesn't have.
pub(crate) struct Target<'r> {
    /// The call, as a refusal names it, such as "a send".
    pub(crate) call: &'static str,
    /// The URL, whose query takes [`SecretPlace::Query`].
    pub(crate) url: Option<&'r mut Url>,
    /// The headers, which take [`SecretPlace::Header`].
    pub(crate) headers: Option<&'r mut Vec<(String, String)>>,
    /// The body or message, which takes [`SecretPlace::Marker`].
    pub(crate) body: Option<&'r mut Vec<u8>>,
}

/// The secrets a plugin may use: its grants, and the app's backend.
pub(crate) struct Keyring<'k> {
    pub(crate) grants: GrantCheck<'k>,
    pub(crate) backend: Option<&'k dyn SecretBackend>,
}

impl Keyring<'_> {
    /// Puts each use's value into `target`, a call to `host` as a `net` grant names it, or
    /// says why the host refuses the call. Returns each form of each value the call now holds,
    /// for the host to hide in the call's failures.
    pub(crate) fn fill(
        &self,
        uses: &[SecretUse<'_>],
        host: &str,
        target: Target<'_>,
    ) -> Result<Vec<String>, HostError> {
        let Target {
            call,
            mut url,
            mut headers,
            body,
        } = target;
        let mut markers = Vec::new();
        let mut placed = Vec::new();
        for secret_use in uses {
            let (place, value) = match secret_use {
                SecretUse::Insert { secret, place } => (
                    *place,
                    self.authorize(secret, SecretKind::Token, host)?.value,
                ),
                SecretUse::Sign(signature) => (signature.place, self.sign(signature, host)?),
            };
            match place {
                SecretPlace::Header(name) => {
                    let headers = headers
                        .as_deref_mut()
                        .ok_or_else(|| no_place(call, "header"))?;
                    add_header(headers, name, value.clone())?;
                    placed.push(value);
                }
                SecretPlace::Query(name) => {
                    let url = url.as_deref_mut().ok_or_else(|| no_place(call, "query"))?;
                    // A failure may quote the value percent-encoded or decoded, so hide both.
                    placed.push(add_query(url, name, &value)?);
                    placed.push(value);
                }
                SecretPlace::Marker(marker) => {
                    if body.is_none() {
                        return Err(no_place(call, "body"));
                    }
                    markers.push((marker, value.clone()));
                    placed.push(value);
                }
            }
        }
        if let Some(body) = body {
            *body = replace_markers(body, &markers)?;
        }
        Ok(placed)
    }

    /// The secret `name`, if the plugin may use it as a `kind` in a call to `host`: its grant
    /// names it, the app has it, and the user set it as a `kind` for `host`. Or why the host
    /// refuses.
    fn authorize(&self, name: &str, kind: SecretKind, host: &str) -> Result<Secret, HostError> {
        if !self
            .grants
            .allows(&Permission::Secrets(alloc::vec![name.into()]))
        {
            return Err(denied(format!(
                "the plugin wasn't granted the secret {name:?}"
            )));
        }
        let backend = self
            .backend
            .ok_or_else(|| failed("the app keeps no secrets for plugins".into()))?;
        let secret = backend
            .secret(name)
            .ok_or_else(|| failed(format!("the user hasn't set the secret {name:?}")))?;
        if secret.kind != kind {
            return Err(denied(match secret.kind {
                SecretKind::Token => format!("the secret {name:?} is a token, which can't sign"),
                SecretKind::SigningKey => {
                    format!("the secret {name:?} is a signing key, which the host only signs with")
                }
            }));
        }
        if !secret
            .hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
        {
            return Err(denied(format!(
                "the user set the secret {name:?} for other hosts than {host}"
            )));
        }
        Ok(secret)
    }

    /// The signature `signature` asks for, written in its encoding, or why the host refuses.
    fn sign(&self, signature: &Signature<'_>, host: &str) -> Result<String, HostError> {
        let key = self.authorize(signature.key, SecretKind::SigningKey, host)?;
        let key = match signature.key_form {
            KeyForm::Utf8 => key.value.into_bytes(),
            KeyForm::Base64 => encoding::base64_decode(&key.value).ok_or_else(|| {
                failed(format!(
                    "the signing key {:?} isn't base64 with padding",
                    signature.key
                ))
            })?,
        };
        let mut message = Vec::new();
        for part in &signature.message {
            match part {
                MessagePart::Bytes(bytes) => message.extend_from_slice(bytes),
                MessagePart::Token(name) => message.extend_from_slice(
                    self.authorize(name, SecretKind::Token, host)?
                        .value
                        .as_bytes(),
                ),
            }
        }
        let mac = match signature.algorithm {
            MacAlgorithm::HmacSha256 => mac_of::<Hmac<Sha256>>(&key, &message)?,
            MacAlgorithm::HmacSha512 => mac_of::<Hmac<Sha512>>(&key, &message)?,
        };
        Ok(encoding::encode(&mac, signature.encoding))
    }
}

/// The HMAC of `message` under `key`.
fn mac_of<M: Mac + KeyInit>(key: &[u8], message: &[u8]) -> Result<Vec<u8>, HostError> {
    // An HMAC takes a key of any length, so this never fails.
    let mut mac = <M as KeyInit>::new_from_slice(key)
        .map_err(|_invalid| failed("the HMAC refused its key".into()))?;
    mac.update(message);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Adds the header `name: value` to `headers`, or says why the host refuses it.
fn add_header(
    headers: &mut Vec<(String, String)>,
    name: &str,
    value: String,
) -> Result<(), HostError> {
    check_header(name, "").map_err(malformed)?;
    if headers
        .iter()
        .any(|(set, _)| set.eq_ignore_ascii_case(name))
    {
        return Err(malformed(format!(
            "the {} header is set twice",
            name.to_ascii_lowercase()
        )));
    }
    if value.chars().any(|c| c.is_control() && c != '\t') {
        return Err(failed(format!(
            "the value for the {name} header holds a control character, such as a line break"
        )));
    }
    headers.push((name.into(), value));
    Ok(())
}

/// Appends the query parameter `name=value` to `url` and returns the value as the URL holds
/// it, or says why the host refuses it.
fn add_query(url: &mut Url, name: &str, value: &str) -> Result<String, HostError> {
    if name.is_empty() || !name.bytes().all(encoding::is_unreserved) {
        return Err(malformed(format!(
            "{name:?} isn't a query parameter's name: letters, digits, '-', '.', '_' and '~'"
        )));
    }
    let encoded = encoding::percent_encode(value);
    url.append_query(name, &encoded);
    Ok(encoded)
}

/// `body` with each marker replaced by its value, or why the host refuses: each marker must
/// occur in `body` exactly once, and no two may overlap.
fn replace_markers(body: &[u8], markers: &[(&str, String)]) -> Result<Vec<u8>, HostError> {
    let mut found = Vec::with_capacity(markers.len());
    for (marker, value) in markers {
        found.push((find_once(body, marker)?, marker.len(), value.as_bytes()));
    }
    found.sort_unstable_by_key(|&(start, _, _)| start);
    let mut replaced = Vec::with_capacity(body.len());
    let mut copied = 0;
    for (start, len, value) in found {
        let before = body
            .get(copied..start)
            .ok_or_else(|| malformed("two markers overlap".into()))?;
        replaced.extend_from_slice(before);
        replaced.extend_from_slice(value);
        copied = start + len;
    }
    replaced.extend_from_slice(body.get(copied..).unwrap_or_default());
    Ok(replaced)
}

/// Where `marker` starts in `body`, if it occurs there exactly once, or why the host refuses.
fn find_once(body: &[u8], marker: &str) -> Result<usize, HostError> {
    if marker.is_empty() {
        return Err(malformed("a marker can't be empty".into()));
    }
    let mut starts = body
        .windows(marker.len())
        .enumerate()
        .filter(|(_, window)| *window == marker.as_bytes())
        .map(|(start, _)| start);
    match (starts.next(), starts.next()) {
        (Some(start), None) => Ok(start),
        (None, _) => Err(malformed(format!(
            "the marker {marker:?} isn't in the body"
        ))),
        (Some(_), Some(_)) => Err(malformed(format!(
            "the marker {marker:?} occurs more than once in the body"
        ))),
    }
}

fn no_place(call: &str, part: &str) -> HostError {
    malformed(format!("{call} has no {part} to put a secret in"))
}

fn denied(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Denied,
        message,
    }
}

fn failed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message,
    }
}

#[cfg(test)]
mod tests;
