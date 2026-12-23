#![expect(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    reason = "a run that can't be measured has an advance of exactly 0, and glyph pen positions \
              are whole pixels"
)]

use achart_draw::text::{Measure, Run};
use achart_draw::theme::{ColorToken, DashToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Color, Command, Dash, DashPattern, Length, Paint, Point, Rect, Stroke};
use achart_text::{FontRegistry, GlyphMask, Inter, PlacedGlyph};
use std::sync::Arc;
use tiny_skia::Pixmap;

use super::{CpuMeasure, Image, MAX_PIXELS, RenderError, Size, image_size, render};

const RED: Color = Color::rgb(220, 30, 30);
const BLUE: Color = Color::rgb(30, 60, 220);
const WHITE: Color = Color::rgb(255, 255, 255);
const BLACK: Color = Color::rgb(0, 0, 0);

/// The golden image of [`scene`], at 2x.
const GOLDEN: &[u8] = include_bytes!("tests/scene.png");

/// Draws `commands` on a white surface `width` by `height`.
fn draw(commands: &[Command], width: u32, height: u32) -> Image {
    let commands: Vec<Command> = [background(width, height)]
        .into_iter()
        .chain(commands.iter().cloned())
        .collect();
    render(&commands, &Theme::default(), Size::new(width, height)).unwrap()
}

fn background(width: u32, height: u32) -> Command {
    let width = f32::from(u16::try_from(width).unwrap());
    let height = f32::from(u16::try_from(height).unwrap());
    fill(WHITE, rect(0.0, 0.0, width, height))
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn fill(color: Color, rect: Rect) -> Command {
    Command::FillRects {
        color: color.into(),
        rects: vec![rect],
    }
}

fn stroke(color: Color, width: f32, dash: Dash) -> Stroke {
    Stroke {
        color: color.into(),
        width: Length::Pixels(width),
        dash,
    }
}

fn pixel(image: &Image, x: u32, y: u32) -> Color {
    image.pixel(x, y).unwrap()
}

/// Whether the pixel at `(x, y)` is exactly `color`, which antialiasing leaves inside a shape.
fn is(image: &Image, (x, y): (u32, u32), color: Color) -> bool {
    pixel(image, x, y) == color
}

/// Checks that each pixel is exactly its colour, naming the case that isn't.
fn assert_pixels(image: &Image, cases: &[((u32, u32), Color, &str)]) {
    for &(at, color, case) in cases {
        let found = pixel(image, at.0, at.1);
        assert_eq!(found, color, "{case} at {at:?}");
    }
}

/// Each pixel `mask` covers when drawn for `glyph`, with its coverage.
pub(crate) fn mask_pixels(glyph: PlacedGlyph, mask: &GlyphMask) -> Vec<((u32, u32), u8)> {
    let left = u32::try_from(glyph.x as i32 + mask.left).unwrap();
    let top = u32::try_from(glyph.y as i32 + mask.top).unwrap();
    let width = usize::try_from(mask.width).unwrap();
    mask.coverage
        .iter()
        .enumerate()
        .map(|(index, &coverage)| {
            let column = u32::try_from(index % width).unwrap();
            let row = u32::try_from(index / width).unwrap();
            ((left + column, top + row), coverage)
        })
        .collect()
}

fn scene_size() -> Size {
    Size {
        scale: 2.0,
        ..Size::new(120, 80)
    }
}

/// A list with a command of every kind, in tokens and values, dashed and solid.
fn scene() -> Vec<Command> {
    let dashed = Stroke {
        color: Paint::Token(ColorToken::Series2),
        width: Length::Pixels(1.5),
        dash: Dash::Pattern(DashPattern::new(&[3.0, 1.0, 0.0, 1.0]).unwrap()),
    };
    vec![
        Command::FillRects {
            color: Paint::Token(ColorToken::CandleUpBody),
            rects: vec![rect(10.0, 20.0, 8.0, 30.0), rect(22.0, 30.0, 8.0, 15.0)],
        },
        Command::StrokeRects {
            stroke: stroke(BLACK, 1.0, Dash::DOTTED),
            rects: vec![rect(34.0, 15.0, 12.0, 40.0)],
        },
        Command::FillTriangles {
            color: Paint::Color(Color { a: 128, ..BLUE }),
            triangles: vec![[
                Point::new(50.0, 60.0),
                Point::new(70.0, 20.0),
                Point::new(90.0, 60.0),
            ]],
        },
        Command::Polyline {
            stroke: dashed,
            points: vec![
                Point::new(5.0, 70.0),
                Point::new(40.0, 62.5),
                Point::new(75.0, 75.0),
                Point::new(115.0, 5.0),
            ],
        },
        Command::Clip {
            offset: Point::new(60.0, 0.0),
            rect: rect(0.0, 0.0, 60.0, 18.0),
            commands: vec![
                Command::Segments {
                    stroke: stroke(RED, 2.0, Dash::SOLID),
                    segments: vec![[Point::new(-20.0, 9.0), Point::new(80.0, 9.0)]],
                },
                Command::Text {
                    origin: Point::new(4.0, 14.0),
                    content: "AVa 12.5%".into(),
                    size: Length::Token(LengthToken::TextXs),
                    color: Paint::Token(ColorToken::AxisText),
                    font: FontToken::Ui.into(),
                    weight: WeightToken::Text.into(),
                },
            ],
        },
    ]
}

#[test]
fn an_empty_list_draws_the_themes_background() {
    let theme = Theme::default();
    let image = render(&[], &theme, Size::new(6, 4)).unwrap();
    assert_eq!(
        (image.width(), image.height()),
        (6, 4),
        "the surface's size"
    );
    let background = theme.color(ColorToken::Background);
    for (x, y) in [(0, 0), (5, 0), (0, 3), (5, 3)] {
        assert_eq!(pixel(&image, x, y), background, "({x}, {y})");
    }
    assert_eq!(image.pixel(6, 0), None, "right of the image");
    assert_eq!(image.pixel(0, 4), None, "below the image");
}

#[test]
fn rectangles_fill_whole_pixels() {
    let image = draw(&[fill(RED, rect(10.0, 10.0, 20.0, 5.0))], 40, 20);
    let cases = [
        ((10, 10), RED, "top-left corner"),
        ((29, 14), RED, "bottom-right corner"),
        ((9, 10), WHITE, "left of it"),
        ((30, 10), WHITE, "right of it"),
        ((10, 9), WHITE, "above it"),
        ((10, 15), WHITE, "below it"),
    ];
    assert_pixels(&image, &cases);
}

#[test]
fn triangles_fill_their_insides() {
    let triangle = [
        Point::new(0.0, 0.0),
        Point::new(40.0, 0.0),
        Point::new(0.0, 40.0),
    ];
    let commands = [Command::FillTriangles {
        color: BLUE.into(),
        triangles: vec![triangle],
    }];
    let image = draw(&commands, 40, 40);
    assert!(is(&image, (5, 5), BLUE), "inside");
    assert!(is(&image, (30, 30), WHITE), "past the long side");
}

#[test]
fn segments_and_polylines_stroke_their_width() {
    let commands = [
        Command::Segments {
            stroke: stroke(RED, 2.0, Dash::SOLID),
            segments: vec![[Point::new(5.0, 10.0), Point::new(45.0, 10.0)]],
        },
        Command::Polyline {
            stroke: stroke(BLUE, 1.0, Dash::SOLID),
            points: vec![
                Point::new(5.0, 30.0),
                Point::new(25.0, 30.0),
                Point::new(25.0, 45.0),
            ],
        },
    ];
    let image = draw(&commands, 50, 50);
    let cases = [
        ((25, 9), RED, "a 2-pixel line covers the pixel above y = 10"),
        ((25, 10), RED, "and the one below"),
        ((25, 8), WHITE, "no further up"),
        ((25, 11), WHITE, "or down"),
        (
            (15, 30),
            BLUE,
            "the polyline's first leg, snapped onto row 30",
        ),
        ((25, 40), BLUE, "its second leg, snapped onto column 25"),
        ((15, 40), WHITE, "the corner isn't filled in"),
    ];
    assert_pixels(&image, &cases);
}

#[test]
fn rectangle_outlines_stay_inside_the_rectangle() {
    let commands = [Command::StrokeRects {
        stroke: stroke(RED, 2.0, Dash::SOLID),
        rects: vec![rect(10.0, 10.0, 20.0, 20.0)],
    }];
    let image = draw(&commands, 40, 40);
    let cases = [
        ((10, 20), RED, "the left edge"),
        ((11, 20), RED, "two pixels wide"),
        ((12, 20), WHITE, "and no wider"),
        ((9, 20), WHITE, "nothing outside"),
        ((29, 29), RED, "the bottom-right corner"),
        ((20, 20), WHITE, "the middle"),
    ];
    assert_pixels(&image, &cases);
}

#[test]
fn dashes_follow_the_pattern_in_line_widths() {
    // Two pixels wide, so the pattern draws 8 pixels and skips 4.
    let commands = [Command::Segments {
        stroke: stroke(RED, 2.0, Dash::DASHED),
        segments: vec![[Point::new(0.0, 10.0), Point::new(40.0, 10.0)]],
    }];
    let image = draw(&commands, 40, 20);
    let drawn: Vec<bool> = (0..24).map(|x| is(&image, (x, 10), RED)).collect();
    let expected: Vec<bool> = (0..24).map(|x| x % 12 < 8).collect();
    assert_eq!(drawn, expected, "8 on, 4 off");
}

#[test]
fn dots_are_round() {
    // Dots 4 pixels wide, 8 apart.
    let commands = [Command::Segments {
        stroke: stroke(BLUE, 4.0, Dash::DOTTED),
        segments: vec![[Point::new(10.0, 10.0), Point::new(40.0, 10.0)]],
    }];
    let image = draw(&commands, 50, 20);
    assert!(is(&image, (10, 10), BLUE), "the first dot's middle");
    assert!(is(&image, (18, 10), BLUE), "the next, a pattern later");
    assert!(is(&image, (14, 10), WHITE), "the gap between them");
    // A square dot would cover its corner pixel; a disc covers about a fifth of it.
    assert!(
        pixel(&image, 8, 8).r > 150,
        "a dot's corner is mostly white"
    );
}

#[test]
fn text_lands_where_achart_text_places_it() {
    let origin = Point::new(4.25, 20.0);
    let commands = [Command::Text {
        origin,
        content: "H".into(),
        size: Length::Pixels(20.0),
        color: BLACK.into(),
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    }];
    let image = draw(&commands, 30, 30);
    let font = Inter::new().unwrap();
    let [glyph] = font.place(origin, "H", 20.0)[..] else {
        panic!("one glyph")
    };
    let mask = font.draw(glyph.key).unwrap();
    for ((x, y), coverage) in mask_pixels(glyph, &mask) {
        let ink = 255 - pixel(&image, x, y).r;
        assert!(
            ink.abs_diff(coverage) <= 1,
            "({x}, {y}): ink {ink}, coverage {coverage}"
        );
    }
    assert!(mask.coverage.contains(&255), "the H's stems are solid");
}

#[test]
fn clips_move_and_limit_what_they_hold() {
    let commands = [Command::Clip {
        offset: Point::new(10.0, 10.0),
        rect: rect(0.0, 0.0, 10.0, 10.0),
        commands: vec![fill(RED, rect(-5.0, -5.0, 30.0, 30.0))],
    }];
    let image = draw(&commands, 40, 40);
    let cases = [
        ((10, 10), RED, "the clip's top-left corner"),
        ((19, 19), RED, "its bottom-right corner"),
        ((9, 15), WHITE, "left of the clip"),
        ((20, 15), WHITE, "right of it"),
        ((15, 20), WHITE, "below it"),
    ];
    assert_pixels(&image, &cases);
}

#[test]
fn nested_clips_show_what_lies_in_both() {
    let inner = Command::Clip {
        offset: Point::new(5.0, 0.0),
        rect: rect(0.0, 0.0, 20.0, 20.0),
        commands: vec![fill(BLUE, rect(0.0, 0.0, 40.0, 40.0))],
    };
    let commands = [
        Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: rect(0.0, 0.0, 15.0, 15.0),
            commands: vec![inner],
        },
        fill(RED, rect(30.0, 30.0, 5.0, 5.0)),
    ];
    let image = draw(&commands, 40, 40);
    assert!(is(&image, (10, 10), BLUE), "inside both");
    assert!(is(&image, (3, 10), WHITE), "left of the inner clip");
    assert!(is(&image, (16, 10), WHITE), "right of the outer clip");
    assert!(
        is(&image, (31, 31), RED),
        "after the clips, drawing isn't limited"
    );
}

#[test]
fn a_scale_draws_each_pixel_larger() {
    let commands = [background(20, 10), fill(RED, rect(5.0, 5.0, 5.0, 5.0))];
    let size = Size {
        scale: 2.0,
        ..Size::new(20, 10)
    };
    let image = render(&commands, &Theme::default(), size).unwrap();
    assert_eq!((image.width(), image.height()), (40, 20), "twice the size");
    assert!(is(&image, (10, 10), RED), "the rectangle's corner");
    assert!(is(&image, (19, 19), RED), "its far corner");
    assert!(is(&image, (9, 10), WHITE), "left of it");
    let odd = Size {
        scale: 1.5,
        ..Size::new(3, 3)
    };
    let theme = Theme::default();
    let image = render(&[], &theme, odd).unwrap();
    assert_eq!(image.width(), 5, "4.5 pixels round up");
    let background = theme.color(ColorToken::Background);
    assert_eq!(
        pixel(&image, 4, 4),
        background,
        "the last pixel is filled too"
    );
    // Below 1, the surface has more of its own pixels than the image, and still covers it.
    let half = Size {
        scale: 0.5,
        ..Size::new(10, 10)
    };
    let image = render(&[], &theme, half).unwrap();
    assert_eq!((image.width(), image.height()), (5, 5), "half the size");
    assert_eq!(pixel(&image, 4, 4), background, "filled to the far corner");
}

#[test]
fn tokens_take_the_themes_values() {
    let theme = Theme::default();
    let commands = [
        Command::FillRects {
            color: Paint::Token(ColorToken::Line),
            rects: vec![rect(0.0, 0.0, 10.0, 10.0)],
        },
        Command::Segments {
            stroke: Stroke {
                color: Paint::Token(ColorToken::Grid),
                width: Length::Token(LengthToken::LineWidth),
                dash: Dash::Token(DashToken::Grid),
            },
            segments: vec![[Point::new(0.0, 15.0), Point::new(10.0, 15.0)]],
        },
    ];
    let image = render(&commands, &theme, Size::new(10, 20)).unwrap();
    assert_eq!(pixel(&image, 5, 5), theme.color(ColorToken::Line), "a fill");
    assert_eq!(
        pixel(&image, 0, 15),
        theme.color(ColorToken::Grid),
        "a line"
    );
}

#[test]
fn the_same_list_gives_the_same_png() {
    let first = render(&scene(), &Theme::default(), scene_size()).unwrap();
    let again = render(&scene(), &Theme::default(), scene_size()).unwrap();
    assert_eq!(first, again, "the same pixels");
    let png = first.to_png().unwrap();
    assert_eq!(png, again.to_png().unwrap(), "the same bytes");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG file");
    let decoded = Pixmap::decode_png(&png).unwrap();
    assert_eq!(decoded, first.pixmap, "it reads back as it was drawn");
}

/// Compares [`scene`] with its golden image, allowing each channel to differ by 2, since the
/// rasterizer's SIMD may round an edge differently on another processor. A broken command
/// changes whole shapes, far more than that.
///
/// To update the image after a deliberate change, run the ignored `write_golden_image`.
#[test]
fn the_scene_matches_its_golden_image() {
    let image = render(&scene(), &Theme::default(), scene_size()).unwrap();
    let golden = Pixmap::decode_png(GOLDEN).unwrap();
    assert_eq!(
        (image.width(), image.height()),
        (golden.width(), golden.height())
    );
    let differing = image
        .pixmap
        .pixels()
        .iter()
        .zip(golden.pixels())
        .filter(|(drawn, expected)| {
            let channels = |pixel: &tiny_skia::PremultipliedColorU8| {
                [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
            };
            channels(drawn)
                .into_iter()
                .zip(channels(expected))
                .any(|(a, b)| a.abs_diff(b) > 2)
        })
        .count();
    assert_eq!(differing, 0, "pixels that differ from tests/scene.png");
}

#[test]
#[ignore = "writes the golden image; run it after a deliberate change to the drawing"]
fn write_golden_image() {
    let image = render(&scene(), &Theme::default(), scene_size()).unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/scene.png");
    std::fs::write(path, image.to_png().unwrap()).unwrap();
}

#[test]
fn bad_sizes_and_scales_are_refused() {
    let theme = Theme::default();
    let scaled = |scale| Size {
        scale,
        ..Size::new(10, 10)
    };
    for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            render(&[], &theme, scaled(scale)),
            Err(RenderError::Scale),
            "{scale}"
        );
    }
    let cases = [
        Size::new(0, 10),
        Size::new(10, 0),
        Size::new(10_000, 10_000),
        Size::new(u32::MAX, u32::MAX),
        Size {
            scale: 1e10,
            ..Size::new(u32::MAX, 1)
        },
    ];
    for size in cases {
        let refused = RenderError::Size {
            width: size.width,
            height: size.height,
        };
        assert_eq!(render(&[], &theme, size), Err(refused), "{size:?}");
    }
}

#[test]
fn images_stop_at_the_most_pixels() {
    let at = |width, height, scale| {
        image_size(Size {
            scale,
            ..Size::new(width, height)
        })
    };
    assert_eq!(at(8192, 8192, 1.0), Some((8192, 8192)), "the most");
    assert_eq!(at(8193, 8192, 1.0), None, "one column more");
    assert_eq!(at(4096, 4096, 2.0), Some((8192, 8192)), "the most, scaled");
    assert_eq!(at(1, 1 << 26, 1.0), Some((1, 1 << 26)), "one tall column");
    assert_eq!(u64::from(8192_u32 * 8192), MAX_PIXELS);
    assert_eq!(at(3, 3, 1.5), Some((5, 5)), "rounded up");
}

#[test]
fn errors_explain_themselves() {
    let cases = [
        (
            RenderError::Scale,
            "the scale must be a finite number above 0",
        ),
        (
            RenderError::Size {
                width: 0,
                height: 5,
            },
            "a surface of 0 by 5 pixels makes an image that is empty or larger than 8192 by 8192",
        ),
        (RenderError::FontUnreadable, "the built-in font didn't load"),
        (
            RenderError::Png("out of memory".into()),
            "couldn't encode the PNG: out of memory",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn an_image_debugs_as_its_size() {
    let image = render(&[], &Theme::default(), Size::new(3, 2)).unwrap();
    assert_eq!(format!("{image:?}"), "Image { width: 3, height: 2, .. }");
}

#[test]
fn the_measurer_measures_as_achart_text_does_at_its_scale() {
    let run = Run {
        content: "AVa",
        size: 13.0,
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    };
    let font = Inter::new().unwrap();
    for scale in [1.0, 1.5] {
        let measure = CpuMeasure::new(scale).unwrap();
        assert_eq!(measure.measure(&run), font.measure(&run, scale), "{scale}");
    }
    // 600 pixels at scale 2 is past the largest size, so only the scale tells them apart.
    let large = Run { size: 600.0, ..run };
    assert!(CpuMeasure::new(1.0).unwrap().measure(&large).advance > 0.0);
    assert_eq!(CpuMeasure::new(2.0).unwrap().measure(&large).advance, 0.0);
    for scale in [0.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            CpuMeasure::new(scale).unwrap_err(),
            RenderError::Scale,
            "{scale}"
        );
    }
}

#[test]
fn a_shadow_darkens_under_and_around_a_surface_and_fades_out() {
    let shadow = Command::Shadow {
        rect: rect(40.0, 40.0, 80.0, 40.0),
        radius: Length::Pixels(8.0),
        color: Paint::Color(Color { a: 200, ..BLACK }),
        offset: Length::Pixels(10.0),
        blur: Length::Pixels(16.0),
    };
    let image = draw(core::slice::from_ref(&shadow), 160, 160);
    let grey = |x, y| image.pixel(x, y).map(|pixel| pixel.r);
    // Inside the moved shape, deeper than the blur: the colour at full strength over white.
    // 255 * (1 - 200/255) is 55, and the stacked bands round a little.
    let inside = grey(80, 70).unwrap();
    assert!(
        (53..=58).contains(&inside),
        "full strength inside: {inside}"
    );
    // At the moved bottom edge, y = 90: about half.
    let edge = grey(80, 90).unwrap();
    assert!((140..=170).contains(&edge), "half at the edge: {edge}");
    // Past the blur, the white is untouched.
    assert_eq!(grey(80, 107), Some(255), "nothing past the blur below");
    assert_eq!(grey(80, 33), Some(255), "nothing past the blur above");
    // The shadow falls down: more below the surface than above it.
    assert!(grey(80, 96) < grey(80, 34), "falls down");
    let column: Vec<u8> = (70..110).map(|y| grey(80, y).unwrap()).collect();
    assert!(
        column.windows(2).all(|pair| pair[0] <= pair[1]),
        "lightens steadily down from the inside: {column:?}"
    );
    // Same commands, same pixels.
    assert!(image == draw(&[shadow], 160, 160), "deterministic");
}

/// Gives Inter SemiBold a format 12 character map with one entry: 'i' draws a zero.
/// A following '0' has to come from the fallback face, which is the built-in SemiBold at 800.
fn zero_for_i() -> achart_text::PreparedFont {
    let mut bytes = include_bytes!("../../achart-text/fonts/Inter-SemiBold.ttf").to_vec();
    // The table directory follows the 12-byte header, one 16-byte record per table.
    let record = bytes[12..]
        .chunks_exact(16)
        .find(|r| r[..4] == *b"cmap")
        .unwrap();
    // Bytes 8 to 11 give the table offset from the start of the font.
    let offset = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
    let zero = Inter::semibold()
        .unwrap()
        .place(Point::new(0.0, 0.0), "0", 20.0)[0]
        .key
        .glyph;
    let i = u32::from('i');
    // The smaller table fits in the original cmap, so other tables keep their offsets.
    let cmap = [
        0x0000_0001_u32, // version 0, one encoding record
        0x0003_000a,     // Windows, full Unicode
        12,              // subtable offset
        0x000c_0000,     // format 12
        28,              // subtable length
        0,               // language
        1,               // one group
        i,               // first character
        i,               // last character
        zero,            // glyph for 'i'
    ];
    for (word, dest) in cmap.into_iter().zip(bytes[offset..].chunks_exact_mut(4)) {
        dest.copy_from_slice(&word.to_be_bytes());
    }
    achart_text::PreparedFont::from_bytes(bytes, 0).unwrap()
}

/// The UI uses Digits: Inter at weight 400 and a face mapping only 'i' to zero at 800.
pub(crate) fn digit_fonts() -> (Theme, Arc<FontRegistry>) {
    use achart_draw::theme::{GenericFamily, Kind, Layer, Value};

    let mut fonts = FontRegistry::new().unwrap();
    fonts.register(
        "Digits",
        400,
        GenericFamily::Serif,
        Inter::new().unwrap().prepared().clone(),
    );
    fonts.register("Digits", 800, GenericFamily::Serif, zero_for_i());
    let fonts = Arc::new(fonts);
    let mut layer = Layer::new("chart");
    layer.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Digits, ui").unwrap(),
    );
    layer.set(
        WeightToken::Strong,
        Value::parse_for(Kind::Weight, "800").unwrap(),
    );
    (Theme::default().with(layer), fonts)
}

#[test]
fn app_fonts_follow_the_theme_and_fall_back_in_the_same_run() {
    use super::render_with_fonts;
    let (theme, fonts) = digit_fonts();
    let size = Size {
        width: 60,
        height: 30,
        scale: 1.5,
    };
    let run = Run {
        content: "i0",
        size: 20.0,
        font: FontToken::Ui.into(),
        weight: WeightToken::Strong.into(),
    };
    let measure = CpuMeasure::with_fonts(size.scale, &theme, Arc::clone(&fonts)).unwrap();
    let bundled = CpuMeasure::new(size.scale).unwrap();
    let digits = Run {
        content: "00",
        ..run.clone()
    };
    let expected = bundled.measure(&digits);
    assert_ne!(
        expected,
        bundled.measure(&run),
        "Inter gives i and 0 different widths"
    );
    assert_eq!(measure.measure(&run), expected);
    // The bundled registry has no Digits family, so both zeros come from Inter.
    let zeros = render(&[font_label(&digits)], &theme, size).unwrap();
    assert_ne!(zeros, render(&[font_label(&run)], &theme, size).unwrap());
    assert_eq!(
        render_with_fonts(&[font_label(&run)], &theme, size, &fonts).unwrap(),
        zeros
    );
    for inter_run in [
        Run {
            weight: WeightToken::Text.into(),
            ..run.clone()
        },
        Run {
            font: Theme::default().font(FontToken::Ui),
            ..run
        },
    ] {
        assert_eq!(
            measure.measure(&inter_run),
            bundled.measure(&inter_run),
            "Inter metrics for {inter_run:?}"
        );
        assert_eq!(
            render_with_fonts(&[font_label(&inter_run)], &theme, size, &fonts).unwrap(),
            render(&[font_label(&inter_run)], &theme, size).unwrap(),
            "Inter pixels for {inter_run:?}"
        );
    }
}

#[test]
fn an_image_lists_each_family_its_text_could_not_use_once() {
    use achart_draw::theme::{Kind, Layer, Value};

    let mut layer = Layer::new("chart");
    layer.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Absent, Inter, Gone, ui").unwrap(),
    );
    let theme = Theme::default().with(layer);
    let run = |font: FontToken| Run {
        content: "1",
        size: 12.0,
        font: font.into(),
        weight: WeightToken::Text.into(),
    };
    let ui = font_label(&run(FontToken::Ui));
    let mono = font_label(&run(FontToken::Mono));
    let size = Size::new(20, 30);
    let image = render(&[ui.clone(), mono, ui.clone()], &theme, size).unwrap();
    // The bundled registry has only Inter, registered as `ui`, so `mono` is missing too.
    assert_eq!(image.missing_families(), ["Absent", "Gone", "mono"]);
    let plain = render(&[ui], &Theme::default(), size).unwrap();
    assert!(plain.missing_families().is_empty());
    let empty = render(&[], &theme, size).unwrap();
    assert!(empty.missing_families().is_empty(), "no text drawn");
}

fn font_label(run: &Run<'_>) -> Command {
    Command::Text {
        origin: Point::new(4.0, 20.0),
        content: run.content.into(),
        size: Length::Pixels(run.size),
        color: BLACK.into(),
        font: run.font.clone(),
        weight: run.weight,
    }
}
