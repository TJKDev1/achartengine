use super::*;

#[test]
fn parses_all_six_scope_prefixes_and_strips_single_space() {
    let cases = [
        (">reset", Scope::Commands, "reset", "reset"),
        ("> reset ", Scope::Commands, "reset", "reset "),
        ("@btc 4h", Scope::Symbols, "btc 4h", "btc 4h"),
        ("@  btc", Scope::Symbols, "btc", " btc"),
        ("+rsi 14", Scope::Add, "rsi 14", "rsi 14"),
        (
            "#crosshair off",
            Scope::Settings,
            "crosshair off",
            "crosshair off",
        ),
        ("~swing", Scope::Workspaces, "swing", "swing"),
        (
            "!why did vol spike?",
            Scope::Ask,
            "why did vol spike?",
            "why did vol spike?",
        ),
    ];
    for (input, expected_scope, expected_body, expected_raw) in cases {
        let parsed = parse_scope(input, None);
        assert_eq!(
            parsed.scope,
            Some(expected_scope),
            "prefix must pick expected scope for `{input}`"
        );
        assert_eq!(
            parsed.body, expected_body,
            "trimmed body must match for `{input}`"
        );
        assert_eq!(
            parsed.raw_body, expected_raw,
            "raw body must strip at most one leading space"
        );
        assert!(
            parsed.from_prefix,
            "from_prefix must be true when prefix parsed"
        );

        let (stripped_scope, stripped_body) = strip_scope_prefix(input);
        assert_eq!(
            stripped_scope,
            Some(expected_scope),
            "strip_scope_prefix scope"
        );
        assert_eq!(stripped_body, expected_body, "strip_scope_prefix body");
    }
}

#[test]
fn active_scope_keeps_leading_prefix_characters_in_body() {
    let parsed = parse_scope(">foo ", Some(Scope::Ask));
    assert_eq!(
        parsed.scope,
        Some(Scope::Ask),
        "active scope must stay unchanged"
    );
    assert_eq!(
        parsed.body, ">foo",
        "body trims outer whitespace while keeping `>`"
    );
    assert_eq!(
        parsed.raw_body, ">foo ",
        "raw_body preserves input verbatim"
    );
    assert!(
        !parsed.from_prefix,
        "active scope was not parsed from prefix"
    );
}

#[test]
fn handles_empty_and_unprefixed_queries() {
    let empty = parse_scope("", None);
    assert_eq!(
        empty,
        ParsedQuery {
            scope: None,
            body: "",
            raw_body: "",
            from_prefix: false,
        },
        "empty query produces empty unscoped ParsedQuery"
    );

    let plain = parse_scope("  btc 4h  ", None);
    assert_eq!(plain.scope, None, "unprefixed text stays unscoped");
    assert_eq!(plain.body, "btc 4h", "body is trimmed");
    assert_eq!(plain.raw_body, "  btc 4h  ", "raw_body keeps spaces");
    assert!(
        !plain.from_prefix,
        "unprefixed query sets from_prefix=false"
    );
}

#[test]
fn labels_and_placeholders_cover_every_scope() {
    assert_eq!(scope_label(Scope::Commands), "Commands", "Commands label");
    assert_eq!(scope_label(Scope::Symbols), "Symbols", "Symbols label");
    assert_eq!(scope_label(Scope::Add), "Add", "Add label");
    assert_eq!(scope_label(Scope::Settings), "Settings", "Settings label");
    assert_eq!(
        scope_label(Scope::Workspaces),
        "Workspaces",
        "Workspaces label"
    );
    assert_eq!(scope_label(Scope::Ask), "Ask", "Ask label");

    assert!(
        !scope_placeholder(None).is_empty(),
        "unscoped placeholder is non-empty"
    );
    for scope in [
        Scope::Commands,
        Scope::Symbols,
        Scope::Add,
        Scope::Settings,
        Scope::Workspaces,
        Scope::Ask,
    ] {
        assert!(
            !scope_placeholder(Some(scope)).is_empty(),
            "scoped placeholder is non-empty"
        );
        assert_ne!(
            scope_placeholder(Some(scope)),
            scope_placeholder(None),
            "each scope has its own placeholder"
        );
    }
}
