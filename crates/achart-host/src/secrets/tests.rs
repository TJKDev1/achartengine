use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{
    ErrorKind, HostError, KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse, Signature,
    SignatureEncoding,
};
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::{format, vec};

use super::{CannedSecrets, Keyring, Secret, SecretBackend, SecretKind, Target};
use crate::Grants;
use crate::grants::GrantCheck;
use crate::net::{HTTP_SCHEMES, Url};
use alloc::boxed::Box;

const HOST: &str = "api.example.com";

/// The key and message of RFC 4231's second test case, and their HMACs.
const JEFE: &str = "Jefe";
const JEFE_MESSAGE: &[u8] = b"what do ya want for nothing?";
const JEFE_SHA256: &str = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";
const JEFE_SHA512: &str = "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737";

/// A check of the grants of the secrets `names`, as the manifest asks and the user approves. It
/// records nothing. The grants are leaked so that they live for the rest of the test run, which
/// lets a keyring hold them.
fn grants(names: &[&str]) -> GrantCheck<'static> {
    let secrets = Permission::Secrets(names.iter().map(ToString::to_string).collect());
    let manifest = Manifest {
        id: "test.broker".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![secrets.clone()],
        name: None,
        icon: None,
    };
    GrantCheck::from(&*Box::leak(Box::new(Grants::new(&manifest, &[secrets]))))
}

fn secret(value: &str, kind: SecretKind) -> Secret {
    Secret {
        value: value.into(),
        kind,
        hosts: vec![HOST.into()],
    }
}

/// The secrets the tests use: a token `api-key`, a signing key `jefe` and the same key in base64,
/// `jefe-base64`.
fn backend() -> CannedSecrets {
    let mut secrets = CannedSecrets::new();
    secrets.set("api-key", secret("tok-123", SecretKind::Token));
    secrets.set("jefe", secret(JEFE, SecretKind::SigningKey));
    secrets.set("jefe-base64", secret("SmVmZQ==", SecretKind::SigningKey));
    secrets
}

/// A request's parts, which a test fills.
struct Request {
    url: Url,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn new(url: &str, body: &str) -> Self {
        Self {
            url: Url::parse(url, HTTP_SCHEMES).unwrap(),
            headers: Vec::new(),
            body: body.into(),
        }
    }

    fn target(&mut self) -> Target<'_> {
        Target {
            call: "an HTTP request",
            url: Some(&mut self.url),
            headers: Some(&mut self.headers),
            body: Some(&mut self.body),
        }
    }
}

/// Fills `uses` into a request with `body` to `https://api.example.com/v1`, as a plugin granted
/// every test secret.
fn fill(uses: &[SecretUse<'_>], body: &str) -> Result<Request, HostError> {
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["api-key", "jefe", "jefe-base64"]),
        backend: Some(&backend),
    };
    let mut request = Request::new("https://api.example.com/v1", body);
    keyring.fill(uses, HOST, request.target())?;
    Ok(request)
}

fn insert<'a>(secret: &'a str, place: SecretPlace<'a>) -> SecretUse<'a> {
    SecretUse::Insert { secret, place }
}

/// `secret_use` with its value going to `place`.
fn placed<'a>(secret_use: SecretUse<'a>, place: SecretPlace<'a>) -> SecretUse<'a> {
    match secret_use {
        SecretUse::Insert { secret, .. } => SecretUse::Insert { secret, place },
        SecretUse::Sign(signature) => SecretUse::Sign(Signature { place, ..signature }),
    }
}

fn sign_jefe(
    key: &'static str,
    key_form: KeyForm,
    algorithm: MacAlgorithm,
    encoding: SignatureEncoding,
) -> SecretUse<'static> {
    SecretUse::Sign(Signature {
        key,
        key_form,
        algorithm,
        message: vec![MessagePart::Bytes(JEFE_MESSAGE)],
        encoding,
        place: SecretPlace::Header("x-sign"),
    })
}

fn refusal(kind: ErrorKind, message: &str) -> HostError {
    HostError {
        kind,
        message: message.into(),
    }
}

fn header(request: &Request, name: &str) -> Option<String> {
    request
        .headers
        .iter()
        .find(|(header, _)| header == name)
        .map(|(_, value)| value.clone())
}

#[test]
fn a_token_goes_into_a_header_a_query_or_a_marker() {
    let request = fill(
        &[
            insert("api-key", SecretPlace::Header("x-api-key")),
            insert("api-key", SecretPlace::Query("apikey")),
            insert("api-key", SecretPlace::Marker("$KEY")),
        ],
        r#"{"key":"$KEY"}"#,
    )
    .unwrap();
    assert_eq!(header(&request, "x-api-key").as_deref(), Some("tok-123"));
    assert_eq!(
        request.url.to_string(),
        "https://api.example.com/v1?apikey=tok-123"
    );
    assert_eq!(request.body, br#"{"key":"tok-123"}"#);
}

#[test]
fn signatures_match_rfc_4231() {
    let cases = [
        (
            MacAlgorithm::HmacSha256,
            SignatureEncoding::LowerHex,
            JEFE_SHA256.to_owned(),
        ),
        (
            MacAlgorithm::HmacSha512,
            SignatureEncoding::LowerHex,
            JEFE_SHA512.to_owned(),
        ),
        (
            MacAlgorithm::HmacSha256,
            SignatureEncoding::UpperHex,
            JEFE_SHA256.to_ascii_uppercase(),
        ),
        (
            MacAlgorithm::HmacSha256,
            SignatureEncoding::Base64,
            "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=".into(),
        ),
    ];
    for (algorithm, encoding, expected) in cases {
        let request = fill(&[sign_jefe("jefe", KeyForm::Utf8, algorithm, encoding)], "").unwrap();
        assert_eq!(
            header(&request, "x-sign"),
            Some(expected),
            "{algorithm:?} in {encoding:?}"
        );
    }
}

#[test]
fn a_key_in_base64_signs_with_the_bytes_it_holds() {
    let use_base64 = sign_jefe(
        "jefe-base64",
        KeyForm::Base64,
        MacAlgorithm::HmacSha256,
        SignatureEncoding::LowerHex,
    );
    let request = fill(&[use_base64], "").unwrap();
    assert_eq!(header(&request, "x-sign").as_deref(), Some(JEFE_SHA256));
}

#[test]
fn a_binance_order_is_signed_as_its_docs_show() {
    const QUERY: &str = "symbol=LTCBTC&side=BUY&type=LIMIT&timeInForce=GTC&quantity=1&price=0.1\
                         &recvWindow=5000&timestamp=1499827319559";
    let mut secrets = CannedSecrets::new();
    secrets.set(
        "binance-secret",
        secret(
            "NhqPtmdSJYdKjVHjA7PZj4Mge3R5YNiP1e3UZjInClVN65XAbvqqM6A7H5fATj0j",
            SecretKind::SigningKey,
        ),
    );
    let keyring = Keyring {
        grants: grants(&["binance-secret"]),
        backend: Some(&secrets),
    };
    let mut request = Request::new(&format!("https://{HOST}/api/v3/order?{QUERY}"), "");
    let sign = SecretUse::Sign(Signature {
        key: "binance-secret",
        key_form: KeyForm::Utf8,
        algorithm: MacAlgorithm::HmacSha256,
        message: vec![MessagePart::Bytes(QUERY.as_bytes())],
        encoding: SignatureEncoding::LowerHex,
        place: SecretPlace::Query("signature"),
    });
    keyring.fill(&[sign], HOST, request.target()).unwrap();
    assert_eq!(
        request.url.target(),
        format!(
            "/api/v3/order?{QUERY}\
             &signature=c8db56825ae71d6d79447849e617115f4a920fa2acdcab2b053c4b2838bd6b71"
        )
    );
}

#[test]
fn a_message_part_can_be_a_token() {
    let sign = SecretUse::Sign(Signature {
        key: "jefe",
        key_form: KeyForm::Utf8,
        algorithm: MacAlgorithm::HmacSha256,
        message: vec![MessagePart::Bytes(b"GET/v1"), MessagePart::Token("api-key")],
        encoding: SignatureEncoding::LowerHex,
        place: SecretPlace::Header("x-sign"),
    });
    let request = fill(&[sign], "").unwrap();
    assert_eq!(
        header(&request, "x-sign").as_deref(),
        Some("f50ed24d3a0da4d86a4dbbee039a1afba8b5ce1dcfebda742df2eb7a069c014e"),
        "the HMAC of GET/v1 followed by the token's value"
    );
}

#[test]
fn uses_run_in_order_after_what_the_plugin_set() {
    let mut request = Request::new("https://api.example.com/v1?a=1", "");
    request.headers.push(("x-first".into(), "plugin".into()));
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&backend),
    };
    let uses = [
        insert("api-key", SecretPlace::Header("x-b")),
        insert("api-key", SecretPlace::Query("b")),
        insert("api-key", SecretPlace::Header("x-a")),
        insert("api-key", SecretPlace::Query("c")),
    ];
    keyring.fill(&uses, HOST, request.target()).unwrap();
    let names: Vec<&str> = request
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["x-first", "x-b", "x-a"]);
    assert_eq!(request.url.target(), "/v1?a=1&b=tok-123&c=tok-123");
}

#[test]
fn a_query_parameter_joins_the_query_as_it_ends() {
    for (url, target) in [
        ("https://api.example.com/v1", "/v1?k=tok-123"),
        ("https://api.example.com/v1?", "/v1?k=tok-123"),
        ("https://api.example.com/v1?a=1&", "/v1?a=1&k=tok-123"),
        ("https://api.example.com/v1?a=1", "/v1?a=1&k=tok-123"),
        ("https://api.example.com", "/?k=tok-123"),
    ] {
        let mut request = Request::new(url, "");
        let backend = backend();
        let keyring = Keyring {
            grants: grants(&["api-key"]),
            backend: Some(&backend),
        };
        keyring
            .fill(
                &[insert("api-key", SecretPlace::Query("k"))],
                HOST,
                request.target(),
            )
            .unwrap();
        assert_eq!(request.url.target(), target, "{url}");
    }
}

#[test]
fn a_query_value_is_percent_encoded() {
    let sign = sign_jefe(
        "jefe",
        KeyForm::Utf8,
        MacAlgorithm::HmacSha256,
        SignatureEncoding::Base64,
    );
    let request = fill(&[placed(sign, SecretPlace::Query("sig"))], "").unwrap();
    assert_eq!(
        request.url.target(),
        "/v1?sig=W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM%3D"
    );
}

#[test]
fn markers_are_replaced_wherever_they_are() {
    let sign = sign_jefe(
        "jefe",
        KeyForm::Utf8,
        MacAlgorithm::HmacSha256,
        SignatureEncoding::LowerHex,
    );
    let uses = [
        insert("api-key", SecretPlace::Marker("$B")),
        placed(sign, SecretPlace::Marker("$A")),
    ];
    let request = fill(&uses, "[$A,$B]").unwrap();
    assert_eq!(
        String::from_utf8(request.body).unwrap(),
        format!("[{JEFE_SHA256},tok-123]"),
        "a marker earlier in the body than one an earlier use names"
    );
}

#[test]
fn a_marker_must_occur_once_without_overlapping_another() {
    for (markers, body, message) in [
        (&["$K"][..], "{}", "the marker \"$K\" isn't in the body"),
        (
            &["$K"],
            "$K$K",
            "the marker \"$K\" occurs more than once in the body",
        ),
        (
            &["aa"],
            "aaa",
            "the marker \"aa\" occurs more than once in the body",
        ),
        (&[""], "{}", "a marker can't be empty"),
        (&["$KEY", "KEY"], "$KEY", "two markers overlap"),
        (&["KEY", "$KEY"], "$KEY", "two markers overlap"),
    ] {
        let uses: Vec<SecretUse<'_>> = markers
            .iter()
            .map(|&marker| insert("api-key", SecretPlace::Marker(marker)))
            .collect();
        assert_eq!(
            fill(&uses, body).err(),
            Some(refusal(ErrorKind::Malformed, message)),
            "{markers:?} in {body:?}"
        );
    }
}

#[test]
fn a_secret_the_plugin_wasnt_granted_is_denied() {
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["jefe"]),
        backend: Some(&backend),
    };
    let mut request = Request::new("https://api.example.com/v1", "");
    assert_eq!(
        keyring.fill(
            &[insert("api-key", SecretPlace::Header("x-api-key"))],
            HOST,
            request.target()
        ),
        Err(refusal(
            ErrorKind::Denied,
            "the plugin wasn't granted the secret \"api-key\""
        ))
    );
}

#[test]
fn a_secret_goes_only_to_its_hosts() {
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&backend),
    };
    let token = [insert("api-key", SecretPlace::Header("x-api-key"))];
    let mut request = Request::new("https://evil.example.com/", "");
    assert_eq!(
        keyring.fill(&token, "evil.example.com", request.target()),
        Err(refusal(
            ErrorKind::Denied,
            "the user set the secret \"api-key\" for other hosts than evil.example.com"
        ))
    );
    let mut request = Request::new("https://api.example.com:8443/", "");
    assert!(
        keyring
            .fill(&token, "api.example.com:8443", request.target())
            .is_err(),
        "another port is another host"
    );
    let mut request = Request::new("https://api.example.com/", "");
    assert_eq!(
        keyring.fill(&token, "API.Example.com", request.target()),
        Ok(vec!["tok-123".to_owned()]),
        "host names match in any case"
    );
}

#[test]
fn a_signing_key_is_never_sent_and_a_token_never_signs() {
    let signing_key_in_message = SecretUse::Sign(Signature {
        key: "jefe",
        key_form: KeyForm::Utf8,
        algorithm: MacAlgorithm::HmacSha256,
        message: vec![MessagePart::Token("jefe")],
        encoding: SignatureEncoding::LowerHex,
        place: SecretPlace::Header("x-sign"),
    });
    let signing_key = "the secret \"jefe\" is a signing key, which the host only signs with";
    for (secret_use, message) in [
        (insert("jefe", SecretPlace::Header("x-key")), signing_key),
        (signing_key_in_message, signing_key),
        (
            sign_jefe(
                "api-key",
                KeyForm::Utf8,
                MacAlgorithm::HmacSha256,
                SignatureEncoding::LowerHex,
            ),
            "the secret \"api-key\" is a token, which can't sign",
        ),
    ] {
        assert_eq!(
            fill(core::slice::from_ref(&secret_use), "").err(),
            Some(refusal(ErrorKind::Denied, message)),
            "{secret_use:?}"
        );
    }
}

#[test]
fn a_secret_the_app_doesnt_have_fails() {
    let mut request = Request::new("https://api.example.com/v1", "");
    let uses = [insert("api-key", SecretPlace::Header("x-api-key"))];
    let none = Keyring {
        grants: grants(&["api-key"]),
        backend: None,
    };
    assert_eq!(
        none.fill(&uses, HOST, request.target()),
        Err(refusal(
            ErrorKind::Failed,
            "the app keeps no secrets for plugins"
        ))
    );
    let empty = CannedSecrets::new();
    let unset = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&empty),
    };
    assert_eq!(
        unset.fill(&uses, HOST, request.target()),
        Err(refusal(
            ErrorKind::Failed,
            "the user hasn't set the secret \"api-key\""
        ))
    );
}

#[test]
fn a_key_that_isnt_base64_fails() {
    let mut secrets = CannedSecrets::new();
    secrets.set("kraken", secret("not base64!", SecretKind::SigningKey));
    let keyring = Keyring {
        grants: grants(&["kraken"]),
        backend: Some(&secrets),
    };
    let sign = sign_jefe(
        "kraken",
        KeyForm::Base64,
        MacAlgorithm::HmacSha512,
        SignatureEncoding::Base64,
    );
    let mut request = Request::new("https://api.example.com/v1", "");
    assert_eq!(
        keyring.fill(&[sign], HOST, request.target()),
        Err(refusal(
            ErrorKind::Failed,
            "the signing key \"kraken\" isn't base64 with padding"
        ))
    );
}

#[test]
fn a_place_the_call_lacks_is_malformed() {
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&backend),
    };
    for (place, message) in [
        (
            SecretPlace::Header("x-k"),
            "a send has no header to put a secret in",
        ),
        (
            SecretPlace::Query("k"),
            "a send has no query to put a secret in",
        ),
    ] {
        let mut body = Vec::new();
        let target = Target {
            call: "a send",
            url: None,
            headers: None,
            body: Some(&mut body),
        };
        assert_eq!(
            keyring.fill(&[insert("api-key", place)], HOST, target),
            Err(refusal(ErrorKind::Malformed, message)),
            "{place:?}"
        );
    }
    let mut request = Request::new("https://api.example.com/v1", "");
    let target = Target {
        body: None,
        ..request.target()
    };
    assert_eq!(
        keyring.fill(
            &[insert("api-key", SecretPlace::Marker("$K"))],
            HOST,
            target
        ),
        Err(refusal(
            ErrorKind::Malformed,
            "an HTTP request has no body to put a secret in"
        ))
    );
}

#[test]
fn a_bad_header_or_query_name_is_malformed() {
    for (place, message) in [
        (
            SecretPlace::Header("host"),
            "the host sets the host header itself",
        ),
        (
            SecretPlace::Header("x key"),
            "\"x key\" isn't a header name: letters, digits and !#$%&'*+-.^_`|~",
        ),
        (
            SecretPlace::Query("a&b"),
            "\"a&b\" isn't a query parameter's name: letters, digits, '-', '.', '_' and '~'",
        ),
        (
            SecretPlace::Query(""),
            "\"\" isn't a query parameter's name: letters, digits, '-', '.', '_' and '~'",
        ),
    ] {
        assert_eq!(
            fill(&[insert("api-key", place)], "").err(),
            Some(refusal(ErrorKind::Malformed, message)),
            "{place:?}"
        );
    }
}

#[test]
fn a_token_with_a_line_break_fails_in_a_header() {
    let mut secrets = CannedSecrets::new();
    secrets.set("api-key", secret("tok\r\nx-evil: 1", SecretKind::Token));
    let keyring = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&secrets),
    };
    let mut request = Request::new("https://api.example.com/v1", "");
    assert_eq!(
        keyring.fill(
            &[insert("api-key", SecretPlace::Header("x-api-key"))],
            HOST,
            request.target()
        ),
        Err(refusal(
            ErrorKind::Failed,
            "the value for the x-api-key header holds a control character, such as a line break"
        ))
    );
    let tab = Secret {
        value: "a\tb".into(),
        ..secret("", SecretKind::Token)
    };
    secrets.set("api-key", tab);
    let keyring = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&secrets),
    };
    let mut request = Request::new("https://api.example.com/v1", "");
    assert_eq!(
        keyring.fill(
            &[insert("api-key", SecretPlace::Header("x-api-key"))],
            HOST,
            request.target()
        ),
        Ok(vec!["a\tb".to_owned()]),
        "a tab is allowed, as in a plugin's header"
    );
}

#[test]
fn a_secret_doesnt_show_its_value() {
    let shown = format!("{:?}", secret("tok-123", SecretKind::Token));
    assert!(!shown.contains("tok-123"), "{shown}");
    assert!(shown.contains("Token") && shown.contains(HOST), "{shown}");
}

#[test]
fn setting_a_canned_secret_again_replaces_it() {
    let mut secrets = CannedSecrets::new();
    secrets.set("k", secret("old", SecretKind::Token));
    secrets.set("k", secret("new", SecretKind::SigningKey));
    assert_eq!(
        secrets.secret("k"),
        Some(secret("new", SecretKind::SigningKey))
    );
    assert_eq!(secrets.secret("other"), None);
}

#[test]
fn fill_returns_each_value_as_the_call_holds_it() {
    let sign = sign_jefe(
        "jefe",
        KeyForm::Utf8,
        MacAlgorithm::HmacSha256,
        SignatureEncoding::Base64,
    );
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["api-key", "jefe"]),
        backend: Some(&backend),
    };
    let mut request = Request::new("https://api.example.com/v1", "$K");
    let uses = [
        insert("api-key", SecretPlace::Header("x-api-key")),
        placed(sign, SecretPlace::Query("sig")),
        insert("api-key", SecretPlace::Marker("$K")),
    ];
    let values = keyring.fill(&uses, HOST, request.target()).unwrap();
    let signature = "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=";
    assert_eq!(
        values,
        [
            "tok-123".to_owned(),
            "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM%3D".to_owned(),
            signature.to_owned(),
            "tok-123".to_owned(),
        ],
        "a query's value both percent-encoded and as it is"
    );
}

#[test]
fn a_header_is_set_once() {
    let mut request = Request::new("https://api.example.com/v1", "");
    request.headers.push(("X-Api-Key".into(), "junk".into()));
    let backend = backend();
    let keyring = Keyring {
        grants: grants(&["api-key"]),
        backend: Some(&backend),
    };
    let uses = [insert("api-key", SecretPlace::Header("x-api-key"))];
    assert_eq!(
        keyring.fill(&uses, HOST, request.target()),
        Err(refusal(
            ErrorKind::Malformed,
            "the x-api-key header is set twice"
        )),
        "a header the plugin set"
    );
    let mut request = Request::new("https://api.example.com/v1", "");
    let twice = [uses[0].clone(), uses[0].clone()];
    assert!(
        keyring.fill(&twice, HOST, request.target()).is_err(),
        "a header two uses set"
    );
}
