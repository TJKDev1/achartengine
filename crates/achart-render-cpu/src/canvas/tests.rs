#![expect(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    reason = "the styles compared are exact in f32, and glyph pen positions are whole pixels"
)]

use achart_draw::text::Run;
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Color, Point};
use achart_frontend_canvas::{Canvas2d, LineCap};
use achart_text::Inter;
use tiny_skia::Pixmap;

use super::{SkiaCanvas, font_size};

const RED: &str = "#ff0000ff";

/// A canvas 20 by 20 pixels, transparent, drawing in red.
fn canvas(inter: &Inter) -> SkiaCanvas<'_> {
    let mut canvas = SkiaCanvas::new(Pixmap::new(20, 20).unwrap(), inter);
    canvas.set_fill_style(RED);
    canvas.set_stroke_style(RED);
    canvas
}

/// The opacity of the pixel at `(x, y)`.
fn alpha(canvas: &SkiaCanvas<'_>, x: u32, y: u32) -> u8 {
    canvas.pixmap.pixel(x, y).unwrap().alpha()
}

/// Fills a square of `side` pixels at the origin.
fn fill_square(canvas: &mut SkiaCanvas<'_>, side: f64) {
    canvas.begin_path();
    canvas.rect(0.0, 0.0, side, side);
    canvas.fill();
}

#[test]
fn a_font_size_is_its_first_number_of_pixels() {
    let cases = [
        (
            "400 12px \"Inter\", system-ui, sans-serif",
            Some(12.0),
            "a CSS font",
        ),
        ("700 10.5px serif", Some(10.5), "a fraction"),
        ("bold serif", None, "no size"),
        ("400 0px serif", None, "zero"),
        ("400 -3px serif", None, "negative"),
        ("400 infpx serif", None, "infinite"),
        ("400 NaNpx serif", None, "not a number"),
    ];
    for (font, size, case) in cases {
        assert_eq!(font_size(font), size, "{case}");
    }
}

#[test]
fn styles_a_browser_would_refuse_are_ignored() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.set_fill_style("red");
    canvas.set_stroke_style("not a colour");
    canvas.set_line_width(0.0);
    canvas.set_line_width(f64::NAN);
    canvas.set_line_dash(&[1.0, -1.0]);
    canvas.set_line_dash(&[f64::INFINITY]);
    canvas.set_line_dash_offset(f64::NAN);
    canvas.set_font("serif");
    let state = &canvas.state;
    let red = Color::rgb(255, 0, 0);
    assert_eq!((state.fill, state.stroke), (red, red), "colours kept");
    assert_eq!(state.line_width, 1.0, "width kept");
    assert!(state.line_dash.is_empty(), "dashes kept");
    assert_eq!(state.line_dash_offset, 0.0, "offset kept");
    assert_eq!(state.font_size, 10.0, "font kept");
}

#[test]
fn styles_a_browser_would_take_are_set() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.set_fill_style("#01020304");
    canvas.set_stroke_style("#05060708");
    canvas.set_line_width(2.5);
    canvas.set_line_cap(LineCap::Round);
    canvas.set_line_dash(&[1.0, 2.0, 3.0]);
    canvas.set_line_dash_offset(-4.0);
    canvas.set_font("400 13px serif");
    let state = &canvas.state;
    let color = |r, g, b, a| Color { r, g, b, a };
    assert_eq!(state.fill, color(1, 2, 3, 4), "fill");
    assert_eq!(state.stroke, color(5, 6, 7, 8), "stroke");
    assert_eq!(state.line_width, 2.5, "width");
    assert_eq!(state.line_cap, LineCap::Round, "cap");
    assert_eq!(
        state.line_dash,
        [1.0, 2.0, 3.0, 1.0, 2.0, 3.0],
        "an odd list repeats once"
    );
    assert_eq!(state.line_dash_offset, -4.0, "offset");
    assert_eq!(state.font_size, 13.0, "font");
    canvas.set_line_dash(&[]);
    assert!(canvas.state.line_dash.is_empty(), "solid again");
}

#[test]
fn restore_brings_back_what_save_kept() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.save();
    canvas.translate(10.0, 10.0);
    canvas.set_fill_style("#0000ffff");
    canvas.begin_path();
    canvas.rect(0.0, 0.0, 5.0, 5.0);
    canvas.clip();
    canvas.restore();
    // Back at the origin, in red, with no clip.
    fill_square(&mut canvas, 20.0);
    let pixel = canvas.pixmap.pixel(0, 0).unwrap();
    assert_eq!((pixel.red(), pixel.blue()), (255, 0), "red at the origin");
    assert_eq!(alpha(&canvas, 19, 19), 255, "not clipped");
    // A restore with nothing saved changes nothing.
    canvas.set_line_width(3.0);
    canvas.restore();
    assert_eq!(canvas.state.line_width, 3.0);
}

#[test]
fn transforms_scale_then_move() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.set_transform(2.0, 4.0, 0.0);
    canvas.translate(1.0, 1.0);
    canvas.begin_path();
    canvas.rect(0.0, 0.0, 2.0, 2.0);
    canvas.fill();
    // (0, 0) lands at 2 * 1 + 4 = 6 across and 2 down, and the square is 4 pixels a side.
    assert_eq!(alpha(&canvas, 6, 2), 255, "its top-left pixel");
    assert_eq!(alpha(&canvas, 9, 5), 255, "its bottom-right pixel");
    assert_eq!(alpha(&canvas, 5, 2), 0, "left of it");
    assert_eq!(alpha(&canvas, 10, 5), 0, "right of it");
}

#[test]
fn clips_nest_and_an_empty_one_hides_everything() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.save();
    canvas.begin_path();
    canvas.rect(0.0, 0.0, 10.0, 20.0);
    canvas.clip();
    canvas.begin_path();
    canvas.rect(5.0, 0.0, 15.0, 20.0);
    canvas.clip();
    fill_square(&mut canvas, 20.0);
    canvas.restore();
    assert_eq!(alpha(&canvas, 7, 7), 255, "inside both");
    assert_eq!(alpha(&canvas, 2, 7), 0, "outside the second");
    assert_eq!(alpha(&canvas, 12, 7), 0, "outside the first");

    let mut hidden = self::canvas(&inter);
    hidden.begin_path();
    hidden.clip();
    fill_square(&mut hidden, 20.0);
    assert!(
        hidden
            .pixmap
            .pixels()
            .iter()
            .all(|pixel| pixel.alpha() == 0)
    );
}

#[test]
fn paths_are_built_as_a_canvas_builds_them() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    // A line from an empty path starts it, so the triangle has its three corners.
    canvas.begin_path();
    canvas.line_to(0.0, 0.0);
    canvas.line_to(20.0, 0.0);
    canvas.line_to(0.0, 20.0);
    canvas.close_path();
    canvas.fill();
    assert_eq!(alpha(&canvas, 2, 2), 255, "inside the triangle");
    assert_eq!(alpha(&canvas, 17, 17), 0, "past its long side");
    // A rectangle with a negative width and height reaches left and up.
    canvas.begin_path();
    canvas.rect(20.0, 20.0, -3.0, -3.0);
    canvas.fill();
    assert_eq!(alpha(&canvas, 18, 18), 255, "the corner square");
    assert_eq!(alpha(&canvas, 16, 18), 0, "left of it");
    // Filling or stroking an empty path draws nothing.
    let mut empty = self::canvas(&inter);
    empty.begin_path();
    empty.fill();
    empty.stroke();
    assert!(empty.pixmap.pixels().iter().all(|pixel| pixel.alpha() == 0));
}

#[test]
fn fill_rect_leaves_the_path_alone() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.begin_path();
    canvas.move_to(0.0, 10.0);
    canvas.line_to(20.0, 10.0);
    canvas.fill_rect(0.0, 0.0, 2.0, 2.0);
    assert_eq!(alpha(&canvas, 1, 1), 255, "the rectangle is filled");
    canvas.set_line_width(2.0);
    canvas.stroke();
    assert_eq!(alpha(&canvas, 10, 9), 255, "the line still strokes");
    assert_eq!(alpha(&canvas, 10, 1), 0, "the rectangle isn't in the path");
}

#[test]
fn strokes_take_the_width_cap_and_dashes() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.set_line_width(4.0);
    canvas.set_line_cap(LineCap::Round);
    canvas.set_line_dash(&[0.0, 10.0]);
    canvas.set_line_dash_offset(-2.0);
    canvas.begin_path();
    canvas.move_to(0.0, 10.0);
    canvas.line_to(20.0, 10.0);
    canvas.stroke();
    // Round dots 4 wide, 10 apart, the first 2 pixels in.
    assert_eq!(alpha(&canvas, 2, 10), 255, "the first dot");
    assert_eq!(alpha(&canvas, 12, 10), 255, "the second dot");
    assert_eq!(alpha(&canvas, 7, 10), 0, "the gap");
    assert_eq!(alpha(&canvas, 2, 12), 0, "4 wide, not more");
    assert!(alpha(&canvas, 0, 8) < 128, "round, not square");
}

#[test]
fn text_is_drawn_at_its_scaled_size_in_its_colour() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.set_fill_style("#00000080");
    canvas.set_font("400 7px serif");
    canvas.set_transform(2.0, 1.0, 0.0);
    canvas.fill_text("H", 0.5, 8.0);
    // At 2x the H is 14 pixels per em, from (2, 16) on the pixmap.
    let [glyph] = inter.place(Point::new(2.0, 16.0), "H", 14.0)[..] else {
        panic!("one glyph")
    };
    let mask = inter.draw(glyph.key).unwrap();
    let width = usize::try_from(mask.width).unwrap();
    let solid = mask.coverage.iter().position(|&coverage| coverage == 255);
    let solid = solid.unwrap();
    let x = u32::try_from(glyph.x as i32 + mask.left).unwrap();
    let y = u32::try_from(glyph.y as i32 + mask.top).unwrap();
    let column = u32::try_from(solid % width).unwrap();
    let row = u32::try_from(solid / width).unwrap();
    assert_eq!(
        alpha(&canvas, x + column, y + row),
        128,
        "half the colour's alpha"
    );
    let empty = mask.coverage.iter().position(|&coverage| coverage == 0);
    if let Some(empty) = empty {
        let column = u32::try_from(empty % width).unwrap();
        let row = u32::try_from(empty / width).unwrap();
        assert_eq!(alpha(&canvas, x + column, y + row), 0, "no ink, no colour");
    }
}

#[test]
fn text_outside_the_clip_isnt_drawn() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.begin_path();
    canvas.rect(0.0, 0.0, 0.0, 0.0);
    canvas.clip();
    canvas.set_font("400 16px serif");
    canvas.fill_text("HH", 0.0, 16.0);
    assert!(
        canvas
            .pixmap
            .pixels()
            .iter()
            .all(|pixel| pixel.alpha() == 0)
    );
}

#[test]
fn text_is_measured_at_the_transforms_scale() {
    let inter = Inter::new().unwrap();
    let mut canvas = canvas(&inter);
    canvas.set_font("400 600px serif");
    let unscaled = canvas.measure_text("AVa");
    let run = Run {
        content: "AVa",
        size: 600.0,
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    };
    let metrics = inter.measure(&run, 1.0);
    assert_eq!(unscaled.width, f64::from(metrics.advance), "width");
    assert_eq!(unscaled.ascent, f64::from(metrics.ascent), "ascent");
    assert_eq!(unscaled.descent, f64::from(metrics.descent), "descent");
    // At 2x it shapes at 1200 pixels, past the largest size, so it measures nothing.
    canvas.set_transform(2.0, 0.0, 0.0);
    assert_eq!(canvas.measure_text("AVa").width, 0.0, "scaled");
}
