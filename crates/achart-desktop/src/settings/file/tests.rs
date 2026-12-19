use achart_abi::{Setting, Settings};

use std::collections::BTreeMap;

use super::*;
use crate::settings::PluginSection;

fn chord(text: &str) -> achart_host::Chord {
    chord_from_text(text).unwrap()
}

/// The values `text` reads as, with no line damaged.
fn read(text: &str) -> Values {
    let parsed = parse(text.as_bytes()).unwrap();
    assert_eq!(parsed.damaged, [], "{text:?}");
    parsed.values
}

/// The lines of `text` that don't read.
fn damaged(text: &[u8]) -> Vec<usize> {
    let parsed = parse(text).unwrap();
    parsed.damaged.iter().map(|damage| damage.line).collect()
}

fn sample() -> Values {
    let mut keys = KeyOverrides::new();
    keys.set(
        chord("control+k"),
        Some(CommandRef {
            owner: Owner::Plugin("achart.marker".into()),
            command: "mark".into(),
        }),
    );
    keys.set(chord("j"), None);
    keys.set(
        chord("t"),
        Some(CommandRef {
            owner: Owner::App,
            command: "toggle-theme".into(),
        }),
    );
    keys.set(
        chord("primary+shift+z"),
        Some(CommandRef {
            owner: Owner::App,
            command: "redo".into(),
        }),
    );
    let variants = BTreeMap::from([
        (
            DefaultsVariant::Timeframe("1h".into()),
            Settings::new().with("period", 50_i64),
        ),
        (
            DefaultsVariant::Both {
                symbol: "BTC/USD".into(),
                timeframe: "1h".into(),
            },
            Settings::new().with("period", 9_i64),
        ),
    ]);
    let sma = PluginSection {
        version: Some(3),
        values: Settings::new()
            .with("period", 20_i64)
            .with("column", "close"),
        variants,
    };
    let plugins = BTreeMap::from([
        ("achart.sma".into(), sma),
        ("empty.plugin".into(), PluginSection::default()),
    ]);
    Values {
        app: Settings::new()
            .with("theme", "dark")
            .with("grid", true)
            .with("opacity", 0.5)
            .with("whole", 3.0)
            .with("big", 1e300)
            .with("low", f64::NEG_INFINITY)
            .with("note", "a \"quoted\" \\ line\nwith\ttabs and \u{1} and é")
            .with("dotted.name", -7_i64),
        plugins,
        keys,
    }
}

const SAMPLE: &str = r#"version = 2

[app]
big = 1e300
"dotted.name" = -7
grid = true
low = -inf
note = "a \"quoted\" \\ line\nwith\ttabs and \u0001 and é"
opacity = 0.5
theme = "dark"
whole = 3.0

[keys]
"control+k" = "plugin/achart.marker/mark"
j = ""
t = "app/toggle-theme"
"primary+shift+z" = "app/redo"

[settings-versions]
"achart.sma" = 3

[plugin."achart.sma"]
column = "close"
period = 20

[plugin."achart.sma".timeframe."1h"]
period = 50

[plugin."achart.sma".symbol."BTC/USD".timeframe."1h"]
period = 9

[plugin."empty.plugin"]
"#;

#[test]
fn values_write_as_the_documented_text() {
    assert_eq!(write(&sample()), SAMPLE);
}

#[test]
fn the_text_reads_back() {
    assert_eq!(read(SAMPLE), sample());
}

#[test]
fn nan_and_infinity_round_trip() {
    let values = Values {
        app: Settings::new()
            .with("nan", f64::NAN)
            .with("inf", f64::INFINITY),
        ..Values::default()
    };
    let text = write(&values);
    assert!(text.contains("inf = inf\nnan = nan\n"), "{text}");
    let parsed = read(&text);
    assert!(matches!(parsed.app.get("nan"), Some(Setting::F64(v)) if v.is_nan()));
    assert_eq!(parsed.app.get("inf"), Some(&Setting::F64(f64::INFINITY)));
}

#[test]
fn comments_blank_lines_and_spacing_are_allowed() {
    let text = "# preferences\n\n  version=1  # the layout\n[app]\n\tsize   =  +4 # px\nx = \"#\" # not a comment inside\ny=1.5e3\nz = \"\\U0001F600\"\n";
    let parsed = read(text);
    assert_eq!(parsed.app.get("size"), Some(&Setting::Int(4)));
    assert_eq!(parsed.app.get("x"), Some(&Setting::Str("#".into())));
    assert_eq!(parsed.app.get("y"), Some(&Setting::F64(1500.0)));
    assert_eq!(parsed.app.get("z"), Some(&Setting::Str("😀".into())));
}

#[test]
fn an_empty_file_has_no_preferences() {
    assert_eq!(read(""), Values::default());
}

#[test]
fn another_version_reads_nothing() {
    for (text, line) in [
        ("version = 3\n[app]\nx = 1\n", 1),
        ("\n# v\nversion = 0\n", 3),
    ] {
        assert_eq!(
            parse(text.as_bytes()).map(|parsed| parsed.values),
            Err(DamagedLine {
                line,
                expected: EXPECTED_VERSION
            }),
            "{text:?}"
        );
    }
}

#[test]
fn damaged_lines_are_listed_and_the_rest_is_read() {
    let text = "version = 1\n[app]\nx = 1\nx = 2\nbad\ny = 3\n[keys]\n\"control+K\" = \"\"\nk = \"app/z\"\n";
    let parsed = parse(text.as_bytes()).unwrap();
    let lines: Vec<_> = parsed.damaged.iter().map(|damage| damage.line).collect();
    assert_eq!(lines, [4, 5, 8]);
    assert_eq!(
        parsed.values.app,
        Settings::new().with("x", 1_i64).with("y", 3_i64)
    );
    assert_eq!(parsed.values.keys.iter().count(), 1);
}

#[test]
fn damaged_files_name_the_line() {
    let cases = [
        ("[app]\nversion = 1\n", vec![1]),
        ("[app]\nx = 1\n", vec![1]),
        ("version = \"1\"\n", vec![1]),
        // A first line that isn't the version, then isn't in a section either.
        ("x = 2\n[app]\ny = 1\n", vec![1, 1]),
        ("version = 1\nx = 1\n", vec![2]),
        ("version = 1\n[app]\n[app]\n", vec![3]),
        ("version = 1\n[other]\nx = 1\n", vec![2]),
        ("version = 1\n[plugin.\"Bad\"]\n", vec![2]),
        ("version = 1\n[plugin.\"a\"] x\n", vec![2]),
        ("version = 1\n[plugin.a]\n", vec![2]),
        ("version = 1\n[apps]\n", vec![2]),
        ("version = 1\n[app\n", vec![2]),
        ("version = 1\n[app]\nx = 1\nx = 2\n", vec![4]),
        ("version = 1\n[plugin.\"a\"]\nx = 1\nx = 2\n", vec![4]),
        ("version = 1\n[app]\nx = yes\n", vec![3]),
        ("version = 1\n[app]\nx = \"open\n", vec![3]),
        ("version = 1\n[app]\nx = \"bad \\q escape\"\n", vec![3]),
        ("version = 1\n[app]\nx = \"\\u00zz\"\n", vec![3]),
        ("version = 1\n[app]\nx = \"\\ud800\"\n", vec![3]),
        ("version = 1\n[app]\nx = \"\\U00110000\"\n", vec![3]),
        ("version = 1\n[app]\nx = 1 2\n", vec![3]),
        ("version = 1\n[app]\nx 1\n", vec![3]),
        ("version = 1\n[app]\n= 1\n", vec![3]),
        ("version = 1\n[app]\nx = 1.2.3\n", vec![3]),
        ("version = 1\n[app]\nx = infinity\n", vec![3]),
        ("version = 1\n[keys]\n\"control+K\" = \"\"\n", vec![3]),
        ("version = 1\n[keys]\nk = 1\n", vec![3]),
        (
            "version = 1\n[keys]\n\"primary+control+k\" = \"\"\n",
            vec![3],
        ),
        ("version = 1\n[keys]\nk = \"elsewhere/x\"\n", vec![3]),
        ("version = 1\n[keys]\nk = \"app/Bad\"\n", vec![3]),
        ("version = 1\n[keys]\nk = \"plugin/Bad/x\"\n", vec![3]),
        ("version = 1\n[keys]\nk = \"plugin/a\"\n", vec![3]),
        ("version = 1\n[keys]\nk = \"\"\nk = \"\"\n", vec![4]),
        (
            "version = 1\n[keys]\n\"shift+control+k\" = \"\"\n\"control+shift+k\" = \"\"\n",
            vec![4],
        ),
        (
            "version = 1\n[keys]\n\"primary+k\" = \"\"\n\"control+k\" = \"\"\n\"meta+k\" = \"\"\n\"k+primary\" = \"\"\n",
            vec![6],
        ),
    ];
    for (text, lines) in cases {
        assert_eq!(damaged(text.as_bytes()), lines, "{text:?}");
    }
}

#[test]
fn a_header_that_doesnt_read_costs_its_section() {
    let text = "version = 1\n[ap]\nx = 1\n[app]\ny = 2\n";
    let parsed = parse(text.as_bytes()).unwrap();
    assert_eq!(parsed.values.app, Settings::new().with("y", 2_i64));
    assert_eq!(damaged(text.as_bytes()), [2]);
}

#[test]
fn a_section_that_comes_again_goes_on() {
    let text = "version = 1\n[app]\nx = 1\n[keys]\n[app]\ny = 2\n";
    let parsed = parse(text.as_bytes()).unwrap();
    assert_eq!(
        parsed.values.app,
        Settings::new().with("x", 1_i64).with("y", 2_i64)
    );
    assert_eq!(damaged(text.as_bytes()), [5]);
}

#[test]
fn headers_take_spaces_and_comments() {
    let text = "version = 1\n[ app ] # mine\nx = 1\n[ plugin . \"a.b\" ]\ny = 2\n[keys]#k\n";
    let values = read(text);
    assert_eq!(values.app, Settings::new().with("x", 1_i64));
    assert_eq!(
        values.plugins.get("a.b").map(|section| &section.values),
        Some(&Settings::new().with("y", 2_i64))
    );
}

#[test]
fn a_byte_order_mark_and_crlf_line_ends_read() {
    let values = read("\u{feff}version = 1\r\n[app]\r\nx = \"a\"\r\n");
    assert_eq!(values.app, Settings::new().with("x", "a"));
}

#[test]
fn a_line_that_isnt_utf8_is_damaged_alone() {
    let text = b"version = 1\n[app]\nx = \"\xff\"\ny = 2\n";
    let parsed = parse(text).unwrap();
    assert_eq!(parsed.values.app, Settings::new().with("y", 2_i64));
    assert_eq!(
        parsed.damaged,
        [DamagedLine {
            line: 3,
            expected: "UTF-8 text"
        }]
    );
}

#[test]
fn many_lines_read_in_linear_time() {
    // 40,000 settings and 20,000 keys. When each line copied the settings before it or
    // searched the keys before it, the time grew with the square of the lines.
    let mut text = String::from("version = 1\n[app]\n");
    for i in 0..40_000 {
        let _infallible = writeln!(text, "s{i} = {i}");
    }
    text.push_str("[keys]\n");
    // CJK ideographs, each a character a chord may hold.
    for ideograph in ('\u{4e00}'..).take(20_000) {
        let _infallible = writeln!(text, "\"control+{ideograph}\" = \"\"");
    }
    let values = read(&text);
    assert_eq!(values.app.iter().count(), 40_000);
    assert_eq!(values.keys.iter().count(), 20_000);
}

#[test]
fn overrides_keep_their_order_through_the_file() {
    let mut keys = KeyOverrides::new();
    keys.set(chord("x"), None);
    keys.set(chord("a"), None);
    let values = Values {
        keys,
        ..Values::default()
    };
    assert_eq!(read(&write(&values)), values);
}

#[test]
fn keys_name_app_and_plugin_commands() {
    let text = "version = 1\n[keys]\na = \"app/x\"\nb = \"plugin/p.q/y\"\nc = \"\"\n";
    let keys = read(text).keys;
    let command = |text: &str| keys.get(&chord(text)).map(|change| change.command.clone());
    assert_eq!(
        command("a"),
        Some(Some(CommandRef {
            owner: Owner::App,
            command: "x".into()
        }))
    );
    assert_eq!(
        command("b"),
        Some(Some(CommandRef {
            owner: Owner::Plugin("p.q".into()),
            command: "y".into()
        }))
    );
    assert_eq!(command("c"), Some(None));
}

#[test]
fn every_escape_reads() {
    let text = "version = 1\n[app]\nx = \"\\\"\\\\\\n\\t\\r\\b\\f\\u00e9\\U0001F600\"\n";
    let parsed = read(text);
    let expected = "\"\\\n\t\r\u{8}\u{c}é😀";
    assert_eq!(parsed.app.get("x"), Some(&Setting::Str(expected.into())));
}

#[test]
fn names_of_letters_digits_dashes_and_underscores_are_bare() {
    let values = Values {
        app: Settings::new()
            .with("snake_case", 1_i64)
            .with("kebab-case", 2_i64)
            .with("Digits9", 3_i64)
            .with("_", 4_i64)
            .with("-", 5_i64)
            .with("a b", 6_i64)
            .with("", 7_i64),
        ..Values::default()
    };
    let text = write(&values);
    for line in [
        "snake_case = 1\n",
        "kebab-case = 2\n",
        "Digits9 = 3\n",
        "_ = 4\n",
        "- = 5\n",
        "\"a b\" = 6\n",
        "\"\" = 7\n",
    ] {
        assert!(text.contains(line), "{line:?} in {text}");
    }
    assert_eq!(read(&text).app, values.app);
}

#[test]
fn a_version_1_file_reads_with_no_settings_versions_or_variants() {
    let text = "version = 1\n[plugin.\"achart.sma\"]\nperiod = 20\n";
    let values = read(text);
    assert_eq!(
        values.plugins.get("achart.sma"),
        Some(&PluginSection {
            version: None,
            values: Settings::new().with("period", 20_i64),
            variants: BTreeMap::new(),
        })
    );
    assert!(is_version_1(format!("# old\n\n{text}").as_bytes()));
    assert!(!is_version_1(SAMPLE.as_bytes()));
    assert!(!is_version_1(b"[app]\nversion = 1\n"));
}

#[test]
fn version_1_has_no_variants_or_settings_versions() {
    let text = "version = 1\n[settings-versions]\n\"a\" = 2\n[plugin.\"a\".symbol.\"BTC\"]\nx = 1\n[plugin.\"a\"]\ny = 2\n";
    let parsed = parse(text.as_bytes()).unwrap();
    let lines: Vec<_> = parsed.damaged.iter().map(|damage| damage.line).collect();
    assert_eq!(lines, [2, 4]);
    assert_eq!(
        parsed.values.plugins.get("a"),
        Some(&PluginSection {
            version: None,
            values: Settings::new().with("y", 2_i64),
            variants: BTreeMap::new(),
        })
    );
}

#[test]
fn a_plugin_without_a_settings_version_reads_as_version_1s() {
    let text = "version = 2\n[settings-versions]\n\"b\" = 4\n\"gone\" = 2\n[plugin.\"a\"]\nx = 1\n[plugin.\"b\"]\nx = 1\n";
    let values = read(text);
    let versions: Vec<_> = values
        .plugins
        .iter()
        .map(|(plugin, section)| (plugin.as_str(), section.version))
        .collect();
    assert_eq!(versions, [("a", None), ("b", Some(4))]);
}

#[test]
fn settings_versions_that_dont_read_are_damaged() {
    for (text, lines) in [
        ("version = 2\n[settings-versions]\n\"a\" = 0\n", vec![3]),
        ("version = 2\n[settings-versions]\n\"a\" = -1\n", vec![3]),
        (
            "version = 2\n[settings-versions]\n\"a\" = 4294967296\n",
            vec![3],
        ),
        ("version = 2\n[settings-versions]\n\"a\" = \"2\"\n", vec![3]),
        ("version = 2\n[settings-versions]\n\"Bad\" = 2\n", vec![3]),
        (
            "version = 2\n[settings-versions]\n\"a\" = 2\n\"a\" = 3\n",
            vec![4],
        ),
        (
            "version = 2\n[settings-versions]\n[settings-versions]\n",
            vec![3],
        ),
        ("version = 2\n[\"settings-versions\"]\n", vec![2]),
        ("version = 2\n[settings-versions.a]\n", vec![2]),
    ] {
        assert_eq!(damaged(text.as_bytes()), lines, "{text:?}");
    }
}

#[test]
fn variant_headers_follow_the_share_files() {
    for text in [
        "version = 2\n[plugin.\"a\".symbol]\n",
        "version = 2\n[plugin.\"a\".symbol.\"\"]\n",
        "version = 2\n[plugin.\"a\".timeframe.\"\"]\n",
        "version = 2\n[plugin.\"a\".\"symbol\".\"BTC\"]\n",
        "version = 2\n[plugin.\"a\".timeframe.\"1h\".symbol.\"BTC\"]\n",
        "version = 2\n[plugin.\"a\".symbol.\"BTC\".timeframe]\n",
        "version = 2\n[plugin.\"a\".symbol.\"BTC\".\"timeframe\".\"1h\"]\n",
        "version = 2\n[plugin.\"a\".symbol.\"BTC\".timeframe.\"\"]\n",
        "version = 2\n[plugin.\"a\".range.\"BTC\"]\n",
        "version = 2\n[\"plugin\".\"a\"]\n",
    ] {
        assert_eq!(damaged(text.as_bytes()), [2], "{text:?}");
    }
    let values = read(
        "version = 2\n[plugin.\"a\".symbol.BTC]\nx = 1\n[plugin.\"a\".timeframe.\"1h\"]\nx = 2\n",
    );
    let section = values.plugins.get("a").unwrap();
    assert_eq!(section.values, Settings::new());
    let variants: Vec<_> = section.variants.iter().collect();
    assert_eq!(
        variants,
        [
            (
                &DefaultsVariant::Timeframe("1h".into()),
                &Settings::new().with("x", 2_i64)
            ),
            (
                &DefaultsVariant::Symbol("BTC".into()),
                &Settings::new().with("x", 1_i64)
            ),
        ]
    );
}

#[test]
fn a_variant_comes_again_and_holds_each_setting_once() {
    let text = "version = 2\n[plugin.\"a\".symbol.\"S\"]\nx = 1\n[app]\n[plugin.\"a\".symbol.\"S\"]\nx = 2\ny = 3\n";
    let parsed = parse(text.as_bytes()).unwrap();
    let lines: Vec<_> = parsed.damaged.iter().map(|damage| damage.line).collect();
    assert_eq!(lines, [5, 6]);
    let section = parsed.values.plugins.get("a").unwrap();
    assert_eq!(
        section.variants.get(&DefaultsVariant::Symbol("S".into())),
        Some(&Settings::new().with("x", 1_i64).with("y", 3_i64))
    );
}
