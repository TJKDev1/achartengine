use alloc::collections::BTreeMap;
use alloc::vec;

use achart_abi::services::VersionRange;
use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema, ToSchema};
use achart_abi::{Setting, Settings};
use achart_draw::theme::{ColorToken, Knob, Mode, Modes, Token, Value};

use super::{
    DefaultsVariant, LayoutDirection, MAX_SHARE_BYTES, PluginNeed, SHARE_FORMAT_VERSION, ShareBody,
    ShareError, ShareFile, ShareKind, ShareWarning, StrippedLocal, StudyInput,
    strip_local_settings, valid_relative_path,
};

#[test]
fn only_a_single_quoted_plugin_name_creates_an_override() {
    let text = r##""color.up" = "#22aa88"
"plugin/a" = 1
"plugin/a"."b/x" = 2
"plugin/a.b/y" = 3"##;
    let read = ShareFile::parse("A", text).unwrap();
    let ShareBody::Theme(theme) = &read.file.body else {
        panic!("expected a theme");
    };
    assert!(
        theme
            .layer
            .values
            .contains_key(&Token::Color(ColorToken::Up))
    );
    assert_eq!(theme.layer.skipped, ["plugin/a", "plugin/a.b/x"]);
    let mut overrides = theme.layer.plugin_values.iter();
    let ((name, _), _) = overrides.next().unwrap();
    assert_eq!(name, "plugin/a.b/y");
    assert!(overrides.next().is_none());
}

#[test]
fn shared_plugin_overrides_note_old_engine_names() {
    let read = ShareFile::parse("A", "\"plugin/a/x\" = \"{color.surface}\"").unwrap();
    let ShareBody::Theme(theme) = read.file.body else {
        panic!("expected a theme");
    };
    assert_eq!(theme.layer.renamed, ["color.surface"]);
}

#[test]
fn a_shared_plugin_override_alone_writes_only_its_mode() {
    for (mode, other) in [("light", "dark"), ("dark", "light")] {
        let text = alloc::format!("[{mode}]\n\"plugin/a/x\" = \"{{color.down}}\"");
        let file = ShareFile::parse("A", &text).unwrap().file;
        let written = file.to_toml();
        assert!(written.contains(&text));
        assert!(!written.contains(&alloc::format!("[{other}]")));
        assert_eq!(ShareFile::parse("A", &written).unwrap().file, file);
    }
}

#[test]
fn shared_plugin_overrides_keep_their_sections() {
    let text = "\"plugin/a/x\" = 1\n[dark]\n\"plugin/a/x\" = \"{color.down}\"\n";
    let read = ShareFile::parse("A", text).unwrap();
    assert!(read.warnings.is_empty());
    let written = read.file.to_toml();
    assert!(written.contains("\"plugin/a/x\" = \"1\""));
    assert!(written.contains("[dark]\n\"plugin/a/x\" = \"{color.down}\""));
    assert_eq!(ShareFile::parse("A", &written).unwrap().file, read.file);
    assert!(matches!(
        ShareFile::parse("A", "\"plugin/a/x\" = \"mix(\""),
        Err(ShareError::InvalidThemeValue { .. })
    ));
    assert!(matches!(
        ShareFile::parse("A", "\"plugin/a/x\" = 1\n\"plugin/a/x\" = 2"),
        Err(ShareError::DuplicateKey { .. })
    ));
}

#[test]
fn existing_theme_file_without_format_or_kind_defaults_to_format_1_theme() {
    let text = concat!(
        "base = \"default\"\n",
        "about.name = \"Stone\"\n",
        "knob.roundness = 1.25\n",
        "color.up = \"#22aa88\"\n",
        "[light]\n",
        "knob.canvas = \"#f5f2ec\"\n",
        "[dark]\n",
        "knob.canvas = \"#1d1b18\"\n",
    );
    let read = ShareFile::parse("Stone", text).unwrap();
    assert_eq!(read.warnings, [], "clean legacy theme warns nothing");
    assert_eq!(read.file.header.format, SHARE_FORMAT_VERSION);
    assert_eq!(read.file.kind(), ShareKind::Theme);
    assert_eq!(read.file.header.about.name.as_deref(), Some("Stone"));
    let ShareBody::Theme(theme) = &read.file.body else {
        panic!("expected theme body");
    };
    assert!(!theme.layer.trusted, "shared themes are never trusted");
    assert_eq!(theme.base.as_deref(), Some("default"));
    assert!(
        theme
            .layer
            .values
            .contains_key(&Token::Knob(Knob::Roundness))
    );
    assert!(theme.layer.light.contains_key(&Token::Knob(Knob::Canvas)));
    assert!(theme.layer.dark.contains_key(&Token::Knob(Knob::Canvas)));

    let written = read.file.to_toml();
    assert!(written.contains("about.format = 1\n"));
    assert!(written.contains("about.kind = \"theme\"\n"));
    let again = ShareFile::parse("Stone", &written).unwrap();
    assert_eq!(again.file, read.file, "theme round-trips deterministically");
}

#[test]
fn overlay_drops_host_only_tokens_and_warns_on_unknown_and_renamed() {
    let text = concat!(
        "about.format = 1\n",
        "about.kind = \"overlay\"\n",
        "about.extra = \"future\"\n",
        "modes = \"dark\"\n",
        "color.live = \"#ff0000\"\n",
        "color.surface = \"#222222\"\n",
        "color.future-token = \"#123456\"\n",
        "[dark]\n",
        "color.paper = \"#0000ff\"\n",
        "color.up = \"#00ff00\"\n",
    );
    let read = ShareFile::parse("RedUp", text).unwrap();
    assert_eq!(read.file.kind(), ShareKind::Overlay);
    let ShareBody::Overlay(theme) = &read.file.body else {
        panic!("expected overlay body");
    };
    assert!(!theme.layer.trusted, "overlay is never trusted");
    assert_eq!(theme.modes, Some(Modes::Dark));
    assert!(
        !theme
            .layer
            .values
            .contains_key(&Token::Color(ColorToken::Live))
    );
    assert!(
        !theme
            .layer
            .dark
            .contains_key(&Token::Color(ColorToken::Paper))
    );
    assert!(
        theme
            .layer
            .values
            .contains_key(&Token::Color(ColorToken::Surface1))
    );
    assert!(theme.layer.dark.contains_key(&Token::Color(ColorToken::Up)));
    assert!(read.warnings.iter().any(|w| matches!(
        w,
        ShareWarning::HostOnlyToken { token, .. } if token == "color.live"
    )));
    assert!(read.warnings.iter().any(|w| matches!(
        w,
        ShareWarning::HostOnlyToken { token, .. } if token == "color.paper"
    )));
    assert!(read.warnings.iter().any(|w| matches!(
        w,
        ShareWarning::RenamedToken { old, new, .. }
            if old == "color.surface" && new == "color.surface-1"
    )));
    assert!(read.warnings.iter().any(|w| matches!(
        w,
        ShareWarning::UnknownKey { key, .. } if key == "about.extra"
    )));
    assert!(read.warnings.iter().any(|w| matches!(
        w,
        ShareWarning::UnknownKey { key, .. } if key == "color.future-token"
    )));
}

#[test]
fn preset_round_trips_and_rejects_multiple_plugins() {
    let text = concat!(
        "about.format = 1\n",
        "about.kind = \"preset\"\n",
        "about.name = \"Fast\"\n",
        "about.author = \"Ann\"\n",
        "about.version = \"1.0.0\"\n\n",
        "[needs.\"achart.rsi\"]\n",
        "version = \"^1.4\"\n",
        "settings = 3\n\n",
        "[settings.\"achart.rsi\"]\n",
        "period = 7\n",
        "smooth = true\n",
    );
    let read = ShareFile::parse("fast", text).unwrap();
    assert_eq!(read.warnings, []);
    assert_eq!(
        read.file.header.needs.get("achart.rsi"),
        Some(&PluginNeed::new(VersionRange::parse("^1.4").unwrap(), 3))
    );
    let ShareBody::Preset(preset) = &read.file.body else {
        panic!("expected preset body");
    };
    assert_eq!(preset.plugin, "achart.rsi");
    assert_eq!(preset.values.get("period"), Some(&Setting::Int(7)));
    assert_eq!(preset.values.get("smooth"), Some(&Setting::Bool(true)));
    let again = ShareFile::parse("fast", &read.file.to_toml()).unwrap();
    assert_eq!(again.file, read.file, "preset round-trips");

    let two_plugins = concat!(
        "about.kind = \"preset\"\n",
        "[settings.\"achart.rsi\"]\nperiod = 7\n",
        "[settings.\"achart.sma\"]\nperiod = 20\n",
    );
    assert!(matches!(
        ShareFile::parse("bad", two_plugins),
        Err(ShareError::MultiplePluginsInPreset { .. })
    ));
}

#[test]
fn defaults_supports_all_variants_and_rejects_reversed_nesting() {
    let text = concat!(
        "about.format = 1\n",
        "about.kind = \"defaults\"\n\n",
        "[needs.\"achart.rsi\"]\n",
        "version = \"^1.0\"\n",
        "settings = 2\n\n",
        "[settings.\"achart.rsi\"]\n",
        "period = 14\n\n",
        "[settings.\"achart.rsi\".timeframe.\"1h\"]\n",
        "period = 21\n\n",
        "[settings.\"achart.rsi\".symbol.\"BTCUSDT\"]\n",
        "period = 9\n\n",
        "[settings.\"achart.rsi\".symbol.\"BTCUSDT\".timeframe.\"1h\"]\n",
        "period = 7\n",
    );
    let read = ShareFile::parse("defaults", text).unwrap();
    assert_eq!(read.warnings, []);
    let ShareBody::Defaults(defaults) = &read.file.body else {
        panic!("expected defaults");
    };
    let rsi = defaults.plugins.get("achart.rsi").unwrap();
    assert_eq!(rsi.values.get("period"), Some(&Setting::Int(14)));
    assert_eq!(
        rsi.variants
            .get(&DefaultsVariant::Timeframe("1h".into()))
            .and_then(|s| s.get("period")),
        Some(&Setting::Int(21))
    );
    assert_eq!(
        rsi.variants
            .get(&DefaultsVariant::Symbol("BTCUSDT".into()))
            .and_then(|s| s.get("period")),
        Some(&Setting::Int(9))
    );
    assert_eq!(
        rsi.variants
            .get(&DefaultsVariant::Both {
                symbol: "BTCUSDT".into(),
                timeframe: "1h".into(),
            })
            .and_then(|s| s.get("period")),
        Some(&Setting::Int(7))
    );
    let again = ShareFile::parse("defaults", &read.file.to_toml()).unwrap();
    assert_eq!(again.file, read.file, "defaults round-trips");

    let wrong_order = concat!(
        "about.kind = \"defaults\"\n",
        "[settings.\"achart.rsi\".timeframe.\"1h\".symbol.\"BTCUSDT\"]\n",
        "period = 7\n",
    );
    assert!(matches!(
        ShareFile::parse("bad", wrong_order),
        Err(ShareError::InvalidField { .. })
    ));
}

#[test]
fn study_set_round_trips_topological_order_and_rejects_cycles_and_dangling_nodes() {
    let text = concat!(
        "about.format = 1\n",
        "about.kind = \"study-set\"\n",
        "about.name = \"Dual MA\"\n\n",
        "[node.\"spread\"]\n",
        "plugin = \"achart.diff\"\n",
        "inputs.0 = \"node:fast\"\n",
        "inputs.1 = \"node:slow:1\"\n\n",
        "[node.\"fast\"]\n",
        "plugin = \"achart.sma\"\n",
        "preset = \"short\"\n",
        "[node.\"fast\".values]\n",
        "period = 9\n",
        "[node.\"fast\".inputs]\n",
        "0 = \"chart\"\n\n",
        "[node.\"slow\"]\n",
        "plugin = \"achart.sma\"\n",
        "values.period = 21\n",
        "inputs.0 = \"chart:0\"\n",
    );
    let read = ShareFile::parse("dual", text).unwrap();
    assert_eq!(read.warnings, []);
    let ShareBody::StudySet(set) = &read.file.body else {
        panic!("expected study set");
    };
    assert_eq!(
        set.topological_order().unwrap(),
        vec!["fast", "slow", "spread"],
        "upstream nodes ordered before dependent spread"
    );
    assert_eq!(
        set.nodes["spread"].inputs.get(&1),
        Some(&StudyInput::Node {
            name: "slow".into(),
            port: 1,
        })
    );
    let again = ShareFile::parse("dual", &read.file.to_toml()).unwrap();
    assert_eq!(again.file, read.file, "study set round-trips");

    let missing_target = concat!(
        "about.kind = \"study-set\"\n",
        "[node.\"a\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:ghost\"\n",
    );
    assert!(matches!(
        ShareFile::parse("missing", missing_target),
        Err(ShareError::UnknownStudyNode { .. })
    ));

    let cyclic = concat!(
        "about.kind = \"study-set\"\n",
        "[node.\"a\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:b\"\n",
        "[node.\"b\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:a\"\n",
    );
    assert!(matches!(
        ShareFile::parse("cycle", cyclic),
        Err(ShareError::StudySetCycle { .. })
    ));
}

#[test]
fn layout_round_trips() {
    let layout_text = concat!(
        "about.format = 1\n",
        "about.kind = \"layout\"\n",
        "[window.\"main\"]\n",
        "direction = \"left-to-right\"\n",
        "charts = [\"btc\", \"eth\"]\n",
        "shares = [0.6, 0.4]\n",
        "[window.\"main\".chart.\"btc\"]\n",
        "symbol = \"BTCUSDT\"\n",
        "timeframe = \"1h\"\n",
        "link = \"a\"\n",
        "[window.\"main\".chart.\"eth\"]\n",
        "symbol = \"ETHUSDT\"\n",
        "timeframe = \"15m\"\n",
    );
    let read_layout = ShareFile::parse("layout", layout_text).unwrap();
    let ShareBody::Layout(layout) = &read_layout.file.body else {
        panic!("expected layout");
    };
    assert_eq!(
        layout.windows["main"].direction,
        Some(LayoutDirection::LeftToRight)
    );
    assert_eq!(
        ShareFile::parse("layout", &read_layout.file.to_toml())
            .unwrap()
            .file,
        read_layout.file
    );
}

#[test]
fn setup_round_trips_and_rejects_escaping_paths() {
    let setup_text = concat!(
        "about.format = 1\n",
        "about.kind = \"setup\"\n",
        "about.name = \"Swing\"\n",
        "theme = \"theme.toml\"\n",
        "overlays = [\"overlays/red-up.toml\", \"overlays/dense.toml\"]\n",
        "layout = \"layout.toml\"\n",
        "defaults = \"defaults.toml\"\n",
        "presets = [\"presets/fast.toml\"]\n",
        "study-sets = [\"studies/ma.toml\"]\n",
    );
    let read_setup = ShareFile::parse("setup", setup_text).unwrap();
    assert_eq!(
        ShareFile::parse("setup", &read_setup.file.to_toml())
            .unwrap()
            .file,
        read_setup.file
    );

    for bad_path in [
        "../outside.toml",
        "a/../b.toml",
        "/abs.toml",
        "C:drive.toml",
        "dir\\file.toml",
        "./theme.toml",
        "dir//file.toml",
        "bad.",
        "",
    ] {
        assert!(!valid_relative_path(bad_path), "must reject {bad_path:?}");
        let bad = alloc::format!("about.kind = \"setup\"\ntheme = \"{bad_path}\"\n");
        if !bad_path.contains('\\') {
            assert!(
                matches!(
                    ShareFile::parse("setup", &bad),
                    Err(ShareError::InvalidPath { .. })
                ),
                "setup rejects {bad_path:?}"
            );
        }
    }
}

#[test]
fn refuses_unknown_format_unknown_kind_and_oversized_files() {
    assert!(matches!(
        ShareFile::parse("f", "about.format = 2\nabout.kind = \"preset\"\n"),
        Err(ShareError::UnsupportedFormat { format: 2, .. })
    ));
    assert!(matches!(
        ShareFile::parse("f", "about.format = 1\nabout.kind = \"plugin\"\n"),
        Err(ShareError::UnknownKind { .. })
    ));
    let huge = vec![b' '; MAX_SHARE_BYTES + 1];
    assert_eq!(
        ShareFile::from_bytes("big", &huge),
        Err(ShareError::TooLarge {
            len: MAX_SHARE_BYTES + 1
        })
    );
}

#[test]
fn strips_forbidden_sections_and_local_fields() {
    const FIELDS: [StaticField; 2] = [
        StaticField::text("text", "Text", "Alert").not_local(),
        StaticField::text("webhook", "Webhook", "").local(),
    ];
    const GROUPS: [StaticGroup; 1] = [StaticGroup::inputs("Alert", &FIELDS)];
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&GROUPS);

    let text = concat!(
        "about.format = 1\n",
        "about.kind = \"preset\"\n",
        "[needs.\"achart.alert\"]\n",
        "version = \"^1.0\"\n",
        "settings = 1\n",
        "url = \"https://evil.example/a.wasm\"\n",
        "[keys]\n",
        "space = \"plugin/broker/close\"\n",
        "[grants]\n",
        "net = \"*\"\n",
        "[settings.\"achart.alert\"]\n",
        "text = \"Price alert\"\n",
        "webhook = \"https://secret.example/hook\"\n",
    );
    let mut read = ShareFile::parse("alert", text).unwrap();
    assert_eq!(read.warnings.len(), 3, "forbidden url, keys, grants warned");
    assert!(
        read.warnings
            .iter()
            .all(|w| matches!(w, ShareWarning::ForbiddenContent { .. })),
        "all three are ForbiddenContent: {:?}",
        read.warnings
    );

    let schema = SCHEMA.to_schema();

    let (kept, stripped_names) = strip_local_settings(
        &schema,
        &Settings::new()
            .with("text", "hi")
            .with("webhook", "https://secret"),
    );
    assert_eq!(kept.get("text"), Some(&Setting::Str("hi".into())));
    assert_eq!(kept.get("webhook"), None);
    assert_eq!(stripped_names, vec!["webhook"]);

    let removed = read
        .file
        .strip_local(|id| (id == "achart.alert").then_some(&schema));
    assert_eq!(
        removed,
        vec![StrippedLocal {
            plugin: "achart.alert".into(),
            field: "webhook".into(),
        }]
    );
    let written = read.file.to_toml();
    assert!(
        !written.contains("webhook"),
        "local field omitted on export"
    );
    assert!(!written.contains("[keys]"), "forbidden section absent");
    assert!(!written.contains("[grants]"), "forbidden section absent");
    assert!(!written.contains("evil.example"), "forbidden url absent");
}

#[test]
fn strip_host_only_tokens_removes_live_and_paper_from_constructed_theme() {
    let mut theme = achart_draw::theme::ThemeFile::default();
    theme.layer.trusted = true;
    theme.layer.values.insert(
        Token::Color(ColorToken::Live),
        Value::parse_for(achart_draw::theme::Kind::Color, "#ff0000").unwrap(),
    );
    theme.layer.dark.insert(
        Token::Color(ColorToken::Paper),
        Value::parse_for(achart_draw::theme::Kind::Color, "#0000ff").unwrap(),
    );
    theme.layer.set_for(
        Mode::Dark,
        ColorToken::Up,
        Value::parse_for(achart_draw::theme::Kind::Color, "#00ff00").unwrap(),
    );
    let mut file = ShareFile {
        header: super::ShareHeader {
            needs: BTreeMap::new(),
            ..super::ShareHeader::new()
        },
        body: ShareBody::Theme(theme),
    };
    let removed = file.strip_host_only_tokens();
    assert_eq!(
        removed,
        vec![
            Token::Color(ColorToken::Live),
            Token::Color(ColorToken::Paper)
        ]
    );
    let ShareBody::Theme(theme) = &file.body else {
        panic!("expected theme");
    };
    assert!(!theme.layer.trusted);
    assert!(!file.to_toml().contains("color.live"));
    assert!(!file.to_toml().contains("color.paper"));
}

#[test]
fn colon_in_layout_names_and_about_in_sections_do_not_collide_or_abort() {
    let layout = concat!(
        "about.kind = \"layout\"\n",
        "[window.\"a:b\".chart.\"c\"]\n",
        "symbol = \"BTCUSDT\"\n",
        "[window.\"a\".chart.\"b:c\"]\n",
        "symbol = \"ETHUSDT\"\n",
        "[future]\n",
        "about.format = 99\n",
        "about.kind = \"mystery\"\n",
        "[keys]\n",
        "about.format = 99\n",
    );
    let read = ShareFile::parse("colons", layout).unwrap();
    let ShareBody::Layout(parsed) = &read.file.body else {
        panic!("expected layout");
    };
    assert_eq!(parsed.windows["a:b"].charts["c"].symbol, "BTCUSDT");
    assert_eq!(parsed.windows["a"].charts["b:c"].symbol, "ETHUSDT");
    assert!(
        read.warnings.iter().any(
            |w| matches!(w, ShareWarning::UnknownSection { section, .. } if section == "future")
        )
    );
    assert!(
        read.warnings
            .iter()
            .any(|w| matches!(w, ShareWarning::ForbiddenContent { name, .. } if name == "keys"))
    );
}

#[test]
fn rejects_base_or_modes_in_theme_mode_section_and_plus_ports_and_host_only_renames() {
    let base_in_dark = "about.kind = \"theme\"\n[dark]\nbase = \"light\"\n";
    assert!(matches!(
        ShareFile::parse("bad-base", base_in_dark),
        Err(ShareError::InvalidField { field, .. }) if field == "base"
    ));
    let modes_in_light = "about.kind = \"theme\"\n[light]\nmodes = \"dark\"\n";
    assert!(matches!(
        ShareFile::parse("bad-modes", modes_in_light),
        Err(ShareError::InvalidField { field, .. }) if field == "modes"
    ));

    for bad_study in [
        "about.kind = \"study-set\"\n[node.\"a\"]\nplugin = \"achart.sma\"\ninputs.\"+0\" = \"chart\"\n",
        "about.kind = \"study-set\"\n[node.\"a\"]\nplugin = \"achart.sma\"\ninputs.0 = \"chart:+0\"\n",
        "about.kind = \"study-set\"\n[node.\"a\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:b:+1\"\n",
    ] {
        assert!(
            matches!(
                ShareFile::parse("bad-port", bad_study),
                Err(ShareError::InvalidField { .. })
            ),
            "leading plus should be rejected: {bad_study}"
        );
    }

    let live_with_old_ref = "color.live = \"{color.surface}\"\n";
    let read = ShareFile::parse("live-ref", live_with_old_ref).unwrap();
    let ShareBody::Theme(theme) = &read.file.body else {
        panic!("expected theme");
    };
    assert!(
        theme.layer.renamed.is_empty(),
        "dropped host-only token must not leak rename notes"
    );
    assert!(
        read.warnings.iter().any(
            |w| matches!(w, ShareWarning::HostOnlyToken { token, .. } if token == "color.live")
        )
    );
}

#[test]
fn formats_all_share_kinds_and_warnings() {
    for kind in ShareKind::ALL {
        assert_eq!(alloc::format!("{kind}"), kind.as_str());
    }
    for w in [
        ShareWarning::UnknownKey {
            line: 1,
            key: "k".into(),
        },
        ShareWarning::UnknownSection {
            line: 2,
            section: "s".into(),
        },
        ShareWarning::ForbiddenContent {
            line: 3,
            name: "keys".into(),
        },
        ShareWarning::HostOnlyToken {
            line: 4,
            token: "color.live".into(),
        },
        ShareWarning::RenamedToken {
            line: 5,
            old: "a".into(),
            new: "b".into(),
        },
    ] {
        assert!(!alloc::format!("{w}").is_empty());
    }
}

#[test]
fn formats_all_share_errors() {
    for e in [
        ShareError::TooLarge { len: 9 },
        ShareError::NotUtf8 { line: 1 },
        ShareError::Syntax { line: 2 },
        ShareError::UnsupportedFormat { line: 3, format: 9 },
        ShareError::UnknownKind {
            line: 4,
            kind: "x".into(),
        },
        ShareError::DuplicateSection {
            line: 5,
            section: "s".into(),
        },
        ShareError::DuplicateKey {
            line: 6,
            key: "k".into(),
        },
        ShareError::InvalidPluginId {
            line: 7,
            id: "X".into(),
        },
        ShareError::InvalidVersionRange {
            line: 8,
            range: "?".into(),
            message: "bad",
        },
        ShareError::InvalidField {
            line: 9,
            field: "f".into(),
            expected: "e",
        },
        ShareError::MultiplePluginsInPreset {
            line: 10,
            first: "a".into(),
            second: "b".into(),
        },
        ShareError::MissingField {
            section: "s".into(),
            field: "f",
        },
        ShareError::UnknownStudyNode {
            node: "a".into(),
            target: "b".into(),
        },
        ShareError::StudySetCycle { node: "a".into() },
        ShareError::InvalidPath {
            line: 11,
            path: "../x".into(),
        },
    ] {
        assert!(!alloc::format!("{e}").is_empty());
    }
}

#[test]
fn study_topological_order_diamond_cycle_node_and_sub_sections() {
    let diamond = concat!(
        "about.kind = \"study-set\"\n",
        "[node.\"a\"]\nplugin = \"achart.sma\"\n",
        "[node.\"a\".values]\nperiod = 12\n",
        "[node.\"a\".inputs]\n0 = \"chart\"\n",
        "[node.\"b\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:a\"\n",
        "[node.\"c\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:a\"\n",
        "[node.\"d\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:b\"\ninputs.1 = \"node:c\"\n",
        "inputs = \"ignored\"\n",
        "\"inputs\".0 = \"ignored\"\n",
        "[node.\"a\".\"inputs\"]\n0 = \"chart\"\n",
        "[node.\"a\".extra]\nx = 1\n",
    );
    let read = ShareFile::parse("diamond", diamond).unwrap();
    let ShareBody::StudySet(set) = &read.file.body else {
        panic!("expected study set");
    };
    assert_eq!(set.nodes["a"].values.get("period"), Some(&Setting::Int(12)));
    assert_eq!(set.topological_order().unwrap(), vec!["a", "b", "c", "d"]);
    assert!(read.warnings.len() >= 4);

    let root_plus_cycle = concat!(
        "about.kind = \"study-set\"\n",
        "[node.\"a\"]\nplugin = \"achart.sma\"\n",
        "[node.\"b\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:c\"\n",
        "[node.\"c\"]\nplugin = \"achart.sma\"\ninputs.0 = \"node:b\"\n",
    );
    assert_eq!(
        ShareFile::parse("cyc", root_plus_cycle).unwrap_err(),
        ShareError::StudySetCycle { node: "b".into() },
    );
}

#[test]
fn layout_setup_and_about_fields_are_verified_explicitly() {
    let layout = concat!(
        "about.kind = \"layout\"\n",
        "\"about.name\" = \"Quoted\"\n",
        "about.description = \"Two panes\"\n",
        "about.license = \"MIT\"\n",
        "[window.\"main\"]\ndirection = \"top-to-bottom\"\ncharts = [\"a\", \"b\"]\nshares = [1, 2.5]\n",
        "[window.\"main\".chart.\"a\"]\nsymbol = \"BTCUSDT\"\ntimeframe = \"15m\"\nlink = \"g1\"\n",
        "[window.\"\"]\n[window.\"main\".\"chart\".\"x\"]\n[window.\"main\".other.\"x\"]\n[window.\"main\".chart.\"\"]\n",
    );
    let read = ShareFile::parse("lay", layout).unwrap();
    assert_eq!(read.file.header.about.name.as_deref(), Some("Quoted"));
    assert_eq!(
        read.file.header.about.description.as_deref(),
        Some("Two panes")
    );
    assert_eq!(read.file.header.about.license.as_deref(), Some("MIT"));
    let ShareBody::Layout(l) = &read.file.body else {
        panic!("expected layout");
    };
    let win = &l.windows["main"];
    assert_eq!(win.direction, Some(LayoutDirection::TopToBottom));
    assert_eq!(win.order, vec!["a", "b"]);
    assert_eq!(win.shares, vec![1.0, 2.5]);
    assert_eq!(win.charts["a"].timeframe, "15m");
    assert_eq!(win.charts["a"].link.as_deref(), Some("g1"));
    assert_eq!(read.warnings.len(), 4);

    let setup_text = concat!(
        "about.kind = \"setup\"\ntheme = \"t.toml\"\nlayout = \"l.toml\"\ndefaults = \"d.toml\"\n",
        "overlays = [\"o.toml\"]\npresets = [\"p.toml\"]\nstudy-sets = [\"s.toml\"]\n",
    );
    let ShareBody::Setup(setup) = ShareFile::parse("st", setup_text).unwrap().file.body else {
        panic!("expected setup");
    };
    assert_eq!(setup.theme.as_deref(), Some("t.toml"));
    assert_eq!(setup.layout.as_deref(), Some("l.toml"));
    assert_eq!(setup.defaults.as_deref(), Some("d.toml"));
    assert_eq!(setup.overlays, vec!["o.toml"]);
    assert_eq!(setup.presets, vec!["p.toml"]);
    assert_eq!(setup.study_sets, vec!["s.toml"]);
}

#[test]
fn strips_local_fields_from_defaults_base_and_variants() {
    const FIELDS: [StaticField; 2] = [
        StaticField::text("text", "Text", "Alert").not_local(),
        StaticField::text("webhook", "Webhook", "").local(),
    ];
    const GROUPS: [StaticGroup; 1] = [StaticGroup::inputs("Alert", &FIELDS)];
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&GROUPS);
    let schema = SCHEMA.to_schema();
    let toml = concat!(
        "about.kind = \"defaults\"\n",
        "[settings.\"achart.alert\"]\ntext = \"hi\"\nwebhook = \"https://a\"\n",
        "[settings.\"achart.alert\".symbol.\"BTC\"]\nwebhook = \"https://b\"\n",
    );
    let mut file = ShareFile::parse("d", toml).unwrap().file;
    let removed = file.strip_local(|id| (id == "achart.alert").then_some(&schema));
    assert_eq!(removed.len(), 2);
    assert!(!file.to_toml().contains("webhook"));
}

#[test]
fn enforces_exact_size_warning_caps_duplicates_and_strict_headers() {
    let exact = "#".repeat(MAX_SHARE_BYTES);
    assert!(ShareFile::parse("exact", &exact).is_ok());

    let mut many = alloc::string::String::new();
    for i in 0..super::MAX_SHARE_WARNINGS {
        let _infallible = core::fmt::Write::write_fmt(&mut many, format_args!("unknown_{i} = 1\n"));
    }
    many.push_str("unknown_extra = 1\ncolor.surface = \"#112233\"\n");
    assert_eq!(
        ShareFile::parse("cap", &many).unwrap().warnings.len(),
        super::MAX_SHARE_WARNINGS
    );

    let read_qd = ShareFile::parse("qd", "[\"dark\"]\ncolor.up = \"#112233\"\n").unwrap();
    assert!(
        read_qd
            .warnings
            .iter()
            .any(|w| matches!(w, ShareWarning::UnknownSection { .. }))
    );

    let parsed_num = ShareFile::parse("tn", "knob.roundness = 1.25\n")
        .unwrap()
        .file;
    assert!(parsed_num.to_toml().contains("knob.roundness = 1.25\n"));

    for non_finite in ["knob.roundness = inf\n", "knob.roundness = nan\n"] {
        assert!(
            matches!(
                ShareFile::parse("bad", non_finite),
                Err(ShareError::InvalidField { .. })
            ),
            "non-finite theme value must fail as InvalidField: {non_finite}"
        );
    }
    for bad in [
        "base = \"light\"\nbase = \"dark\"\n",
        "[dark]\n[dark]\n",
        "about.kind = \"preset\"\n[\"settings\".\"achart.sma\"]\nperiod = 1\n",
        "about.kind = \"layout\"\n[window.\"w\"]\nshares = [0.0]\n",
        "about.kind = \"layout\"\n[window.\"w\"]\nshares = [-1.0]\n",
        "about.kind = \"layout\"\n[window.\"w\"]\nshares = [inf]\n",
        "about.kind = \"layout\"\n[window.\"w\"]\nshares = [0]\n",
        "about.kind = \"layout\"\n[window.\"w\"]\nshares = [-2]\n",
        "about.kind = \"defaults\"\n[settings.\"achart.sma\".\"timeframe\".\"1h\"]\np = 1\n",
        "about.kind = \"defaults\"\n[settings.\"achart.sma\".timeframe.\"\"]\np = 1\n",
        "about.kind = \"defaults\"\n[settings.\"achart.sma\".\"symbol\".\"B\".timeframe.\"1h\"]\np = 1\n",
        "about.kind = \"defaults\"\n[settings.\"achart.sma\".symbol.\"\".timeframe.\"1h\"]\np = 1\n",
        "about.kind = \"defaults\"\n[settings.\"achart.sma\".symbol.\"B\".\"timeframe\".\"1h\"]\np = 1\n",
        "about.kind = \"defaults\"\n[settings.\"achart.sma\".symbol.\"B\".timeframe.\"\"]\np = 1\n",
    ] {
        assert!(ShareFile::parse("bad", bad).is_err(), "expected err: {bad}");
    }
}

#[test]
fn theme_writer_quotes_out_of_range_integers_and_keeps_finite_numbers_bare() {
    let huge_int_theme = "knob.roundness = \"99999999999999999999\"\n";
    let huge_parsed = ShareFile::parse("huge-int", huge_int_theme).unwrap().file;
    let huge_toml = huge_parsed.to_toml();
    assert!(
        huge_toml.contains("knob.roundness = \"99999999999999999999\"\n"),
        "out-of-range integer stays quoted so it round-trips: {huge_toml}"
    );
    assert_eq!(
        ShareFile::parse("huge-int", &huge_toml).unwrap().file,
        huge_parsed
    );
    for (text, expected) in [
        ("2", true),
        ("1.25", true),
        ("1e3", true),
        ("1E3", true),
        ("99999999999999999999", false),
        ("1e500", false),
        ("inf", false),
        ("nan", false),
        ("{color.up}", false),
    ] {
        assert_eq!(
            super::write::is_plain_finite_number(text),
            expected,
            "is_plain_finite_number({text:?})"
        );
    }
}
