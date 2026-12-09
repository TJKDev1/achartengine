use achart_abi::{CallValue, ErrorKind, HostError, HttpMethod, HttpResponse};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    CannedNet, HTTP_SCHEMES, HttpRequest, MAX_HTTP_RESPONSE_BYTES, NetBackend, RESERVED_HEADERS,
    SOCKET_SCHEMES, Scheme, Url, check_header,
};
use crate::{Completion, NodeLink};

#[test]
fn a_url_splits_into_its_parts() {
    let cases = [
        (
            "https://api.example.com/v1/bars?limit=5",
            Scheme::Https,
            "api.example.com",
            443,
            "/v1/bars?limit=5",
        ),
        (
            "https://API.Example.com",
            Scheme::Https,
            "api.example.com",
            443,
            "/",
        ),
        (
            "https://example.com?q=1",
            Scheme::Https,
            "example.com",
            443,
            "/?q=1",
        ),
        (
            "https://example.com:8443/",
            Scheme::Https,
            "example.com",
            8443,
            "/",
        ),
        (
            "http://localhost:3000/a",
            Scheme::Http,
            "localhost",
            3000,
            "/a",
        ),
        ("http://[::1]/", Scheme::Http, "[::1]", 80, "/"),
        (
            "https://[2001:db8::1]:1/",
            Scheme::Https,
            "[2001:db8::1]",
            1,
            "/",
        ),
        (
            "https://example.com/a%2Fb/@user:x?q=[1]&r=$!'()*+,;=~",
            Scheme::Https,
            "example.com",
            443,
            "/a%2Fb/@user:x?q=[1]&r=$!'()*+,;=~",
        ),
    ];
    for (url, scheme, host, port, target) in cases {
        let parsed = Url::parse(url, HTTP_SCHEMES).unwrap();
        assert_eq!(parsed.scheme(), scheme, "{url}");
        assert_eq!(parsed.host(), host, "{url}");
        assert_eq!(parsed.port(), port, "{url}");
        assert_eq!(parsed.target(), target, "{url}");
    }
}

#[test]
fn a_url_shows_without_its_default_port() {
    let cases = [
        ("https://Example.com", "https://example.com/"),
        ("https://example.com:443/a", "https://example.com/a"),
        ("https://example.com:80/a", "https://example.com:80/a"),
        ("http://localhost:80/", "http://localhost/"),
        ("http://localhost:443/", "http://localhost:443/"),
    ];
    for (url, shown) in cases {
        assert_eq!(
            Url::parse(url, HTTP_SCHEMES).unwrap().to_string(),
            shown,
            "{url}"
        );
    }
}

#[test]
fn a_grant_names_the_port_unless_it_is_the_default() {
    let cases = [
        ("https://example.com/", "example.com"),
        ("https://example.com:8443/", "example.com:8443"),
        ("https://example.com:80/", "example.com:80"),
        ("http://localhost/", "localhost"),
        ("http://localhost:443/", "localhost:443"),
        ("https://[::1]:9/", "[::1]:9"),
    ];
    for (url, name) in cases {
        assert_eq!(
            Url::parse(url, HTTP_SCHEMES).unwrap().grant_name(),
            name,
            "{url}"
        );
    }
}

#[test]
fn only_three_hosts_are_localhost() {
    for (url, local) in [
        ("http://localhost/", true),
        ("http://127.0.0.1/", true),
        ("http://[::1]/", true),
        ("http://127.0.0.2/", false),
        ("http://localhost.example.com/", false),
        ("http://[::2]/", false),
    ] {
        assert_eq!(
            Url::parse(url, HTTP_SCHEMES).unwrap().is_localhost(),
            local,
            "{url}"
        );
    }
}

/// URLs that parsers read in different ways, or that hold what a request never sends, and why
/// the host refuses each.
const AMBIGUOUS_URLS: &[(&str, &str)] = &[
    ("", "a URL must start with https:// or http://"),
    (
        "ftp://example.com/",
        "a URL must start with https:// or http://",
    ),
    (
        "HTTPS://example.com/",
        "a URL must start with https:// or http://",
    ),
    (
        "//example.com/",
        "a URL must start with https:// or http://",
    ),
    ("https://example.com/#top", "a URL can't hold '#'"),
    ("https://example.com/a b", "a URL can't hold ' '"),
    ("https://example.com\\@evil.com/", "a URL can't hold '\\\\'"),
    ("https://example.com/\t", "a URL can't hold '\\t'"),
    ("https://exämple.com/", "a URL can't hold 'ä'"),
    (
        "https://user:pass@example.com/",
        "a URL can't hold a user name or password",
    ),
    (
        "https://example.com@evil.com/",
        "a URL can't hold a user name or password",
    ),
    (
        "https:///a",
        "a URL's host must be letters, digits, '-' and '.', not \"\"",
    ),
    (
        "https://",
        "a URL's host must be letters, digits, '-' and '.', not \"\"",
    ),
    (
        "https://:443/",
        "a URL's host must be letters, digits, '-' and '.', not \"\"",
    ),
    (
        "https://ex%61mple.com/",
        "a URL's host must be letters, digits, '-' and '.', not \"ex%61mple.com\"",
    ),
    (
        "https://a_b.com/",
        "a URL's host must be letters, digits, '-' and '.', not \"a_b.com\"",
    ),
    (
        "https://a[b]/",
        "a URL's host must be letters, digits, '-' and '.', not \"a[b]\"",
    ),
    (
        "https://[::1/",
        "\"[::1\" isn't an IPv6 address in brackets",
    ),
    ("https://[]/", "\"[]\" isn't an IPv6 address in brackets"),
    (
        "https://[1.2.3.4]/",
        "\"[1.2.3.4]\" isn't an IPv6 address in brackets",
    ),
    (
        "https://[::g]/",
        "\"[::g]\" isn't an IPv6 address in brackets",
    ),
    ("https://[::1]x/", "\"x\" can't follow a URL's host"),
    (
        "https://example.com:/",
        "a URL's port must be 1 to 65535, not \"\"",
    ),
    (
        "https://example.com:0/",
        "a URL's port must be 1 to 65535, not \"0\"",
    ),
    (
        "https://example.com:65536/",
        "a URL's port must be 1 to 65535, not \"65536\"",
    ),
    (
        "https://example.com:000443/",
        "a URL's port must be 1 to 65535, not \"000443\"",
    ),
    (
        "https://example.com:+1/",
        "a URL's port must be 1 to 65535, not \"+1\"",
    ),
    (
        "https://example.com:1:2/",
        "a URL's port must be 1 to 65535, not \"1:2\"",
    ),
    (
        "https://example.com/%",
        "each '%' in a URL must start an escape such as %2F",
    ),
    (
        "https://example.com/%4",
        "each '%' in a URL must start an escape such as %2F",
    ),
    (
        "https://example.com/?%zz",
        "each '%' in a URL must start an escape such as %2F",
    ),
];

#[test]
fn an_ambiguous_url_is_refused() {
    for &(url, reason) in AMBIGUOUS_URLS {
        assert_eq!(
            Url::parse(url, HTTP_SCHEMES),
            Err(String::from(reason)),
            "{url:?}"
        );
    }
}

#[test]
fn the_highest_port_is_allowed() {
    assert_eq!(
        Url::parse("https://example.com:65535/", HTTP_SCHEMES).map(|url| url.port()),
        Ok(65535)
    );
    assert_eq!(
        Url::parse("https://example.com:08/", HTTP_SCHEMES).map(|url| url.port()),
        Ok(8),
        "a leading zero within five digits"
    );
}

/// Headers the host refuses, and why.
const REFUSED_HEADERS: &[(&str, &str, &str)] = &[
    (
        "",
        "a",
        "\"\" isn't a header name: letters, digits and !#$%&'*+-.^_`|~",
    ),
    (
        "a b",
        "a",
        "\"a b\" isn't a header name: letters, digits and !#$%&'*+-.^_`|~",
    ),
    (
        "a:",
        "a",
        "\"a:\" isn't a header name: letters, digits and !#$%&'*+-.^_`|~",
    ),
    (
        "ä",
        "a",
        "\"ä\" isn't a header name: letters, digits and !#$%&'*+-.^_`|~",
    ),
    ("Host", "evil.com", "the host sets the host header itself"),
    (
        "x",
        "a\r\nhost: evil.com",
        "the x header's value can't hold a control character, such as a line break",
    ),
    (
        "X",
        "a\nb",
        "the x header's value can't hold a control character, such as a line break",
    ),
    (
        "x",
        "a\0",
        "the x header's value can't hold a control character, such as a line break",
    ),
    (
        "x",
        "a\u{7f}",
        "the x header's value can't hold a control character, such as a line break",
    ),
];

#[test]
fn a_header_must_be_a_token_with_a_plain_value_and_not_one_the_host_sets() {
    for (name, value) in [
        ("accept", "application/json"),
        ("X-Api-Version", "2"),
        ("a!#$%&'*+-.^_`|~9", ""),
        ("x", "tab\there, and ünïcode"),
        ("hostname", "a"),
    ] {
        assert_eq!(check_header(name, value), Ok(()), "{name}: {value}");
    }
    for &(name, value, reason) in REFUSED_HEADERS {
        assert_eq!(
            check_header(name, value),
            Err(String::from(reason)),
            "{name:?}: {value:?}"
        );
    }
    for name in RESERVED_HEADERS {
        assert_eq!(
            check_header(&name.to_ascii_uppercase(), ""),
            Err(alloc::format!("the host sets the {name} header itself")),
            "{name}, in any case"
        );
    }
}

fn request(url: &str) -> HttpRequest {
    HttpRequest {
        method: HttpMethod::Get,
        url: Url::parse(url, HTTP_SCHEMES).unwrap(),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

fn ok(body: &[u8]) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: body.to_vec(),
    }
}

/// Sends `request` through `net` and returns the outcome it finished the call with.
fn send(net: &mut CannedNet, request: HttpRequest) -> Result<Vec<u8>, HostError> {
    let link = NodeLink::default();
    net.request(
        "test.plugin",
        request,
        Completion::new(0, link.inbox().clone()),
    );
    let mut results = link.take_results();
    assert_eq!(results.len(), 1, "finished before request returned");
    results.remove(0).outcome
}

#[test]
fn canned_net_answers_from_its_responses_and_keeps_what_it_was_sent() {
    let mut net = CannedNet::new();
    net.respond("https://example.com/a", Ok(ok(b"a")));
    let refused = HostError {
        kind: ErrorKind::Failed,
        message: "connection reset".into(),
    };
    net.respond("https://example.com/b", Err(refused.clone()));
    assert_eq!(
        send(&mut net, request("https://EXAMPLE.com:443/a")),
        Ok(ok(b"a").encode().unwrap()),
        "matched as the URL shows"
    );
    assert_eq!(
        send(&mut net, request("https://example.com/b")),
        Err(refused)
    );
    assert_eq!(
        send(&mut net, request("https://example.com/c")),
        Err(HostError {
            kind: ErrorKind::Failed,
            message: "no response is set for https://example.com/c".into(),
        })
    );
    let sent: Vec<(String, String)> = net
        .sent()
        .iter()
        .map(|(plugin, request)| (plugin.clone(), request.url.to_string()))
        .collect();
    assert_eq!(
        sent,
        [
            ("test.plugin".into(), "https://example.com/a".into()),
            ("test.plugin".into(), "https://example.com/b".into()),
            ("test.plugin".into(), "https://example.com/c".into()),
        ]
    );
}

#[test]
fn canned_net_refuses_a_body_past_the_limit() {
    let mut net = CannedNet::new();
    net.respond(
        "https://example.com/at",
        Ok(ok(&vec![0; MAX_HTTP_RESPONSE_BYTES])),
    );
    net.respond(
        "https://example.com/past",
        Ok(ok(&vec![0; MAX_HTTP_RESPONSE_BYTES + 1])),
    );
    assert!(send(&mut net, request("https://example.com/at")).is_ok());
    assert_eq!(
        send(&mut net, request("https://example.com/past")),
        Err(HostError {
            kind: ErrorKind::TooLarge,
            message: "the response body is past the limit of 16777216 bytes".into(),
        })
    );
}

#[test]
fn canned_net_fails_a_status_outside_100_to_599() {
    let mut net = CannedNet::new();
    for status in [99, 100, 599, 600] {
        let response = HttpResponse {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        };
        net.respond(
            &alloc::format!("https://example.com/{status}"),
            Ok(response),
        );
    }
    let failed = |status| {
        Err(HostError {
            kind: ErrorKind::Failed,
            message: alloc::format!("the server sent status {status}"),
        })
    };
    assert_eq!(
        send(&mut net, request("https://example.com/99")),
        failed(99)
    );
    assert!(send(&mut net, request("https://example.com/100")).is_ok());
    assert!(send(&mut net, request("https://example.com/599")).is_ok());
    assert_eq!(
        send(&mut net, request("https://example.com/600")),
        failed(600)
    );
}

#[test]
fn schemes_have_their_names_ports_and_security() {
    assert_eq!(
        [Scheme::Http, Scheme::Https, Scheme::Ws, Scheme::Wss].map(|scheme| (
            scheme.name(),
            scheme.default_port(),
            scheme.is_secure()
        )),
        [
            ("http", 80, false),
            ("https", 443, true),
            ("ws", 80, false),
            ("wss", 443, true)
        ]
    );
}

#[test]
fn a_url_must_use_one_of_the_schemes_asked_for() {
    for (url, scheme) in [
        ("wss://stream.example.com/trades", Scheme::Wss),
        ("ws://localhost:9000/", Scheme::Ws),
    ] {
        let parsed = Url::parse(url, SOCKET_SCHEMES).map(|url| url.scheme());
        assert_eq!(parsed, Ok(scheme), "{url}");
    }
    for (url, schemes, reason) in [
        (
            "wss://stream.example.com/",
            HTTP_SCHEMES,
            "a URL must start with https:// or http://",
        ),
        (
            "https://stream.example.com/",
            SOCKET_SCHEMES,
            "a URL must start with wss:// or ws://",
        ),
        (
            "wss:stream.example.com/",
            SOCKET_SCHEMES,
            "a URL must start with wss:// or ws://",
        ),
    ] {
        assert_eq!(Url::parse(url, schemes), Err(String::from(reason)), "{url}");
    }
}
