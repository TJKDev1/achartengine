use alloc::string::String;
use alloc::vec::Vec;

use super::css_font;

fn families(names: &[&str]) -> Vec<String> {
    names.iter().copied().map(String::from).collect()
}

#[test]
fn generic_families_become_css_ones_and_names_are_quoted() {
    let cases = [
        (
            families(&["Inter", "ui"]),
            "400 12px \"Inter\", system-ui, sans-serif",
            "ui",
        ),
        (
            families(&["mono"]),
            "400 12px ui-monospace, monospace",
            "mono",
        ),
        (
            families(&["Charter", "serif"]),
            "400 12px \"Charter\", serif",
            "serif",
        ),
        (
            families(&["Font Awesome 6", "ui"]),
            "400 12px \"Font Awesome 6\", system-ui, sans-serif",
            "a name with spaces is one family",
        ),
        (
            families(&[r#"A "B" \C"#, "ui"]),
            r#"400 12px "A \"B\" \\C", system-ui, sans-serif"#,
            "quotes and backslashes escaped",
        ),
        (
            families(&["A, B; 1px x", "ui"]),
            "400 12px \"A, B; 1px x\", system-ui, sans-serif",
            "commas and semicolons stay inside the string",
        ),
        (
            families(&["A\nB\u{7f}"]),
            "400 12px \"A\\a B\\7f \"",
            "control characters as hex escapes",
        ),
        (
            families(&["Ui", "MONO", " serif"]),
            "400 12px \"Ui\", \"MONO\", \" serif\"",
            "only the exact generic names are generic",
        ),
        (
            Vec::new(),
            "400 12px system-ui, sans-serif",
            "no families draws in ui",
        ),
    ];
    for (families, font, case) in cases {
        assert_eq!(css_font(400, 12.0, &families), font, "{case}");
    }
}

#[test]
fn the_weight_and_size_lead() {
    assert_eq!(
        css_font(600, 10.5, &families(&["ui"])),
        "600 10.5px system-ui, sans-serif",
        "weight, then size in pixels"
    );
    assert_eq!(
        css_font(400, 12.25, &families(&["ui"])),
        "400 12.25px system-ui, sans-serif",
        "two fractional digits"
    );
    assert_eq!(
        css_font(400, 12.0625, &families(&["ui"])),
        "400 12.0625px system-ui, sans-serif",
        "four fractional digits"
    );
    for (size, case) in [
        (-4.0, "negative size"),
        (f32::NAN, "nan size"),
        (f32::INFINITY, "infinite size"),
    ] {
        assert_eq!(
            css_font(400, size, &families(&["ui"])),
            "400 0px system-ui, sans-serif",
            "{case}"
        );
    }
}

#[test]
fn css_colours_pad_every_byte_but_font_escapes_do_not() {
    for byte in 0..=u8::MAX {
        let mut colour = String::new();
        super::push_hex(&mut colour, byte, true);
        assert_eq!(colour, alloc::format!("{byte:02x}"));
        let ch = char::from(byte);
        if ch.is_control() {
            let name = String::from(ch);
            assert_eq!(
                css_font(400, 12.0, &[name]),
                alloc::format!(r#"400 12px "\{byte:x} ""#)
            );
        }
    }
}
