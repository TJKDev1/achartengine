use achart_host::manifest::{Orders, Permission};

use super::{PermissionText, describe, describe_briefly, describe_host, split_port};

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|&item| item.into()).collect()
}

#[test]
fn a_host_says_where_it_connects() {
    let cases = [
        ("api.example.com", "api.example.com, encrypted"),
        (
            "stream.example.com:8443",
            "stream.example.com, port 8443, encrypted",
        ),
        ("localhost", "localhost: a program on this computer"),
        (
            "localhost:8080",
            "localhost, port 8080: a program on this computer",
        ),
        (
            "127.0.0.1:9000",
            "127.0.0.1, port 9000: a program on this computer",
        ),
        ("[::1]", "[::1]: a program on this computer"),
        ("[::1]:8080", "[::1], port 8080: a program on this computer"),
        ("[2001:db8::1]:443", "[2001:db8::1], port 443, encrypted"),
        ("[2001:db8::1]", "[2001:db8::1], encrypted"),
        ("localhost.evil.com", "localhost.evil.com, encrypted"),
    ];
    for (host, words) in cases {
        assert_eq!(describe_host(host), words, "{host}");
    }
}

#[test]
fn a_port_splits_off_after_the_last_colon_outside_brackets() {
    let cases = [
        ("a.com", ("a.com", None)),
        ("a.com:1", ("a.com", Some("1"))),
        ("a.com:", ("a.com", None)),
        ("[::1]", ("[::1]", None)),
        ("[::1]:2", ("[::1]", Some("2"))),
        ("[::]", ("[::]", None)),
        ("[::]:3", ("[::]", Some("3"))),
    ];
    for (host, split) in cases {
        assert_eq!(split_port(host), split, "{host}");
    }
}

#[test]
fn a_net_permission_lists_every_host_and_what_it_can_send() {
    let text = describe(&Permission::Net(strs(&["a.com", "localhost:80"])));
    assert_eq!(
        text,
        PermissionText {
            summary: "Connect to these servers, and no others".into(),
            details: strs(&[
                "It can send what it reads, including chart data, to them.",
                "a.com, encrypted",
                "localhost, port 80: a program on this computer",
            ]),
        }
    );
}

#[test]
fn each_permission_has_its_own_words() {
    let permissions = [
        Permission::Net(Vec::new()),
        Permission::Storage,
        Permission::Secrets(strs(&["exchange.key"])),
        Permission::Orders(Orders::Paper),
        Permission::Orders(Orders::Live),
        Permission::ReadGraph,
        Permission::Notify,
        Permission::Clipboard,
        Permission::FilesPick,
        Permission::Bus {
            publish: strs(&["a"]),
            subscribe: strs(&["b", "c"]),
        },
        Permission::UserHosts,
    ];
    let summaries: Vec<String> = permissions
        .iter()
        .map(|permission| describe(permission).summary)
        .collect();
    for (index, summary) in summaries.iter().enumerate() {
        let repeated = summaries.iter().filter(|other| *other == summary).count();
        assert_eq!(repeated, 1, "{summary:?}, permission {index}, is used once");
    }
    let live = describe(&Permission::Orders(Orders::Live));
    assert!(live.summary.contains("real money"), "live orders: {live:?}");
    let secrets = describe(&Permission::Secrets(strs(&["exchange.key"])));
    assert_eq!(
        secrets.details.last().map(String::as_str),
        Some("Key: exchange.key"),
        "each key by name"
    );
    let bus = describe(&Permission::Bus {
        publish: strs(&["a"]),
        subscribe: strs(&["b", "c"]),
    });
    assert_eq!(
        bus.details,
        strs(&["Sends on: a", "Listens to: b, c"]),
        "bus topics"
    );
    let listening = describe(&Permission::Bus {
        publish: Vec::new(),
        subscribe: strs(&["b"]),
    });
    assert_eq!(
        listening.details,
        strs(&["Listens to: b"]),
        "no topics to send on"
    );
}

#[test]
fn a_page_names_what_a_permission_covers_and_explains_nothing() {
    let net = Permission::Net(strs(&[
        "a.com",
        "ws.a.com:8443",
        "127.0.0.1:9000",
        "localhost",
    ]));
    let keys = Permission::Secrets(strs(&["exchange.key", "exchange.secret"]));
    let bus = Permission::Bus {
        publish: strs(&["ticks"]),
        subscribe: Vec::new(),
    };
    let cases: [(Permission, &[&str]); 8] = [
        (
            net,
            &[
                "a.com",
                "ws.a.com:8443",
                "127.0.0.1:9000 (this computer)",
                "localhost (this computer)",
            ],
        ),
        (keys, &["Key: exchange.key", "Key: exchange.secret"]),
        (bus, &["Sends on: ticks"]),
        (Permission::Storage, &[]),
        (Permission::Orders(Orders::Live), &[]),
        (Permission::ReadGraph, &[]),
        (Permission::FilesPick, &[]),
        (Permission::UserHosts, &[]),
    ];
    for (permission, details) in cases {
        let brief = describe_briefly(&permission);
        assert_eq!(brief.details, details, "{permission:?}");
        assert_eq!(brief.summary, describe(&permission).summary);
    }
}
