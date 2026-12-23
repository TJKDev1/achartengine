use super::*;

const YELLOW: Color = Color::rgb(0xff, 0xd0, 0x00);
const NAVY: Color = Color::rgb(0x14, 0x24, 0x5c);

fn ink(theme: &Theme, fill: impl Into<Paint>) -> Paint {
    theme.ink_on(fill.into(), Theme::BACKGROUND_STEP)
}

#[test]
fn ink_reads_on_every_token_of_every_built_in_theme() {
    for (name, theme) in every_built_in() {
        for token in ColorToken::ALL {
            for step in 0..=Theme::TOP_STEP {
                let fill = theme.paint(token.into(), step);
                if fill.a != u8::MAX {
                    continue;
                }
                let ink = theme.paint(theme.ink_on(token.into(), step), step);
                let ratio = ink.contrast(fill);
                assert!(
                    ink.a == u8::MAX && ratio >= 4.5,
                    "{name} in {}: {ratio:.2} on {token:?} on step {step}",
                    theme.mode()
                );
            }
        }
    }
}

#[test]
fn ink_is_a_theme_colour_or_else_black_or_white() {
    let (light, dark) = (Theme::new(Mode::Light), Theme::new(Mode::Dark));
    let text = Paint::Token(ColorToken::Text);
    let background = Paint::Token(ColorToken::Background);
    let (black, white) = (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255));
    let grey = |byte| Color::rgb(byte, byte, byte);
    for (theme, fill, expected, case) in [
        (&light, YELLOW, text, "a bright fill in light mode"),
        (&dark, YELLOW, background, "a bright fill in dark mode"),
        (&light, NAVY, background, "a dark fill in light mode"),
        (&dark, NAVY, text, "a dark fill in dark mode"),
        // The base's dark text and background both fall short of 4.5 on these two greys.
        (&dark, grey(0x76), black.into(), "a grey nearer white"),
        (&dark, grey(0x5e), white.into(), "a grey nearer black"),
    ] {
        assert_eq!(ink(theme, fill), expected, "{case}");
    }
}

#[test]
fn ink_is_the_background_when_the_text_reads_as_well() {
    let mut layer = Layer::new("one colour");
    layer.set(ColorToken::Text, Color::rgb(255, 255, 255));
    layer.set(ColorToken::Background, Color::rgb(255, 255, 255));
    let theme = Theme::new(Mode::Light).with(layer);
    assert_eq!(ink(&theme, NAVY), ColorToken::Background.into());
}

#[test]
fn ink_skips_see_through_theme_colours() {
    let glass = |r, g, b| Color { r, g, b, a: 128 };
    let mut layer = Layer::new("see-through");
    layer.set(ColorToken::Text, glass(0, 0, 0));
    layer.set(ColorToken::Background, glass(255, 255, 255));
    let theme = Theme::new(Mode::Light).with(layer);
    assert_eq!(ink(&theme, YELLOW), Color::rgb(0, 0, 0).into());
}

#[test]
fn a_see_through_fill_counts_as_over_the_background() {
    let faint = Color { a: 16, ..NAVY };
    let light = Theme::new(Mode::Light);
    assert_eq!(ink(&light, NAVY), ColorToken::Background.into(), "opaque");
    assert_eq!(ink(&light, faint), ColorToken::Text.into(), "nearly white");
}

#[test]
fn ink_is_picked_for_the_step_it_is_drawn_on() {
    // Text that turns from black to white as the surface under it turns from white to black.
    let mut steps = Layer::new("steps");
    let (black, white) = (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255));
    steps.set(ColorToken::Background, white);
    steps.set(ColorToken::Surface1, black);
    steps.set(ColorToken::Text, Value::parse("{surface}").unwrap());
    let theme = Theme::new(Mode::Light).with(steps);
    let see_through = Paint::Color(Color { a: 0, ..black });
    assert_eq!(theme.ink_on(see_through, 0), black.into(), "on white");
    assert_eq!(
        theme.ink_on(see_through, 1),
        ColorToken::Background.into(),
        "on black"
    );
    let text = |step| theme.paint(theme.ink_on(black.into(), step), step);
    assert_eq!(text(0), white, "the text token on step 0");
    assert_eq!(text(1), white, "and not the black it is on step 1");
}
