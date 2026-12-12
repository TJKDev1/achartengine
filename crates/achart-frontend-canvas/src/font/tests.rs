use super::css_font;

#[test]
fn generic_families_become_css_ones_and_names_are_quoted() {
    let cases = [
        (
            "Inter, ui",
            "400 12px \"Inter\", system-ui, sans-serif",
            "the default",
        ),
        ("mono", "400 12px ui-monospace, monospace", "mono"),
        ("Charter, serif", "400 12px \"Charter\", serif", "serif"),
        (
            " Font Awesome 6 ,, ui ",
            "400 12px \"Font Awesome 6\", system-ui, sans-serif",
            "spaces trimmed, empty names dropped",
        ),
        (
            r#"A "B" \C"#,
            r#"400 12px "A \"B\" \\C""#,
            "quotes and backslashes escaped",
        ),
    ];
    for (families, font, case) in cases {
        assert_eq!(css_font(400, 12.0, families), font, "{case}");
    }
}

#[test]
fn the_weight_and_size_lead() {
    assert_eq!(
        css_font(600, 10.5, "ui"),
        "600 10.5px system-ui, sans-serif",
        "weight, then size in pixels"
    );
}
